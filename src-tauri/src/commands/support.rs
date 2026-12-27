//! Guards and helpers shared by the command files.

use super::error::{IpcError, IpcResult};

pub(super) fn refuse_if_recovery_required() -> IpcResult<()> {
    match crate::switch_transaction::recovery_requirement() {
        Some(detail) => Err(IpcError::RecoveryRequired(detail)),
        None => Ok(()),
    }
}

/// Run blocking work (a registry mutation may wait up to
/// [`crate::locking::DEFAULT_TIMEOUT`] on the vault lock; waking WSL boots a
/// VM) off the async runtime's worker threads.
pub(super) async fn off_runtime<T, F>(work: F) -> IpcResult<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| IpcError::Internal(format!("background task failed: {error}")))
}
