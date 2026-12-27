//! Claude Code's "session belongs to another account" prompt.

use tauri::{Emitter, Manager};

use super::error::IpcResult;
use super::state::AppState;
use super::support::off_runtime;

/// The saved "skip the account prompt" setting and the settings revision it
/// was read at.
fn account_dialog_preference(state: &AppState) -> crate::account_dialog::Preference {
    let snapshot = state.settings.snapshot();
    crate::account_dialog::Preference {
        enabled: snapshot.settings.skip_account_dialog,
        revision: snapshot.revision,
    }
}

/// Send the Settings screen what it should show now.
pub(super) fn emit_account_dialog_status(app: &tauri::AppHandle) -> crate::account_dialog::Status {
    let state = app.state::<AppState>();
    let shared = app.state::<crate::account_dialog::Shared>();
    let status = shared.view(account_dialog_preference(&state));
    if let Err(error) = app.emit(crate::account_dialog::STATUS_EVENT, &status) {
        log::warn!("account dialog: could not tell the Settings screen: {error}");
    }
    status
}

/// Make Claude Code's `settings.json` match the saved setting, then tell the
/// Settings screen. The setting is read inside, once this run may go ahead, so
/// whichever run is last applies the latest value. Blocking (lock waits, disk
/// syncs): never call it on the UI thread.
pub fn reconcile_account_dialog(app: &tauri::AppHandle) -> crate::account_dialog::Status {
    let state = app.state::<AppState>();
    let shared = app.state::<crate::account_dialog::Shared>();
    let ledger = state.data_dir.join(crate::account_dialog::LEDGER_FILE);
    let preference = || account_dialog_preference(&state);
    crate::account_dialog::reconcile(&shared, &preference, &ledger);
    emit_account_dialog_status(app)
}

/// At start-up: the same, then ask the installed Claude Code which version it
/// is. The version comes from a child process and is kept apart from the file's
/// result, so a slow answer cannot hold up or overwrite it.
pub fn start_account_dialog(app: &tauri::AppHandle) {
    reconcile_account_dialog(app);
    let state = app.state::<AppState>();
    let shared = app.state::<crate::account_dialog::Shared>();
    let binary = state
        .settings
        .snapshot()
        .settings
        .claude_binary_path
        .map(std::path::PathBuf::from);
    let found = crate::claude_cli::resolve(binary)
        .ok()
        .and_then(|resolved| crate::claude_cli::detect_version(&resolved.path));
    match &found {
        Some(version) => log::info!("Claude Code version: {version}"),
        None => log::info!("Claude Code version: unknown"),
    }
    shared.set_version(crate::account_dialog::ClaudeVersion::from_detected(found));
    emit_account_dialog_status(app);
}

/// What the Settings screen should show for the "skip the account prompt"
/// setting. Also pushed as an `account-dialog-status` event whenever it
/// changes.
#[tauri::command]
pub fn account_dialog_status(
    state: tauri::State<'_, AppState>,
    shared: tauri::State<'_, crate::account_dialog::Shared>,
) -> crate::account_dialog::Status {
    shared.view(account_dialog_preference(&state))
}

/// Try again to make `settings.json` match the saved setting: the "Retry"
/// button next to a removal that could not finish.
#[tauri::command]
pub async fn retry_account_dialog(
    app: tauri::AppHandle,
) -> IpcResult<crate::account_dialog::Status> {
    off_runtime(move || reconcile_account_dialog(&app)).await
}
