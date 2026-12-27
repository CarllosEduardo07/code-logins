//! Fixtures shared by the command tests.

use super::state::AppState;

/// An `AppState` rooted in a temp dir.
///
/// `AppState::new` opens the history database and reads settings, so it
/// must never be pointed at a real data directory from a test — see
/// `test_support::guard_real_store` for what that cost us once already.
pub(super) fn temp_state() -> (tempfile::TempDir, AppState) {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = AppState::new(dir.path().to_path_buf());
    (dir, state)
}
