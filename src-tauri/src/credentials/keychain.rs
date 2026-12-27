//! The macOS Keychain, reached through `/usr/bin/security`.

use super::types::{CredentialError, EntryState};

// ---------------------------------------------------------------------------
// macOS Keychain access.
// ---------------------------------------------------------------------------

/// Generic-password Keychain access, scoped to this module.
///
/// Import-safe on every platform, mirroring the Python `macos_keychain`
/// module's own doc comment: its functions are only meaningful on macOS, and
/// every call site here is already gated by [`Platform::Macos`] /
/// `use_keychain()`, but the module compiles (and simply errors if somehow
/// called) on every target so the rest of `credentials.rs` never needs
/// `#[cfg(target_os = "macos")]` sprinkled through its control flow.
///
/// Like the Python version, shells out to `/usr/bin/security` for every op
/// instead of calling Security.framework in-process: this app is unsigned
/// on macOS, so a stable Apple-signed "creator" is what stops every rebuild
/// from re-triggering the access prompt. Not yet run against a live Keychain
/// in this environment (no macOS machine here).
pub(super) mod macos_keychain {
    #[derive(Debug)]
    pub struct KeychainError(pub String);

    impl std::fmt::Display for KeychainError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.0)
        }
    }

    impl std::error::Error for KeychainError {}

    /// Account name for the active-credential Keychain item, mirroring
    /// Claude Code's `getUsername()`
    /// (`utils/secureStorage/macOsKeychainHelpers.ts`). `$USER` first, then
    /// the OS username, then a stable final fallback. Matching this exactly
    /// matters on headless/launchd/cron hosts where `$USER` is unset: a
    /// divergent default would key a *different* Keychain item than Claude
    /// Code, so the two could not see each other's active credential.
    pub fn keychain_account_name() -> String {
        if let Ok(user) = std::env::var("USER") {
            if !user.is_empty() {
                return user;
            }
        }
        #[cfg(unix)]
        {
            // SAFETY: geteuid() has no preconditions; getpwuid() with a
            // valid uid returns either a valid pointer into libc's static
            // buffer or NULL, both of which we check before dereferencing.
            unsafe {
                let pw = libc::getpwuid(libc::geteuid());
                if !pw.is_null() {
                    let name = std::ffi::CStr::from_ptr((*pw).pw_name);
                    if let Ok(s) = name.to_str() {
                        if !s.is_empty() {
                            return s.to_string();
                        }
                    }
                }
            }
        }
        "claude-code-user".to_string()
    }

    /// `-g`, not `-w`: `-w` collapses to an unmarked hex dump for any
    /// non-printable byte; `-g` always labels which form it used.
    ///
    /// macOS 26 has been independently reported to truncate long
    /// output; odd-length hex fails loudly below either way. The errors never
    /// quote the output: it holds the login.
    #[cfg(any(target_os = "macos", test))]
    fn parse_password_line(stderr: &[u8]) -> Result<String, KeychainError> {
        const PREFIX: &str = "password: ";
        let text = String::from_utf8_lossy(stderr);
        let line = text
            .lines()
            .find(|l| l.starts_with(PREFIX))
            .ok_or_else(|| KeychainError("no password line in security -g output".into()))?;
        let rest = &line[PREFIX.len()..];
        if let Some(quoted) = rest.strip_prefix('"') {
            // Never escaped by `security`, so the closing quote is
            // always the line's last byte.
            quoted
                .strip_suffix('"')
                .map(str::to_string)
                .ok_or_else(|| KeychainError("security cut the password line short".into()))
        } else if let Some(hex) = rest.strip_prefix("0x") {
            let hex: String = hex.chars().take_while(char::is_ascii_hexdigit).collect();
            if hex.len() % 2 != 0 {
                return Err(KeychainError("odd-length hex password".into()));
            }
            let bytes: Result<Vec<u8>, _> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
                .collect();
            let bytes = bytes
                .map_err(|e| KeychainError(format!("malformed hex password from security: {e}")))?;
            String::from_utf8(bytes)
                .map_err(|e| KeychainError(format!("keychain item was not valid UTF-8: {e}")))
        } else if rest.is_empty() {
            Ok(String::new()) // `security` prints no quotes at all for an empty password
        } else {
            Err(KeychainError("unrecognized password line format".into()))
        }
    }

    #[cfg(all(target_os = "macos", not(test)))]
    mod imp {
        use super::{parse_password_line, KeychainError};
        use std::process::{Command, Output};

        /// Absolute path — never resolved via `$PATH`, so nothing earlier
        /// on it can intercept credential access.
        const SECURITY_BIN: &str = "/usr/bin/security";

        /// `security`'s exit code for `errSecItemNotFound`; corroborated by
        /// stderr in [`is_not_found`], never trusted alone.
        const EXIT_ITEM_NOT_FOUND: i32 = 44;

        fn stderr_says_not_found(output: &Output) -> bool {
            String::from_utf8_lossy(&output.stderr)
                .to_lowercase()
                .contains("could not be found in the keychain")
        }

        fn is_not_found(output: &Output) -> bool {
            output.status.code() == Some(EXIT_ITEM_NOT_FOUND) && stderr_says_not_found(output)
        }

        /// `security` never echoes `-w`'s value back on failure, so this
        /// leaks no more than the exit code and its own stderr text.
        fn describe_failure(output: &Output) -> String {
            let code = output
                .status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "terminated by signal".to_string());
            format!(
                "exit {code}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )
        }

        fn run(args: &[&str]) -> Result<Output, KeychainError> {
            Command::new(SECURITY_BIN)
                .args(args)
                .output()
                .map_err(|e| KeychainError(format!("failed to run {SECURITY_BIN}: {e}")))
        }

        pub fn get_password(service: &str, account: &str) -> Result<Option<String>, KeychainError> {
            let output = run(&["find-generic-password", "-s", service, "-a", account, "-g"])?;
            if output.status.success() {
                parse_password_line(&output.stderr).map(Some)
            } else if is_not_found(&output) {
                Ok(None)
            } else {
                Err(KeychainError(format!(
                    "keychain find-generic-password failed for {service}/{account}: {}",
                    describe_failure(&output)
                )))
            }
        }

        pub fn set_password(
            service: &str,
            account: &str,
            password: &str,
        ) -> Result<(), KeychainError> {
            // No `-T` here: on an item that already exists, `-T` is an ACL
            // *write*, and macOS re-prompts for the login password on every
            // such call even when the trusted-app list wouldn't change —
            // confirmed live, and independently by other projects hitting
            // this exact dialog. Default creator trust already covers a
            // freshly created item: this binary made it, so this binary
            // can read it back without ever needing `-T` at all.
            let output = run(&[
                "add-generic-password",
                "-U",
                "-s",
                service,
                "-a",
                account,
                "-w",
                password,
            ])?;
            if output.status.success() {
                Ok(())
            } else {
                Err(KeychainError(format!(
                    "keychain add-generic-password failed for {service}/{account}: {}",
                    describe_failure(&output)
                )))
            }
        }

        pub fn delete_password(service: &str, account: &str) -> Result<(), KeychainError> {
            let output = run(&["delete-generic-password", "-s", service, "-a", account])?;
            if output.status.success() || is_not_found(&output) {
                Ok(()) // already absent counts as success
            } else {
                Err(KeychainError(format!(
                    "keychain delete-generic-password failed for {service}/{account}: {}",
                    describe_failure(&output)
                )))
            }
        }
    }

    /// The Keychain equivalent of `test_support::guard_real_store`.
    ///
    /// Keychain items are machine-global and keyed by service name, so no
    /// `TempDir` can sandbox them. The test implementation is compiled instead
    /// of the production implementation, making it impossible for a macOS test
    /// binary to reach the real Keychain APIs.
    #[cfg(all(target_os = "macos", test))]
    mod imp {
        use super::KeychainError;

        fn unavailable(op: &str) -> KeychainError {
            KeychainError(format!(
                "macOS Keychain unavailable in tests ({op}); the test implementation \
                 never accesses machine-global Keychain items"
            ))
        }

        pub fn get_password(
            _service: &str,
            _account: &str,
        ) -> Result<Option<String>, KeychainError> {
            Err(unavailable("get_password"))
        }

        pub fn set_password(
            _service: &str,
            _account: &str,
            _password: &str,
        ) -> Result<(), KeychainError> {
            Err(unavailable("set_password"))
        }

        pub fn delete_password(_service: &str, _account: &str) -> Result<(), KeychainError> {
            Err(unavailable("delete_password"))
        }
    }

    #[cfg(not(target_os = "macos"))]
    mod imp {
        use super::KeychainError;

        fn unsupported() -> KeychainError {
            KeychainError("the Keychain is only available on macOS".to_string())
        }

        pub fn get_password(
            _service: &str,
            _account: &str,
        ) -> Result<Option<String>, KeychainError> {
            Err(unsupported())
        }
        pub fn set_password(
            _service: &str,
            _account: &str,
            _password: &str,
        ) -> Result<(), KeychainError> {
            Err(unsupported())
        }
        pub fn delete_password(_service: &str, _account: &str) -> Result<(), KeychainError> {
            Err(unsupported())
        }
    }

    pub use imp::{delete_password, get_password, set_password};

    #[cfg(test)]
    mod tests {
        use super::parse_password_line;

        fn parse(text: &str) -> Result<String, String> {
            parse_password_line(text.as_bytes()).map_err(|error| error.to_string())
        }

        #[test]
        fn every_password_form_is_read() {
            let output = "keychain: \"login\"\npassword: \"a\"b\"\n";
            assert_eq!(parse(output).unwrap(), "a\"b");
            assert_eq!(parse("password: 0x6162C3A9  \"ab\"").unwrap(), "ab\u{e9}");
            assert_eq!(parse("password: ").unwrap(), "");
        }

        #[test]
        fn an_unreadable_password_never_shows_in_the_error() {
            for line in [
                "password: 0x736b2d616e7", // odd length
                "password: 0xff736b2d",    // not UTF-8
                "password: sk-ant-oat01-secret",
                "password: \"sk-ant-oat01-secret", // cut short
                "password: \"",
            ] {
                let error = parse(line).unwrap_err();
                for part in ["sk-ant", "secret", "736b2d"] {
                    assert!(!error.contains(part), "{line}: {error}");
                }
            }
        }
    }
}

pub(super) fn restore_keychain_entry(
    service: &str,
    account: &str,
    state: &EntryState<String>,
) -> Result<(), CredentialError> {
    match state {
        EntryState::Absent => macos_keychain::delete_password(service, account),
        EntryState::Present(value) => macos_keychain::set_password(service, account, value),
    }
    .map_err(|error| CredentialError::Restore(error.to_string()))
}

/// Read one of Claude Code's own Keychain items by service name, for the
/// one-time import of logins a 0.4 test build left in profile folders. Never
/// under test: the Keychain is machine-global.
#[cfg(all(target_os = "macos", not(test)))]
pub(crate) fn read_claude_keychain_item(service: &str) -> Result<Option<String>, String> {
    let account = macos_keychain::keychain_account_name();
    macos_keychain::get_password(service, &account).map_err(|error| error.to_string())
}

#[cfg(target_os = "macos")]
pub(crate) fn recovery_keychain_get(account: &str) -> Result<Option<String>, String> {
    macos_keychain::get_password("code-logins-switch-recovery", account)
        .map_err(|error| error.to_string())
}

#[cfg(all(target_os = "macos", not(test)))]
pub(crate) fn recovery_keychain_set(account: &str, value: &str) -> Result<(), String> {
    macos_keychain::set_password("code-logins-switch-recovery", account, value)
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "macos")]
pub(crate) fn recovery_keychain_delete(account: &str) -> Result<(), String> {
    macos_keychain::delete_password("code-logins-switch-recovery", account)
        .map_err(|error| error.to_string())
}
