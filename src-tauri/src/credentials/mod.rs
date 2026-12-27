//! Credential storage layer for Code Logins.
//!
//! Ported from claude-swap (MIT) — <https://github.com/realiti4/claude-swap>,
//! `claude_swap/credentials.py`. Owns *where* Claude Code's credentials live
//! and *how* they are read/written: the macOS Keychain-vs-file routing,
//! per-process capability detection and sticky fallback, and the
//! `.enc`-wins backup reconciliation between the Keychain and the file
//! backup vault.
//!
//! [`CredentialStore`] is a leaf collaborator, mirroring the Python class of
//! the same name: it never assumes ownership of account/slot orchestration
//! (that belongs to a future `switcher` port) and reads its live
//! configuration (`platform`, `credentials_dir`) from a small [`StoreHost`]
//! view, exactly as the Python version reads `self._host.platform` /
//! `self._host.credentials_dir` at call time rather than snapshotting them at
//! construction.
//!
//! # Hard rule inherited from upstream
//!
//! **Never hold a credential or config lock (see [`crate::locking`]) across a
//! network call.** Every method here is pure local file/Keychain I/O — no
//! network access — so it is always safe to call while holding a
//! `crate::locking::FileLock`. A future caller that layers OAuth refresh on
//! top of this module must acquire the lock, do the local read/write, release
//! it, and only *then* make any HTTP call.
//!
//! # What is faithfully ported vs. adapted
//!
//! The path layout, retry/backoff constants, and every branch of the
//! Keychain-vs-file decision tree are ported 1:1 from the Python source.
//! What differs is necessarily the shape of the API: Python's exceptions
//! become [`CredentialError`] variants, and the `_StoreHost` `Protocol`
//! becomes the [`StoreHost`] trait. macOS Keychain access shells out to
//! `/usr/bin/security`, matching the Python version exactly (see
//! [`mod@macos_keychain`]).
//!
//! One on-disk format is a deliberate, intentional departure from upstream:
//! the `.enc` vault files (per-account backups, `.enc.prev` generations, and
//! unclaimed-credential stash entries) are no longer raw base64 — base64 is
//! obfuscation, not encryption. They are now a small versioned JSON envelope
//! applying real platform-native protection (Windows DPAPI; honest
//! `"plain"` 0600 files elsewhere a native primitive isn't available); see
//! the envelope doc comment near [`CredentialEnvelope`] and
//! [`protection_scheme`]. This only ever existed as raw base64 because the
//! vault used to need to be byte-compatible with the upstream Python tool's
//! own format; that constraint is gone now that this vault is this app's
//! own, so [`unwrap_credential`] still reads the old raw-base64 shape
//! transparently, but every write upgrades to the envelope.

mod blob;
mod envelope;
mod file_io;
mod home_login;
mod keychain;
mod store;
#[cfg(test)]
mod test_fixtures;
mod types;

pub use blob::{
    approved_form, is_console_key, looks_like_api_key, merge_shared_credential_fields,
    shared_credential_fields,
};
#[cfg(test)]
pub(crate) use envelope::with_failing_protection;
pub(crate) use envelope::{check_protection, protect_bytes, unprotect_bytes, unwrap_credential};
pub use envelope::{protection_scheme, ProtectionScheme};
pub(crate) use home_login::{delete_home_login, read_home_login, write_home_login};
#[cfg(all(target_os = "macos", not(test)))]
pub(crate) use keychain::{read_claude_keychain_item, recovery_keychain_set};
#[cfg(target_os = "macos")]
pub(crate) use keychain::{recovery_keychain_delete, recovery_keychain_get};
pub use store::CredentialStore;
pub(crate) use types::{ActiveCredentialState, DisplacedLogin, EntryState};
pub use types::{
    ActiveCredentials, Backend, CredentialError, Platform, StashedSuccessor, StoreHost,
    ACCOUNT_CREDENTIAL_KEYS, CLAUDE_CODE_KEYCHAIN_SERVICE, CLAUDE_CODE_MANAGED_KEYCHAIN_SERVICE,
    GUI_SECURITY_SERVICE, SHARED_CREDENTIAL_KEYS,
};
