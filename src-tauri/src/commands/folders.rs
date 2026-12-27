//! Folder commands: where Claude Code is used, and which account a folder uses.

use super::error::IpcResult;
use super::read_only::snapshot_uncached;
use super::state::AppState;
use super::support::{off_runtime, refuse_if_recovery_required};
use crate::model::Snapshot;

/// Folders Claude Code is used in on this computer. Also brings back logins
/// whose folders are unlinked, once their chats have closed.
#[tauri::command]
pub async fn folders() -> IpcResult<crate::folders::FolderScan> {
    off_runtime(|| {
        crate::links::tidy();
        crate::folders::scan()
    })
    .await
}

/// Make a folder always use one account, or (`None`) the one in use again.
#[tauri::command]
pub async fn link_folder(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    path: String,
    account_number: Option<u32>,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    off_runtime(move || crate::links::set_link(std::path::Path::new(&path), account_number))
        .await??;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}
