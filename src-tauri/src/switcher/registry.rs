//! This app's own store on disk: where its files live, and reading and writing
//! `sequence.json`.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::error::SwitchError;
use crate::credentials::{Platform as CredPlatform, StoreHost};
use crate::paths;

// ---------------------------------------------------------------------------
// On-disk layout — mirrors `claude_swap.switcher.ClaudeAccountSwitcher.__init__`.
// ---------------------------------------------------------------------------

/// `<backup_root>/sequence.json` — the account registry (slot numbers, email/
/// org identity, aliases, disabled flags, `activeAccountNumber`).
pub(super) fn accounts_file() -> PathBuf {
    paths::backup_root().join("sequence.json")
}

/// `<backup_root>/credentials` — per-account credential backups, owned by
/// [`CredentialStore`] via [`GuiStoreHost::credentials_dir`].
pub(super) fn credentials_dir() -> PathBuf {
    paths::backup_root().join("credentials")
}

/// `<our backup_root>/.lock` — the lock guarding OUR vault. Only ever taken by
/// this app; no other process has a reason to touch this specific file. See
/// `crate::switch_transaction` for how this relates to the live-state locks
/// this module sometimes also takes.
pub(crate) fn vault_lock_path() -> PathBuf {
    paths::backup_root().join(".lock")
}

pub(super) fn account_config_path(account_num: &str, email: &str) -> PathBuf {
    account_config_path_at(&paths::backup_root(), account_num, email)
}

/// Same layout as [`account_config_path`], parameterized on the store root so
/// a caller can address a backup under a root other than the live vault.
fn account_config_path_at(root: &Path, account_num: &str, email: &str) -> PathBuf {
    root.join("configs")
        .join(format!(".claude-config-{account_num}-{email}.json"))
}

/// [`StoreHost`] for this crate's [`CredentialStore`]: platform is detected
/// live (never cached across calls, matching the trait's contract), and
/// `credentials_dir` is OUR OWN `<backup_root>/credentials` — this app's
/// vault, and the only credential store this app ever reads or writes.
pub(crate) struct GuiStoreHost;

impl StoreHost for GuiStoreHost {
    /// Under `cfg(test)` this is pinned to `Linux` — the file-only backend —
    /// no matter what OS is running the suite.
    ///
    /// `TempDir` isolates `credentials_dir()`, but the macOS Keychain branch
    /// ignores that directory entirely and writes to machine-global items
    /// keyed by service name. On a developer Mac the suite would overwrite
    /// `Claude Code-credentials`/$USER — the live login — and `guard_real_store`
    /// cannot stop it, because that guard checks paths and the Keychain is not
    /// a path. `credentials.rs`'s own `TestHost` already pins the platform for
    /// this reason; this host had been left detecting.
    fn platform(&self) -> CredPlatform {
        #[cfg(test)]
        {
            CredPlatform::Linux
        }
        #[cfg(not(test))]
        {
            CredPlatform::detect()
        }
    }
    fn credentials_dir(&self) -> PathBuf {
        credentials_dir()
    }
    fn login_home(&self, account_num: &str, email: &str) -> Option<PathBuf> {
        crate::links::login_home(account_num, email)
    }
    /// Our own Keychain namespace — see [`crate::credentials::GUI_SECURITY_SERVICE`].
    fn keychain_service(&self) -> &str {
        crate::credentials::GUI_SECURITY_SERVICE
    }
}

// ---------------------------------------------------------------------------
// Atomic writes — mirrors `credentials.rs::atomic_write` (private there, so
// this is a small local copy rather than a cross-module reach-in).
// ---------------------------------------------------------------------------

pub(crate) fn atomic_write(target: &Path, contents: &[u8]) -> std::io::Result<()> {
    crate::durable_fs::stage_sibling(target, contents, Some(0o600))?
        .commit()
        .map_err(Into::into)
}

// ---------------------------------------------------------------------------
// sequence.json access.
// ---------------------------------------------------------------------------

pub(super) fn read_sequence_data() -> Option<Map<String, Value>> {
    read_sequence_data_at(&paths::backup_root())
}

/// Same as [`read_sequence_data`], parameterized on the store root so a
/// caller can read a registry under a root other than the live vault.
fn read_sequence_data_at(root: &Path) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(root.join("sequence.json")).ok()?;
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// The registry to add an account to: empty only when there is no file yet.
/// A file that can't be read is an error, or saving would drop every account.
pub(super) fn read_sequence_data_to_extend() -> Result<Map<String, Value>, SwitchError> {
    let text = match std::fs::read_to_string(accounts_file()) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(error.into()),
    };
    Ok(serde_json::from_str(&text)?)
}

pub(super) fn write_sequence_data(data: &Map<String, Value>) -> Result<(), SwitchError> {
    let body = serde_json::to_string_pretty(&Value::Object(data.clone()))?;
    atomic_write(&accounts_file(), body.as_bytes())?;
    Ok(())
}

pub(super) fn write_account_config(
    account_num: &str,
    email: &str,
    config_text: &str,
) -> std::io::Result<()> {
    atomic_write(
        &account_config_path(account_num, email),
        config_text.as_bytes(),
    )
}

pub(crate) fn read_account_config(account_num: &str, email: &str) -> Option<String> {
    read_account_config_at(&paths::backup_root(), account_num, email)
}

/// Same as [`read_account_config`], parameterized on the store root (see
/// [`account_config_path_at`]).
fn read_account_config_at(root: &Path, account_num: &str, email: &str) -> Option<String> {
    std::fs::read_to_string(account_config_path_at(root, account_num, email))
        .ok()
        .filter(|s| !s.is_empty())
}

/// Ensure `data["accounts"]` is an object, replacing anything else (missing,
/// wrong type, corrupt) with an empty one so callers can always
/// `and_then(Value::as_object_mut)` without a fallible step of their own.
pub(super) fn ensure_accounts_object(data: &mut Map<String, Value>) {
    if !matches!(data.get("accounts"), Some(Value::Object(_))) {
        data.insert("accounts".to_string(), Value::Object(Map::new()));
    }
}

pub(crate) fn refuse_pending_recovery() -> Result<(), SwitchError> {
    if crate::switch_transaction::recovery_requirement().is_some() {
        Err(crate::switch_transaction::TransactionError::RecoveryRequired.into())
    } else {
        Ok(())
    }
}

/// The lowest slot number `>= 1` not already used as an `accounts` key.
///
/// Deliberately *not* upstream's `max(existing) + 1` (`_get_next_account_number`):
/// reusing the lowest free slot means a freed slot is recycled instead of
/// leaving a permanent gap, since slots are a comparatively scarcer, more
/// visible resource in the GUI's account list than in the CLI. Recycling is
/// why [`remove_account`] and [`sweep_orphaned_slot_files`] must leave no
/// backup behind for a freed number.
pub(super) fn next_free_slot(data: &Map<String, Value>) -> u32 {
    let used: std::collections::HashSet<u32> = data
        .get("accounts")
        .and_then(Value::as_object)
        .map(|accounts| {
            accounts
                .keys()
                .filter_map(|k| k.parse::<u32>().ok())
                .collect()
        })
        .unwrap_or_default();
    let mut candidate = 1u32;
    while used.contains(&candidate) {
        candidate += 1;
    }
    candidate
}

/// Append `slot` to `data["sequence"]` (creating the array if absent),
/// skipping it if already present.
pub(super) fn add_to_sequence(data: &mut Map<String, Value>, slot: u32) {
    match data.get_mut("sequence").and_then(Value::as_array_mut) {
        Some(arr) => {
            if !arr.iter().any(|v| v.as_u64() == Some(u64::from(slot))) {
                arr.push(Value::from(slot));
            }
        }
        None => {
            data.insert(
                "sequence".to_string(),
                Value::Array(vec![Value::from(slot)]),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- next_free_slot -----------------------------------------------------
    // Pure function, no filesystem/env involved.

    #[test]
    fn next_free_slot_is_one_when_no_accounts_exist() {
        let data = Map::new();
        assert_eq!(next_free_slot(&data), 1);
    }

    #[test]
    fn next_free_slot_reuses_a_freed_slot_instead_of_only_ever_growing() {
        let data = serde_json::json!({
            "accounts": {"1": {}, "3": {}}
        })
        .as_object()
        .unwrap()
        .clone();
        // Slot 2 was freed (never allocated between 1 and 3) and must be
        // reused rather than skipped straight to 4.
        assert_eq!(next_free_slot(&data), 2);
    }

    #[test]
    fn next_free_slot_grows_past_the_highest_slot_when_none_are_free() {
        let data = serde_json::json!({
            "accounts": {"1": {}, "2": {}}
        })
        .as_object()
        .unwrap()
        .clone();
        assert_eq!(next_free_slot(&data), 3);
    }
}
