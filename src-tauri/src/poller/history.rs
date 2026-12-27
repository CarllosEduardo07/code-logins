//! Opening the history store and pruning it on a slow cadence.

use std::panic::AssertUnwindSafe;
use std::time::Duration;

use tauri::{AppHandle, Manager};

use crate::history::HistoryStore;

pub(super) fn open_history(app: &AppHandle) -> Option<HistoryStore> {
    let dir = match app.path().app_data_dir() {
        Ok(d) => d,
        Err(e) => {
            log::warn!("poller: could not resolve app data dir: {e}");
            return None;
        }
    };
    match HistoryStore::open(&dir) {
        Ok(store) => Some(store),
        Err(e) => {
            log::warn!("poller: could not open history store: {e}");
            None
        }
    }
}

/// First prune this long after the loop starts: late enough to stay out of
/// the startup burst, early enough that a session never runs unpruned.
const HISTORY_PRUNE_FIRST_AFTER: Duration = Duration::from_secs(60);

/// Then at most this often. Retention is measured in days.
const HISTORY_PRUNE_EVERY: Duration = Duration::from_secs(24 * 3600);

/// Whether raw history is due for pruning, given time since the loop started
/// and since the last prune (`None` when this run has not pruned yet).
pub(super) fn history_prune_due(since_start: Duration, since_last_prune: Option<Duration>) -> bool {
    match since_last_prune {
        Some(elapsed) => elapsed >= HISTORY_PRUNE_EVERY,
        None => since_start >= HISTORY_PRUNE_FIRST_AFTER,
    }
}

/// Roll raw samples older than the user's retention setting into daily
/// rollups. Best-effort: a failure is logged and retried at the next due time.
pub(super) fn prune_history(app: &AppHandle, store: &HistoryStore) {
    let keep_days = app
        .state::<crate::commands::AppState>()
        .settings
        .snapshot()
        .settings
        .history_retention_days;
    match std::panic::catch_unwind(AssertUnwindSafe(|| store.prune(keep_days))) {
        Ok(Ok(n)) => log::info!("poller: pruned {n} raw sample(s) older than {keep_days}d"),
        Ok(Err(e)) => log::warn!("poller: history prune failed: {e}"),
        Err(_) => log::warn!("poller: history prune panicked; continuing"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- history pruning cadence ------------------------------------------------

    #[test]
    fn history_is_pruned_once_shortly_after_start_then_at_most_daily() {
        let minute = Duration::from_secs(60);
        assert!(!history_prune_due(Duration::from_secs(5), None));
        assert!(history_prune_due(minute, None));
        assert!(!history_prune_due(Duration::from_secs(7200), Some(minute)));
        let day = Some(HISTORY_PRUNE_EVERY);
        assert!(history_prune_due(Duration::from_secs(90_000), day));
    }
}
