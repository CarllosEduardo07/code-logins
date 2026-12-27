//! Small file and encoding helpers.

use std::io;
use std::path::Path;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;

// ---------------------------------------------------------------------------
// Atomic file I/O helpers.
// ---------------------------------------------------------------------------

/// Atomically write `contents` to `target`: write to a sibling temp file in
/// the same directory (so the final rename is same-filesystem and therefore
/// atomic), then rename over the destination. 0600 on non-Windows, mirroring
/// every `sys.platform != "win32": os.chmod(path, 0o600)` guard in the Python
/// source — skipped on Windows because ACL-based permissions don't map onto
/// POSIX mode bits there.
///
/// `tempfile::NamedTempFile` is intentionally not used here: `tempfile` is a
/// dev-dependency only (used by this crate's tests), not a runtime one, so
/// production code hand-rolls the same "unique name in the target directory,
/// create_new, write, rename, cleanup on failure" shape Python's
/// `tempfile.mkstemp(dir=..., suffix=".tmp")` provides.
pub(super) fn atomic_write(target: &Path, contents: &[u8]) -> io::Result<()> {
    crate::durable_fs::stage_sibling(target, contents, Some(0o600))?
        .commit()
        .map_err(Into::into)
}

/// Best-effort process-local randomness for the unclaimed-credential entry
/// id's uniqueness nonce (Python: `secrets.token_hex(3)`).
///
/// No RNG crate (`rand`, `getrandom`) is in `Cargo.toml`, so this is seeded
/// from `std::collections::hash_map::RandomState`, whose per-process seed is
/// itself sourced from OS randomness (it exists precisely to make
/// `HashMap`'s hasher unpredictable). That makes it real-entropy-backed, but
/// it is *not* a documented CSPRNG API — the id is a forensic filename
/// suffix, not a security boundary, so this is judged adequate; flagged here
/// for anyone hardening this further.
pub(super) fn random_hex_suffix(len_bytes: usize) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let mut bytes = Vec::with_capacity(len_bytes + 8);
    while bytes.len() < len_bytes {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(bytes.len() as u64);
        bytes.extend_from_slice(&hasher.finish().to_le_bytes());
    }
    bytes.truncate(len_bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `base64::decode` with the same strictness as Python's
/// `base64.b64decode(encoded, validate=True)`: reject non-alphabet input
/// instead of silently discarding it, so a corrupt `.enc` can never decode to
/// something that looks like an (empty) valid backup.
pub(super) fn base64_decode_strict(encoded: &str) -> Result<Vec<u8>, base64::DecodeError> {
    BASE64_STANDARD.decode(encoded)
}
