//! The credential Claude Code is using now: reading, writing and restoring it.

use std::io;

use serde_json::{Map, Value};

use super::CredentialStore;
use crate::credentials::blob::{looks_like_active_credential, looks_like_api_key, set_managed_key};
use crate::credentials::file_io::atomic_write;
use crate::credentials::keychain::macos_keychain::{self, KeychainError};
use crate::credentials::keychain::restore_keychain_entry;
use crate::credentials::types::{
    ActiveCredentialState, ActiveCredentials, Backend, CredentialError, EntryState, StoreHost,
    ACTIVE_READ_ATTEMPTS, ACTIVE_READ_RETRY_DELAY, CLAUDE_CODE_KEYCHAIN_SERVICE,
    CLAUDE_CODE_MANAGED_KEYCHAIN_SERVICE,
};
use crate::paths::Platform;

impl<H: StoreHost> CredentialStore<H> {
    // -- active credential: read ---------------------------------------------

    /// Read Claude Code's active credential — OAuth *or* managed API key.
    ///
    /// Thin wrapper over [`read_active_credentials`](Self::read_active_credentials)
    /// preserving the historic `Option<String>` contract: `Some(s)` if
    /// found, `Some(String::new())` if not found, `None` on a file read
    /// error.
    pub fn read_credentials(&mut self) -> Option<String> {
        self.read_active_credentials().value
    }

    /// Read the active OAuth Keychain item with a bounded retry.
    ///
    /// Returns `(value, failed)`. `value` is `Ok`-shaped: `Some(s)` found,
    /// `None` absent. `failed` is true only when *every* attempt raised a
    /// [`KeychainError`] (locked / denied / timeout); a genuinely absent item
    /// is not retried.
    fn read_active_oauth_keychain(&mut self) -> (Option<String>, bool) {
        let mut last_error: Option<KeychainError> = None;
        for attempt in 0..ACTIVE_READ_ATTEMPTS {
            let account = macos_keychain::keychain_account_name();
            match self
                .kc_call(|| macos_keychain::get_password(CLAUDE_CODE_KEYCHAIN_SERVICE, &account))
            {
                Ok(value) => return (value, false),
                Err(e) => {
                    last_error = Some(e);
                    if attempt + 1 < ACTIVE_READ_ATTEMPTS {
                        std::thread::sleep(ACTIVE_READ_RETRY_DELAY);
                    }
                }
            }
        }
        log::warn!(
            "Keychain read failed after {ACTIVE_READ_ATTEMPTS} attempt(s), trying file: {}",
            last_error.map(|e| e.to_string()).unwrap_or_default()
        );
        (None, true)
    }

    /// Read Claude Code's active credential, classifying the outcome.
    ///
    /// Tries the OAuth credential first (Keychain on macOS when usable, with
    /// a bounded retry, then the plaintext `.credentials.json` Claude Code
    /// also falls back to), and only then the managed-key locations (macOS
    /// Keychain, then `~/.claude.json` `primaryApiKey`). Trying OAuth fully
    /// first means a macOS OAuth login that only has a file fallback
    /// (Keychain empty) is never misread as an API key. Non-mutating aside
    /// from the Keychain-capability cache.
    pub fn read_active_credentials(&mut self) -> ActiveCredentials {
        self.read_active_credentials_inner().0
    }

    /// The live login, or `None` when it can't be read for certain: a file or
    /// Keychain error, a fallback standing in for the Keychain, or half a file.
    pub fn read_active_credentials_certain(&mut self) -> Option<String> {
        if crate::paths::credentials_path().try_exists().is_err() {
            return None;
        }
        let (active, degraded) = self.read_active_credentials_inner();
        if degraded || active.keychain_unavailable {
            return None;
        }
        active
            .value
            .filter(|value| value.is_empty() || looks_like_active_credential(value))
    }

    /// Also returns whether the Keychain could not be read, even when a file
    /// covered for it.
    fn read_active_credentials_inner(&mut self) -> (ActiveCredentials, bool) {
        let mut keychain_failed = false;

        // 1. OAuth Keychain (macOS, when usable), with a bounded retry.
        if self.use_keychain() {
            let (val, failed) = self.read_active_oauth_keychain();
            keychain_failed = failed;
            if let Some(v) = val {
                if !v.is_empty() {
                    if looks_like_active_credential(&v) {
                        let active = ActiveCredentials {
                            value: Some(v),
                            keychain_unavailable: false,
                        };
                        return (active, false);
                    }
                    // Neither JSON nor an API key: likely a truncated or
                    // corrupted read. Fall through to the file tier below
                    // rather than handing back garbage.
                    log::warn!(
                        "Keychain OAuth credential failed a structural sanity check \
                         (possible truncated/corrupted read); falling back to file"
                    );
                    keychain_failed = true;
                }
            }
        } else if self.host.platform() == Platform::Macos {
            // Keychain already known unusable this process: if nothing is
            // found below, that absence is "keychain unavailable", not a
            // genuinely empty slot.
            keychain_failed = true;
        }

        // 2. OAuth plaintext file (Claude Code's own fallback; every platform).
        let cred_file = crate::paths::credentials_path();
        if cred_file.exists() {
            match std::fs::read_to_string(&cred_file) {
                Ok(text) => {
                    if !text.trim().is_empty() {
                        let active = ActiveCredentials {
                            value: Some(text),
                            keychain_unavailable: false,
                        };
                        return (active, keychain_failed);
                    }
                }
                Err(e) => {
                    log::error!("Failed to read credentials file: {e}");
                    let active = ActiveCredentials {
                        value: None,
                        keychain_unavailable: false,
                    };
                    return (active, keychain_failed);
                }
            }
        }

        // 3. Managed API key (Keychain on macOS, then primaryApiKey).
        let key = self.read_managed_key();
        if !key.is_empty() {
            let active = ActiveCredentials {
                value: Some(key),
                keychain_unavailable: false,
            };
            return (active, keychain_failed);
        }
        // Nothing anywhere. Flag a failed-and-uncovered OAuth Keychain read
        // so the UI distinguishes it from a real empty slot.
        let active = ActiveCredentials {
            value: Some(String::new()),
            keychain_unavailable: keychain_failed,
        };
        (active, keychain_failed)
    }

    /// Snapshot exact presence and bytes for every active credential backend.
    /// Unlike [`Self::read_active_credentials`], this never normalizes absent
    /// and empty values or falls through between backends.
    pub(crate) fn snapshot_active_state(
        &mut self,
    ) -> Result<ActiveCredentialState, CredentialError> {
        let file = crate::durable_fs::snapshot(&crate::paths::credentials_path())?;
        let credentials_file = if file.existed {
            EntryState::Present(file.bytes)
        } else {
            EntryState::Absent
        };
        let (oauth_keychain, managed_keychain) = if self.host.platform() == Platform::Macos {
            let account = macos_keychain::keychain_account_name();
            let oauth = macos_keychain::get_password(CLAUDE_CODE_KEYCHAIN_SERVICE, &account)
                .map_err(|error| CredentialError::Snapshot(error.to_string()))?;
            let managed =
                macos_keychain::get_password(CLAUDE_CODE_MANAGED_KEYCHAIN_SERVICE, &account)
                    .map_err(|error| CredentialError::Snapshot(error.to_string()))?;
            (
                oauth.map_or(EntryState::Absent, EntryState::Present),
                managed.map_or(EntryState::Absent, EntryState::Present),
            )
        } else {
            (EntryState::Absent, EntryState::Absent)
        };
        Ok(ActiveCredentialState {
            credentials_file,
            oauth_keychain,
            managed_keychain,
        })
    }

    /// Restore every backend exactly, including absence. A failure is
    /// propagated so journal recovery can retain its artifacts and retry.
    pub(crate) fn restore_active_state(
        &mut self,
        state: &ActiveCredentialState,
    ) -> Result<(), CredentialError> {
        let file_state = match &state.credentials_file {
            EntryState::Absent => crate::durable_fs::FileState {
                existed: false,
                bytes: Vec::new(),
            },
            EntryState::Present(bytes) => crate::durable_fs::FileState {
                existed: true,
                bytes: bytes.clone(),
            },
        };
        crate::durable_fs::restore(&crate::paths::credentials_path(), &file_state, Some(0o600))
            .map_err(std::io::Error::from)?;

        if self.host.platform() == Platform::Macos {
            let account = macos_keychain::keychain_account_name();
            restore_keychain_entry(
                CLAUDE_CODE_KEYCHAIN_SERVICE,
                &account,
                &state.oauth_keychain,
            )?;
            restore_keychain_entry(
                CLAUDE_CODE_MANAGED_KEYCHAIN_SERVICE,
                &account,
                &state.managed_keychain,
            )?;
        } else if state.oauth_keychain != EntryState::Absent
            || state.managed_keychain != EntryState::Absent
        {
            return Err(CredentialError::Restore(
                "snapshot contains Keychain state on a non-macOS backend".to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn verify_active_state(
        &mut self,
        expected: &ActiveCredentialState,
    ) -> Result<(), CredentialError> {
        if self.snapshot_active_state()? == *expected {
            Ok(())
        } else {
            Err(CredentialError::VerificationFailed)
        }
    }

    /// Read the active managed API key, or `""` when absent. Non-mutating
    /// aside from the Keychain-capability cache.
    fn read_managed_key(&mut self) -> String {
        if self.use_keychain() {
            let account = macos_keychain::keychain_account_name();
            let val = match self.kc_call(|| {
                macos_keychain::get_password(CLAUDE_CODE_MANAGED_KEYCHAIN_SERVICE, &account)
            }) {
                Ok(v) => v,
                Err(e) => {
                    log::warn!("Managed-key Keychain read failed: {e}");
                    None
                }
            };
            if let Some(v) = val {
                if !v.is_empty() {
                    return v;
                }
            }
        }
        if let Some(cfg) = self.read_global_config() {
            if let Some(Value::String(key)) = cfg.get("primaryApiKey") {
                if !key.is_empty() {
                    return key.clone();
                }
            }
        }
        String::new()
    }

    /// Read and parse `~/.claude.json`, or `None` when absent/unreadable.
    fn read_global_config(&self) -> Option<Map<String, Value>> {
        let path = crate::paths::global_config_path();
        if !path.exists() {
            return None;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                log::warn!("Failed to read global config: {e}");
                return None;
            }
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => Some(map),
            Ok(_) => None,
            Err(e) => {
                log::warn!("Failed to read global config: {e}");
                None
            }
        }
    }

    /// Atomically apply `mutator` to `~/.claude.json`, preserving every key
    /// it doesn't touch (`oauthAccount`, projects, settings, …). 0600
    /// mirrors every other atomic write in this module.
    fn update_global_config(
        &self,
        mutator: impl FnOnce(&mut Map<String, Value>),
    ) -> Result<(), CredentialError> {
        let path = crate::paths::global_config_path();
        let mut data = self.read_global_config().unwrap_or_default();
        mutator(&mut data);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(&Value::Object(data))?;
        atomic_write(&path, body.as_bytes())?;
        Ok(())
    }

    // -- active credential: write --------------------------------------------

    /// Atomically write Claude Code's plaintext active-credentials file.
    fn write_active_credentials_file(&self, credentials: &str) -> io::Result<()> {
        let cred_dir = crate::paths::claude_config_home();
        std::fs::create_dir_all(&cred_dir)?;
        atomic_write(&cred_dir.join(".credentials.json"), credentials.as_bytes())
    }

    /// Best-effort removal of the active-credential Keychain item (macOS
    /// only). Claude Code reads the Keychain before the plaintext file, so
    /// once we fall back to the file we must clear any stale Keychain entry
    /// or Claude Code would resurrect it.
    fn delete_active_keychain_entry(&self) {
        if self.host.platform() != Platform::Macos {
            return;
        }
        let account = macos_keychain::keychain_account_name();
        // Best-effort: intentionally not routed through `kc_call` (matches
        // Python calling `macos_keychain.delete_password` directly here) —
        // a down Keychain can't be cleaned right now, and that must not flip
        // the capability cache off the back of a cleanup attempt.
        let _ = macos_keychain::delete_password(CLAUDE_CODE_KEYCHAIN_SERVICE, &account);
    }

    /// Write Claude Code's active credential, enforcing a single auth axis.
    ///
    /// Detects the kind from the payload (raw `sk-ant-api…` key vs OAuth
    /// JSON) and mirrors Claude Code's own `saveApiKey`/`removeApiKey`:
    /// activating one axis clears the other so a stale credential can't
    /// shadow the switch.
    pub fn write_credentials(&mut self, credentials: &str) -> Result<(), CredentialError> {
        if looks_like_api_key(Some(credentials)) {
            self.write_managed_credentials(credentials.trim())
        } else {
            self.write_oauth_credentials(credentials)?;
            self.clear_managed_key();
            Ok(())
        }
    }

    /// Replace only Claude Code's active OAuth generation.
    ///
    /// Active refresh already holds the credential locks and must not touch
    /// global config while the GUI vault lock is held. Unlike
    /// [`Self::write_credentials`], this deliberately leaves the managed-key
    /// axis unchanged.
    pub(crate) fn write_refreshed_oauth_credentials(
        &mut self,
        credentials: &str,
    ) -> Result<(), CredentialError> {
        let oauth = serde_json::from_str::<Value>(credentials)
            .ok()
            .and_then(|value| value.get("claudeAiOauth").cloned())
            .and_then(|value| value.as_object().cloned())
            .ok_or_else(|| CredentialError::Write("refreshed OAuth payload is malformed".into()))?;
        let has_pair = ["accessToken", "refreshToken"].into_iter().all(|field| {
            oauth
                .get(field)
                .and_then(Value::as_str)
                .is_some_and(|value| !value.is_empty())
        });
        if !has_pair {
            return Err(CredentialError::Write(
                "refreshed OAuth payload lacks a complete token pair".into(),
            ));
        }
        self.write_oauth_credentials(credentials)
    }

    /// Give settings that are about to be installed the same key fields
    /// [`Self::write_credentials`] writes, so installing them can't undo it.
    /// Returns the place a key is expected to end up in.
    pub(crate) fn carry_key_fields(
        &mut self,
        cfg: &mut Map<String, Value>,
        credentials: &str,
    ) -> Option<Backend> {
        if !looks_like_api_key(Some(credentials)) {
            cfg.shift_remove("primaryApiKey");
            return None;
        }
        let in_keychain = self.use_keychain();
        set_managed_key(cfg, credentials.trim(), in_keychain);
        Some(if in_keychain {
            Backend::Keychain
        } else {
            Backend::File
        })
    }

    /// Activate a managed API key, then clear OAuth (mutual exclusion).
    ///
    /// Always records `key[-20:]` in `customApiKeyResponses.approved`
    /// (Claude Code does this on every platform, even on Keychain success —
    /// otherwise it re-prompts to approve the key). Stores the key in the
    /// macOS Keychain when usable, else `primaryApiKey`.
    fn write_managed_credentials(&mut self, api_key: &str) -> Result<(), CredentialError> {
        let mut wrote_to_keychain = false;
        if self.use_keychain() {
            let account = macos_keychain::keychain_account_name();
            match self.kc_call(|| {
                macos_keychain::set_password(
                    CLAUDE_CODE_MANAGED_KEYCHAIN_SERVICE,
                    &account,
                    api_key,
                )
            }) {
                Ok(()) => wrote_to_keychain = true,
                Err(e) => {
                    log::warn!("Managed-key Keychain write failed, falling back to config: {e}")
                }
            }
        }

        self.update_global_config(|cfg| set_managed_key(cfg, api_key, wrote_to_keychain))
            .map_err(|e| CredentialError::Write(format!("Failed to write managed API key: {e}")))?;

        // Mutual exclusion: drop the OAuth credential so it can't shadow the key.
        self.clear_oauth_credential();
        if self.host.platform() == Platform::Macos && !wrote_to_keychain {
            // Same stale-Keychain resurrection guard as the OAuth path.
            self.pin_file_mode();
        }
        self.last_active_credentials_backend = Some(if wrote_to_keychain {
            Backend::Keychain
        } else {
            Backend::File
        });
        Ok(())
    }

    /// Clear any active managed API key (Claude Code `removeApiKey`
    /// semantics). Leaves `customApiKeyResponses.approved` untouched — Claude
    /// Code's own `removeApiKey` doesn't clear it either.
    fn clear_managed_key(&mut self) {
        if self.host.platform() == Platform::Macos {
            let account = macos_keychain::keychain_account_name();
            // Best-effort, not routed through kc_call — matches Python.
            let _ = macos_keychain::delete_password(CLAUDE_CODE_MANAGED_KEYCHAIN_SERVICE, &account);
        }
        if let Some(cfg) = self.read_global_config() {
            if cfg.get("primaryApiKey").is_some() {
                if let Err(e) = self.update_global_config(|c| {
                    c.shift_remove("primaryApiKey");
                }) {
                    log::warn!("Failed to clear primaryApiKey: {e}");
                }
            }
        }
    }

    /// Clear the active OAuth credential — Keychain item and plaintext file.
    /// Best-effort: a down Keychain or missing file is fine.
    fn clear_oauth_credential(&self) {
        self.delete_active_keychain_entry();
        let cred_file = crate::paths::credentials_path();
        if cred_file.exists() {
            if let Err(e) = std::fs::remove_file(&cred_file) {
                log::warn!("Failed to remove credentials file: {e}");
            }
        }
    }

    /// Write Claude Code's active OAuth credentials.
    ///
    /// macOS writes the Keychain when usable (backend `Keychain`), then
    /// **rewrites an already-present** `.credentials.json` with the same
    /// fresh creds (never *creating* one when absent, never *deleting* one)
    /// so a running Claude Code session's disk-mtime cache invalidation
    /// fires and it hot-reloads instead of serving a memoized token until
    /// restart. If the Keychain write fails — or is already known unusable —
    /// writes the plaintext file and best-effort clears any stale Keychain
    /// entry, recording backend `File`. Linux/WSL/Windows always write the
    /// file.
    fn write_oauth_credentials(&mut self, credentials: &str) -> Result<(), CredentialError> {
        if self.use_keychain() {
            let account = macos_keychain::keychain_account_name();
            match self.kc_call(|| {
                macos_keychain::set_password(CLAUDE_CODE_KEYCHAIN_SERVICE, &account, credentials)
            }) {
                Ok(()) => {
                    self.refresh_stale_credentials_file(credentials);
                    self.last_active_credentials_backend = Some(Backend::Keychain);
                    return Ok(());
                }
                Err(e) => {
                    log::warn!("Keychain write failed, falling back to file: {e}");
                }
            }
        }

        // File mode: non-macOS, macOS Keychain known unusable, or a Keychain
        // write that just failed.
        self.write_active_credentials_file(credentials)
            .map_err(|e| CredentialError::Write(format!("Failed to write credentials: {e}")))?;
        self.delete_active_keychain_entry();
        if self.host.platform() == Platform::Macos {
            // The delete above is best-effort; pin file mode so a later
            // read-timeout cooldown can't re-probe onto a possible residual
            // and resurrect the wrong account.
            self.pin_file_mode();
        }
        self.last_active_credentials_backend = Some(Backend::File);
        Ok(())
    }

    /// Bump an already-present `.credentials.json`'s mtime after a Keychain
    /// write (rewrite-when-present / never-create). Best-effort: the
    /// Keychain write is authoritative on macOS and already succeeded, so a
    /// failure here must not fail the switch.
    fn refresh_stale_credentials_file(&self, credentials: &str) {
        let cred_file = crate::paths::credentials_path();
        if !cred_file.exists() {
            return;
        }
        if let Err(e) = self.write_active_credentials_file(credentials) {
            log::warn!(
                "Could not refresh .credentials.json after Keychain write ({e}); \
                 a running session may not hot-reload until restart"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use crate::credentials::blob::approved_form;
    use crate::credentials::test_fixtures::{file_backed_store, TestHost};

    // -- CredentialStore: global-config / active-credential file paths -------
    //
    // These go through `crate::paths`, which (mirroring the Python source)
    // is expected to honor `CLAUDE_CONFIG_DIR`. Env vars are process-global,
    // so these tests are serialized on `crate::test_support::ENV_LOCK` — the
    // single crate-wide lock shared with `paths.rs` and `switcher.rs`. A
    // module-local mutex here would only guard this file's tests against
    // each other while a test in a different module raced past it and
    // mutated the same env var concurrently.

    use crate::test_support::{env_lock, EnvGuard};

    struct EnvVarScope {
        // Declaration order matters: fields drop top-to-bottom, so `_env`
        // (which restores CLAUDE_CONFIG_DIR) must be listed — and therefore
        // drop — before `_lock` (which releases the shared lock). Otherwise
        // another thread could start mutating the env the instant the lock
        // is released, before this scope's own restore has happened.
        _env: EnvGuard,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl EnvVarScope {
        fn set(dir: &Path) -> Self {
            let lock = env_lock();
            let env = EnvGuard::set("CLAUDE_CONFIG_DIR", dir.to_str().expect("utf8 temp path"));
            Self {
                _env: env,
                _lock: lock,
            }
        }
    }

    #[test]
    fn write_oauth_credentials_writes_plaintext_file_on_non_macos() {
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvVarScope::set(dir.path());

        let mut store = file_backed_store(dir.path());
        store
            .write_credentials(r#"{"claudeAiOauth": {"accessToken": "tok"}}"#)
            .unwrap();

        let cred_file = dir.path().join(".credentials.json");
        assert!(cred_file.exists());
        let text = std::fs::read_to_string(&cred_file).unwrap();
        assert!(text.contains("claudeAiOauth"));
        assert_eq!(store.last_active_credentials_backend(), Some(Backend::File));
    }

    #[test]
    fn write_refreshed_oauth_credentials_does_not_mutate_managed_key_config() {
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvVarScope::set(dir.path());
        let global_config = dir.path().join(".claude.json");
        std::fs::write(
            &global_config,
            r#"{"primaryApiKey":"keep-me","customApiKeyResponses":{"approved":["keep"]}}"#,
        )
        .unwrap();
        let before = std::fs::read_to_string(&global_config).unwrap();
        let refreshed =
            r#"{"claudeAiOauth":{"accessToken":"new-access","refreshToken":"new-refresh"}}"#;

        let mut store = file_backed_store(dir.path());
        store.write_refreshed_oauth_credentials(refreshed).unwrap();

        assert_eq!(std::fs::read_to_string(global_config).unwrap(), before);
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".credentials.json")).unwrap(),
            refreshed
        );
    }

    #[test]
    fn write_managed_credentials_sets_primary_api_key_and_approved() {
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvVarScope::set(dir.path());

        let mut store = file_backed_store(dir.path());
        store
            .write_credentials("sk-ant-api03-abcdefghijklmnopqrstuvwxyz")
            .unwrap();

        let global_config = dir.path().join(".claude.json");
        let data: Value =
            serde_json::from_str(&std::fs::read_to_string(&global_config).unwrap()).unwrap();
        assert_eq!(
            data["primaryApiKey"],
            "sk-ant-api03-abcdefghijklmnopqrstuvwxyz"
        );
        let approved = data["customApiKeyResponses"]["approved"]
            .as_array()
            .unwrap();
        assert!(
            approved
                .iter()
                .any(|v| v
                    == &Value::String(approved_form("sk-ant-api03-abcdefghijklmnopqrstuvwxyz")))
        );

        // Mutual exclusion: activating a managed key must clear any OAuth file.
        assert!(!dir.path().join(".credentials.json").exists());
    }

    #[test]
    fn write_credentials_switches_axis_from_oauth_to_managed_key() {
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvVarScope::set(dir.path());

        let mut store = file_backed_store(dir.path());
        store
            .write_credentials(r#"{"claudeAiOauth": {"accessToken": "tok"}}"#)
            .unwrap();
        assert!(dir.path().join(".credentials.json").exists());

        store
            .write_credentials("sk-ant-api03-abcdefghijklmnopqrstuvwxyz")
            .unwrap();
        assert!(!dir.path().join(".credentials.json").exists());

        let global_config = dir.path().join(".claude.json");
        let data: Value =
            serde_json::from_str(&std::fs::read_to_string(&global_config).unwrap()).unwrap();
        assert_eq!(
            data["primaryApiKey"],
            "sk-ant-api03-abcdefghijklmnopqrstuvwxyz"
        );
    }

    #[test]
    fn clearing_the_managed_key_keeps_the_other_keys_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvVarScope::set(dir.path());
        let global_config = dir.path().join(".claude.json");
        std::fs::write(
            &global_config,
            r#"{"zeta":1,"primaryApiKey":"sk-ant-api03-old","oauthAccount":{"emailAddress":"a@example.com"},"alpha":2}"#,
        )
        .unwrap();

        let mut store = file_backed_store(dir.path());
        store
            .write_credentials(r#"{"claudeAiOauth": {"accessToken": "tok"}}"#)
            .unwrap();

        let text = std::fs::read_to_string(&global_config).unwrap();
        let data: Map<String, Value> = serde_json::from_str(&text).unwrap();
        // Removing a key must not move the last key into its slot.
        assert_eq!(
            data.keys().map(String::as_str).collect::<Vec<_>>(),
            vec!["zeta", "oauthAccount", "alpha"]
        );
        assert!(text.find("\"oauthAccount\"").unwrap() < text.find("\"alpha\"").unwrap());
        assert_eq!(data["oauthAccount"]["emailAddress"], "a@example.com");
    }

    #[test]
    fn snapshot_distinguishes_absent_from_present_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvVarScope::set(dir.path());
        let mut store = file_backed_store(dir.path());

        let absent = store.snapshot_active_state().unwrap();
        assert_eq!(absent.credentials_file, EntryState::Absent);
        std::fs::write(dir.path().join(".credentials.json"), b"").unwrap();
        let empty = store.snapshot_active_state().unwrap();
        assert_eq!(empty.credentials_file, EntryState::Present(Vec::new()));
    }

    #[test]
    fn restore_reinstates_exact_bytes_and_removes_a_previously_absent_file() {
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvVarScope::set(dir.path());
        let mut store = file_backed_store(dir.path());
        let absent = store.snapshot_active_state().unwrap();
        std::fs::write(dir.path().join(".credentials.json"), b"temporary").unwrap();
        store.restore_active_state(&absent).unwrap();
        assert!(!dir.path().join(".credentials.json").exists());

        let original = b"{\"claudeAiOauth\":{\"accessToken\":\"original\"}}";
        std::fs::write(dir.path().join(".credentials.json"), original).unwrap();
        let snapshot = store.snapshot_active_state().unwrap();
        std::fs::write(dir.path().join(".credentials.json"), b"changed").unwrap();
        store.restore_active_state(&snapshot).unwrap();
        assert_eq!(
            std::fs::read(dir.path().join(".credentials.json")).unwrap(),
            original
        );
        store.verify_active_state(&snapshot).unwrap();
    }

    #[test]
    fn verification_detects_a_stale_shadow_generation() {
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvVarScope::set(dir.path());
        let mut store = file_backed_store(dir.path());
        std::fs::write(dir.path().join(".credentials.json"), b"first").unwrap();
        let expected = store.snapshot_active_state().unwrap();
        std::fs::write(dir.path().join(".credentials.json"), b"second").unwrap();
        assert!(matches!(
            store.verify_active_state(&expected),
            Err(CredentialError::VerificationFailed)
        ));
    }

    #[test]
    fn unknown_keychain_presence_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvVarScope::set(dir.path());
        let mut store = CredentialStore::new(TestHost {
            platform: Platform::Macos,
            credentials_dir: dir.path().to_path_buf(),
        });
        assert!(matches!(
            store.snapshot_active_state(),
            Err(CredentialError::Snapshot(_))
        ));
    }

    #[test]
    fn oauth_to_api_key_transition_can_restore_the_exact_oauth_backend() {
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvVarScope::set(dir.path());
        let mut store = file_backed_store(dir.path());
        let oauth = r#"{"claudeAiOauth":{"accessToken":"oauth"}}"#;
        store.write_credentials(oauth).unwrap();
        let before = store.snapshot_active_state().unwrap();
        store
            .write_credentials("sk-ant-api03-abcdefghijklmnopqrstuvwxyz")
            .unwrap();
        assert!(!dir.path().join(".credentials.json").exists());
        store.restore_active_state(&before).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".credentials.json")).unwrap(),
            oauth
        );
    }
}
