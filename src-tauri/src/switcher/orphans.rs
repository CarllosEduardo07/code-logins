//! Deleting backups no registered slot refers to.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};

use super::displaced::registered;
use super::error::SwitchError;
use super::manage::remove_file_if_present;
use super::registry::{read_sequence_data, refuse_pending_recovery, vault_lock_path, GuiStoreHost};
use super::unfinished::sweep_login_stages;
use crate::credentials::CredentialStore;
use crate::paths;

// ---------------------------------------------------------------------------
// Orphaned slot files.
//
// `next_free_slot` recycles numbers, so a credential or config backup left
// behind by a removal that could not finish (or by a crash between an add's
// file write and its registry write) would otherwise be picked up by the next
// account to land on that number.
// ---------------------------------------------------------------------------

/// Which per-slot backup a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotFileKind {
    /// `credentials/.creds-{num}-{email}.enc` or its `.enc.prev`.
    Credentials,
    /// `configs/.claude-config-{num}-{email}.json`.
    Config,
    /// `credentials/.unclaimed-successor-{num}-{id}.enc`: a new login kept
    /// aside for the slot. The id takes the place of the email.
    Successor,
}

impl SlotFileKind {
    fn dir(self, root: &Path) -> PathBuf {
        match self {
            Self::Credentials | Self::Successor => root.join("credentials"),
            Self::Config => root.join("configs"),
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Credentials => ".creds-",
            Self::Config => ".claude-config-",
            Self::Successor => ".unclaimed-successor-",
        }
    }

    /// Longest first: `.enc.prev` must win over `.enc`.
    fn suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Credentials => &[".enc.prev", ".enc"],
            Self::Config => &[".json"],
            Self::Successor => &[".enc"],
        }
    }

    /// `(slot, email)` from a file name of this kind. `None` for anything
    /// else, including the legacy `None` slot and in-flight `.stage` files.
    pub(super) fn parse(self, name: &str) -> Option<(u32, String)> {
        let rest = name.strip_prefix(self.prefix())?;
        let rest = self
            .suffixes()
            .iter()
            .find_map(|suffix| rest.strip_suffix(*suffix))?;
        let (number, email) = rest.split_once('-')?;
        if email.is_empty() {
            return None;
        }
        Some((number.parse().ok()?, email.to_string()))
    }
}

/// A per-slot backup file whose slot number is not in the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
struct OrphanedSlotFile {
    kind: SlotFileKind,
    number: u32,
    email: String,
    path: PathBuf,
}

/// Every slot backup under `root` whose number is not an `accounts` key in
/// `data`. Reads directory listings only; deletes nothing.
///
/// Only `root/credentials` and `root/configs` are looked at — never the live
/// `~/.claude.json` or Claude Code's own credential store. A registry without
/// an `accounts` object yields nothing rather than "everything is orphaned".
fn orphaned_slot_files(root: &Path, data: &Map<String, Value>) -> Vec<OrphanedSlotFile> {
    let Some(accounts) = data.get("accounts").and_then(Value::as_object) else {
        return Vec::new();
    };
    let registered: std::collections::HashSet<u32> = accounts
        .keys()
        .filter_map(|k| k.parse::<u32>().ok())
        .collect();

    let mut out = Vec::new();
    for kind in [
        SlotFileKind::Credentials,
        SlotFileKind::Config,
        SlotFileKind::Successor,
    ] {
        let Ok(entries) = std::fs::read_dir(kind.dir(root)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some((number, email)) = kind.parse(&name) else {
                continue;
            };
            if !registered.contains(&number) {
                out.push(OrphanedSlotFile {
                    kind,
                    number,
                    email,
                    path: entry.path(),
                });
            }
        }
    }
    out
}

/// Delete one orphan through the same helpers a removal uses, so a
/// credential orphan also loses its `.prev` and (macOS) Keychain copy.
fn delete_orphan(
    store: &mut CredentialStore<GuiStoreHost>,
    orphan: &OrphanedSlotFile,
) -> Result<(), SwitchError> {
    if orphan.kind != SlotFileKind::Credentials {
        remove_file_if_present(&orphan.path)?;
    } else {
        let number = orphan.number.to_string();
        store.delete_account_credentials_strict(&number, &orphan.email)?;
    }
    Ok(())
}

/// Delete slot backups no registry slot references. Best-effort, run once at
/// startup; returns how many orphaned files were found.
///
/// Does nothing at all when the registry is missing or unreadable — "no
/// registry" must never be read as "every file is an orphan" — or when a
/// switch recovery is pending, since recovery may still need those files.
pub fn sweep_orphaned_slot_files() -> Result<usize, SwitchError> {
    sweep_orphaned_slot_files_with_timeout(crate::locking::DEFAULT_TIMEOUT)
}

fn sweep_orphaned_slot_files_with_timeout(timeout: Duration) -> Result<usize, SwitchError> {
    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;

    let Some(data) = read_sequence_data() else {
        return Ok(0);
    };
    let orphans = orphaned_slot_files(&paths::backup_root(), &data);

    let mut store = CredentialStore::new(GuiStoreHost);
    for orphan in &orphans {
        match delete_orphan(&mut store, orphan) {
            // The file name holds the email, so it stays out of the log.
            Ok(()) => log::info!(
                "removed an orphaned backup of slot {} ({:?})",
                orphan.number,
                orphan.kind
            ),
            Err(e) => log::warn!(
                "could not remove an orphaned backup of slot {} ({:?}): {e}",
                orphan.number,
                orphan.kind
            ),
        }
    }
    // The same for Admin keys, which `remove_account` once left behind.
    if let Some(accounts) = registered(&mut store, &data) {
        let keys: Vec<String> = accounts
            .iter()
            .map(|account| account.account.stable_key())
            .collect();
        let removed = crate::billing::sweep_admin_keys(&keys);
        if removed > 0 {
            log::info!("removed {removed} Admin key(s) of removed accounts");
        }
    }
    Ok(orphans.len())
}

/// The settings files this app writes in a Claude folder.
const CLAUDE_FILES: [&str; 3] = [".claude.json", ".config.json", "settings.json"];

/// Delete what a kill or a power loss left half written: staged files, once
/// the login in them is kept (see [`super::unfinished`]), and the before-images
/// of finished switches. Best-effort, run once at startup; returns how many were deleted. Does
/// nothing while an interrupted switch waits to be recovered.
pub fn sweep_unfinished_writes() -> Result<usize, SwitchError> {
    let _lock = crate::locking::acquire_or_err(vault_lock_path(), crate::locking::DEFAULT_TIMEOUT)?;
    refuse_pending_recovery()?;
    let root = paths::backup_root();
    if crate::switch_journal::JournalStore::new(&root)
        .path()
        .exists()
    {
        return Ok(0);
    }

    let sweep = crate::durable_fs::sweep_stages;
    let homes = root.join("homes");
    let mut removed = crate::recovery_store::RecoveryStore::new(&root).remove_finished();
    for dir in [
        root.clone(),
        root.join("configs"),
        root.join("billing"),
        homes.clone(),
    ] {
        removed += sweep(&dir, None);
    }
    let linked = std::fs::read_dir(homes).into_iter().flatten().flatten();
    let mut claude: Vec<PathBuf> = linked.map(|home| home.path()).collect();
    claude.push(paths::claude_config_home());
    claude.extend(paths::global_config_path().parent().map(Path::to_path_buf));
    removed += sweep_login_stages(&claude);
    for dir in claude {
        removed += sweep(&dir, Some(&CLAUDE_FILES));
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::switcher::registry::{account_config_path, credentials_dir};
    use crate::switcher::test_fixtures::{seed_two_accounts, setup_env, write_json_file};

    // -- orphaned slot files ----------------------------------------------------

    #[test]
    fn slot_file_names_parse_only_numbered_backups() {
        let creds = SlotFileKind::Credentials;
        assert_eq!(
            creds.parse(".creds-12-first-last@example.com.enc"),
            Some((12, "first-last@example.com".to_string()))
        );
        assert_eq!(
            creds.parse(".creds-3-a@example.com.enc.prev"),
            Some((3, "a@example.com".to_string()))
        );
        assert_eq!(creds.parse(".creds-None-a@example.com.enc"), None);
        assert_eq!(creds.parse("..creds-1-a@x.io.enc.1.stage"), None);
        assert_eq!(creds.parse(".unclaimed-abc.enc"), None);
        assert_eq!(
            SlotFileKind::Config.parse(".claude-config-4-Mixed@Example.com.json"),
            Some((4, "Mixed@Example.com".to_string()))
        );
    }

    #[test]
    fn sweep_deletes_backups_no_registry_slot_references_and_nothing_else() {
        let _env = setup_env();
        seed_two_accounts(); // slots 1 and 2; slot 2 has backups

        // Slot 3 is gone from the registry but its files survived.
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("3", "Carol@Example.com", "orphan-creds")
            .unwrap();
        store
            .write_account_credentials("3", "Carol@Example.com", "orphan-creds-2")
            .unwrap();
        let orphan_prev = credentials_dir().join(".creds-3-carol@example.com.enc.prev");
        assert!(orphan_prev.exists(), "precondition: slot 3 has a .prev");
        let orphan_config = account_config_path("3", "Carol@Example.com");
        write_json_file(&orphan_config, &serde_json::json!({"oauthAccount": {}}));
        let unrelated = credentials_dir().join(".unclaimed-keep.enc");
        std::fs::write(&unrelated, "not a slot").unwrap();

        let found = sweep_orphaned_slot_files().unwrap();

        assert_eq!(found, 3, "the .enc, its .prev, and the config");
        let leftover = store.read_account_credentials("3", "Carol@Example.com");
        assert!(leftover.is_empty());
        assert!(!orphan_prev.exists());
        assert!(!orphan_config.exists());
        assert!(unrelated.exists());
        let bravo = store.read_account_credentials("2", "bravo@example.com");
        assert_eq!(bravo, "target-creds-2");
        assert!(account_config_path("2", "bravo@example.com").exists());
        let live = std::fs::read_to_string(paths::credentials_path()).unwrap();
        assert_eq!(live, "original-active-creds-for-account-1");
    }

    #[test]
    fn unfinished_writes_are_swept_where_logins_are_written_and_never_mid_recovery() {
        let _env = setup_env();
        seed_two_accounts();
        let root = paths::backup_root();
        let home = root.join("homes").join("2-abcdef01");
        let images = root.join("switch-recovery").join("1-2-3");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&images).unwrap();
        std::fs::write(images.join("active-credential.protected"), "image").unwrap();
        // No process has this number: Windows hands out multiples of four, and
        // it is over every limit elsewhere.
        let stage = |dir: &Path, name: &str| {
            let path = dir.join(format!(".{name}.4294967291.0.stage"));
            std::fs::write(&path, "token").unwrap();
            path
        };
        let slot = ".creds-2-bravo@example.com.enc";
        let saved_too = stage(&credentials_dir(), slot);
        std::fs::copy(credentials_dir().join(slot), &saved_too).unwrap();
        let swept = [
            saved_too,
            stage(&root, "sequence.json"),
            stage(&home, ".credentials.json"),
            stage(&paths::claude_config_home(), ".credentials.json"),
            stage(&paths::claude_config_home(), ".claude.json"),
        ];
        let not_ours = stage(&paths::claude_config_home(), "history.jsonl");
        let live = std::fs::read(paths::credentials_path()).unwrap();

        let journal = root.join("switch-journal.json");
        std::fs::write(&journal, "{}").unwrap();
        assert_eq!(sweep_unfinished_writes().unwrap(), 0);
        assert!(images.exists() && swept.iter().all(|path| path.exists()));

        std::fs::remove_file(&journal).unwrap();
        assert_eq!(sweep_unfinished_writes().unwrap(), swept.len() + 1);
        assert!(!images.exists() && swept.iter().all(|path| !path.exists()));
        assert!(not_ours.exists());
        assert_eq!(std::fs::read(paths::credentials_path()).unwrap(), live);
        let mut store = CredentialStore::new(GuiStoreHost);
        assert_eq!(
            store.read_account_credentials("2", "bravo@example.com"),
            "target-creds-2"
        );
    }

    #[test]
    fn sweep_never_reads_a_missing_registry_as_every_file_being_orphaned() {
        let _env = setup_env();
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("1", "alpha@example.com", "only-copy")
            .unwrap();

        assert_eq!(sweep_orphaned_slot_files().unwrap(), 0);
        let kept = store.read_account_credentials("1", "alpha@example.com");
        assert_eq!(kept, "only-copy");
    }
}
