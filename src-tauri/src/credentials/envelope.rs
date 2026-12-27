//! Protecting credentials at rest: the versioned envelope and the platform
//! primitive behind it.

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;

use super::file_io::base64_decode_strict;

// ---------------------------------------------------------------------------
// Credential vault envelope — real platform-native protection.
// ---------------------------------------------------------------------------
//
// Every per-account backup, `.prev` generation, and unclaimed-credential
// stash entry this store writes to a *file* (as opposed to the macOS
// Keychain, which is already OS-managed protection with no on-disk format of
// its own) is wrapped in a small versioned JSON envelope before it touches
// disk:
//
// ```json
// {"v":1,"scheme":"dpapi"|"plain","data":"<base64>"}
// ```
//
// `scheme` records what protection was *actually* applied to `data` for
// this particular blob, honestly — `"plain"` means exactly what it says:
// `data` is nothing more than base64 of the raw credential bytes, present
// only because JSON strings can't hold arbitrary bytes. `v` is the envelope
// format version, so a future format change can migrate forward instead of
// orphaning old vault files. Both fields, plus the fact that the bytes parse
// as this JSON shape at all, make the envelope self-describing: a reader
// never needs out-of-band knowledge of which build wrote a given file.
//
// Vault files written before this envelope existed are raw base64 with no
// wrapper at all (the exact shape `atomic_b64_write`/`base64_decode_strict`
// used to round-trip). [`unwrap_credential`] accepts both transparently —
// envelope first, legacy raw-base64 as the fallback — and every write path
// upgrades a slot to the envelope the next time it writes, never on a bare
// read. `scheme: "keychain"` is a valid envelope value (see
// [`ProtectionScheme`]) but the file backend never produces it: Keychain
// items are already real OS-level protection and store the raw credential
// string directly, with no envelope needed on that path.

/// The current on-disk envelope format version. Bump this if the envelope
/// shape ever changes, and teach [`unwrap_credential`] to still read the
/// old one.
const CREDENTIAL_ENVELOPE_VERSION: u32 = 1;

#[derive(serde::Serialize, serde::Deserialize)]
struct CredentialEnvelope {
    v: u32,
    scheme: String,
    data: String,
}

/// Which real protection this platform/build actually provides for
/// file-backed credential storage right now — exposed so callers (the UI)
/// can report the truth instead of implying "encrypted" where it isn't.
///
/// This reflects the *platform's* native capability, not a specific store's
/// live Keychain-usability state: on macOS the Keychain is the real
/// protection primitive Claude Swap uses for backups whenever it's usable,
/// but a backup that has to fall back to a file (Keychain locked/unusable)
/// still lands in a [`ProtectionScheme::Plain`] envelope — there is no
/// macOS file-encryption primitive available among this crate's
/// dependencies, and claiming otherwise would be dishonest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectionScheme {
    /// Windows DPAPI (`CryptProtectData`/`CryptUnprotectData`, per-user):
    /// the ciphertext is useless if copied to another machine or another
    /// user account on the same machine.
    Dpapi,
    /// macOS Keychain (Security.framework), per-user, OS-managed.
    Keychain,
    /// No OS-native protection is available or was applied: base64-in-envelope
    /// with 0600 file permissions and nothing more. This is the honest state
    /// on Linux/WSL (no Secret Service crate in this project's dependencies)
    /// and is also what a macOS write downgrades to if the Keychain fails.
    /// Windows never writes it; an entry an earlier version wrote still reads.
    Plain,
}

impl ProtectionScheme {
    pub fn as_str(self) -> &'static str {
        match self {
            ProtectionScheme::Dpapi => "dpapi",
            ProtectionScheme::Keychain => "keychain",
            ProtectionScheme::Plain => "plain",
        }
    }
}

/// The real protection [`CredentialStore`]'s file backend provides on this
/// platform/build. See [`ProtectionScheme`] for what each value means and
/// why macOS reports `Keychain` here even though a Keychain-unusable
/// fallback write still lands in a `Plain` file envelope.
pub fn protection_scheme() -> ProtectionScheme {
    #[cfg(windows)]
    {
        ProtectionScheme::Dpapi
    }
    #[cfg(target_os = "macos")]
    {
        ProtectionScheme::Keychain
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        ProtectionScheme::Plain
    }
}

/// Windows DPAPI (`CryptProtectData`/`CryptUnprotectData`) bindings, scoped
/// to this module. Import-safe on every platform for the same reason
/// `macos_keychain` is: every real call site is already gated by
/// `cfg(windows)` in [`wrap_platform_bytes`]/[`unwrap_dpapi`], but keeping
/// the module unconditional avoids sprinkling `cfg(windows)` through the
/// envelope logic itself.
///
/// Off Windows the stub `imp` is unreachable by construction, so dead-code
/// lints are allowed there only — Windows still fails on genuinely unused items.
#[cfg_attr(not(windows), allow(dead_code, unused_imports))]
mod dpapi {
    #[derive(Debug)]
    pub struct DpapiError(pub String);

    impl std::fmt::Display for DpapiError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.0)
        }
    }

    impl std::error::Error for DpapiError {}

    #[cfg(windows)]
    mod imp {
        use super::DpapiError;
        use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
        use windows_sys::Win32::Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

        // SAFETY (both functions below): `CryptProtectData`/`CryptUnprotectData`
        // are simple in/out blob transforms — no callback, no window handle
        // (CRYPTPROTECT_UI_FORBIDDEN forbids any UI), no shared state. The
        // input blob points at a Rust-owned buffer that outlives the call; the
        // output blob is zero-initialized and is only populated by the API on
        // success, at which point `pbData` is an OS allocation (via
        // `LocalAlloc` under the hood) that must be released with `LocalFree`
        // — done immediately after copying it into a Rust `Vec` so no raw
        // pointer escapes this function.
        fn call(data: &[u8], protect: bool) -> Result<Vec<u8>, DpapiError> {
            let input = CRYPT_INTEGER_BLOB {
                cbData: data.len() as u32,
                pbData: data.as_ptr() as *mut u8,
            };
            let mut output = CRYPT_INTEGER_BLOB {
                cbData: 0,
                pbData: std::ptr::null_mut(),
            };
            let ok = unsafe {
                if protect {
                    CryptProtectData(
                        &input,
                        std::ptr::null(),
                        std::ptr::null(),
                        std::ptr::null(),
                        std::ptr::null(),
                        CRYPTPROTECT_UI_FORBIDDEN,
                        &mut output,
                    )
                } else {
                    CryptUnprotectData(
                        &input,
                        std::ptr::null_mut(),
                        std::ptr::null(),
                        std::ptr::null(),
                        std::ptr::null(),
                        CRYPTPROTECT_UI_FORBIDDEN,
                        &mut output,
                    )
                }
            };
            if ok == 0 {
                let err = std::io::Error::last_os_error();
                return Err(DpapiError(format!(
                    "{} failed: {err}",
                    if protect {
                        "CryptProtectData"
                    } else {
                        "CryptUnprotectData"
                    }
                )));
            }
            // SAFETY: `ok != 0` guarantees the API populated `output` with a
            // valid `pbData`/`cbData` pair before returning.
            let bytes =
                unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }
                    .to_vec();
            // SAFETY: `output.pbData` is the OS allocation from the successful
            // call above, never freed elsewhere, and not used again after
            // this point.
            unsafe {
                LocalFree(output.pbData as HLOCAL);
            }
            Ok(bytes)
        }

        pub fn protect(plaintext: &[u8]) -> Result<Vec<u8>, DpapiError> {
            call(plaintext, true)
        }

        pub fn unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, DpapiError> {
            call(ciphertext, false)
        }
    }

    #[cfg(not(windows))]
    mod imp {
        use super::DpapiError;

        fn unsupported() -> DpapiError {
            DpapiError("DPAPI is only available on Windows".to_string())
        }

        pub fn protect(_plaintext: &[u8]) -> Result<Vec<u8>, DpapiError> {
            Err(unsupported())
        }
        pub fn unprotect(_ciphertext: &[u8]) -> Result<Vec<u8>, DpapiError> {
            Err(unsupported())
        }
    }

    pub use imp::{protect, unprotect};
}

/// Windows could not encrypt a secret, so it was not written.
#[derive(Debug, thiserror::Error)]
#[error("it could not be encrypted, so it was not saved: {0}")]
pub(crate) struct ProtectError(#[source] dpapi::DpapiError);

/// Apply this platform's real file-backend protection to `plaintext`.
///
/// On Windows a DPAPI failure (rare — no user profile, corrupt master key, …)
/// is an error, never a silent write in the clear. The caller still holds the
/// secret and whatever was stored before is untouched, so nothing is lost by
/// refusing; [`check_protection`] keeps a renewal from starting in that state.
fn wrap_platform_bytes(plaintext: &[u8]) -> Result<(ProtectionScheme, Vec<u8>), ProtectError> {
    #[cfg(test)]
    if FAIL_PROTECTION.with(std::cell::Cell::get) {
        return Err(ProtectError(dpapi::DpapiError("made to fail".into())));
    }
    #[cfg(windows)]
    {
        let ciphertext = dpapi::protect(plaintext).map_err(ProtectError)?;
        Ok((ProtectionScheme::Dpapi, ciphertext))
    }
    #[cfg(not(windows))]
    {
        Ok((ProtectionScheme::Plain, plaintext.to_vec()))
    }
}

#[cfg(test)]
thread_local! {
    static FAIL_PROTECTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `work` with every encryption on this thread failing.
#[cfg(test)]
pub(crate) fn with_failing_protection<T>(work: impl FnOnce() -> T) -> T {
    FAIL_PROTECTION.with(|fail| fail.set(true));
    let result = work();
    FAIL_PROTECTION.with(|fail| fail.set(false));
    result
}

/// Whether a login can be encrypted right now. Asked before a login is
/// renewed: the old one is used up then, and its replacement must be saved.
pub(crate) fn check_protection() -> Result<(), ProtectError> {
    wrap_platform_bytes(b"check").map(|_| ())
}

/// Encode `plaintext` into the versioned on-disk envelope described above.
pub(crate) fn protect_bytes(plaintext: &[u8]) -> Result<Vec<u8>, ProtectError> {
    let (scheme, protected) = wrap_platform_bytes(plaintext)?;
    let envelope = CredentialEnvelope {
        v: CREDENTIAL_ENVELOPE_VERSION,
        scheme: scheme.as_str().to_string(),
        data: BASE64_STANDARD.encode(protected),
    };
    // A struct of plain String fields cannot fail to serialize.
    Ok(serde_json::to_vec(&envelope).expect("credential envelope serialization cannot fail"))
}

pub(super) fn wrap_credential(plaintext: &str) -> Result<Vec<u8>, ProtectError> {
    protect_bytes(plaintext.as_bytes())
}

pub(crate) fn unprotect_bytes(raw: &[u8]) -> Result<Vec<u8>, String> {
    let envelope = serde_json::from_slice::<CredentialEnvelope>(raw)
        .map_err(|error| format!("protected artifact is not a valid envelope: {error}"))?;
    if envelope.v != CREDENTIAL_ENVELOPE_VERSION {
        return Err(format!(
            "unsupported protected artifact version {}",
            envelope.v
        ));
    }
    let protected = BASE64_STANDARD
        .decode(&envelope.data)
        .map_err(|error| format!("protected artifact data is not valid base64: {error}"))?;
    match envelope.scheme.as_str() {
        "dpapi" => unwrap_dpapi(&protected),
        "plain" | "keychain" => Ok(protected),
        other => Err(format!("unrecognized protected artifact scheme {other:?}")),
    }
}

/// Decode a stored credential blob, accepting both the current versioned
/// envelope and a legacy raw-base64 blob with no envelope at all (every
/// vault file written before this format existed).
///
/// Detection is envelope-first and structural, not a file-extension or
/// version guess: bytes that parse as `{"v":.., "scheme":.., "data":..}`
/// are treated as the new format (legacy base64 never happens to parse as a
/// JSON object, so there's no ambiguity); anything else falls through to a
/// legacy raw-base64 decode.
///
/// **Never destroys anything.** This function only decodes a byte string
/// already in memory — every caller is responsible for leaving the
/// underlying file/Keychain entry exactly as it was on `Err`; a failed
/// unwrap must never be treated as license to delete or overwrite the
/// stored bytes. Recovery (re-login) is possible only if the bytes survive.
pub(crate) fn unwrap_credential(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();

    if let Ok(envelope) = serde_json::from_str::<CredentialEnvelope>(trimmed) {
        let raw = serde_json::to_vec(&envelope)
            .map_err(|error| format!("could not normalize credential envelope: {error}"))?;
        let plaintext = unprotect_bytes(&raw)?;
        return String::from_utf8(plaintext)
            .map_err(|e| format!("decrypted credential was not valid UTF-8: {e}"));
    }

    // Legacy path: no envelope, just base64 of the raw credential bytes —
    // the only format every vault file used before this change.
    let bytes = base64_decode_strict(trimmed)
        .map_err(|e| format!("not a valid credential envelope or legacy base64 payload: {e}"))?;
    String::from_utf8(bytes)
        .map_err(|e| format!("legacy credential payload was not valid UTF-8: {e}"))
}

#[cfg(windows)]
fn unwrap_dpapi(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    dpapi::unprotect(ciphertext).map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn unwrap_dpapi(_ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    Err(
        "this credential was DPAPI-protected on Windows and cannot be decoded on this platform"
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    use crate::credentials::test_fixtures::{expected_file_backend_scheme, file_backed_store};

    // -- credential envelope: format, legacy compat, and decrypt-failure safety --

    #[test]
    fn protection_scheme_reports_this_platforms_real_primitive() {
        let expected = if cfg!(windows) {
            ProtectionScheme::Dpapi
        } else if cfg!(target_os = "macos") {
            ProtectionScheme::Keychain
        } else {
            ProtectionScheme::Plain
        };
        assert_eq!(protection_scheme(), expected);
    }

    #[test]
    fn wrap_credential_round_trips_and_is_versioned() {
        let wrapped = wrap_credential("round-trip-secret").unwrap();
        let text = String::from_utf8(wrapped).unwrap();
        let envelope: Value = serde_json::from_str(&text).expect("wrap_credential emits JSON");
        assert_eq!(envelope["v"], 1);
        assert_eq!(envelope["scheme"], expected_file_backend_scheme());
        assert_eq!(unwrap_credential(&text).unwrap(), "round-trip-secret");
    }

    #[test]
    fn envelope_bytes_are_structurally_detectable_from_legacy_base64() {
        let wrapped = wrap_credential("distinguish-me").unwrap();
        let wrapped_text = String::from_utf8(wrapped).unwrap();
        // A legacy raw-base64 blob never happens to parse as a JSON object;
        // the new envelope always does. That structural difference is the
        // entire detection mechanism — no separate file marker is needed.
        assert!(serde_json::from_str::<Value>(&wrapped_text)
            .unwrap()
            .is_object());
        let legacy = BASE64_STANDARD.encode(b"distinguish-me");
        assert!(serde_json::from_str::<Value>(&legacy).is_err());
    }

    #[test]
    fn legacy_raw_base64_backup_still_reads_and_upgrades_to_envelope_on_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        let enc_path = dir.path().join(".creds-1-legacy@example.com.enc");
        std::fs::write(&enc_path, BASE64_STANDARD.encode(b"legacy-secret")).unwrap();

        // Reading a pre-envelope vault file works transparently.
        assert_eq!(
            store.read_account_credentials("1", "legacy@example.com"),
            "legacy-secret"
        );

        // The next write upgrades the slot to the envelope format.
        store
            .write_account_credentials("1", "legacy@example.com", "new-secret")
            .unwrap();
        let on_disk = std::fs::read_to_string(&enc_path).unwrap();
        let envelope: Value =
            serde_json::from_str(on_disk.trim()).expect("rewrite upgrades to envelope JSON");
        assert_eq!(envelope["v"], 1);
        assert_eq!(
            store.read_account_credentials("1", "legacy@example.com"),
            "new-secret"
        );
    }

    #[test]
    fn a_login_that_cannot_be_encrypted_is_refused_and_the_stored_one_stays() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        store
            .write_account_credentials("1", "x@example.com", "old-secret")
            .unwrap();
        let enc_path = dir.path().join(".creds-1-x@example.com.enc");
        let before = std::fs::read(&enc_path).unwrap();

        let (saved, kept) = with_failing_protection(|| {
            (
                store.write_account_credentials("1", "x@example.com", "new-secret"),
                store.stash_successor("1", "old-secret", "new-secret"),
            )
        });

        let error = saved.unwrap_err().to_string();
        assert!(error.contains("made to fail"), "{error}");
        assert!(kept.is_err());
        assert_eq!(std::fs::read(&enc_path).unwrap(), before);
        let in_the_clear = BASE64_STANDARD.encode("new-secret");
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
            assert!(!text.contains(&in_the_clear), "{text}");
        }
    }

    #[test]
    fn a_plain_entry_of_an_earlier_version_still_reads() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        let data = BASE64_STANDARD.encode("downgraded-secret");
        std::fs::write(
            dir.path().join(".creds-1-x@example.com.enc"),
            format!(r#"{{"v":1,"scheme":"plain","data":"{data}"}}"#),
        )
        .unwrap();
        assert_eq!(
            store.read_account_credentials("1", "x@example.com"),
            "downgraded-secret"
        );
    }

    #[test]
    fn unwrap_credential_rejects_unrecognized_scheme() {
        assert!(unwrap_credential(r#"{"v":1,"scheme":"quantum","data":"AA=="}"#).is_err());
    }

    #[test]
    fn unwrap_credential_accepts_keychain_scheme_as_opaque_bytes() {
        // The file backend never produces this, but a byte stream carrying
        // it (e.g. a future migration) must still round-trip rather than
        // being rejected outright.
        let envelope = format!(
            r#"{{"v":1,"scheme":"keychain","data":"{}"}}"#,
            BASE64_STANDARD.encode(b"already-plaintext-from-keychain")
        );
        assert_eq!(
            unwrap_credential(&envelope).unwrap(),
            "already-plaintext-from-keychain"
        );
    }

    #[test]
    fn truncated_envelope_is_an_error_and_leaves_the_stored_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        let enc_path = dir.path().join(".creds-1-x@example.com.enc");
        // Truncated mid-object: not valid JSON, and not valid base64 either
        // (contains `{`, `"`, `:`), so both decode paths must fail closed.
        let truncated = r#"{"v":1,"scheme":"plain","data":"dGVzdC1z"#;
        std::fs::write(&enc_path, truncated).unwrap();

        assert_eq!(store.read_account_credentials("1", "x@example.com"), "");
        // A failed unwrap must never destroy or rewrite the stored bytes.
        assert_eq!(std::fs::read_to_string(&enc_path).unwrap(), truncated);
    }

    #[test]
    fn envelope_with_invalid_data_field_is_an_error_and_leaves_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        let enc_path = dir.path().join(".creds-1-x@example.com.enc");
        let bad = r#"{"v":1,"scheme":"plain","data":"not valid base64 !!"}"#;
        std::fs::write(&enc_path, bad).unwrap();

        assert_eq!(store.read_account_credentials("1", "x@example.com"), "");
        assert_eq!(std::fs::read_to_string(&enc_path).unwrap(), bad);
    }

    #[cfg(unix)]
    #[test]
    fn envelope_file_has_0600_permissions_on_unix_fallback() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        store
            .write_account_credentials("1", "perms@example.com", "secret")
            .unwrap();
        let enc_path = dir.path().join(".creds-1-perms@example.com.enc");
        let mode = std::fs::metadata(&enc_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_round_trip_actually_calls_the_windows_crypto_api() {
        let plaintext = b"dpapi-round-trip-secret";
        let ciphertext = dpapi::protect(plaintext).expect("CryptProtectData should succeed");
        // Sanity that DPAPI actually transformed the bytes rather than
        // passing them through.
        assert_ne!(ciphertext, plaintext);
        let recovered = dpapi::unprotect(&ciphertext).expect("CryptUnprotectData should succeed");
        assert_eq!(recovered, plaintext);
    }

    #[cfg(windows)]
    #[test]
    fn corrupted_dpapi_ciphertext_errors_without_destroying_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        let enc_path = dir.path().join(".creds-1-x@example.com.enc");
        let bogus_ciphertext =
            BASE64_STANDARD.encode(b"not-real-dpapi-ciphertext-bytes-0123456789");
        let envelope = format!(r#"{{"v":1,"scheme":"dpapi","data":"{bogus_ciphertext}"}}"#);
        std::fs::write(&enc_path, &envelope).unwrap();

        assert_eq!(store.read_account_credentials("1", "x@example.com"), "");
        assert_eq!(std::fs::read_to_string(&enc_path).unwrap(), envelope);
    }
}
