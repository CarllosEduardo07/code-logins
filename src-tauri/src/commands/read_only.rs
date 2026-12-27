//! Read-only commands. Safe to call on a timer. These never mutate credential
//! state.

use super::error::{IpcError, IpcResult};
use super::state::AppState;
use super::support::off_runtime;
use crate::model::{Account, Environment, Snapshot};
use crate::switcher::{self, SwitchError};

/// Accounts with no usage data. Fast and offline — this is what paints the UI
/// on first frame, before any network call has completed.
#[tauri::command]
pub fn accounts() -> IpcResult<Vec<Account>> {
    switcher::read_accounts().map_err(Into::into)
}

/// Accounts plus freshly-fetched usage, and every detected environment.
///
/// Degrades rather than fails: if usage cannot be fetched, accounts still come
/// back carrying their last-known values and a stale status. A blank UI is
/// worse than an old number that is labelled old.
#[tauri::command]
pub async fn snapshot(state: tauri::State<'_, AppState>) -> IpcResult<Snapshot> {
    recent_or(&state, snapshot_uncached(&state)).await
}

/// A recent reading, or the one `read` makes, rather than another request
/// against the per-token usage budget. Every window asks once on mount, all at
/// the same moment: the first one reads and the others wait for its answer.
async fn recent_or(
    state: &AppState,
    read: impl std::future::Future<Output = IpcResult<Snapshot>>,
) -> IpcResult<Snapshot> {
    if let Some(cached) = state.cached_snapshot(SNAPSHOT_CACHE_TTL) {
        return Ok(cached);
    }
    let _reading = state.reading.lock().await;
    match state.cached_snapshot(SNAPSHOT_CACHE_TTL) {
        Some(cached) => Ok(cached),
        None => read.await,
    }
}

/// Read usage and record it in the ledger the poller plans against. A request
/// or a refusal the poller never hears of makes it poll into a limit.
async fn read_counted_snapshot(state: &AppState) -> Result<Snapshot, SwitchError> {
    state.with_budget(|budget| budget.record_request(chrono::Utc::now()));
    let fetched = switcher::read_snapshot().await?;
    if fetched.rate_limited {
        state.with_budget(|budget| budget.record_rate_limited(chrono::Utc::now(), None));
    }
    Ok(fetched.snapshot)
}

/// Fetch a snapshot ignoring the cache, and refresh the cache with it.
///
/// Used by the mutating commands: after a switch or a registration the cached
/// value is stale by definition, and returning it would show the user the state
/// from before their own action.
pub(super) async fn snapshot_uncached(state: &AppState) -> IpcResult<Snapshot> {
    match read_counted_snapshot(state).await {
        Ok(mut snap) => {
            merge_environments(&mut snap);
            state.store_snapshot(&snap);
            Ok(snap)
        }
        Err(SwitchError::NoAccountsManaged) => Err(IpcError::NotConfigured),
        Err(e) => Err(e.into()),
    }
}

/// Outcome of a user-pressed Refresh.
///
/// `refreshed` is deliberately explicit rather than inferred from whether the
/// numbers changed: a genuine fetch that returns identical usage is not the
/// same event as a request that was never sent, and the UI must be able to
/// tell the user which happened instead of implying freshness it did not get.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshResult {
    pub snapshot: Snapshot,
    /// `false` when the cooldown was still running and `snapshot` is the
    /// previously-held value.
    pub refreshed: bool,
    /// Seconds until pressing Refresh will actually fetch again.
    pub retry_after_seconds: u64,
}

/// How long after a manual refresh the next one is refused.
///
/// Matched to [`crate::poller::poll_policy::URGENT_INTERVAL_S`], the fastest
/// cadence the daemon will ever choose for itself: the user gets a control as
/// responsive as the poller's own most aggressive mode, and no faster.
///
/// Be clear about what this does and does not buy. It stops burst clicking,
/// which is the realistic failure. It does **not** by itself guarantee the
/// endpoint's rolling budget of ~28-30 requests per hour per token: someone
/// pressing this every 60 seconds for a solid hour, on top of the poller's own
/// spend, would exceed it. That case is handled where it was always handled —
/// [`crate::poller::poll_policy`]'s 429 backoff, which widens the cadence
/// after a rate limit rather than pretending it cannot happen.
pub const MANUAL_REFRESH_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(60);

/// Fetch usage now, at the user's request, subject to a cooldown.
///
/// This is the escape hatch for the fixed poll cadence: the daemon's interval
/// is no longer configurable, so this is how someone who wants a number *right
/// now* gets one. It is throttled because it is the only fetch path a user can
/// trigger arbitrarily fast, and it spends from the same per-token budget that
/// [`snapshot`]'s cache exists to protect.
#[tauri::command]
pub async fn refresh_snapshot(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> IpcResult<RefreshResult> {
    if let Some(remaining) = state.manual_refresh_cooldown(MANUAL_REFRESH_COOLDOWN) {
        // Hand back what we already hold rather than spending a request. Any
        // age is acceptable here — the point is precisely not to fetch — and
        // the UI labels staleness from the snapshot's own timestamps.
        if let Some(cached) = state.cached_snapshot(std::time::Duration::MAX) {
            return Ok(RefreshResult {
                snapshot: cached,
                refreshed: false,
                // Round up: reporting 0 while still refusing would invite an
                // immediate retry that is also refused.
                retry_after_seconds: remaining.as_secs().saturating_add(1),
            });
        }
    }

    // Marked before the await, not after: two clicks landing together must not
    // both observe an expired cooldown and both fetch.
    state.mark_manual_refresh();
    let snapshot = snapshot_uncached(&state).await?;
    // Repaint the tray and tell the other window, so a refresh pressed in the
    // popover is visible on the dashboard too.
    crate::poller::publish_snapshot(&app, &snapshot);

    Ok(RefreshResult {
        snapshot,
        refreshed: true,
        retry_after_seconds: MANUAL_REFRESH_COOLDOWN.as_secs(),
    })
}

/// Detected credential realms: native, plus any WSL distro.
///
/// Never starts a stopped WSL distro — see [`crate::wsl`]. A stopped distro
/// comes back as `Asleep` with no filesystem access performed at all.
#[tauri::command]
pub fn environments() -> Vec<Environment> {
    crate::wsl::detect_environments()
}

/// Fold detected environments into a snapshot, attaching the accounts we read
/// to the native realm and leaving other realms as detected.
fn merge_environments(snap: &mut Snapshot) {
    let detected = crate::wsl::detect_environments();
    if detected.is_empty() {
        return;
    }

    // The accounts we just read belong to the native realm.
    let native_accounts: Vec<Account> = snap
        .environments
        .iter()
        .flat_map(|e| e.accounts.iter().cloned())
        .collect();

    snap.environments = detected
        .into_iter()
        .map(|mut env| {
            if env.kind == crate::model::EnvKind::Native {
                env.accounts = native_accounts.clone();
            }
            env
        })
        .collect();
}

/// How long a snapshot may be reused before another fetch is worth spending.
///
/// Sized to absorb the startup pile-up (multiple windows mounting at once)
/// without meaningfully staling the display — the poller refreshes on its own
/// adaptive cadence regardless, and pushes the result to every window.
const SNAPSHOT_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(20);

/// Who Claude Code is signed in as now. Read-only.
#[tauri::command]
pub async fn current_login() -> IpcResult<Option<switcher::CurrentLogin>> {
    off_runtime(switcher::current_login).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn windows_that_open_together_share_one_reading() {
        let (_dir, state) = super::super::test_fixtures::temp_state();
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let window = || {
            recent_or(&state, async {
                reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::task::yield_now().await;
                let read = Snapshot::new(Vec::new());
                state.store_snapshot(&read);
                Ok(read)
            })
        };
        let (main, popover, notch) = tokio::join!(window(), window(), window());
        assert!(main.is_ok() && popover.is_ok() && notch.is_ok());
        assert_eq!(reads.into_inner(), 1);
    }

    /// The user must never be able to out-poll the daemon's own most
    /// aggressive mode. `URGENT_INTERVAL_S` is the tightest cadence
    /// `poll_policy` will ever choose for itself, having been derived against
    /// the real endpoint; a manual control allowed to fire faster than that
    /// would be spending the budget on a schedule nothing reasoned about.
    #[test]
    fn a_held_down_refresh_cannot_beat_the_pollers_own_fastest_cadence() {
        let cooldown = MANUAL_REFRESH_COOLDOWN.as_secs_f64();
        let urgent = crate::poller::poll_policy::URGENT_INTERVAL_S;
        assert!(
            cooldown >= urgent,
            "manual refresh every {cooldown}s is faster than the poller's own \
             urgent cadence of {urgent}s"
        );
    }
}
