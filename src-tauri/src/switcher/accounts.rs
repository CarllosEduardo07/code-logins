//! Listing the managed accounts and telling which one is live. Never touches the
//! network.

use serde_json::{Map, Value};

use super::active_usage::same_oauth_lineage;
use super::error::SwitchError;
use super::manage::ACCOUNT_COLOURS;
use super::registry::{read_sequence_data, GuiStoreHost};
use crate::credentials::CredentialStore;
use crate::model::{Account, AccountKind, BillingLimits, UsageStatus};
use crate::oauth;
use crate::paths;

/// Slot number of the live login, or `None` when there is none or it is
/// unmanaged. Decided from the login itself, see [`live_account_number`]
/// (never from the stored `activeAccountNumber`, which is just cswap's own
/// memory of where it left things and can drift from what's actually live).
pub(super) fn current_account_number(data: &Map<String, Value>) -> Option<String> {
    let mut store = CredentialStore::new(GuiStoreHost);
    let live = store.read_active_credentials_certain();
    live_account_number(&mut store, data, live.as_deref())
}

/// Which slot `live` belongs to, mirroring cswap's `_active_slot`: the ids
/// inside the login, then a slot whose backup is the same login, then the name
/// in `~/.claude.json`, which another program can change under the login.
fn live_account_number(
    store: &mut CredentialStore<GuiStoreHost>,
    data: &Map<String, Value>,
    live: Option<&str>,
) -> Option<String> {
    let labelled = labelled_account_number(data);
    let Some(live) = live.filter(|live| !live.is_empty()) else {
        return labelled;
    };
    let accounts = data.get("accounts").and_then(Value::as_object)?;
    let text = |record: &Value, key: &str| {
        let value = record.get(key).and_then(Value::as_str).unwrap_or_default();
        value.trim().to_string()
    };

    let mut ruled_out: Vec<&String> = Vec::new();
    if let (Some(account_id), org_id) = oauth::login_ids(live) {
        let org_id = org_id.unwrap_or_default();
        let mut fits: Vec<(&String, String)> = Vec::new();
        for (num, record) in accounts {
            let (uuid, org) = (text(record, "uuid"), text(record, "organizationUuid"));
            if uuid.is_empty() {
                continue;
            }
            if uuid == account_id && (org == org_id || org.is_empty() || org_id.is_empty()) {
                fits.push((num, org));
            } else {
                ruled_out.push(num);
            }
        }
        if fits.len() > 1 {
            fits.retain(|(_, org)| *org == org_id);
        }
        if let [(num, _)] = fits.as_slice() {
            return Some((*num).clone());
        }
    }

    let mut holds_live = |num: &String| {
        let email = accounts.get(num).map(|record| text(record, "email"));
        email.is_some_and(|email| {
            same_oauth_lineage(&store.read_account_credentials(num, &email), live)
        })
    };
    let labelled = labelled.filter(|num| !ruled_out.contains(&num));
    if labelled.as_ref().is_some_and(&mut holds_live) {
        return labelled;
    }
    let holders: Vec<&String> = accounts
        .keys()
        .filter(|num| !ruled_out.contains(num) && labelled.as_ref() != Some(*num))
        .filter(|num| holds_live(num))
        .collect();
    match holders.as_slice() {
        [num] => Some((*num).clone()),
        _ => labelled,
    }
}

/// Whether an interrupted switch left a login live without anyone being able to
/// tell whose it is: recovery then saves `activeAccountNumber` as `null`. The
/// name in `~/.claude.json` is no proof of the owner until the next switch.
pub(super) fn live_owner_unknown(data: &Map<String, Value>) -> bool {
    data.get("activeAccountNumber").is_some_and(Value::is_null)
}

/// The slot named by `~/.claude.json`'s `oauthAccount` block.
fn labelled_account_number(data: &Map<String, Value>) -> Option<String> {
    let text = std::fs::read_to_string(paths::global_config_path()).ok()?;
    slot_named_by(data, &serde_json::from_str(&text).ok()?)
}

/// The slot named by the `oauthAccount` block of a `~/.claude.json`.
pub(crate) fn slot_named_by(data: &Map<String, Value>, config: &Value) -> Option<String> {
    let oauth_account = config.get("oauthAccount")?.as_object()?;
    let email = oauth_account
        .get("emailAddress")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let organization_uuid = oauth_account
        .get("organizationUuid")
        .and_then(Value::as_str)
        .unwrap_or("");

    let accounts = data.get("accounts").and_then(Value::as_object)?;
    for (num, record) in accounts {
        let record_email = record.get("email").and_then(Value::as_str).unwrap_or("");
        let record_org = record
            .get("organizationUuid")
            .and_then(Value::as_str)
            .unwrap_or("");
        if record_email == email && record_org == organization_uuid {
            return Some(num.clone());
        }
    }
    None
}

/// Who Claude Code is signed in as, by name only.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentLogin {
    pub email: String,
    /// The account in this app's list with that name, if it is there.
    pub account_number: Option<u32>,
}

/// Reads the name in `~/.claude.json`, never the login, so macOS asks nothing.
pub fn current_login() -> Option<CurrentLogin> {
    if paths::claude_login_present() == Some(false) {
        return None;
    }
    let text = std::fs::read_to_string(paths::global_config_path()).ok()?;
    let config: Value = serde_json::from_str(&text).ok()?;
    let email = config.get("oauthAccount")?.get("emailAddress")?.as_str()?;
    if email.trim().is_empty() {
        return None;
    }
    let data = read_sequence_data().unwrap_or_default();
    Some(CurrentLogin {
        email: email.to_string(),
        account_number: labelled_account_number(&data).and_then(|num| num.parse().ok()),
    })
}

// ---------------------------------------------------------------------------
// Account enumeration (no network) — mirrors the account-row half of
// `_build_list_payload` / `account_row`, without the usage fetch.
// ---------------------------------------------------------------------------

/// Enumerate every managed account, marking the one whose credential is
/// currently live. Pure local I/O — never touches the network.
///
/// A missing or unreadable `sequence.json` is treated as "no accounts
/// managed yet" (an empty list), matching Python's `_read_json` tolerance
/// for a corrupt/absent registry rather than raising.
pub fn read_accounts() -> Result<Vec<Account>, SwitchError> {
    let data = read_sequence_data().unwrap_or_default();
    Ok(accounts_from_sequence(&data))
}

fn accounts_from_sequence(data: &Map<String, Value>) -> Vec<Account> {
    accounts_with_active(data, current_account_number(data))
}

/// [`accounts_from_sequence`] with the account in use already decided. `None`
/// marks none, for callers that don't look at `active`.
pub(super) fn accounts_with_active(
    data: &Map<String, Value>,
    active_num: Option<String>,
) -> Vec<Account> {
    let accounts_map = match data.get("accounts").and_then(Value::as_object) {
        Some(m) => m,
        None => return Vec::new(),
    };

    // Prefer the recorded rotation order; fall back to numeric slot order for
    // a registry with accounts but no (or a malformed) `sequence` array.
    let order: Vec<String> = match data.get("sequence").and_then(Value::as_array) {
        Some(seq) => seq
            .iter()
            .filter_map(|v| {
                v.as_u64()
                    .map(|n| n.to_string())
                    .or_else(|| v.as_str().map(str::to_string))
            })
            .collect(),
        None => {
            let mut nums: Vec<String> = accounts_map.keys().cloned().collect();
            nums.sort_by_key(|s| s.parse::<u64>().unwrap_or(u64::MAX));
            nums
        }
    };

    let mut out = Vec::with_capacity(order.len());
    for num_str in order {
        let Some(record) = accounts_map.get(&num_str).and_then(Value::as_object) else {
            continue;
        };
        let Ok(number) = num_str.parse::<u32>() else {
            continue;
        };
        let email = record
            .get("email")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let uuid = record
            .get("uuid")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string);
        let org_uuid_raw = record
            .get("organizationUuid")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let organization_uuid = if org_uuid_raw.is_empty() {
            None
        } else {
            Some(org_uuid_raw.clone())
        };
        let organization_name = record
            .get("organizationName")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let alias = record
            .get("alias")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let colour = record
            .get("colour")
            .and_then(Value::as_u64)
            .and_then(|colour| u8::try_from(colour).ok())
            .filter(|colour| ACCOUNT_COLOURS.contains(colour));
        // Disabled ("held out of rotation") is a separate boolean field in
        // cswap's JSON; this model folds it into `UsageStatus::Disabled`,
        // which is exactly what that variant's doc comment describes and is
        // what `Account::is_switchable` already keys off.
        let disabled = record
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let active = active_num.as_deref() == Some(num_str.as_str());
        let kind = if is_pay_as_you_go_record(record) {
            AccountKind::ApiKey
        } else {
            AccountKind::Subscription
        };
        let billing_limits = BillingLimits {
            monthly_limit_usd: record.get("monthlyLimitUsd").and_then(Value::as_f64),
            prepaid_balance_usd: record.get("prepaidBalanceUsd").and_then(Value::as_f64),
            balance_set_at: record
                .get("balanceSetAt")
                .and_then(Value::as_str)
                .map(str::to_string),
        };

        out.push(Account {
            linked: crate::links::login_home(&num_str, &email).is_some(),
            number,
            email,
            uuid,
            alias,
            organization_name,
            organization_uuid,
            is_organization: Some(!org_uuid_raw.is_empty()),
            active,
            usage_status: if disabled {
                UsageStatus::Disabled
            } else if kind == AccountKind::ApiKey {
                UsageStatus::PayAsYouGo
            } else {
                UsageStatus::Unknown
            },
            usage: None,
            usage_fetched_at: None,
            usage_age_seconds: None,
            checks_refused: false,
            kind,
            billing: None,
            billing_limits,
            login_expires_at: None,
            colour,
        });
    }
    out
}

/// Whether a registry record bills from API credits: a raw managed API key
/// (`kind: "api_key"`) or a Console key stored as a setup token
/// (`consoleKey: true`).
pub(super) fn is_pay_as_you_go_record(record: &Map<String, Value>) -> bool {
    record.get("kind").and_then(Value::as_str) == Some("api_key")
        || record.get("consoleKey").and_then(Value::as_bool) == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::switcher::test_fixtures::{oauth_creds_json, seed_two_accounts, setup_env};

    // -- read_accounts ----------------------------------------------------------

    #[test]
    fn read_accounts_marks_the_live_login_as_active() {
        let _env = setup_env();
        seed_two_accounts();

        let accounts = read_accounts().unwrap();
        assert_eq!(accounts.len(), 2);
        let alpha = accounts.iter().find(|a| a.number == 1).unwrap();
        let bravo = accounts.iter().find(|a| a.number == 2).unwrap();
        assert!(alpha.active);
        assert!(!bravo.active);
        assert_eq!(alpha.organization_uuid.as_deref(), Some("org-1"));
        assert_eq!(alpha.is_organization, Some(true));
    }

    #[test]
    fn read_accounts_is_empty_when_no_registry_exists() {
        let _env = setup_env();
        assert!(read_accounts().unwrap().is_empty());
    }

    #[test]
    fn the_account_in_use_comes_from_the_login_not_from_a_stale_name_in_the_config() {
        let _env = setup_env();
        seed_two_accounts();
        let live = oauth_creds_json("bravo-refresh", "bravo-access");
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("2", "bravo@example.com", &live)
            .unwrap();
        std::fs::write(paths::credentials_path(), &live).unwrap();

        // The config still names alpha; the login belongs to bravo.
        let sequence = read_sequence_data().unwrap();
        assert_eq!(current_account_number(&sequence).as_deref(), Some("2"));
    }
}
