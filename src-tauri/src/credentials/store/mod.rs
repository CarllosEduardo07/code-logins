//! [`CredentialStore`]: where each login lives and whether the Keychain is usable.
//! Its operations are split by what they act on.

mod active;
mod backup;
mod stash;

use std::time::Instant;

use crate::credentials::keychain::macos_keychain::KeychainError;
use crate::credentials::types::{Backend, StoreHost, KEYCHAIN_RECHECK_COOLDOWN};
use crate::paths::Platform;

// ---------------------------------------------------------------------------
// CredentialStore.
// ---------------------------------------------------------------------------

/// Owns the active and per-account backup credential stores.
///
/// One store per switcher/session: the Keychain-capability cache is
/// per-process, learned from real Keychain calls, and a fresh process
/// re-evaluates from scratch — mirroring the Python class docstring exactly.
pub struct CredentialStore<H: StoreHost> {
    host: H,
    /// macOS Keychain usability, learned per-process from real Keychain
    /// calls (see `kc_call` / `use_keychain`). `None` = not yet probed;
    /// `Some(true/false)` once an op has run.
    keychain_usable_cache: Option<bool>,
    /// When file mode was entered by a real failure, the instant after which
    /// to re-probe the Keychain. `None` = no pending re-probe (never failed,
    /// or forced to file mode deliberately — see `pin_file_mode`).
    keychain_disabled_until: Option<Instant>,
    last_active_credentials_backend: Option<Backend>,
}

impl<H: StoreHost> CredentialStore<H> {
    pub fn new(host: H) -> Self {
        Self {
            host,
            keychain_usable_cache: None,
            keychain_disabled_until: None,
            last_active_credentials_backend: None,
        }
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    /// Where the most recent active-credential write landed, for a
    /// post-switch follow-up message.
    pub fn last_active_credentials_backend(&self) -> Option<Backend> {
        self.last_active_credentials_backend
    }

    // -- Keychain capability cache ------------------------------------------

    /// Run a Keychain operation, learning Keychain usability from the
    /// outcome.
    ///
    /// A success (including "item not found", which the wrapped ops report
    /// as `Ok(None)`, not an error) marks the Keychain usable — but only
    /// flips the cache `None -> Some(true)`, never `Some(false) ->
    /// Some(true)`: once a call has failed this process we stay in file mode
    /// so one process invocation can't split-brain between backends. A
    /// [`KeychainError`] marks it unusable and is returned to the caller to
    /// fall back.
    fn kc_call<T>(
        &mut self,
        op: impl FnOnce() -> Result<T, KeychainError>,
    ) -> Result<T, KeychainError> {
        match op() {
            Ok(value) => {
                if self.keychain_usable_cache.is_none() {
                    self.keychain_usable_cache = Some(true);
                }
                Ok(value)
            }
            Err(e) => {
                self.keychain_usable_cache = Some(false);
                self.keychain_disabled_until = Some(Instant::now() + KEYCHAIN_RECHECK_COOLDOWN);
                Err(e)
            }
        }
    }

    /// Whether credential ops should target the macOS Keychain right now.
    ///
    /// `false` off macOS. On macOS, `true` until a Keychain op fails, which
    /// drops to file mode until the recheck cooldown elapses (self-healing a
    /// transient failure) — unless [`pin_file_mode`](Self::pin_file_mode) was
    /// called, which stays sticky with no cooldown.
    fn use_keychain(&mut self) -> bool {
        if self.host.platform() != Platform::Macos {
            return false;
        }
        if self.keychain_usable_cache == Some(false) {
            if let Some(deadline) = self.keychain_disabled_until {
                if Instant::now() >= deadline {
                    self.keychain_usable_cache = None; // cooldown elapsed -> re-probe
                    self.keychain_disabled_until = None;
                }
            }
        }
        self.keychain_usable_cache != Some(false)
    }

    /// Pin file mode for the rest of the process — no Keychain re-probe.
    ///
    /// A read timeout is safe to recover from (re-probe on cooldown), but an
    /// active-credential *write* that falls back to the file is not: its
    /// best-effort delete of the old Keychain item may have failed, leaving
    /// a stale entry. Re-probing later could read that residual and show the
    /// wrong account, so once a write falls back this process never
    /// re-probes onto a Keychain it could not verify-clear.
    fn pin_file_mode(&mut self) {
        self.keychain_usable_cache = Some(false);
        self.keychain_disabled_until = None;
    }
}
