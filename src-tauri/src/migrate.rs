//! One-time move of the data directory left by an earlier name of this app
//! into `code-logins`.
//!
//! Tauri derives `app_data_dir()` from the bundle identifier
//! (`tauri.conf.json`'s `identifier`), so each rename moves where the whole
//! app-data tree lives — `accounts/` (the credential vault: `sequence.json`,
//! `credentials/`, `configs/`, `.lock`), `history.sqlite3` (+ `-shm`/`-wal`),
//! and `settings.json`. Without this module the renamed app would look in the
//! new, empty directory, show first-run, and silently orphan a user's real
//! accounts sitting one directory over.
//!
//! There are two kinds of source (see [`legacy_sources`]):
//!
//! - `cc-logins` belongs to CC Logins, the app this one was forked from. It is
//!   a separate, still installed app, so its directory is **only ever read**.
//! - `dev.apex36.*` are older identifiers of that same app which nothing uses
//!   any more. They are renamed out of the way after a verified copy.
//!
//! # Safety model
//!
//! 1. **Never while CC Logins runs.** Each app would renew the same logins, and
//!    a renewed login makes the other app's copy useless. [`prepare`] asks on
//!    every start, not only when there is something to copy, and touches
//!    nothing when the answer is yes. This is also what makes it right to copy
//!    `history.sqlite3` next to its `-wal` and `-shm` files: SQLite only
//!    changes them while the app that owns them is open, so with that app
//!    closed the three are one consistent set.
//! 2. **No-op if the target already has managed app data.** Diagnostic
//!    `app.log*` files do not count: a start that was refused under rule 1 has
//!    already written one. Never overwrite a newer store with an older one —
//!    this also makes the migration idempotent.
//! 3. **No-op if no source has data.** A fresh install must not log a scary
//!    migration message about a directory that was never there. A source that
//!    exists but can't be read is a failure, not an absence: starting empty
//!    would hide the user's logins behind a new vault.
//! 4. **Copy aside, verify, then rename into place.** The copy is made in a
//!    sibling, `code-logins.migrating-<pid>`, and flushed to disk. Only after
//!    every regular file has been found there with the same size and SHA-256
//!    does one rename make it the data directory. An interrupted copy is
//!    therefore never mistaken for a finished one, and the next start begins
//!    again from the untouched source. Logs are copied but not compared, and
//!    lock files are left behind: neither is state.
//! 5. **A failure puts nothing in place.** The caller must not start on an
//!    empty vault then, or that vault would block every later attempt (rule 2).
//! 6. **Unfinished copies hold credentials, so they are removed**: at once
//!    after a failure, and at the next start after a crash. Only directories
//!    with exactly the name from rule 4 qualify, and only under the migration
//!    lock, so a copy another process is still making is never touched.
//! 7. **Retire by rename, not delete.** A verified `dev.apex36.*` directory
//!    becomes `<name>.migrated-<unix-seconds>`: a live-looking credential
//!    directory nothing manages is a hazard, but it stays recoverable.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// How long a second first launch waits for the one that is copying.
const LOCK_TIMEOUT: Duration = Duration::from_secs(60);

/// What becomes of a source once its data has been copied and verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterCopy {
    /// Another installed app owns it: leave every byte as it is.
    Keep,
    /// Nothing uses it any more: rename it out of the way.
    Retire,
}

/// A data directory an earlier name of this app may have left.
#[derive(Debug, Clone)]
pub struct LegacySource {
    pub dir: PathBuf,
    pub after: AfterCopy,
}

/// Every known source next to `data_dir`, newest first.
pub fn legacy_sources(data_dir: &Path) -> Vec<LegacySource> {
    [
        (crate::old_app::ID, AfterCopy::Keep),
        ("dev.apex36.cc-logins", AfterCopy::Retire),
        ("dev.apex36.claude-account-switcher", AfterCopy::Retire),
    ]
    .map(|(name, after)| LegacySource {
        dir: data_dir.with_file_name(name),
        after,
    })
    .into()
}

/// Whether the app may start on `data_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Startup {
    Ready,
    /// CC Logins is open. Nothing was read or written.
    OldAppRunning,
    /// There is older data and it could not be brought over. Nothing was put
    /// in place, and the next start tries again.
    Failed {
        reason: String,
    },
}

/// Everything that must be settled before the vault is opened: refuse to run
/// next to CC Logins, then bring older data over. `old_app_running` is
/// [`crate::old_app::is_running`], passed in so tests never look at the
/// real computer.
pub fn prepare(data_dir: &Path, old_app_running: impl FnOnce() -> bool) -> Startup {
    if old_app_running() {
        return Startup::OldAppRunning;
    }
    match migrate_app_data_chain(&legacy_sources(data_dir), data_dir) {
        MigrationOutcome::Failed { reason } => Startup::Failed { reason },
        _ => Startup::Ready,
    }
}

/// Result of [`migrate_app_data_chain`]. Every branch is observable so callers
/// (and tests) can assert on exactly what happened rather than just "it didn't
/// panic". `accounts_migrated` is the account count found in
/// `accounts/sequence.json`, or `0` if there is no such file (e.g. a data dir
/// that only ever held `settings.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationOutcome {
    /// The target already had content; no source was read.
    NewDirAlreadyPopulated,
    /// No source holds any data; nothing to migrate.
    NoOldData,
    /// A verified copy is in place and the source was left as it was.
    Copied { accounts_migrated: usize },
    /// A verified copy is in place and the source was renamed to the contained
    /// path.
    Migrated {
        accounts_migrated: usize,
        retired_old_dir: PathBuf,
    },
    /// A verified copy is in place, but renaming the source out of the way
    /// afterwards failed (e.g. a file still open elsewhere).
    MigratedButOldDirNotRetired {
        accounts_migrated: usize,
        reason: String,
    },
    /// The copy could not be made, verified or put in place. The source is
    /// untouched and the target still has no managed content.
    Failed { reason: String },
}

/// Bring over the first source, newest to oldest, that holds any data. Later
/// ones are never looked at, so an older store cannot replace a newer one.
/// See the module docs for the full safety model.
pub fn migrate_app_data_chain(sources: &[LegacySource], new_dir: &Path) -> MigrationOutcome {
    migrate_chain_with(sources, new_dir, copy_dir_recursive)
}

fn migrate_chain_with(
    sources: &[LegacySource],
    new_dir: &Path,
    copy: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> MigrationOutcome {
    let populated = dir_has_managed_content(new_dir).unwrap_or(false);
    let nothing_to_copy = || {
        sources
            .iter()
            .all(|source| matches!(dir_has_managed_content(&source.dir), Ok(false)))
    };
    // The normal start: no lock file is made unless there is work for it.
    if unfinished_copies(new_dir).is_empty() {
        if populated {
            return MigrationOutcome::NewDirAlreadyPopulated;
        }
        if nothing_to_copy() {
            return MigrationOutcome::NoOldData;
        }
    }

    let lock_path = sibling(new_dir, ".migrating.lock");
    let _lock = match crate::locking::acquire_or_err(&lock_path, LOCK_TIMEOUT) {
        Ok(lock) => lock,
        Err(error) if populated => {
            log::warn!("could not look for unfinished copies: {error}");
            return MigrationOutcome::NewDirAlreadyPopulated;
        }
        Err(error) => {
            return failed(format!("another copy may be running: {error}"));
        }
    };
    for leftover in unfinished_copies(new_dir) {
        log::warn!("removing an unfinished copy: {}", leftover.display());
        remove_unfinished(&leftover);
    }
    let outcome = sources
        .iter()
        .map(|source| migrate_app_data(source, new_dir, &copy))
        .find(|outcome| *outcome != MigrationOutcome::NoOldData)
        .unwrap_or(MigrationOutcome::NoOldData);
    // Whoever still waits for it finds the target populated.
    let _ = fs::remove_file(&lock_path);
    outcome
}

fn migrate_app_data(
    source: &LegacySource,
    new_dir: &Path,
    copy: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> MigrationOutcome {
    // Again, now under the lock: another launch may have just finished.
    match dir_has_managed_content(new_dir) {
        Ok(false) => {}
        Ok(true) => return MigrationOutcome::NewDirAlreadyPopulated,
        Err(e) => return failed(format!("cannot read {}: {e}", new_dir.display())),
    }
    let old_dir = source.dir.as_path();
    match dir_has_managed_content(old_dir) {
        Ok(true) => {}
        // Deliberately no log line here — see module docs, rule 3.
        Ok(false) => return MigrationOutcome::NoOldData,
        Err(e) => return failed(format!("cannot read {}: {e}", old_dir.display())),
    }

    log::info!(
        "copying app data {} -> {}",
        old_dir.display(),
        new_dir.display()
    );
    let staging = sibling(new_dir, &format!("{UNFINISHED}{}", std::process::id()));
    let result = copy(old_dir, &staging)
        .map_err(|e| format!("copying {} failed: {e}", old_dir.display()))
        .and_then(|()| verify_copy(old_dir, &staging))
        .and_then(|count| {
            put_in_place(&staging, new_dir)
                .map(|()| count)
                .map_err(|e| format!("could not move the copy to {}: {e}", new_dir.display()))
        });
    let accounts_migrated = match result {
        Ok(count) => count,
        Err(reason) => {
            remove_unfinished(&staging);
            return failed(reason);
        }
    };

    if source.after == AfterCopy::Keep {
        log::info!(
            "copied {accounts_migrated} account(s); {} was left as it was",
            old_dir.display()
        );
        return MigrationOutcome::Copied { accounts_migrated };
    }
    let retired = retired_dir_path(old_dir);
    match fs::rename(old_dir, &retired) {
        Ok(()) => {
            log::info!(
                "migrated {accounts_migrated} account(s); old data dir moved to {}",
                retired.display()
            );
            MigrationOutcome::Migrated {
                accounts_migrated,
                retired_old_dir: retired,
            }
        }
        Err(e) => {
            // The copy at new_dir is fully verified and usable at this
            // point -- the app is not orphaned -- so this is degraded, not
            // fatal. Leave old_dir in place rather than risk losing it.
            let reason = format!(
                "verified copy at {}, but could not retire {} (rename to {} failed): {e}",
                new_dir.display(),
                old_dir.display(),
                retired.display()
            );
            log::error!("{reason}");
            MigrationOutcome::MigratedButOldDirNotRetired {
                accounts_migrated,
                reason,
            }
        }
    }
}

fn failed(reason: String) -> MigrationOutcome {
    log::error!("migration failed, nothing was changed: {reason}");
    MigrationOutcome::Failed { reason }
}

// ---------------------------------------------------------------------------
// The copy on its way: `<new_dir>.migrating-<pid>`
// ---------------------------------------------------------------------------

const UNFINISHED: &str = ".migrating-";

/// `<dir><suffix>`, next to `dir`.
fn sibling(dir: &Path, suffix: &str) -> PathBuf {
    let mut name = dir.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    dir.with_file_name(name)
}

/// Copies an earlier process left behind. A name that isn't exactly ours, or
/// anything but a real directory (so not a link to one), is not listed.
fn unfinished_copies(new_dir: &Path) -> Vec<PathBuf> {
    let (Some(parent), Some(name)) = (new_dir.parent(), new_dir.file_name()) else {
        return Vec::new();
    };
    let prefix = format!("{}{UNFINISHED}", name.to_string_lossy());
    let is_ours = |name: &str| {
        name.strip_prefix(&prefix)
            .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
    };
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| entry.file_name().to_str().is_some_and(is_ours))
        .map(|entry| entry.path())
        .collect()
}

fn remove_unfinished(dir: &Path) {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => log::warn!(
            "could not remove {}, the next start tries again: {e}",
            dir.display()
        ),
        _ => {}
    }
}

/// Make the verified copy the data directory. `new_dir` may hold logs by now;
/// they move into the copy. It is then removed as an *empty* directory, so
/// anything that turned up in it since stops this instead of being lost.
fn put_in_place(staging: &Path, new_dir: &Path) -> std::io::Result<()> {
    match fs::read_dir(new_dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                if is_diagnostic_log(&entry.path()) {
                    fs::rename(entry.path(), staging.join(entry.file_name()))?;
                }
            }
            fs::remove_dir(new_dir)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    crate::durable_fs::replace(staging, new_dir)
}

// ---------------------------------------------------------------------------
// What counts as data
// ---------------------------------------------------------------------------

fn is_diagnostic_log(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "app.log" || name.starts_with("app.log."))
}

/// `.lock`, `<name>.lock`: they say who is using a store right now, and nobody
/// uses the copy yet.
fn is_lock(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(".lock"))
}

/// Whether `dir` holds anything besides logs. A missing directory, or an empty
/// one, holds nothing.
fn dir_has_managed_content(dir: &Path) -> std::io::Result<bool> {
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                if !is_diagnostic_log(&entry?.path()) {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// `<old_dir>.migrated-<unix-seconds>` — a sibling of `old_dir`, so it stays
/// discoverable next to where the user would look for the original.
fn retired_dir_path(old_dir: &Path) -> PathBuf {
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    sibling(old_dir, &format!(".migrated-{epoch}"))
}

/// Number of registered accounts recorded in `<dir>/accounts/sequence.json`,
/// or `None` if that file does not exist (e.g. a data dir that never had any
/// accounts added). Mirrors the `{"accounts": {"1": {...}, "2": {...}}}`
/// shape `crate::switcher` reads and writes.
///
/// # Errors
///
/// Returns `Err` if the file exists but cannot be read or does not parse as
/// JSON — an unreadable/corrupt registry must fail verification loudly
/// rather than silently being counted as zero accounts, which would let a
/// broken copy pass as "verified".
fn count_accounts(dir: &Path) -> Result<Option<usize>, String> {
    let seq_path = dir.join("accounts").join("sequence.json");
    if !seq_path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(&seq_path)
        .map_err(|e| format!("failed to read {}: {e}", seq_path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| format!("failed to parse {}: {e}", seq_path.display()))?;
    let count = value
        .get("accounts")
        .and_then(Value::as_object)
        .map(|m| m.len())
        .unwrap_or(0);
    Ok(Some(count))
}

/// Verify that `copy` is a trustworthy copy of `old_dir`: every entry is there,
/// every regular file has the same size and SHA-256, and the account registry
/// parses with the same number of accounts, which is returned.
fn verify_copy(old_dir: &Path, copy: &Path) -> Result<usize, String> {
    verify_tree(old_dir, copy)?;
    match (count_accounts(old_dir)?, count_accounts(copy)?) {
        (old, new) if old == new => Ok(new.unwrap_or(0)),
        (old, new) => Err(format!(
            "account count mismatch after copy: old={old:?} new={new:?}"
        )),
    }
}

fn verify_tree(src: &Path, dst: &Path) -> Result<(), String> {
    let entries = fs::read_dir(src).map_err(|e| format!("cannot list {}: {e}", src.display()))?;
    for entry in entries {
        let src_path = entry
            .map_err(|e| format!("cannot list {}: {e}", src.display()))?
            .path();
        if is_lock(&src_path) || is_diagnostic_log(&src_path) {
            continue;
        }
        let dst_path = dst.join(src_path.file_name().unwrap_or_default());
        let kind = |path: &Path| {
            fs::symlink_metadata(path)
                .map(|meta| meta.file_type())
                .map_err(|e| format!("cannot check {}: {e}", path.display()))
        };
        let (from, to) = (kind(&src_path)?, kind(&dst_path)?);
        let same = if from.is_symlink() {
            to.is_symlink() && fs::read_link(&src_path).ok() == fs::read_link(&dst_path).ok()
        } else if from.is_dir() {
            verify_tree(&src_path, &dst_path)?;
            to.is_dir()
        } else {
            to.is_file() && fingerprint(&src_path)? == fingerprint(&dst_path)?
        };
        if !same {
            return Err(format!("the copy of {} is different", src_path.display()));
        }
    }
    Ok(())
}

/// Size and SHA-256, read in pieces: the usage history can be large.
fn fingerprint(path: &Path) -> Result<(u64, Vec<u8>), String> {
    let read = || -> std::io::Result<(u64, Vec<u8>)> {
        let mut file = fs::File::open(path)?;
        let mut digest = Sha256::new();
        let mut size = 0;
        let mut buffer = vec![0; 1 << 16];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                return Ok((size, digest.finalize().to_vec()));
            }
            size += read as u64;
            digest.update(&buffer[..read]);
        }
    };
    read().map_err(|e| format!("cannot read {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// Recursive copy
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn copy_symlink(src: &Path, dst: &Path) -> std::io::Result<()> {
    let target = fs::read_link(src)?;
    std::os::unix::fs::symlink(target, dst)
}

#[cfg(windows)]
fn copy_symlink(src: &Path, dst: &Path) -> std::io::Result<()> {
    let target = fs::read_link(src)?;
    if src.is_dir() {
        std::os::windows::fs::symlink_dir(target, dst)
    } else {
        std::os::windows::fs::symlink_file(target, dst)
    }
}

#[cfg(not(any(unix, windows)))]
fn copy_symlink(src: &Path, dst: &Path) -> std::io::Result<()> {
    // No portable symlink primitive off unix/windows; copy the link's
    // contents as the closest achievable approximation.
    let target = fs::read_link(src)?;
    fs::copy(target, dst).map(|_| ())
}

/// Recursively copy a directory tree into `dst`, which must not exist yet, and
/// flush it to disk. Preserves structure and file contents, but no metadata
/// beyond what `fs::copy` keeps. Lock files stay behind.
fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if is_lock(&src_path) {
            continue;
        } else if file_type.is_symlink() {
            copy_symlink(&src_path, &dst_path)?;
        } else if file_type.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            fs::copy(&src_path, &dst_path)?;
            sync_file(&dst_path)?;
        }
    }
    #[cfg(unix)]
    fs::set_permissions(dst, fs::metadata(src)?.permissions())?;
    Ok(())
}

/// Windows flushes only through a handle that may write, which a read-only
/// file refuses; that one is left to the system to flush.
fn sync_file(path: &Path) -> std::io::Result<()> {
    if cfg!(windows) && fs::metadata(path)?.permissions().readonly() {
        return Ok(());
    }
    fs::OpenOptions::new()
        .read(true)
        .write(cfg!(windows))
        .open(path)?
        .sync_all()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------
//
// Every test here operates entirely inside `tempfile::tempdir()` trees passed
// directly as source and target -- this module never calls
// `paths::backup_root()` or any other path-resolution function, so there is
// no environment variable to redirect and no way for a test to reach a real
// app-data directory, on this or any other platform. Whether CC Logins runs is
// always a value the test passes in, for the same reason.

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tempfile::{tempdir, TempDir};

    fn write_sequence(dir: &Path, account_count: usize) {
        let accounts_dir = dir.join("accounts");
        fs::create_dir_all(&accounts_dir).unwrap();
        let mut accounts = serde_json::Map::new();
        for i in 1..=account_count {
            accounts.insert(
                i.to_string(),
                serde_json::json!({
                    "added": "2026-07-28T00:00:00Z",
                    "email": format!("user{i}@example.com"),
                    "organizationName": "",
                    "organizationUuid": format!("uuid-{i}"),
                }),
            );
        }
        let body = serde_json::json!({
            "accounts": accounts,
            "activeAccountNumber": 1,
            "lastUpdated": "2026-07-28T00:00:00Z",
            "sequence": (1..=account_count).collect::<Vec<_>>(),
        });
        fs::write(
            accounts_dir.join("sequence.json"),
            serde_json::to_string_pretty(&body).unwrap(),
        )
        .unwrap();
        // A per-account credential file, to prove the copy isn't just
        // touching sequence.json.
        let creds_dir = accounts_dir.join("credentials");
        fs::create_dir_all(&creds_dir).unwrap();
        for i in 1..=account_count {
            fs::write(creds_dir.join(format!("{i}.enc")), format!("secret-{i}")).unwrap();
        }
    }

    fn populate(dir: &Path) {
        write_sequence(dir, 3);
        fs::write(dir.join("accounts").join(".lock"), "").unwrap();
        fs::write(dir.join("settings.json"), r#"{"threshold":90}"#).unwrap();
        fs::write(dir.join("history.sqlite3"), b"just bytes").unwrap();
        fs::write(dir.join("history.sqlite3-wal"), b"newer bytes").unwrap();
        fs::write(dir.join("history.sqlite3-shm"), b"index").unwrap();
        fs::write(dir.join("app.log"), "old log").unwrap();
    }

    /// Every path below `dir`, with each file's bytes: `None` is a directory.
    fn tree(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut found = BTreeMap::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = PathBuf::from(path.file_name().unwrap());
            if path.is_dir() {
                for (below, bytes) in tree(&path) {
                    found.insert(name.join(below), bytes);
                }
                found.insert(name, None);
            } else {
                found.insert(name, Some(fs::read(&path).unwrap()));
            }
        }
        found
    }

    /// An `%APPDATA%` of its own, with the names the app really uses.
    struct AppData {
        root: TempDir,
        cc_logins: PathBuf,
        recent: PathBuf,
        ancient: PathBuf,
        target: PathBuf,
    }

    impl AppData {
        fn new() -> Self {
            let root = tempdir().unwrap();
            let at = |name: &str| root.path().join(name);
            Self {
                cc_logins: at("cc-logins"),
                recent: at("dev.apex36.cc-logins"),
                ancient: at("dev.apex36.claude-account-switcher"),
                target: at("code-logins"),
                root,
            }
        }

        fn prepare(&self) -> Startup {
            prepare(&self.target, || false)
        }

        fn migrate(&self) -> MigrationOutcome {
            migrate_app_data_chain(&legacy_sources(&self.target), &self.target)
        }

        fn migrate_with(
            &self,
            copy: impl Fn(&Path, &Path) -> std::io::Result<()>,
        ) -> MigrationOutcome {
            migrate_chain_with(&legacy_sources(&self.target), &self.target, copy)
        }

        fn names(&self) -> Vec<String> {
            let entries = fs::read_dir(self.root.path()).unwrap();
            let mut names: Vec<String> = entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    #[test]
    fn cc_logins_data_is_copied_and_the_source_stays_byte_identical() {
        let app = AppData::new();
        populate(&app.cc_logins);
        let before = tree(&app.cc_logins);

        assert_eq!(
            app.migrate(),
            MigrationOutcome::Copied {
                accounts_migrated: 3
            }
        );

        assert_eq!(tree(&app.cc_logins), before);
        // Everything arrived but the lock file, and nothing else is left over.
        let mut expected = before;
        expected.remove(&Path::new("accounts").join(".lock"));
        assert_eq!(tree(&app.target), expected);
        assert_eq!(app.names(), ["cc-logins", "code-logins"]);
    }

    #[test]
    fn a_second_start_changes_nothing() {
        let app = AppData::new();
        populate(&app.cc_logins);
        assert_eq!(app.prepare(), Startup::Ready);
        fs::write(app.target.join("settings.json"), r#"{"threshold":50}"#).unwrap();
        let (source, target) = (tree(&app.cc_logins), tree(&app.target));

        assert_eq!(app.migrate(), MigrationOutcome::NewDirAlreadyPopulated);

        assert_eq!(tree(&app.cc_logins), source);
        assert_eq!(tree(&app.target), target);
    }

    #[test]
    fn a_copy_that_fails_halfway_leaves_nothing_and_is_retried() {
        let app = AppData::new();
        populate(&app.cc_logins);
        let before = tree(&app.cc_logins);

        let outcome = app.migrate_with(|src, dst| {
            fs::create_dir_all(dst)?;
            fs::copy(src.join("settings.json"), dst.join("settings.json"))?;
            Err(std::io::Error::other("disk full"))
        });

        assert!(
            matches!(&outcome, MigrationOutcome::Failed { reason } if reason.contains("disk full")),
            "{outcome:?}"
        );
        assert_eq!(app.names(), ["cc-logins"]);
        assert_eq!(tree(&app.cc_logins), before);

        assert_eq!(app.prepare(), Startup::Ready);
        assert!(app.target.join("history.sqlite3").exists());
    }

    #[test]
    fn a_copy_cut_short_by_a_crash_is_not_taken_for_a_finished_one() {
        let app = AppData::new();
        populate(&app.cc_logins);
        // The process dies in the middle: no cleanup of its own runs.
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            app.migrate_with(|src, dst| {
                fs::create_dir_all(dst)?;
                fs::copy(src.join("settings.json"), dst.join("settings.json"))?;
                panic!("power cut");
            })
        }));
        assert!(crash.is_err());
        let unfinished = format!("code-logins.migrating-{}", std::process::id());
        assert!(app.names().contains(&unfinished));
        assert!(!app.target.exists());

        assert_eq!(app.prepare(), Startup::Ready);

        assert_eq!(app.names(), ["cc-logins", "code-logins"]);
        assert!(app.target.join("accounts").join("sequence.json").exists());
    }

    #[test]
    fn unfinished_copies_are_removed_even_when_the_target_is_in_use() {
        let app = AppData::new();
        populate(&app.target);
        let before = tree(&app.target);
        populate(&app.root.path().join("code-logins.migrating-4242"));
        // Not our pattern: none of these may be touched.
        let others = [
            "code-logins.migrating-",
            "code-logins.migrating-4242x",
            "code-logins.migrating-old",
            "code-logins2.migrating-4242",
        ];
        for name in others {
            populate(&app.root.path().join(name));
        }
        // Our pattern, but a file.
        fs::write(app.root.path().join("code-logins.migrating-7"), "x").unwrap();

        assert_eq!(app.migrate(), MigrationOutcome::NewDirAlreadyPopulated);

        let mut expected: Vec<&str> = others.to_vec();
        expected.extend(["code-logins", "code-logins.migrating-7"]);
        expected.sort();
        assert_eq!(app.names(), expected);
        assert_eq!(tree(&app.target), before);
    }

    #[test]
    fn a_corrupted_copy_is_refused_and_nothing_is_put_in_place() {
        let login = Path::new("accounts").join("credentials").join("2.enc");
        type Damage = fn(&Path) -> std::io::Result<()>;
        let damages: [(&str, Damage); 3] = [
            ("same size, other bytes", |file| fs::write(file, "secret-X")),
            ("cut short", |file| fs::write(file, "secr")),
            ("missing", |file| fs::remove_file(file)),
        ];
        for (name, damage) in damages {
            let app = AppData::new();
            populate(&app.cc_logins);
            let before = tree(&app.cc_logins);

            let outcome = app.migrate_with(|src, dst| {
                copy_dir_recursive(src, dst)?;
                damage(&dst.join(&login))
            });

            assert!(
                matches!(&outcome, MigrationOutcome::Failed { reason } if reason.contains("2.enc")),
                "{name}: {outcome:?}"
            );
            assert_eq!(app.names(), ["cc-logins"], "{name}");
            assert_eq!(tree(&app.cc_logins), before, "{name}");
        }
    }

    #[test]
    fn a_retired_source_stays_when_its_copy_is_refused() {
        let app = AppData::new();
        populate(&app.recent);

        let outcome = app.migrate_with(|src, dst| {
            copy_dir_recursive(src, dst)?;
            fs::write(dst.join("settings.json"), "{}")
        });

        assert!(matches!(outcome, MigrationOutcome::Failed { .. }));
        assert_eq!(app.names(), ["dev.apex36.cc-logins"]);
    }

    #[test]
    fn a_populated_target_is_untouched() {
        let app = AppData::new();
        populate(&app.cc_logins);
        fs::create_dir_all(&app.target).unwrap();
        fs::write(app.target.join("settings.json"), r#"{"threshold":50}"#).unwrap();
        let (source, target) = (tree(&app.cc_logins), tree(&app.target));

        assert_eq!(app.migrate(), MigrationOutcome::NewDirAlreadyPopulated);

        assert_eq!(tree(&app.cc_logins), source);
        assert_eq!(tree(&app.target), target);
        assert_eq!(app.names(), ["cc-logins", "code-logins"]);
    }

    #[test]
    fn an_empty_target_does_not_block() {
        // Tauri may create app_data_dir() as an empty directory.
        let app = AppData::new();
        populate(&app.cc_logins);
        fs::create_dir_all(&app.target).unwrap();

        assert!(matches!(app.migrate(), MigrationOutcome::Copied { .. }));
        assert!(app.target.join("settings.json").exists());
    }

    #[test]
    fn a_target_with_only_logs_is_filled_and_keeps_its_logs() {
        let app = AppData::new();
        populate(&app.cc_logins);
        fs::create_dir_all(&app.target).unwrap();
        fs::write(app.target.join("app.log"), "own log").unwrap();
        fs::write(app.target.join("app.log.old"), "own older log").unwrap();

        assert!(matches!(app.migrate(), MigrationOutcome::Copied { .. }));

        let read = |name: &str| fs::read_to_string(app.target.join(name)).unwrap();
        assert_eq!(read("app.log"), "own log");
        assert_eq!(read("app.log.old"), "own older log");
        assert_eq!(read("settings.json"), r#"{"threshold":90}"#);
        assert_eq!(
            fs::read_to_string(app.cc_logins.join("app.log")).unwrap(),
            "old log"
        );
    }

    #[test]
    fn a_running_cc_logins_blocks_before_anything_is_read_or_written() {
        let app = AppData::new();
        populate(&app.cc_logins);
        let before = tree(app.root.path());

        assert_eq!(prepare(&app.target, || true), Startup::OldAppRunning);
        assert_eq!(tree(app.root.path()), before);

        // It is asked on every start, not only while there is data to copy.
        assert_eq!(app.prepare(), Startup::Ready);
        assert_eq!(prepare(&app.target, || true), Startup::OldAppRunning);
    }

    #[test]
    fn a_fresh_install_starts_without_making_anything() {
        let app = AppData::new();
        assert_eq!(app.migrate(), MigrationOutcome::NoOldData);
        assert_eq!(app.prepare(), Startup::Ready);
        assert!(app.names().is_empty());
    }

    #[test]
    fn the_newest_source_with_data_wins_and_the_others_are_untouched() {
        let app = AppData::new();
        populate(&app.cc_logins);
        for (dir, threshold) in [(&app.recent, 50), (&app.ancient, 40)] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("settings.json"), threshold.to_string()).unwrap();
        }

        assert!(matches!(app.migrate(), MigrationOutcome::Copied { .. }));

        assert_eq!(
            fs::read_to_string(app.target.join("settings.json")).unwrap(),
            r#"{"threshold":90}"#
        );
        assert_eq!(
            app.names(),
            [
                "cc-logins",
                "code-logins",
                "dev.apex36.cc-logins",
                "dev.apex36.claude-account-switcher"
            ]
        );
    }

    #[test]
    fn a_retired_identifier_is_renamed_after_the_copy() {
        for older in [false, true] {
            let app = AppData::new();
            let source = if older { &app.ancient } else { &app.recent };
            populate(source);
            // CC Logins once wrote its log here while its data was elsewhere.
            fs::create_dir_all(&app.cc_logins).unwrap();
            fs::write(app.cc_logins.join("app.log"), "log").unwrap();
            let before = tree(source);

            let outcome = app.migrate();
            let MigrationOutcome::Migrated {
                accounts_migrated,
                retired_old_dir,
            } = outcome
            else {
                panic!("expected Migrated, got {outcome:?}");
            };

            assert_eq!(accounts_migrated, 3);
            assert!(app.target.join("accounts").join("sequence.json").exists());
            assert!(!source.exists());
            // Renamed, not deleted, and next to where it was.
            assert_eq!(tree(&retired_old_dir), before);
            assert_eq!(retired_old_dir.parent(), source.parent());
            assert!(retired_old_dir
                .to_string_lossy()
                .starts_with(&format!("{}.migrated-", source.display())));
        }
    }

    #[test]
    fn a_registry_that_does_not_parse_fails_and_keeps_the_app_from_starting() {
        let app = AppData::new();
        populate(&app.cc_logins);
        let registry = app.cc_logins.join("accounts").join("sequence.json");
        fs::write(&registry, "{ not valid json").unwrap();
        let before = tree(&app.cc_logins);

        let Startup::Failed { reason } = app.prepare() else {
            panic!("a broken registry must not look like zero accounts");
        };

        assert!(reason.contains("parse"), "unexpected reason: {reason}");
        assert_eq!(tree(&app.cc_logins), before);
        assert_eq!(app.names(), ["cc-logins"]);
    }

    #[test]
    fn a_source_without_accounts_is_still_copied() {
        let app = AppData::new();
        fs::create_dir_all(&app.cc_logins).unwrap();
        fs::write(app.cc_logins.join("settings.json"), r#"{"threshold":90}"#).unwrap();

        assert_eq!(
            app.migrate(),
            MigrationOutcome::Copied {
                accounts_migrated: 0
            }
        );
        assert!(app.target.join("settings.json").exists());
    }

    #[test]
    fn only_logs_do_not_count_as_data() {
        let app = AppData::new();
        assert!(!dir_has_managed_content(&app.target).unwrap());
        fs::create_dir_all(&app.target).unwrap();
        assert!(!dir_has_managed_content(&app.target).unwrap());
        fs::write(app.target.join("app.log"), "current").unwrap();
        fs::write(app.target.join("app.log.old"), "previous").unwrap();
        assert!(!dir_has_managed_content(&app.target).unwrap());
        fs::write(app.target.join("settings.json"), "{}").unwrap();
        assert!(dir_has_managed_content(&app.target).unwrap());
    }
}
