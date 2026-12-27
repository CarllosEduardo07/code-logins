//! Usage history commands (read-only).

use super::error::{IpcError, IpcResult};
use super::state::AppState;

/// Headline history figures backing the stat row on the History screen.
#[tauri::command]
pub fn history_summary(
    state: tauri::State<'_, AppState>,
    days: Option<i64>,
) -> IpcResult<Option<crate::history::HistorySummary>> {
    let Some(h) = state.history.as_ref() else {
        return Ok(None);
    };
    h.summary(days.unwrap_or(30))
        .map(Some)
        .map_err(|e| IpcError::Internal(e.to_string()))
}

/// Per-day min/max/avg for one account, for the burn-rate charts.
///
/// Returns an empty series rather than an error when there is no history yet —
/// a fresh install has nothing to chart, which is a normal state, not a fault.
#[tauri::command]
pub fn history_series(
    state: tauri::State<'_, AppState>,
    account_key: String,
    days: Option<i64>,
) -> IpcResult<Vec<crate::history::DayStat>> {
    let Some(h) = state.history.as_ref() else {
        return Ok(Vec::new());
    };
    h.daily_rollup(&account_key, days.unwrap_or(30))
        .map_err(|e| IpcError::Internal(e.to_string()))
}

/// Raw samples for one account over a recent window, for the Dashboard.
///
/// Unlike [`history_series`], this keeps the intraday shape, the 5h/7d split
/// and the per-model scoped windows instead of averaging them into one number
/// per day. Same failure posture: no history yet is an empty series, not an
/// error, so the UI can say "no history yet" honestly.
#[tauri::command]
pub fn history_samples(
    state: tauri::State<'_, AppState>,
    account_key: String,
    hours: Option<i64>,
) -> IpcResult<Vec<crate::history::Sample>> {
    let Some(h) = state.history.as_ref() else {
        return Ok(Vec::new());
    };
    // Clamped to the raw retention window the poller prunes to: asking for
    // more would silently return only what survived pruning, which reads as
    // a gap in usage.
    let retention_days = state.settings.snapshot().settings.history_retention_days;
    let hours = hours.unwrap_or(24).clamp(1, retention_days * 24);
    let until = chrono::Utc::now();
    let since = until - chrono::Duration::hours(hours);
    h.series(&account_key, since, until)
        .map_err(|e| IpcError::Internal(e.to_string()))
}

/// Whether history is actually available this session.
///
/// The UI must be able to say "no history yet" honestly instead of rendering an
/// empty chart that looks like zero usage.
#[tauri::command]
pub fn history_available(state: tauri::State<'_, AppState>) -> bool {
    state.history.is_some()
}
