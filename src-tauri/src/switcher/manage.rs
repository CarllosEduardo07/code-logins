//! Changing accounts that are already registered.

use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value};

use super::accounts::{current_account_number, is_pay_as_you_go_record};
use super::displaced::{owned_only_by, registered};
use super::error::SwitchError;
use super::names::check_alias;
use super::registry::{
    account_config_path, read_sequence_data, refuse_pending_recovery, vault_lock_path,
    write_sequence_data, GuiStoreHost,
};
use super::switch::refuse_linked;
use crate::credentials::CredentialStore;

/// Hold an account out of (`enabled = false`) or return it to
/// (`enabled = true`) automatic rotation.
///
/// A disabled slot stays managed and remains a valid explicit switch target —
/// only auto-switch and the usage-aware strategies skip it (this mirrors
/// `Account::is_switchable` on the read side, which already excludes
/// [`crate::model::UsageStatus::Disabled`]).
///
/// Refuses via [`SwitchError::CannotDisableActive`] to disable the account
/// that is *currently* live: doing so would leave auto-switch with no valid
/// home to land on next, since the active account keeps running until the
/// user explicitly switches away from it regardless of this flag.
pub fn set_account_enabled(number: u32, enabled: bool) -> Result<(), SwitchError> {
    set_account_enabled_with_timeout(number, enabled, crate::locking::DEFAULT_TIMEOUT)
}

fn set_account_enabled_with_timeout(
    number: u32,
    enabled: bool,
    timeout: Duration,
) -> Result<(), SwitchError> {
    // `disabled` lives only in our own sequence.json — vault-only, same
    // reasoning as `add_current_account_with_timeout`.
    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;

    let mut data = read_sequence_data().ok_or(SwitchError::NoAccountsManaged)?;
    let num = number.to_string();

    let exists = data
        .get("accounts")
        .and_then(Value::as_object)
        .map(|accounts| accounts.contains_key(&num))
        .unwrap_or(false);
    if !exists {
        return Err(SwitchError::UnknownAccount(num));
    }

    if !enabled && current_account_number(&data).as_deref() == Some(num.as_str()) {
        return Err(SwitchError::CannotDisableActive(num));
    }

    if let Some(record) = data
        .get_mut("accounts")
        .and_then(Value::as_object_mut)
        .and_then(|accounts| accounts.get_mut(&num))
        .and_then(Value::as_object_mut)
    {
        if enabled {
            record.shift_remove("disabled");
        } else {
            record.insert("disabled".to_string(), Value::Bool(true));
        }
    }
    data.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    write_sequence_data(&data)?;

    Ok(())
}

// ---------------------------------------------------------------------------
// Account management: alias / remove / reorder.
//
// Registry-only edits follow `set_account_enabled_with_timeout` exactly: vault
// lock, recovery gate, read, mutate, stamp `lastUpdated`, atomic write.
// ---------------------------------------------------------------------------

/// Longest alias accepted, in characters. Long enough for a real name, short
/// enough to fit a tray menu row.
pub const MAX_ALIAS_CHARS: usize = 40;

/// Set or clear the display alias of `number`.
///
/// Whitespace is trimmed; `None` or an empty result removes the alias so the
/// account falls back to its (masked) email.
pub fn set_account_alias(number: u32, alias: Option<&str>) -> Result<(), SwitchError> {
    set_account_alias_with_timeout(number, alias, crate::locking::DEFAULT_TIMEOUT)
}

fn set_account_alias_with_timeout(
    number: u32,
    alias: Option<&str>,
    timeout: Duration,
) -> Result<(), SwitchError> {
    // Validated before the lock: a refusal must cost nothing.
    let alias = alias.map(str::trim).filter(|a| !a.is_empty());
    check_alias(alias)?;

    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;

    let mut data = read_sequence_data().ok_or(SwitchError::NoAccountsManaged)?;
    let num = number.to_string();

    let Some(record) = data
        .get_mut("accounts")
        .and_then(Value::as_object_mut)
        .and_then(|accounts| accounts.get_mut(&num))
        .and_then(Value::as_object_mut)
    else {
        return Err(SwitchError::UnknownAccount(num));
    };
    match alias {
        Some(a) => {
            record.insert("alias".to_string(), Value::String(a.to_string()));
        }
        None => {
            record.shift_remove("alias");
        }
    }
    data.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    write_sequence_data(&data)?;

    Ok(())
}

/// The account colours a user can pick.
pub(super) const ACCOUNT_COLOURS: std::ops::RangeInclusive<u8> = 1..=5;

/// Set or clear the colour of `number`. `None` goes back to the automatic one.
pub fn set_account_colour(number: u32, colour: Option<u8>) -> Result<(), SwitchError> {
    set_account_colour_with_timeout(number, colour, crate::locking::DEFAULT_TIMEOUT)
}

fn set_account_colour_with_timeout(
    number: u32,
    colour: Option<u8>,
    timeout: Duration,
) -> Result<(), SwitchError> {
    if colour.is_some_and(|colour| !ACCOUNT_COLOURS.contains(&colour)) {
        return Err(SwitchError::InvalidInput(
            "an account colour must be a number from 1 to 5".to_string(),
        ));
    }

    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;

    let mut data = read_sequence_data().ok_or(SwitchError::NoAccountsManaged)?;
    let num = number.to_string();

    let Some(record) = data
        .get_mut("accounts")
        .and_then(Value::as_object_mut)
        .and_then(|accounts| accounts.get_mut(&num))
        .and_then(Value::as_object_mut)
    else {
        return Err(SwitchError::UnknownAccount(num));
    };
    match colour {
        Some(colour) => {
            record.insert("colour".to_string(), Value::from(colour));
        }
        None => {
            record.shift_remove("colour");
        }
    }
    data.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    write_sequence_data(&data)?;

    Ok(())
}

/// Largest dollar figure accepted for a limit or balance: anything above is a
/// typo, not a budget.
const MAX_BILLING_USD: f64 = 10_000_000.0;

/// Set or clear an API account's monthly limit and prepaid balance.
///
/// `balanceSetAt` records when the balance was entered, so spend is counted
/// from then; it is restamped only when the balance itself changes, so saving
/// the form again does not forget what was spent.
pub fn set_billing_limits(
    number: u32,
    monthly_limit_usd: Option<f64>,
    prepaid_balance_usd: Option<f64>,
) -> Result<(), SwitchError> {
    set_billing_limits_with_timeout(
        number,
        monthly_limit_usd,
        prepaid_balance_usd,
        crate::locking::DEFAULT_TIMEOUT,
    )
}

fn set_billing_limits_with_timeout(
    number: u32,
    monthly_limit_usd: Option<f64>,
    prepaid_balance_usd: Option<f64>,
    timeout: Duration,
) -> Result<(), SwitchError> {
    for value in [monthly_limit_usd, prepaid_balance_usd]
        .into_iter()
        .flatten()
    {
        if !value.is_finite() || !(0.0..MAX_BILLING_USD).contains(&value) {
            return Err(SwitchError::InvalidInput(
                "enter a dollar amount of 0 or more".to_string(),
            ));
        }
    }

    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;

    let mut data = read_sequence_data().ok_or(SwitchError::NoAccountsManaged)?;
    let num = number.to_string();
    let Some(record) = data
        .get_mut("accounts")
        .and_then(Value::as_object_mut)
        .and_then(|accounts| accounts.get_mut(&num))
        .and_then(Value::as_object_mut)
    else {
        return Err(SwitchError::UnknownAccount(num));
    };
    if !is_pay_as_you_go_record(record) {
        return Err(SwitchError::InvalidInput(
            "only API-key accounts have a money limit".to_string(),
        ));
    }
    match monthly_limit_usd {
        Some(limit) => {
            record.insert("monthlyLimitUsd".to_string(), Value::from(limit));
        }
        None => {
            record.remove("monthlyLimitUsd");
        }
    }
    match prepaid_balance_usd {
        Some(balance) => {
            let unchanged = record.get("prepaidBalanceUsd").and_then(Value::as_f64)
                == Some(balance)
                && record.get("balanceSetAt").is_some();
            if !unchanged {
                record.insert("prepaidBalanceUsd".to_string(), Value::from(balance));
                record.insert(
                    "balanceSetAt".to_string(),
                    Value::String(chrono::Utc::now().to_rfc3339()),
                );
            }
        }
        None => {
            record.remove("prepaidBalanceUsd");
            record.remove("balanceSetAt");
        }
    }
    data.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    write_sequence_data(&data)?;
    Ok(())
}

/// Whether a `sequence` / `activeAccountNumber` entry names `number`. Both
/// numbers and numeric strings are accepted, matching [`accounts_from_sequence`].
fn registry_entry_is(value: &Value, number: u32) -> bool {
    value.as_u64() == Some(u64::from(number))
        || value.as_str().and_then(|s| s.trim().parse::<u32>().ok()) == Some(number)
}

/// The registered email of slot `num`, or `None` when there is no such slot.
fn registered_email(data: &Map<String, Value>, num: &str) -> Option<String> {
    let record = data.get("accounts")?.as_object()?.get(num)?;
    let email = record
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some(email.to_string())
}

/// Stop managing `number` and delete everything stored for it.
///
/// Refuses the live account ([`SwitchError::CannotRemoveActive`]): removing
/// it would leave Claude Code running on a login nothing manages.
///
/// Order is the safety property. The registry is durably rewritten without
/// the slot **first**, so there is never a registry entry pointing at deleted
/// files. Only then are the slot's credential backup (`.enc`, `.prev`, macOS
/// Keychain) and config backup deleted. If that second step fails the account
/// is still removed and [`SwitchError::RemovedWithLeftovers`] says so; the
/// files are unreferenced by then and [`sweep_orphaned_slot_files`] deletes
/// them at the next launch, before [`next_free_slot`] can hand the number to
/// a new account.
///
/// The account's Admin key goes too, unless another account uses it, and so do
/// the logins switches set aside that are surely this account's.
///
/// Usage history is keyed by `Account::stable_key`, not the slot, and is
/// left alone.
pub fn remove_account(number: u32) -> Result<(), SwitchError> {
    remove_account_with_timeout(number, crate::locking::DEFAULT_TIMEOUT)
}

fn remove_account_with_timeout(number: u32, timeout: Duration) -> Result<(), SwitchError> {
    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;

    let mut data = read_sequence_data().ok_or(SwitchError::NoAccountsManaged)?;
    let num = number.to_string();

    let Some(email) = registered_email(&data, &num) else {
        return Err(SwitchError::UnknownAccount(num));
    };

    if current_account_number(&data).as_deref() == Some(num.as_str()) {
        return Err(SwitchError::CannotRemoveActive(num));
    }
    refuse_linked(&num, &email)?;

    // Whose the shared files are is read off the registry and the saved logins,
    // so it is settled while both are still there.
    let mut store = CredentialStore::new(GuiStoreHost);
    let (removed, remaining): (Vec<_>, Vec<_>) = registered(&mut store, &data)
        .unwrap_or_default()
        .into_iter()
        .partition(|account| account.number == num);

    // 1. The registry, durably, so nothing references the files below.
    if let Some(accounts) = data.get_mut("accounts").and_then(Value::as_object_mut) {
        accounts.shift_remove(&num);
    }
    if let Some(sequence) = data.get_mut("sequence").and_then(Value::as_array_mut) {
        sequence.retain(|entry| !registry_entry_is(entry, number));
    }
    if data
        .get("activeAccountNumber")
        .is_some_and(|entry| registry_entry_is(entry, number))
    {
        data.shift_remove("activeAccountNumber");
    }
    data.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    write_sequence_data(&data)?;

    // 2. The files. Every step is attempted and every failure reported.
    let mut failures: Vec<String> = Vec::new();
    for removed in &removed {
        let set_aside = owned_only_by(&mut store, removed, &remaining);
        if let Err(e) = store.remove_displaced_logins(&set_aside) {
            failures.push(format!("a login set aside: {e}"));
        }
        let key = removed.account.stable_key();
        let shared = remaining
            .iter()
            .any(|account| account.account.stable_key() == key);
        if !shared {
            if let Err(e) = crate::billing::forget_admin_key(&key) {
                failures.push(format!("Admin key: {e}"));
            }
        }
    }
    if let Err(e) = store.delete_account_credentials_strict(&num, &email) {
        failures.push(e.to_string());
    }
    if let Err(e) = remove_file_if_present(&account_config_path(&num, &email)) {
        failures.push(format!("config backup: {e}"));
    }
    match store.stashed_successors(&num) {
        Ok(entries) => {
            for entry in entries {
                if let Err(e) = store.remove_stashed_successor(&entry) {
                    failures.push(format!("kept login: {e}"));
                }
            }
        }
        Err(e) => failures.push(format!("kept logins: {e}")),
    }
    if failures.is_empty() {
        Ok(())
    } else {
        let detail = failures.join("; ");
        Err(SwitchError::RemovedWithLeftovers(num, detail))
    }
}

/// `remove_file` that treats an already-absent file as success.
pub(super) fn remove_file_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Replace the rotation order with `order`.
///
/// `order` must name every managed slot exactly once; anything else is
/// [`SwitchError::InvalidInput`] and changes nothing. `sequence` is both the
/// display order and the order `Strategy::NextAvailable` walks, so this is a
/// real behavioural change, not a view preference.
pub fn reorder_accounts(order: &[u32]) -> Result<(), SwitchError> {
    reorder_accounts_with_timeout(order, crate::locking::DEFAULT_TIMEOUT)
}

fn reorder_accounts_with_timeout(order: &[u32], timeout: Duration) -> Result<(), SwitchError> {
    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;

    let mut data = read_sequence_data().ok_or(SwitchError::NoAccountsManaged)?;

    let mut existing: Vec<u32> = data
        .get("accounts")
        .and_then(Value::as_object)
        .map(|accounts| {
            accounts
                .keys()
                .filter_map(|k| k.parse::<u32>().ok())
                .collect()
        })
        .unwrap_or_default();
    existing.sort_unstable();
    let mut requested = order.to_vec();
    requested.sort_unstable();
    if requested != existing {
        return Err(SwitchError::InvalidInput(
            "the new order must list every account exactly once".to_string(),
        ));
    }

    data.insert(
        "sequence".to_string(),
        Value::Array(order.iter().copied().map(Value::from).collect()),
    );
    data.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    write_sequence_data(&data)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AccountKind, UsageStatus};
    use crate::paths;
    use crate::switcher::accounts::read_accounts;
    use crate::switcher::registry::{accounts_file, credentials_dir};
    use crate::switcher::test_fixtures::{seed_two_accounts, setup_env, write_json_file};

    #[test]
    fn billing_limits_are_set_cleared_and_keep_their_balance_stamp() {
        let _env = setup_env();
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1, 2],
                "accounts": {
                    "1": {"email": "api-key-1@token.local", "kind": "api_key"},
                    "2": {"email": "alpha@example.com"}
                }
            }),
        );
        let read = || -> Value {
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap()
        };
        let timeout = crate::locking::DEFAULT_TIMEOUT;

        set_billing_limits_with_timeout(1, Some(50.0), Some(200.0), timeout).unwrap();
        let first = read();
        assert_eq!(first["accounts"]["1"]["monthlyLimitUsd"], 50.0);
        assert_eq!(first["accounts"]["1"]["prepaidBalanceUsd"], 200.0);
        let stamp = first["accounts"]["1"]["balanceSetAt"].clone();
        assert!(stamp.is_string());

        // Saving the same balance again keeps when it was entered.
        set_billing_limits_with_timeout(1, None, Some(200.0), timeout).unwrap();
        let second = read();
        assert_eq!(second["accounts"]["1"]["balanceSetAt"], stamp);
        assert!(second["accounts"]["1"].get("monthlyLimitUsd").is_none());

        let account = read_accounts().unwrap().remove(0);
        assert_eq!(account.kind, AccountKind::ApiKey);
        assert_eq!(account.usage_status, UsageStatus::PayAsYouGo);
        assert_eq!(account.billing_limits.prepaid_balance_usd, Some(200.0));

        set_billing_limits_with_timeout(1, None, None, timeout).unwrap();
        let cleared = read();
        assert!(cleared["accounts"]["1"].get("prepaidBalanceUsd").is_none());
        assert!(cleared["accounts"]["1"].get("balanceSetAt").is_none());

        assert!(matches!(
            set_billing_limits_with_timeout(2, Some(10.0), None, timeout),
            Err(SwitchError::InvalidInput(_))
        ));
        assert!(matches!(
            set_billing_limits_with_timeout(1, Some(-1.0), None, timeout),
            Err(SwitchError::InvalidInput(_))
        ));
    }

    #[test]
    fn registry_mutations_refuse_pending_switch_recovery() {
        let _env = setup_env();
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1],
                "accounts": {"1": {"email": "owner@example.com"}}
            }),
        );
        crate::switch_transaction::set_recovery_requirement(Some("repair required".into()));

        let error = set_account_enabled_with_timeout(1, false, Duration::from_secs(1)).unwrap_err();

        crate::switch_transaction::set_recovery_requirement(None);
        assert!(matches!(
            error,
            SwitchError::Transaction(crate::switch_transaction::TransactionError::RecoveryRequired)
        ));
    }

    // -- set_account_enabled ----------------------------------------------------

    #[test]
    fn set_account_enabled_refuses_to_disable_the_active_account() {
        let _env = setup_env();
        seed_two_accounts(); // account 1 (alpha) is active

        let err = set_account_enabled(1, false).unwrap_err();
        assert!(matches!(err, SwitchError::CannotDisableActive(ref n) if n == "1"));

        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert!(
            seq["accounts"]["1"].get("disabled").is_none(),
            "must be a strict no-op"
        );
    }

    #[test]
    fn set_account_enabled_toggles_the_disabled_flag_on_a_non_active_account() {
        let _env = setup_env();
        seed_two_accounts(); // account 2 (bravo) is not active

        set_account_enabled(2, false).unwrap();
        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["accounts"]["2"]["disabled"], true);

        set_account_enabled(2, true).unwrap();
        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert!(seq["accounts"]["2"].get("disabled").is_none());
    }

    #[test]
    fn set_account_enabled_errors_on_an_unknown_account() {
        let _env = setup_env();
        seed_two_accounts();

        let err = set_account_enabled(99, false).unwrap_err();
        assert!(matches!(err, SwitchError::UnknownAccount(ref n) if n == "99"));
    }

    // -- set_account_alias ------------------------------------------------------

    fn read_registry() -> Value {
        serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap()
    }

    #[test]
    fn set_account_alias_trims_sets_and_clears() {
        let _env = setup_env();
        seed_two_accounts();

        set_account_alias(2, Some("  Work  ")).unwrap();
        assert_eq!(read_registry()["accounts"]["2"]["alias"], "Work");
        let bravo = read_accounts()
            .unwrap()
            .into_iter()
            .find(|account| account.number == 2)
            .unwrap();
        assert_eq!(bravo.display_name(), "Work");

        set_account_alias(2, Some("   ")).unwrap();
        assert!(read_registry()["accounts"]["2"].get("alias").is_none());

        set_account_alias(2, Some("Personal")).unwrap();
        assert_eq!(read_registry()["accounts"]["2"]["alias"], "Personal");
        set_account_alias(2, None).unwrap();
        assert!(read_registry()["accounts"]["2"].get("alias").is_none());
    }

    #[test]
    fn set_account_alias_refuses_an_overlong_alias_as_a_strict_no_op() {
        let _env = setup_env();
        seed_two_accounts();

        let longest = "x".repeat(MAX_ALIAS_CHARS);
        set_account_alias(2, Some(&longest)).unwrap();

        let too_long = "y".repeat(MAX_ALIAS_CHARS + 1);
        let err = set_account_alias(2, Some(&too_long)).unwrap_err();
        assert!(matches!(err, SwitchError::InvalidInput(_)), "got {err:?}");
        let registry = read_registry();
        assert_eq!(registry["accounts"]["2"]["alias"], longest.as_str());
    }

    #[test]
    fn set_account_alias_errors_on_an_unknown_account() {
        let _env = setup_env();
        seed_two_accounts();

        let err = set_account_alias(99, Some("Nobody")).unwrap_err();
        assert!(matches!(err, SwitchError::UnknownAccount(ref n) if n == "99"));
    }

    // -- remove_account ---------------------------------------------------------

    #[test]
    fn remove_account_refuses_the_active_account() {
        let _env = setup_env();
        seed_two_accounts(); // account 1 (alpha) is live

        let err = remove_account(1).unwrap_err();
        assert!(matches!(err, SwitchError::CannotRemoveActive(ref n) if n == "1"));

        let registry = read_registry();
        assert!(
            registry["accounts"].get("1").is_some(),
            "must be a strict no-op"
        );
        assert_eq!(registry["sequence"], serde_json::json!([1, 2]));
    }

    #[test]
    fn remove_account_drops_the_registry_entry_then_every_backup_of_that_slot_only() {
        let _env = setup_env();
        seed_two_accounts();
        // A registry that still remembers slot 2 as active (as a string, the
        // way older writers stored it) must not keep pointing at it.
        let mut registry = read_registry();
        registry["activeAccountNumber"] = Value::from("2");
        write_json_file(&accounts_file(), &registry);

        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("1", "alpha@example.com", "alpha-backup")
            .unwrap();
        // A second write leaves a `.prev` generation behind for slot 2.
        store
            .write_account_credentials("2", "bravo@example.com", "target-creds-2b")
            .unwrap();
        let prev = credentials_dir().join(".creds-2-bravo@example.com.enc.prev");
        assert!(prev.exists(), "precondition: slot 2 has a .prev backup");

        remove_account(2).unwrap();

        let registry = read_registry();
        assert!(registry["accounts"].get("2").is_none());
        assert_eq!(registry["sequence"], serde_json::json!([1]));
        assert!(registry.get("activeAccountNumber").is_none());
        let leftover = store.read_account_credentials("2", "bravo@example.com");
        assert!(leftover.is_empty());
        assert!(!prev.exists());
        assert!(!account_config_path("2", "bravo@example.com").exists());

        // Everything else is untouched: the other slot and the live login.
        assert!(registry["accounts"].get("1").is_some());
        let alpha = store.read_account_credentials("1", "alpha@example.com");
        assert_eq!(alpha, "alpha-backup");
        let live = std::fs::read_to_string(paths::credentials_path()).unwrap();
        assert_eq!(live, "original-active-creds-for-account-1");
    }

    #[test]
    fn remove_account_errors_on_an_unknown_account() {
        let _env = setup_env();
        seed_two_accounts();

        let err = remove_account(99).unwrap_err();
        assert!(matches!(err, SwitchError::UnknownAccount(ref n) if n == "99"));
    }

    #[test]
    fn remove_account_refuses_pending_switch_recovery() {
        let _env = setup_env();
        seed_two_accounts();
        crate::switch_transaction::set_recovery_requirement(Some("repair required".into()));

        let error = remove_account_with_timeout(2, Duration::from_secs(1)).unwrap_err();

        crate::switch_transaction::set_recovery_requirement(None);
        assert!(matches!(
            error,
            SwitchError::Transaction(crate::switch_transaction::TransactionError::RecoveryRequired)
        ));
        assert!(read_registry()["accounts"].get("2").is_some());
    }

    // -- reorder_accounts -------------------------------------------------------

    #[test]
    fn reorder_accounts_rewrites_the_rotation_order() {
        let _env = setup_env();
        seed_two_accounts();

        reorder_accounts(&[2, 1]).unwrap();

        assert_eq!(read_registry()["sequence"], serde_json::json!([2, 1]));
        let numbers: Vec<u32> = read_accounts()
            .unwrap()
            .into_iter()
            .map(|account| account.number)
            .collect();
        assert_eq!(numbers, vec![2, 1]);
    }

    #[test]
    fn reorder_accounts_refuses_anything_but_a_permutation_of_the_slots() {
        let _env = setup_env();
        seed_two_accounts();

        for bad in [vec![1], vec![1, 2, 3], vec![1, 1], Vec::new()] {
            let err = reorder_accounts(&bad).unwrap_err();
            assert!(matches!(err, SwitchError::InvalidInput(_)), "{bad:?}");
        }
        assert_eq!(read_registry()["sequence"], serde_json::json!([1, 2]));
    }
}
