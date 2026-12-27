//! Per-account backups and their previous generation.

use std::io;
use std::path::{Path, PathBuf};

use super::CredentialStore;
use crate::credentials::envelope::{unwrap_credential, wrap_credential};
use crate::credentials::file_io::atomic_write;
use crate::credentials::home_login::{read_home_login, write_home_login};
use crate::credentials::keychain::macos_keychain::{self, KeychainError};
use crate::credentials::types::{CredentialError, StoreHost};
use crate::paths::Platform;

impl<H: StoreHost> CredentialStore<H> {
    // -- per-account backup credentials --------------------------------------
    //
    // Two backends for per-account backups: versioned-envelope `.enc` files
    // (see the envelope doc comment near [`CredentialEnvelope`]) under
    // `credentials_dir` and the macOS Keychain (`GUI_SECURITY_SERVICE`). On
    // macOS reads are `.enc`-wins: a fallback `.enc` (written while the
    // Keychain was unusable) is authoritative over a possibly-stale Keychain
    // copy, so a Keychain that recovers can't shadow a newer file. A
    // successful Keychain write therefore reconciles the `.enc` away
    // (correctness-critical, not best-effort).

    /// This host's Keychain service, owned so it can outlive a `&self` borrow
    /// inside a `kc_call` closure.
    fn kc_service(&self) -> String {
        self.host.keychain_service().to_string()
    }

    /// Lowercased for identity keys, because Linux filenames are
    /// case-sensitive and Windows/macOS are not — `User@X.com` and
    /// `user@x.com` were two slots on one platform and one slot (silently
    /// overwriting each other) on the others.
    fn key_email(email: &str) -> String {
        email.trim().to_ascii_lowercase()
    }

    fn backup_enc_path(&self, account_num: &str, email: &str) -> PathBuf {
        let email = Self::key_email(email);
        self.host
            .credentials_dir()
            .join(format!(".creds-{account_num}-{email}.enc"))
    }

    fn backup_username(&self, account_num: &str, email: &str) -> String {
        format!("account-{account_num}-{}", Self::key_email(email))
    }

    /// Read a per-account backup from the Keychain only (no file fallback).
    /// `""` when absent; propagates a real Keychain failure.
    fn kc_read_backup(&mut self, account_num: &str, email: &str) -> Result<String, KeychainError> {
        let account = self.backup_username(account_num, email);
        let service = self.kc_service();
        let creds = self.kc_call(|| macos_keychain::get_password(&service, &account))?;
        Ok(creds.unwrap_or_default())
    }

    fn kc_write_backup(
        &mut self,
        account_num: &str,
        email: &str,
        credentials: &str,
    ) -> Result<(), KeychainError> {
        let account = self.backup_username(account_num, email);
        let service = self.kc_service();
        self.kc_call(|| macos_keychain::set_password(&service, &account, credentials))
    }

    fn kc_delete_backup(&mut self, account_num: &str, email: &str) -> Result<(), KeychainError> {
        let account = self.backup_username(account_num, email);
        let service = self.kc_service();
        self.kc_call(|| macos_keychain::delete_password(&service, &account))
    }

    fn kc_delete_backup_prev(
        &mut self,
        account_num: &str,
        email: &str,
    ) -> Result<(), KeychainError> {
        let account = self.prev_backup_username(account_num, email);
        let service = self.kc_service();
        self.kc_call(|| macos_keychain::delete_password(&service, &account))
    }

    fn delete_backup_keychain_quiet(&mut self, account_num: &str, email: &str) {
        if let Err(e) = self.kc_delete_backup(account_num, email) {
            log::warn!("Failed to delete credentials from Keychain: {e}");
        }
    }

    /// Atomically write a per-account backup `.enc` (versioned envelope) file.
    fn write_backup_enc(
        &self,
        account_num: &str,
        email: &str,
        credentials: &str,
    ) -> io::Result<()> {
        self.atomic_envelope_write(&self.backup_enc_path(account_num, email), credentials)
    }

    /// Atomically write a credential file wrapped in the versioned envelope
    /// (0600), applying whatever real protection this platform's file
    /// backend provides — see the envelope doc comment above
    /// [`CredentialEnvelope`].
    pub(super) fn atomic_envelope_write(&self, target: &Path, credentials: &str) -> io::Result<()> {
        std::fs::create_dir_all(self.host.credentials_dir())?;
        atomic_write(
            target,
            &wrap_credential(credentials).map_err(io::Error::other)?,
        )
    }

    /// Stop a leftover `.enc` from shadowing a just-written Keychain backup.
    ///
    /// `.enc`-wins reads make this correctness-critical: delete the `.enc`;
    /// if the delete fails, atomically rewrite it with the same fresh creds;
    /// if that also fails, propagate so the inconsistency surfaces rather
    /// than serving stale (this is the one backup-write step in this module
    /// that is *not* best-effort).
    fn reconcile_enc_after_keychain_write(
        &mut self,
        account_num: &str,
        email: &str,
        credentials: &str,
    ) -> io::Result<()> {
        let enc_file = self.backup_enc_path(account_num, email);
        if !enc_file.exists() {
            return Ok(());
        }
        match std::fs::remove_file(&enc_file) {
            Ok(()) => return Ok(()),
            Err(e) => {
                log::warn!(
                    "Could not delete .enc after Keychain backup write ({e}); \
                     rewriting it with the fresh credentials to keep both consistent"
                );
            }
        }
        self.write_backup_enc(account_num, email, credentials)
    }

    /// Read account credentials from backup. `""` when missing.
    ///
    /// macOS is `.enc`-wins (a fallback file beats a possibly-stale Keychain
    /// copy); only an absent or corrupt `.enc` falls through to the
    /// Keychain. Linux/WSL/Windows read the `.enc` only.
    pub fn read_account_credentials(&mut self, account_num: &str, email: &str) -> String {
        self.read_account_credentials_inner(account_num, email).0
    }

    /// Like [`Self::read_account_credentials`], but a backup that is there and
    /// can't be read is an error instead of looking like a missing one.
    pub fn read_account_credentials_checked(
        &mut self,
        account_num: &str,
        email: &str,
    ) -> Result<String, CredentialError> {
        match self.read_account_credentials_inner(account_num, email) {
            (credentials, true) if credentials.is_empty() => Err(CredentialError::Snapshot(
                format!("the saved login of account {account_num} could not be read"),
            )),
            (credentials, _) => Ok(credentials),
        }
    }

    /// The backup (`""` when none was found) and whether any read failed.
    fn read_account_credentials_inner(&mut self, account_num: &str, email: &str) -> (String, bool) {
        if let Some(home) = self.host.login_home(account_num, email) {
            return match read_home_login(&home) {
                Ok(login) => (login.unwrap_or_default(), false),
                Err(error) => {
                    log::warn!("Failed to read a linked account's login: {error}");
                    (String::new(), true)
                }
            };
        }
        self.read_vault_inner(account_num, email)
    }

    /// The vault's own copy, whether or not the account is linked.
    pub(crate) fn read_vault_credentials(&mut self, account_num: &str, email: &str) -> String {
        self.read_vault_inner(account_num, email).0
    }

    fn read_vault_inner(&mut self, account_num: &str, email: &str) -> (String, bool) {
        let mut failed = false;
        let enc_file = self.backup_enc_path(account_num, email);
        let enc_present = match enc_file.try_exists() {
            Ok(present) => present,
            Err(e) => {
                log::warn!("Failed to read credentials file: {e}");
                failed = true;
                false
            }
        };

        if enc_present {
            match std::fs::read_to_string(&enc_file) {
                Ok(raw) => match unwrap_credential(&raw) {
                    Ok(decoded) if !decoded.is_empty() => return (decoded, false),
                    Ok(_) => {} // empty/whitespace .enc is not a real backup
                    Err(e) => {
                        log::warn!(
                            "Failed to read credentials file (leaving stored bytes untouched): {e}"
                        );
                        failed = true;
                    }
                },
                Err(e) => {
                    log::warn!("Failed to read credentials file: {e}");
                    failed = true;
                }
            }
        }

        if self.host.platform() == Platform::Macos {
            match self.kc_read_backup(account_num, email) {
                Ok(v) => return (v, failed),
                Err(e) => {
                    log::warn!("Failed to read credentials from Keychain: {e}");
                    failed = true;
                }
            }
        }
        (String::new(), failed)
    }

    /// Write account credentials to backup (pure I/O — no session
    /// invalidation).
    ///
    /// macOS writes the Keychain when usable, then reconciles the `.enc`
    /// away. When the Keychain is unusable it writes the `.enc` atomically,
    /// then best-effort deletes any stale Keychain copy so a recovered
    /// Keychain can't shadow the fresh file. Linux/WSL/Windows write the
    /// `.enc` only.
    ///
    /// Before overwriting, the current generation is retained as a `.prev`
    /// file (one generation, best-effort).
    pub fn write_account_credentials(
        &mut self,
        account_num: &str,
        email: &str,
        credentials: &str,
    ) -> Result<(), CredentialError> {
        if let Some(home) = self.host.login_home(account_num, email) {
            return write_home_login(&home, credentials);
        }
        self.write_vault_credentials(account_num, email, credentials)
    }

    pub(crate) fn write_vault_credentials(
        &mut self,
        account_num: &str,
        email: &str,
        credentials: &str,
    ) -> Result<(), CredentialError> {
        self.retain_previous_backup(account_num, email, credentials);

        if self.use_keychain() {
            match self.kc_write_backup(account_num, email, credentials) {
                Ok(()) => {
                    return self
                        .reconcile_enc_after_keychain_write(account_num, email, credentials)
                        .map_err(|e| {
                            CredentialError::Write(format!(
                                "failed to reconcile .enc backup after Keychain write for \
                                 slot {account_num}: {e}"
                            ))
                        });
                }
                Err(e) => {
                    log::warn!("Keychain backup write failed, falling back to file: {e}");
                }
            }
        }

        // File mode: write the .enc atomically, then (macOS) best-effort
        // drop the stale Keychain copy.
        if let Err(e) = self.write_backup_enc(account_num, email, credentials) {
            // The full error names the file, and the file name holds the email.
            let inner = e.get_ref().and_then(|inner| inner.source());
            let cause = inner.map_or_else(|| e.kind().to_string(), ToString::to_string);
            log::warn!("Failed to write credentials file: {cause}");
            return Err(CredentialError::Write(format!(
                "failed to write credentials file: {cause}"
            )));
        }
        if self.host.platform() == Platform::Macos {
            self.delete_backup_keychain_quiet(account_num, email);
        }
        Ok(())
    }

    /// Delete account credentials from backup (both backends on macOS,
    /// best-effort). Includes the legacy `account-None-{email}` alias.
    fn delete_account_credentials(&mut self, account_num: &str, email: &str) {
        self.delete_vault_credentials(account_num, email);
    }

    pub(crate) fn delete_vault_credentials(&mut self, account_num: &str, email: &str) {
        let mut nums = vec![account_num.to_string()];
        if account_num != "None" {
            nums.push("None".to_string());
        }
        for num in &nums {
            let enc_file = self.backup_enc_path(num, email);
            match enc_file.try_exists() {
                Ok(true) => {
                    if let Err(e) = std::fs::remove_file(&enc_file) {
                        log::warn!("Failed to delete credentials file: {e}");
                    }
                }
                Ok(false) => {}
                Err(e) => log::warn!("Failed to delete credentials file: {e}"),
            }
            if self.host.platform() == Platform::Macos {
                self.delete_backup_keychain_quiet(num, email);
            }
            self.delete_previous_backup(num, email);
        }
    }

    /// Clear a slot key, failing closed: error unless emptiness is assured.
    ///
    /// For transactional pre-commit clears (a swap/move write-or-clear step,
    /// or rollback restoration): a destination that must be empty but may
    /// still serve material is exactly the wrong-credential state the
    /// transaction exists to prevent, so backend failures abort the commit
    /// rather than being logged away. Absence itself counts as success on
    /// both backends (missing `.enc`; Keychain "not found"). Legacy-alias and
    /// `.prev` sweeps stay best-effort — reads never serve them.
    pub fn delete_account_credentials_strict(
        &mut self,
        account_num: &str,
        email: &str,
    ) -> Result<(), CredentialError> {
        // Best-effort sweep first: same cruft cleanup a normal delete performs.
        self.delete_account_credentials(account_num, email);

        // Then assure the served key really is gone, propagating failures.
        let enc_path = self.backup_enc_path(account_num, email);
        if let Err(e) = std::fs::remove_file(&enc_path) {
            if e.kind() != io::ErrorKind::NotFound {
                return Err(CredentialError::ClearFailed {
                    account_num: account_num.to_string(),
                    email: email.to_string(),
                    reason: format!("aborting before commit: {e}"),
                });
            }
        }
        if self.host.platform() == Platform::Macos {
            if let Err(e) = self.kc_delete_backup(account_num, email) {
                return Err(CredentialError::ClearFailed {
                    account_num: account_num.to_string(),
                    email: email.to_string(),
                    reason: format!("aborting before commit: {e}"),
                });
            }
        }
        // Final belt: catches any backend view the deletes above missed.
        if !self.read_account_credentials(account_num, email).is_empty() {
            return Err(CredentialError::ClearFailed {
                account_num: account_num.to_string(),
                email: email.to_string(),
                reason: "aborting before commit".to_string(),
            });
        }
        Ok(())
    }

    /// Drop a slot key's retained `.prev` generation (both backends).
    /// Best-effort, like retention itself.
    pub fn delete_previous_backup(&mut self, account_num: &str, email: &str) {
        let prev_file = self.prev_backup_path(account_num, email);
        if prev_file.exists() {
            if let Err(e) = std::fs::remove_file(&prev_file) {
                log::warn!("Failed to delete .prev file: {e}");
            }
        }
        if self.host.platform() == Platform::Macos {
            if let Err(e) = self.kc_delete_backup_prev(account_num, email) {
                log::warn!("Failed to delete .prev from Keychain: {e}");
            }
        }
    }

    // -- previous-generation retention ---------------------------------------
    //
    // One retained generation per slot, routed by the same rule as the
    // backup itself: Keychain when the Keychain is in use, `.enc.prev` file
    // otherwise. Retention must not *weaken* the user's storage posture — a
    // Mac whose credentials live in the Keychain must not grow a plaintext
    // copy just for recovery.

    fn prev_backup_path(&self, account_num: &str, email: &str) -> PathBuf {
        let email = Self::key_email(email);
        self.host
            .credentials_dir()
            .join(format!(".creds-{account_num}-{email}.enc.prev"))
    }

    fn prev_backup_username(&self, account_num: &str, email: &str) -> String {
        format!("{}.prev", self.backup_username(account_num, email))
    }

    /// Retain the slot's current backup as `.prev` before it is replaced.
    fn retain_previous_backup(&mut self, account_num: &str, email: &str, new_credentials: &str) {
        let current = self.read_account_credentials(account_num, email);

        // Empty can mean "no backup" or "a backup exists that this platform
        // cannot decode" — a DPAPI envelope read on Linux/macOS. Treating the
        // second as the first destroyed the only copy on the next write, which
        // this module's docs promise cannot happen. Keep the raw bytes.
        if current.is_empty() {
            let path = self.backup_enc_path(account_num, email);
            if path.exists() {
                let prev = self.prev_backup_path(account_num, email);
                if let Err(e) = std::fs::copy(&path, &prev) {
                    log::warn!(
                        "Failed to retain an undecodable backup for account {account_num}: {e}"
                    );
                } else {
                    log::warn!(
                        "Backup for account {account_num} could not be decoded on this platform; \
                         retained the raw bytes as .prev rather than overwriting them"
                    );
                }
            }
            return;
        }

        if current == new_credentials {
            return;
        }
        let result: Result<(), String> = if self.use_keychain() {
            let username = self.prev_backup_username(account_num, email);
            let service = self.kc_service();
            self.kc_call(|| macos_keychain::set_password(&service, &username, &current))
                .map_err(|e| e.to_string())
        } else {
            let path = self.prev_backup_path(account_num, email);
            self.atomic_envelope_write(&path, &current)
                .map_err(|e| e.to_string())
        };
        if let Err(e) = result {
            log::warn!(
                "Failed to retain previous credential generation for account {account_num}: {e}"
            );
        }
    }

    /// Read the retained previous generation. `""` when absent/corrupt.
    /// `.enc.prev`-wins like the main backup read.
    pub fn read_previous_backup(&mut self, account_num: &str, email: &str) -> String {
        let prev_file = self.prev_backup_path(account_num, email);
        if prev_file.exists() {
            match std::fs::read_to_string(&prev_file) {
                Ok(raw) => match unwrap_credential(&raw) {
                    Ok(decoded) if !decoded.is_empty() => return decoded,
                    Ok(_) => {}
                    Err(e) => log::warn!(
                        "Failed to read .prev file (leaving stored bytes untouched): {e}"
                    ),
                },
                Err(e) => log::warn!("Failed to read .prev file: {e}"),
            }
        }
        if self.host.platform() == Platform::Macos {
            let username = self.prev_backup_username(account_num, email);
            let service = self.kc_service();
            match self.kc_call(|| macos_keychain::get_password(&service, &username)) {
                Ok(v) => return v.unwrap_or_default(),
                Err(e) => log::warn!("Failed to read .prev from Keychain: {e}"),
            }
        }
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    use crate::credentials::test_fixtures::{expected_file_backend_scheme, file_backed_store};

    // -- CredentialStore: backup credentials (file-backed; no Keychain) ------

    #[test]
    fn write_then_read_account_credentials_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());

        store
            .write_account_credentials("1", "user@example.com", "the-secret-token")
            .unwrap();

        assert_eq!(
            store.read_account_credentials("1", "user@example.com"),
            "the-secret-token"
        );

        // On-disk format: the versioned envelope, not raw base64.
        let enc_path = dir.path().join(".creds-1-user@example.com.enc");
        let on_disk = std::fs::read_to_string(&enc_path).unwrap();
        let envelope: Value = serde_json::from_str(on_disk.trim()).expect("valid envelope JSON");
        assert_eq!(envelope["v"], 1);
        assert_eq!(envelope["scheme"], expected_file_backend_scheme());
        assert_eq!(
            unwrap_credential(on_disk.trim()).unwrap(),
            "the-secret-token"
        );
    }

    #[test]
    fn read_account_credentials_missing_is_empty_string() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        assert_eq!(
            store.read_account_credentials("7", "nobody@example.com"),
            ""
        );
    }

    #[test]
    fn corrupt_enc_file_is_treated_as_missing_not_crash() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        std::fs::write(
            dir.path().join(".creds-1-x@example.com.enc"),
            "!!!not-base64!!!",
        )
        .unwrap();
        assert_eq!(store.read_account_credentials("1", "x@example.com"), "");
    }

    #[test]
    fn second_write_retains_first_generation_as_prev() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());

        store
            .write_account_credentials("1", "a@example.com", "gen-one")
            .unwrap();
        store
            .write_account_credentials("1", "a@example.com", "gen-two")
            .unwrap();

        assert_eq!(
            store.read_account_credentials("1", "a@example.com"),
            "gen-two"
        );
        assert_eq!(store.read_previous_backup("1", "a@example.com"), "gen-one");
    }

    #[test]
    fn writing_identical_credentials_does_not_disturb_prev() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());

        store
            .write_account_credentials("1", "a@example.com", "gen-one")
            .unwrap();
        store
            .write_account_credentials("1", "a@example.com", "gen-two")
            .unwrap();
        // Writing the same value again must not overwrite .prev with gen-two.
        store
            .write_account_credentials("1", "a@example.com", "gen-two")
            .unwrap();

        assert_eq!(store.read_previous_backup("1", "a@example.com"), "gen-one");
    }

    #[test]
    fn delete_account_credentials_strict_clears_enc_and_prev() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());

        store
            .write_account_credentials("1", "a@example.com", "gen-one")
            .unwrap();
        store
            .write_account_credentials("1", "a@example.com", "gen-two")
            .unwrap();
        assert!(!store.read_previous_backup("1", "a@example.com").is_empty());

        store
            .delete_account_credentials_strict("1", "a@example.com")
            .unwrap();

        assert_eq!(store.read_account_credentials("1", "a@example.com"), "");
        assert_eq!(store.read_previous_backup("1", "a@example.com"), "");
    }

    #[test]
    fn delete_account_credentials_strict_is_a_success_when_already_absent() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        // Never written — must not error just because there was nothing to clear.
        store
            .delete_account_credentials_strict("9", "ghost@example.com")
            .unwrap();
    }
}
