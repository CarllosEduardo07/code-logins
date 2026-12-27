//! Constants, errors and the types the rest of this module shares.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use super::blob::looks_like_active_credential;

// ---------------------------------------------------------------------------
// Constants (mirroring the module-level constants in credentials.py).
// ---------------------------------------------------------------------------

/// This app's OWN Keychain service for per-account backup credentials.
///
/// Deliberately its own namespace: Keychain items are keyed by service +
/// account alone, so any service name shared with another tool would mean
/// both writing over each other's backups whenever slot number and email
/// matched — the normal case.
pub const GUI_SECURITY_SERVICE: &str = "code-logins";

/// Service name of Claude Code's *active* OAuth credential in the macOS
/// Keychain (read by Claude Code itself; we read/write it when switching
/// accounts).
pub const CLAUDE_CODE_KEYCHAIN_SERVICE: &str = "Claude Code-credentials";

/// Service name of Claude Code's *active* managed API key
/// (`sk-ant-api…`, activated via `/login`) in the macOS Keychain. Distinct
/// from the OAuth service above (no `-credentials` suffix) — Claude Code
/// resolves it on a separate auth axis. On non-macOS the managed key instead
/// lives in `~/.claude.json` as `primaryApiKey`.
pub const CLAUDE_CODE_MANAGED_KEYCHAIN_SERVICE: &str = "Claude Code";

/// Bounded retry for the active OAuth-credential Keychain read: a
/// locked/contended login Keychain can fail a single call transiently, and a
/// second attempt shortly after usually succeeds.
pub(super) const ACTIVE_READ_ATTEMPTS: u32 = 2;
pub(super) const ACTIVE_READ_RETRY_DELAY: Duration = Duration::from_millis(300);

/// After a Keychain failure the store drops to file mode so one process
/// invocation can't split-brain between backends; a long-running process
/// re-probes after this cooldown so a transient failure self-heals instead of
/// disabling the Keychain for the whole process lifetime.
pub(super) const KEYCHAIN_RECHECK_COOLDOWN: Duration = Duration::from_secs(60);

/// The credential object's siblings of `claudeAiOauth` that are
/// machine-shared OAuth integrations rotating independently of any account
/// slot, so on activation the live copy is authoritative over a slot's
/// snapshot. Everything else stays slot-owned.
pub const SHARED_CREDENTIAL_KEYS: &[&str] = &[
    "mcpOAuth",
    "mcpOAuthClientConfig",
    "mcpXaaIdp",
    "mcpXaaIdpConfig",
    "pluginSecrets",
];

/// Account-scoped siblings of `claudeAiOauth` this store knows about, named
/// so the unrecognized-key probe in [`shared_credential_fields`] doesn't flag
/// them.
pub const ACCOUNT_CREDENTIAL_KEYS: &[&str] = &["claudeAiOauth", "trustedDeviceToken"];

// ---------------------------------------------------------------------------
// Errors.
// ---------------------------------------------------------------------------

/// Errors from [`CredentialStore`] operations.
///
/// Mirrors the raised-exception surface of `credentials.py`
/// (`CredentialError` / `CredentialWriteError`) but as a closed enum instead
/// of a class hierarchy of stringly-messaged exceptions.
#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// A credential *write* failed outright (Python's `CredentialWriteError`).
    #[error("failed to write credentials: {0}")]
    Write(String),

    #[error("could not snapshot exact active credential state: {0}")]
    Snapshot(String),

    #[error("could not restore exact active credential state: {0}")]
    Restore(String),

    #[error("active credential state does not match the recovery snapshot")]
    VerificationFailed,

    /// A destination that must end up empty could not be verified empty
    /// (Python's `delete_account_credentials_strict`, which fails closed
    /// rather than risk resurfacing another account's material).
    #[error("could not clear stored credentials for slot {account_num} ({email}): {reason}")]
    ClearFailed {
        account_num: String,
        email: String,
        reason: String,
    },
}

/// A login a switch set aside because it could not tell whose it was.
pub(crate) struct DisplacedLogin {
    pub(crate) entry_id: String,
    pub(crate) login: String,
    pub(crate) since: chrono::DateTime<chrono::Utc>,
}

// ---------------------------------------------------------------------------
// Platform.
// ---------------------------------------------------------------------------

/// Use the canonical `Platform` enum from `crate::paths`. See that module's
/// docstring for platform-detection logic and the XDG layout rationale.
pub use crate::paths::Platform;

/// The live configuration a [`CredentialStore`] reads from its owner, e.g. a
/// future `switcher` port. Mirrors the `_StoreHost` `Protocol` in
/// credentials.py: intentionally data-only (no orchestration methods), and
/// read at call time so a caller can change `platform`/`credentials_dir`
/// between calls (the Python docstring calls this out explicitly — tests
/// override `switcher.platform` post-construction and the store must observe
/// it).
///
/// Logging is *not* part of this trait (unlike the Python `_logger` field):
/// this port uses the crate-wide `log` facade directly, since Rust's `log`
/// crate is already a global sink rather than an object needing to be threaded
/// through.
pub trait StoreHost {
    fn platform(&self) -> Platform;
    fn credentials_dir(&self) -> PathBuf;

    /// Keychain service name for this host's per-account backups.
    ///
    /// Keychain items are keyed by service + account only — `credentials_dir`
    /// is ignored on that backend — so two hosts sharing a service name share
    /// one namespace no matter how separate their directories are. Required,
    /// not defaulted, so a new host cannot silently land in someone else's
    /// namespace.
    fn keychain_service(&self) -> &str;

    /// The Claude folder an account's login lives in instead, when it is
    /// linked to a folder (see [`crate::links`]).
    fn login_home(&self, _account_num: &str, _email: &str) -> Option<PathBuf> {
        None
    }
}

/// Which backend the most recent active-credential write landed on. Mirrors
/// the `"keychain" | "file"` strings Python stashes in
/// `_last_active_credentials_backend` for the post-switch follow-up message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Keychain,
    File,
}

impl Backend {
    pub fn as_str(self) -> &'static str {
        match self {
            Backend::Keychain => "keychain",
            Backend::File => "file",
        }
    }
}

/// Outcome of reading Claude Code's active credential.
///
/// `value` is the credential string (OAuth JSON or a raw managed key),
/// `Some(String::new())` when none exists in any backend, or `None` on a
/// plaintext-file read error — this three-way split mirrors Python's
/// `value: str | None` where `""` and `None` are meaningfully different.
/// `keychain_unavailable` is true only when the macOS OAuth Keychain read
/// failed (locked / denied / timeout) and nothing else covered it, letting
/// callers distinguish a transiently unreadable Keychain from a genuinely
/// empty slot.
#[derive(Clone, PartialEq, Eq)]
pub struct ActiveCredentials {
    pub value: Option<String>,
    pub keychain_unavailable: bool,
}

/// Never prints the login.
impl std::fmt::Debug for ActiveCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self.value.as_deref() {
            None => "unreadable",
            Some("") => "empty",
            Some(_) => "present",
        };
        f.debug_struct("ActiveCredentials")
            .field("value", &state)
            .field("keychain_unavailable", &self.keychain_unavailable)
            .finish()
    }
}

/// One kept replacement login (see [`CredentialStore::stash_successor`]). Says
/// which used-up login it replaces; the login itself stays in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashedSuccessor {
    pub entry_id: String,
    pub replaces: String,
}

impl StashedSuccessor {
    /// Whether this login replaces `spent`.
    pub fn is_for(&self, spent: &str) -> bool {
        !spent.is_empty() && self.replaces == fingerprint_hash(spent)
    }
}

pub(super) fn fingerprint_hash(credentials: &str) -> String {
    let fingerprint = crate::oauth::credential_fingerprint(credentials).unwrap_or_default();
    fingerprint
        .rsplit(':')
        .next()
        .unwrap_or_default()
        .to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "presence", content = "value")]
pub(crate) enum EntryState<T> {
    Absent,
    Present(T),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActiveCredentialState {
    pub credentials_file: EntryState<Vec<u8>>,
    pub oauth_keychain: EntryState<String>,
    pub managed_keychain: EntryState<String>,
}

impl ActiveCredentialState {
    /// The login in these bytes, looked for in the order Claude Code does; an
    /// API key in its settings is not part of them. The error is what stands in
    /// the place of a login and is none, such as half a file.
    pub fn login(&self) -> Result<Option<String>, String> {
        let entry = |entry: &EntryState<String>| match entry {
            EntryState::Present(text) if !text.trim().is_empty() => Some(checked(text)),
            _ => None,
        };
        let keychain = entry(&self.oauth_keychain);
        if let Some(Ok(login)) = keychain {
            return Ok(login);
        }
        if let EntryState::Present(bytes) = &self.credentials_file {
            match std::str::from_utf8(bytes) {
                Ok(text) if text.trim().is_empty() => {}
                Ok(text) => return checked(text),
                Err(_) => return Err(String::from_utf8_lossy(bytes).into_owned()),
            }
        }
        keychain
            .or_else(|| entry(&self.managed_keychain))
            .unwrap_or(Ok(None))
    }
}

fn checked(text: &str) -> Result<Option<String>, String> {
    if looks_like_active_credential(text) {
        Ok(Some(text.to_string()))
    } else {
        Err(text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_yields_the_login_claude_code_would_use() {
        const OAUTH: &str = r#"{"claudeAiOauth":{}}"#;
        const KEY: &str = "sk-ant-api03-key";
        let login = |keychain: &str, file: &[u8], managed: &str| {
            let entry = |text: &str| EntryState::Present(text.to_string());
            ActiveCredentialState {
                credentials_file: EntryState::Present(file.to_vec()),
                oauth_keychain: entry(keychain),
                managed_keychain: entry(managed),
            }
            .login()
        };
        let found = |login: &str| Ok(Some(login.to_string()));

        assert_eq!(login(OAUTH, b"{\"file\":1}", KEY), found(OAUTH));
        assert_eq!(login("", OAUTH.as_bytes(), KEY), found(OAUTH));
        assert_eq!(login("{half", OAUTH.as_bytes(), KEY), found(OAUTH));
        assert_eq!(login("", b" \n", KEY), found(KEY));
        assert_eq!(login("", b"", ""), Ok(None));
        assert_eq!(login("", b"{half", KEY), Err("{half".to_string()));
        assert_eq!(login("", b"\xff", KEY), Err("\u{fffd}".to_string()));
        assert_eq!(login("{half", b"", KEY), Err("{half".to_string()));
    }
}
