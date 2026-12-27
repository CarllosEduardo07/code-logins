//! When a login a switch set aside may go.
//!
//! A switch keeps the live login aside (`.unclaimed-*`) when it can't tell that
//! it belongs to the account being left. Nothing reads those again: they are
//! there for a person to recover. So they go with the account they belong to,
//! or after a while, but never while one may be the only working login of an
//! account that is still here.

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use super::active_usage::{backup_is_newer, same_oauth_lineage};
use super::error::SwitchError;
use super::registry::{read_sequence_data, refuse_pending_recovery, vault_lock_path, GuiStoreHost};
use super::switch::tokens_wiped;
use crate::credentials::{CredentialError, CredentialStore, DisplacedLogin};
use crate::model::Account;
use crate::oauth;
use crate::oauth_quarantine::OAuthQuarantine;
use crate::paths;

/// How long a login set aside is kept.
const KEEP_DAYS: i64 = 30;

/// A registered account, straight from its record: one missing from the
/// rotation order still counts here.
pub(super) struct Registered {
    pub(super) number: String,
    pub(super) account: Account,
    /// Its saved logins, newest first. `None` when they can't be read.
    logins: Option<Vec<String>>,
}

impl Registered {
    /// Its working login, if it has one.
    fn working(&self) -> Option<&str> {
        let login = self.logins.as_ref()?.first()?;
        let rejected = oauth::credential_fingerprint(login).is_some_and(|fingerprint| {
            OAuthQuarantine::new(paths::backup_root())
                .is_rejected(&self.account.refresh_key(), &fingerprint)
        });
        (!tokens_wiped(login) && !rejected).then_some(login)
    }

    /// Whether `login` is this account's, by the ids inside it or because it is
    /// one of its saved logins.
    fn owns(&self, login: &str) -> bool {
        self.has_ids_of(login) == Some(true) || self.has_saved(login)
    }

    /// Whether `login` is one of its saved logins.
    pub(super) fn has_saved(&self, login: &str) -> bool {
        let mut saved = self.logins.iter().flatten();
        saved.any(|own| same_oauth_lineage(own, login))
    }

    /// `None` when either side has no account id to compare.
    pub(super) fn has_ids_of(&self, login: &str) -> Option<bool> {
        let (account, org) = oauth::login_ids(login);
        let same_account = account? == self.account.uuid.as_deref()?.trim();
        let other_org = match (&org, &self.account.organization_uuid) {
            (Some(theirs), Some(own)) => theirs != own.trim(),
            _ => false,
        };
        Some(same_account && !other_org)
    }
}

/// Every account in `data`. `None` when it has no list of accounts, which is
/// not the same as an empty one.
pub(super) fn registered(
    store: &mut CredentialStore<GuiStoreHost>,
    data: &Map<String, Value>,
) -> Option<Vec<Registered>> {
    let accounts = data.get("accounts").and_then(Value::as_object)?;
    let text = |record: &Value, key: &str| {
        let value = record.get(key).and_then(Value::as_str).unwrap_or_default();
        (!value.trim().is_empty()).then(|| value.to_string())
    };
    let read = |(number, record): (&String, &Value)| {
        let email = text(record, "email").unwrap_or_default();
        let logins = store
            .read_account_credentials_checked(number, &email)
            .ok()
            .map(|login| {
                let mut logins = vec![login, store.read_previous_backup(number, &email)];
                logins.retain(|login| !login.is_empty());
                logins
            });
        Registered {
            number: number.clone(),
            account: Account {
                email,
                uuid: text(record, "uuid"),
                organization_uuid: text(record, "organizationUuid"),
                ..Default::default()
            },
            logins,
        }
    };
    Some(accounts.iter().map(read).collect())
}

/// The logins set aside that belong to `removed` and to nobody in `remaining`.
/// None while the live login can't be read: it could be one of them.
pub(super) fn owned_only_by(
    store: &mut CredentialStore<GuiStoreHost>,
    removed: &Registered,
    remaining: &[Registered],
) -> Vec<DisplacedLogin> {
    let Some(live) = store.read_active_credentials_certain() else {
        return Vec::new();
    };
    let mut displaced = store.displaced_logins();
    displaced.retain(|kept| {
        removed.owns(&kept.login)
            && !remaining.iter().any(|account| account.owns(&kept.login))
            && !same_oauth_lineage(&live, &kept.login)
    });
    displaced
}

/// Keep a copy of a live login that is about to be replaced and may be saved
/// nowhere. One copy, however often the same login comes back.
pub(super) fn set_live_aside(
    store: &mut CredentialStore<GuiStoreHost>,
    live: &str,
) -> Result<(), CredentialError> {
    let kept = store.displaced_logins();
    if kept
        .iter()
        .any(|kept| same_oauth_lineage(&kept.login, live))
    {
        return Ok(());
    }
    let mut context = Map::new();
    context.insert(
        "reason".to_string(),
        Value::String("replaced-live-login".to_string()),
    );
    store.write_unclaimed_credential(live, context).map(|_| ())
}

/// The account a login belongs to.
pub(crate) struct LoginOwner {
    pub(crate) number: String,
    pub(crate) email: String,
    /// Known from the login itself, not only guessed.
    pub(crate) proven: bool,
}

/// Whose `login` is. `guess` decides only what the login leaves open, and never
/// against the ids inside it.
pub(crate) fn owner_of(
    store: &mut CredentialStore<GuiStoreHost>,
    data: &Map<String, Value>,
    login: &str,
    guess: Option<&str>,
) -> Option<LoginOwner> {
    let accounts = registered(store, data)?;
    let owners: Vec<&Registered> = accounts
        .iter()
        .filter(|account| account.owns(login))
        .collect();
    let (owner, proven) = match owners.as_slice() {
        [owner] => (*owner, true),
        _ => {
            let guessed = accounts
                .iter()
                .find(|account| Some(account.number.as_str()) == guess)?;
            if guessed.has_ids_of(login) == Some(false) {
                return None;
            }
            (guessed, false)
        }
    };
    Some(LoginOwner {
        number: owner.number.clone(),
        email: owner.account.email.clone(),
        proven,
    })
}

/// Whether every account `login` could belong to has a working login of its
/// own that is not older.
fn is_spare(login: &str, accounts: &[Registered]) -> bool {
    accounts
        .iter()
        .filter(|account| account.owns(login) || account.has_ids_of(login).is_none())
        .all(|account| {
            account
                .working()
                .is_some_and(|own| !backup_is_newer(login, own))
        })
}

/// Delete the logins set aside more than [`KEEP_DAYS`] ago that no account can
/// still need. Best-effort, run once at startup; returns how many went. One
/// that can't be read stays, and so does every one while the registry or the
/// live login can't be read.
pub fn sweep_displaced_logins() -> Result<usize, SwitchError> {
    sweep_displaced_logins_at(Utc::now())
}

fn sweep_displaced_logins_at(now: DateTime<Utc>) -> Result<usize, SwitchError> {
    let _lock = crate::locking::acquire_or_err(vault_lock_path(), crate::locking::DEFAULT_TIMEOUT)?;
    refuse_pending_recovery()?;

    let mut store = CredentialStore::new(GuiStoreHost);
    let mut old = store.displaced_logins();
    old.retain(|kept| now - kept.since > chrono::Duration::days(KEEP_DAYS));
    if old.is_empty() {
        return Ok(0);
    }
    let accounts = read_sequence_data().and_then(|data| registered(&mut store, &data));
    let (Some(accounts), Some(live)) = (accounts, store.read_active_credentials_certain()) else {
        return Ok(0);
    };
    old.retain(|kept| !same_oauth_lineage(&live, &kept.login) && is_spare(&kept.login, &accounts));
    store.remove_displaced_logins(&old)?;
    Ok(old.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::switcher::registry::{accounts_file, credentials_dir};
    use crate::switcher::remove_account;
    use crate::switcher::test_fixtures::{setup_env, write_json_file};

    fn login(refresh: &str, account: Option<&str>, expires_at: f64) -> String {
        let mut login = serde_json::json!({"claudeAiOauth": {
            "accessToken": format!("access-{refresh}"),
            "refreshToken": refresh,
            "expiresAt": expires_at,
        }});
        if let Some(account) = account {
            login["claudeAiOauth"]["accountUuid"] = account.into();
        }
        login.to_string()
    }

    /// Accounts 1 (live) and 2, each with a saved login.
    fn seed(store: &mut CredentialStore<GuiStoreHost>) {
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1, 2],
                "accounts": {
                    "1": {"email": "a@example.com", "uuid": "u-1", "organizationUuid": "org-1"},
                    "2": {"email": "b@example.com", "uuid": "u-2", "organizationUuid": "org-2"}
                }
            }),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount": {"emailAddress": "a@example.com", "organizationUuid": "org-1"}}),
        );
        let one = login("one", Some("u-1"), 5e12);
        std::fs::create_dir_all(paths::claude_config_home()).unwrap();
        std::fs::write(paths::credentials_path(), &one).unwrap();
        store
            .write_account_credentials("1", "a@example.com", &one)
            .unwrap();
        store
            .write_account_credentials("2", "b@example.com", &login("two", Some("u-2"), 5e12))
            .unwrap();
    }

    fn set_aside(store: &mut CredentialStore<GuiStoreHost>, id: &str, login: &str) {
        store
            .write_unclaimed_credential_named(id, login, Map::new())
            .unwrap();
    }

    fn kept(store: &CredentialStore<GuiStoreHost>) -> Vec<String> {
        let mut ids: Vec<String> = store.list_unclaimed_credentials().keys().cloned().collect();
        ids.sort();
        ids
    }

    fn in_31_days() -> DateTime<Utc> {
        Utc::now() + chrono::Duration::days(31)
    }

    #[test]
    fn removing_an_account_takes_only_the_logins_that_are_surely_its_own() {
        let _env = setup_env();
        let mut store = CredentialStore::new(GuiStoreHost);
        seed(&mut store);
        set_aside(&mut store, "by-id", &login("older", Some("u-2"), 1.0));
        set_aside(&mut store, "by-lineage", &login("two", None, 1.0));
        set_aside(&mut store, "of-one", &login("older-1", Some("u-1"), 1.0));
        set_aside(&mut store, "unknown", &login("mystery", None, 1.0));
        std::fs::write(credentials_dir().join(".unclaimed-broken.enc"), "{").unwrap();

        remove_account(2).unwrap();

        assert_eq!(kept(&store), ["broken", "of-one", "unknown"]);
        let one = store.read_account_credentials("1", "a@example.com");
        assert!(one.contains("access-one"));
    }

    #[test]
    fn a_login_two_accounts_could_own_stays_when_one_is_removed() {
        let _env = setup_env();
        let mut store = CredentialStore::new(GuiStoreHost);
        seed(&mut store);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1, 2, 3],
                "accounts": {
                    "1": {"email": "a@example.com", "uuid": "u-1", "organizationUuid": "org-1"},
                    "2": {"email": "b@example.com", "uuid": "u-2", "organizationUuid": "org-2"},
                    "3": {"email": "b@example.com", "uuid": "u-2", "organizationUuid": "org-3"}
                }
            }),
        );
        set_aside(&mut store, "shared", &login("older", Some("u-2"), 1.0));

        remove_account(2).unwrap();

        assert_eq!(kept(&store), ["shared"]);
    }

    #[test]
    fn old_logins_go_once_every_possible_owner_has_a_working_one() {
        let _env = setup_env();
        let mut store = CredentialStore::new(GuiStoreHost);
        seed(&mut store);
        set_aside(&mut store, "spare", &login("older", Some("u-2"), 1.0));
        set_aside(&mut store, "stranger", &login("else", Some("u-9"), 1.0));
        set_aside(&mut store, "unknown", &login("mystery", None, 1.0));
        set_aside(&mut store, "newer", &login("renewed", Some("u-2"), 6e12));
        set_aside(&mut store, "is-live", &login("one", None, 1.0));
        store.stash_successor("2", "spent", "successor").unwrap();
        std::fs::write(credentials_dir().join(".unclaimed-broken.enc"), "{").unwrap();
        let before = kept(&store);

        assert_eq!(sweep_displaced_logins().unwrap(), 0, "all are recent");
        assert_eq!(kept(&store), before);

        assert_eq!(sweep_displaced_logins_at(in_31_days()).unwrap(), 3);
        let left = kept(&store);
        assert_eq!(left[..3], ["broken", "is-live", "newer"]);
        assert!(left[3].starts_with("successor-2-") && left.len() == 4);
        assert!(!store.stashed_successors("2").unwrap().is_empty());
    }

    #[test]
    fn an_old_login_stays_while_a_possible_owner_has_none_that_works() {
        let _env = setup_env();
        let mut store = CredentialStore::new(GuiStoreHost);
        seed(&mut store);
        set_aside(&mut store, "its-own", &login("older", Some("u-2"), 1.0));
        set_aside(&mut store, "unknown", &login("mystery", None, 1.0));
        let path = credentials_dir().join(".creds-2-b@example.com.enc");
        let working = std::fs::read(&path).unwrap();

        // Unreadable, missing, signed out, and known to be dead.
        std::fs::write(&path, "{").unwrap();
        assert_eq!(sweep_displaced_logins_at(in_31_days()).unwrap(), 0);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(sweep_displaced_logins_at(in_31_days()).unwrap(), 0);
        let wiped = r#"{"claudeAiOauth":{"accessToken":"","refreshToken":""}}"#;
        store
            .write_account_credentials("2", "b@example.com", wiped)
            .unwrap();
        assert_eq!(sweep_displaced_logins_at(in_31_days()).unwrap(), 0);
        std::fs::write(&path, &working).unwrap();
        let two = login("two", Some("u-2"), 5e12);
        let account = Account {
            email: "b@example.com".into(),
            organization_uuid: Some("org-2".into()),
            ..Default::default()
        };
        let quarantine = OAuthQuarantine::new(paths::backup_root());
        let dead = oauth::credential_fingerprint(&two).unwrap();
        quarantine
            .reject(&account.refresh_key(), &dead, Utc::now())
            .unwrap();
        assert_eq!(sweep_displaced_logins_at(in_31_days()).unwrap(), 0);

        quarantine
            .clear_obsolete(&account.refresh_key(), "another")
            .unwrap();
        assert_eq!(sweep_displaced_logins_at(in_31_days()).unwrap(), 2);
        assert!(kept(&store).is_empty());
    }

    #[test]
    fn an_unreadable_registry_or_a_pending_recovery_sweeps_nothing() {
        let _env = setup_env();
        let mut store = CredentialStore::new(GuiStoreHost);
        seed(&mut store);
        set_aside(&mut store, "spare", &login("older", Some("u-2"), 1.0));

        crate::switch_transaction::set_recovery_requirement(Some("repair".into()));
        assert!(sweep_displaced_logins_at(in_31_days()).is_err());
        crate::switch_transaction::set_recovery_requirement(None);

        for registry in ["", "{", "{}"] {
            std::fs::write(accounts_file(), registry).unwrap();
            assert_eq!(sweep_displaced_logins_at(in_31_days()).unwrap(), 0);
        }
        assert_eq!(kept(&store), ["spare"]);
    }

    #[test]
    fn the_admin_key_goes_with_the_last_account_that_uses_it() {
        let _env = setup_env();
        let mut store = CredentialStore::new(GuiStoreHost);
        seed(&mut store);
        let mut registry: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        // Two people of one organisation share its key. The second is missing
        // from the rotation order, which must not make it count less.
        registry["accounts"]["3"] =
            serde_json::json!({"email": "c@example.com", "organizationUuid": "org-2"});
        write_json_file(&accounts_file(), &registry);
        crate::billing::write_admin_key("org:org-1", Some("admin-one")).unwrap();
        crate::billing::write_admin_key("org:org-2", Some("admin-two")).unwrap();

        remove_account(2).unwrap();
        assert!(crate::billing::read_admin_key("org:org-2").is_some());

        remove_account(3).unwrap();
        assert!(crate::billing::read_admin_key("org:org-2").is_none());
        assert_eq!(
            crate::billing::read_admin_key("org:org-1").as_deref(),
            Some("admin-one")
        );
    }

    #[test]
    fn keys_earlier_removals_left_behind_are_swept() {
        let _env = setup_env();
        let mut store = CredentialStore::new(GuiStoreHost);
        seed(&mut store);
        crate::billing::write_admin_key("org:org-1", Some("admin-one")).unwrap();
        crate::billing::write_admin_key("org:gone", Some("admin-gone")).unwrap();

        crate::switcher::sweep_orphaned_slot_files().unwrap();

        assert!(crate::billing::read_admin_key("org:gone").is_none());
        assert!(crate::billing::read_admin_key("org:org-1").is_some());
    }
}
