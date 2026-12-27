//! The supervised loop.

use std::panic::AssertUnwindSafe;
use std::time::Duration;

use chrono::{DateTime, Utc};
use tauri::{AppHandle, Emitter, Manager};

use super::decision::{account_reset_windows, parse_rfc3339_epoch};
use super::history::{history_prune_due, open_history, prune_history};
use super::poll_policy;
use super::state::{datetime_epoch_seconds, Decision, PollerLoopState};
use super::tray_icon::{publish_daemon_status, publish_snapshot};
use crate::commands::AppState;
use crate::model::{Account, Snapshot};
use crate::switcher;

/// Poll read-only, record history, paint the tray, emit events for the
/// frontend, and — only when `config.auto_switch_enabled` — perform a
/// decided switch. Runs forever; intended to be spawned once via
/// `tauri::async_runtime::spawn` by the caller. See the module doc comment
/// for the panic-safety and WSL-safety guarantees this loop upholds.
#[derive(Debug, Clone, PartialEq)]
enum LoopWake {
    Policy(crate::runtime::RuntimePolicy),
    Deadline,
    PolicyChannelClosed,
}

async fn wait_for_policy_or_deadline(
    policy_rx: &mut tokio::sync::watch::Receiver<crate::runtime::RuntimePolicy>,
    deadline: tokio::time::Instant,
) -> LoopWake {
    tokio::select! {
        changed = policy_rx.changed() => {
            if changed.is_err() {
                LoopWake::PolicyChannelClosed
            } else {
                // Clone and drop the watch borrow before the caller awaits
                // anything else. `borrow_and_update` also closes the race
                // between `changed` becoming ready and reading the value.
                let policy = policy_rx.borrow_and_update().clone();
                LoopWake::Policy(policy)
            }
        }
        _ = tokio::time::sleep_until(deadline) => LoopWake::Deadline,
    }
}

fn tokio_deadline_for(
    deadline: DateTime<Utc>,
    wall_now: DateTime<Utc>,
    instant_now: tokio::time::Instant,
) -> tokio::time::Instant {
    if deadline <= wall_now {
        return instant_now;
    }
    deadline
        .signed_duration_since(wall_now)
        .to_std()
        .ok()
        .and_then(|duration| instant_now.checked_add(duration))
        .unwrap_or(instant_now)
}

fn next_loop_deadline(
    state: &PollerLoopState,
    next_poll_at: tokio::time::Instant,
    wall_now: DateTime<Utc>,
    instant_now: tokio::time::Instant,
) -> tokio::time::Instant {
    let grace_at = state
        .daemon
        .pending
        .filter(|pending| {
            pending.policy_revision == state.policy.revision && !state.requires_fresh_snapshot
        })
        .map(|pending| tokio_deadline_for(pending.deadline, wall_now, instant_now));
    grace_at.map_or(next_poll_at, |deadline| deadline.min(next_poll_at))
}

pub async fn run(
    app: AppHandle,
    mut policy_rx: tokio::sync::watch::Receiver<crate::runtime::RuntimePolicy>,
) {
    let initial_policy = policy_rx.borrow_and_update().clone();
    log::info!(
        "poller: starting (threshold={}, auto_switch_enabled={})",
        initial_policy.threshold,
        initial_policy.auto_switch_enabled
    );

    let history = open_history(&app);
    let started = std::time::Instant::now();
    let mut last_prune: Option<std::time::Instant> = None;
    let shared = app.state::<AppState>();
    let mut state = PollerLoopState::new(initial_policy);
    let mut prev_binding_pct: Option<f64> = None;
    let mut next_reset: Option<f64> = None;

    // Resume where the last run left off. The endpoint budgets a *trailing
    // hour* per token, which a fresh process has no way to know it already
    // spent — so a relaunch used to start at full cadence against a token it
    // had just drained, and a restart loop never escaped the 429s it caused.
    let now0 = Utc::now();
    let mut interval_s = shared
        .with_budget(|budget| budget.resume_interval(now0))
        .unwrap_or(poll_policy::DEFAULT_INTERVAL_S)
        .max(poll_policy::MIN_INTERVAL_S);
    let startup_wait_s = shared.with_budget(|budget| budget.wait_before_first_poll(now0));
    if startup_wait_s > 0.0 {
        log::info!(
            "poller: {} request(s) already spent in the trailing hour; first poll deferred {startup_wait_s:.0}s",
            shared.with_budget(|budget| budget.spent(now0))
        );
    }
    let mut next_poll_at = tokio::time::Instant::now() + Duration::from_secs_f64(startup_wait_s);

    loop {
        let wall_now = Utc::now();
        let instant_now = tokio::time::Instant::now();
        let wake_at = next_loop_deadline(&state, next_poll_at, wall_now, instant_now);

        match wait_for_policy_or_deadline(&mut policy_rx, wake_at).await {
            LoopWake::Policy(policy) => {
                let now = Utc::now();
                if state.apply_policy(policy, now) {
                    let decision = state.decision_at(now);
                    publish_daemon_status(&app, state.policy.revision, decision.phase(), now);
                    // Enabling, resuming, or changing decision inputs must
                    // release the barrier only with a fresh observation.
                    if state.policy.auto_switch_enabled
                        && match state.policy.paused_until {
                            Some(until) => until <= now,
                            None => true,
                        }
                    {
                        // Sooner than planned, but still within the budget:
                        // a refused request releases nothing.
                        let wait_s =
                            shared.with_budget(|budget| budget.wait_before_unscheduled_poll(now));
                        next_poll_at = next_poll_at
                            .min(tokio::time::Instant::now() + Duration::from_secs_f64(wait_s));
                    }
                }
                continue;
            }
            LoopWake::PolicyChannelClosed => {
                log::info!("poller: policy channel closed; stopping");
                return;
            }
            LoopWake::Deadline => {}
        }

        let now = Utc::now();
        let due = state.decision_at(now);
        if let Decision::Switch {
            from,
            to,
            policy_revision,
        } = due
        {
            if crate::switch_transaction::recovery_requirement().is_some() {
                // Nothing may switch until that is settled. Left pending, its
                // deadline, now past, would wake this loop without a pause.
                state.daemon.pending = None;
                continue;
            }
            // The state machine checks this too; keep the guard adjacent to
            // the side effect so an old-policy decision cannot cross it.
            if policy_revision == state.policy.revision
                && state.policy.auto_switch_enabled
                && !state.requires_fresh_snapshot
            {
                publish_daemon_status(&app, policy_revision, due.phase(), now);
                let trusted = state.last_trusted_snapshot.clone();
                if let Some(snapshot) = trusted {
                    if perform_switch(&app, &snapshot, from, to).await {
                        state.complete_switch(from, to, now);
                    } else {
                        state.switch_failed(to, now);
                        state.requires_fresh_snapshot = true;
                    }
                } else {
                    state.daemon.pending = None;
                    state.requires_fresh_snapshot = true;
                }
                next_poll_at = tokio::time::Instant::now();
                continue;
            }
        }

        if tokio::time::Instant::now() < next_poll_at {
            publish_daemon_status(&app, state.policy.revision, due.phase(), now);
            continue;
        }

        // A command may have been refused since this poll was planned.
        let backoff_s = shared.with_budget(|budget| budget.backoff_remaining(now));
        if backoff_s > 0.0 {
            next_poll_at = tokio::time::Instant::now() + Duration::from_secs_f64(backoff_s);
            continue;
        }

        let visible = window_visible(&app);

        // Counted before the outcome is known: a request that came back 429
        // was still a request, and the endpoint's window counts attempts.
        let asked_at = datetime_epoch_seconds(Utc::now());
        shared.with_budget(|budget| budget.record_request(Utc::now()));

        let fetched = match fetch_snapshot_guarded().await {
            Some(s) => s,
            None => {
                let now = Utc::now();
                let decision = state.on_fetch_failed(now);
                publish_daemon_status(&app, state.policy.revision, decision.phase(), now);
                let now_epoch = now_epoch_s();
                let sleep_s = poll_policy::sleep_before_next_poll(poll_policy::SleepPlan {
                    wanted_s: interval_s.clamp(
                        poll_policy::MIN_INTERVAL_S,
                        poll_policy::EXHAUSTED_INTERVAL_S,
                    ),
                    interval_s,
                    quiet: false,
                    until_reset_s: next_reset
                        .filter(|at| *at > now_epoch)
                        .map(|at| at - now_epoch),
                    backoff_s: 0.0,
                });
                next_poll_at = tokio::time::Instant::now() + Duration::from_secs_f64(sleep_s);
                continue;
            }
        };

        if fetched.rate_limited {
            let spent = shared.with_budget(|budget| {
                budget.record_rate_limited(Utc::now(), None);
                budget.spent(Utc::now())
            });
            log::info!(
                "poller: usage endpoint rate-limited us; {spent} request(s) spent in the trailing hour"
            );
        }
        let refused = fetched.rate_limited;
        let snapshot = fetched.snapshot;

        if let Some(store) = &history {
            match std::panic::catch_unwind(AssertUnwindSafe(|| store.record(&snapshot))) {
                Ok(Ok(n)) if n > 0 => log::debug!("poller: recorded {n} new sample(s)"),
                Ok(Ok(_)) => {}
                Ok(Err(e)) => log::warn!("poller: history record failed: {e}"),
                Err(_) => log::warn!("poller: history record panicked; continuing"),
            }

            if history_prune_due(started.elapsed(), last_prune.map(|at| at.elapsed())) {
                last_prune = Some(std::time::Instant::now());
                prune_history(&app, store);
            }
        }

        // Paint the tray and push the update to the frontend — see
        // `publish_snapshot`'s doc comment; this loop is the only place that
        // fetches usage on a schedule, so republishing what it already
        // fetched here spends no extra budget against `poll_policy`'s floor.
        publish_snapshot(&app, &snapshot);
        shared.store_polled_snapshot(&snapshot);

        let now = Utc::now();
        let decision = match std::panic::catch_unwind(AssertUnwindSafe(|| {
            state.on_snapshot(for_decisions(snapshot.clone()), now)
        })) {
            Ok(d) => d,
            Err(_) => {
                log::warn!("poller: state decision panicked; degrading this tick");
                Decision::Degraded {
                    reason: crate::runtime::DegradedReason::FetchFailed,
                }
            }
        };

        if let Err(e) = app.emit("poller://decision", &decision) {
            log::debug!("poller: emit decision failed: {e}");
        }
        publish_daemon_status(&app, state.policy.revision, decision.phase(), now);

        let mut sleep_override: Option<f64> = None;

        match &decision {
            Decision::Switch { from, to, .. } => {
                let (from, to) = (*from, *to);
                if crate::switch_transaction::recovery_requirement().is_none()
                    && perform_switch(&app, &snapshot, from, to).await
                {
                    state.complete_switch(from, to, now);
                    next_poll_at = tokio::time::Instant::now();
                    continue;
                }
                state.switch_failed(to, now);
            }
            Decision::Exhausted { earliest_reset } => {
                let wait = earliest_reset
                    .map(|reset| {
                        reset
                            .signed_duration_since(now)
                            .to_std()
                            .map_or(poll_policy::ACTIVE_MAX_INTERVAL_S, |wait| {
                                wait.as_secs_f64()
                            })
                            .max(poll_policy::DEFAULT_INTERVAL_S)
                    })
                    .unwrap_or(poll_policy::ACTIVE_MAX_INTERVAL_S);
                sleep_override = Some(wait.min(poll_policy::EXHAUSTED_INTERVAL_S));
            }
            Decision::Disabled
            | Decision::Paused { .. }
            | Decision::Monitoring
            | Decision::Cooldown { .. }
            | Decision::Warning { .. }
            | Decision::Degraded { .. } => {}
        }

        let active = snapshot.active_account();
        let new_binding_pct = active.and_then(|a| a.binding_utilisation());
        // What used to stand in for "was there a 429 recently": any account
        // marked Stale, evaluated for this tick alone. It fired on a dropped
        // connection and cleared one tick after a genuine refusal, so the AIMD
        // backoff reacted to the wrong events in both directions. The ledger
        // now answers it from real 429s over the whole window.
        let limiting_reset = active.and_then(active_limiting_reset_ts);
        let now_epoch = datetime_epoch_seconds(now);
        // Every account's, not only the active one's: this one timer reads them
        // all, and an idle account that refilled is one to switch to. Counted
        // from when it asked: a limit that refilled while the others were being
        // read was read before that.
        next_reset = earliest_reset_after(&snapshot, asked_at);

        let outcome = poll_policy::FetchOutcome {
            prev_interval_s: Some(interval_s),
            prev_binding_pct,
            new_binding_pct,
            is_active: true,
            threshold: state.policy.threshold,
            // A real 429 seen inside the trailing window, not "some account is
            // Stale this tick" — that proxy fired on any network blip and
            // cleared one tick after a genuine refusal.
            recent_429: shared.with_budget(|budget| budget.recently_rate_limited(now)),
            refused,
        };
        let (planned_poll_epoch, next_interval) =
            std::panic::catch_unwind(AssertUnwindSafe(|| {
                poll_policy::plan_after_fetch(
                    &outcome,
                    now_epoch,
                    pseudo_random_unit(),
                    next_reset,
                    limiting_reset,
                )
            }))
            .unwrap_or((now_epoch + interval_s, interval_s));
        interval_s = next_interval;
        prev_binding_pct = new_binding_pct;

        let near_line = state.policy.auto_switch_enabled
            && new_binding_pct.is_some_and(|pct| {
                pct >= state.policy.threshold - poll_policy::ESCALATION_MARGIN_PCT
            });
        let planned_at = now_epoch_s();
        let sleep_s = poll_policy::sleep_before_next_poll(poll_policy::SleepPlan {
            wanted_s: sleep_override.unwrap_or(planned_poll_epoch - planned_at),
            interval_s,
            // Slow down while nobody has the dashboard open, but keep the
            // planned pace near the switch line: hidden is this app's normal
            // state, and auto-switch has to see the line coming.
            quiet: !visible && !near_line,
            until_reset_s: next_reset.map(|at| at - planned_at),
            backoff_s: shared.with_budget(|budget| budget.backoff_remaining(Utc::now())),
        });
        next_poll_at = tokio::time::Instant::now() + Duration::from_secs_f64(sleep_s);
    }
}

/// Perform a decided switch, gated by the caller having already checked
/// `auto_switch_enabled`. The switch runs in its own Tokio task so a panic is
/// returned as a `JoinError` instead of killing the daemon loop. Nothing here
/// holds a lock across the async validation or mutation.
async fn perform_switch(app: &AppHandle, snapshot: &Snapshot, from: u32, to: u32) -> bool {
    let Some(target) = find_account(snapshot, to).cloned() else {
        log::warn!("poller: decided to switch to account {to} but it is missing from the snapshot");
        return false;
    };

    let result = tokio::spawn(async move { switcher::switch_to(&target).await }).await;
    match result {
        Ok(Ok(())) => {
            let _ = app.emit(
                "poller://switch-performed",
                &serde_json::json!({ "from": from, "to": to, "ok": true }),
            );
            true
        }
        Ok(Err(e)) => {
            log::warn!("poller: switch_to({to}) failed: {e}");
            let _ = app.emit(
                "poller://switch-performed",
                &serde_json::json!({ "from": from, "to": to, "ok": false, "error": e.to_string() }),
            );
            false
        }
        Err(error) => {
            log::warn!("poller: switch_to({to}) task failed: {error}");
            false
        }
    }
}

/// Fetch a snapshot inside its own task so a panic anywhere in the read path
/// surfaces as a `JoinError` here instead of killing this loop. No lock of
/// any kind is held across this call — `read_snapshot` itself never holds
/// one across its network I/O (see its doc comment), and nothing above it in
/// this file holds one either.
async fn fetch_snapshot_guarded() -> Option<switcher::SnapshotFetch> {
    match tokio::spawn(switcher::read_snapshot()).await {
        Ok(Ok(fetched)) => Some(fetched),
        Ok(Err(e)) => {
            log::warn!("poller: snapshot read failed: {e}");
            None
        }
        Err(join_err) => {
            log::warn!("poller: snapshot read task failed: {join_err}");
            None
        }
    }
}

/// Numbers too old to trust are shown, but never decide a switch.
fn for_decisions(mut snapshot: Snapshot) -> Snapshot {
    for account in snapshot
        .environments
        .iter_mut()
        .flat_map(|e| &mut e.accounts)
    {
        if account.usage_status == crate::model::UsageStatus::Unavailable {
            account.usage = None;
        }
    }
    snapshot
}

fn window_visible(app: &AppHandle) -> bool {
    // Unknown defaults to visible: the safer failure mode is "poll a bit
    // more than necessary", not "go quiet because a query failed".
    app.get_webview_window("main")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(true)
}

fn find_account(snapshot: &Snapshot, number: u32) -> Option<&Account> {
    snapshot
        .environments
        .iter()
        .flat_map(|e| e.accounts.iter())
        .find(|a| a.number == number)
}

fn active_limiting_reset_ts(account: &Account) -> Option<f64> {
    let mut latest: Option<i64> = None;
    for (pct, resets_at) in account_reset_windows(account) {
        if pct >= 100.0 {
            if let Some(ts) = resets_at.and_then(parse_rfc3339_epoch) {
                latest = Some(latest.map_or(ts, |l| l.max(ts)));
            }
        }
    }
    latest.map(|t| t as f64)
}

/// When the first limit of any account refills after `since`.
fn earliest_reset_after(snapshot: &Snapshot, since: f64) -> Option<f64> {
    snapshot
        .environments
        .iter()
        .flat_map(|e| &e.accounts)
        .flat_map(account_reset_windows)
        .filter_map(|(_, resets_at)| parse_rfc3339_epoch(resets_at?))
        .filter(|ts| *ts as f64 > since)
        .min()
        .map(|ts| ts as f64)
}

fn now_epoch_s() -> f64 {
    chrono::Utc::now().timestamp_millis() as f64 / 1000.0
}

/// A cheap, non-cryptographic jitter source (no `rand` dependency in this
/// crate): the sub-second fraction of the system clock. Good enough for
/// spreading poll ticks apart — see [`poll_policy::JITTER_FRAC`] — not used
/// for anything security-sensitive.
fn pseudo_random_unit() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    (nanos as f64) / 1_000_000_000.0
}

#[cfg(test)]
mod tests {
    use super::super::test_fixtures::{account, fixed_now, runtime_policy, snapshot};
    use super::*;

    #[test]
    fn the_next_refill_counts_whichever_account_it_belongs_to() {
        let now = fixed_now();
        let at = |minutes: i64| (now + chrono::Duration::minutes(minutes)).to_rfc3339();
        let (over, week, idle) = (at(-5), at(4_000), at(30));
        let mut active = account(1, true, Some(100.0), Some(&over));
        active.usage.as_mut().unwrap().seven_day = Some(crate::model::UsageWindow {
            pct: 89.0,
            resets_at: Some(week),
            ..Default::default()
        });
        let all = snapshot(vec![active, account(2, false, Some(100.0), Some(&idle))]);

        let epoch = datetime_epoch_seconds(now);
        let next = earliest_reset_after(&all, epoch).expect("one is ahead");
        assert_eq!(((next - epoch) / 60.0).round(), 30.0);
        assert_eq!(earliest_reset_after(&snapshot(vec![]), epoch), None);
    }

    #[tokio::test(start_paused = true)]
    async fn policy_update_wakes_a_long_sleep_immediately() {
        let (tx, mut rx) = tokio::sync::watch::channel(runtime_policy(1));
        let sleeper = tokio::spawn(async move {
            wait_for_policy_or_deadline(
                &mut rx,
                tokio::time::Instant::now() + Duration::from_secs(3600),
            )
            .await
        });
        tokio::task::yield_now().await;

        tx.send_replace(runtime_policy(2));

        assert!(matches!(sleeper.await.unwrap(), LoopWake::Policy(policy) if policy.revision == 2));
    }

    #[tokio::test(start_paused = true)]
    async fn policy_update_coalesces_rapid_changes_to_the_latest_complete_value() {
        let (tx, mut rx) = tokio::sync::watch::channel(runtime_policy(1));
        tx.send_replace(runtime_policy(2));
        tx.send_replace(runtime_policy(3));

        let wake = wait_for_policy_or_deadline(
            &mut rx,
            tokio::time::Instant::now() + Duration::from_secs(3600),
        )
        .await;

        assert!(matches!(wake, LoopWake::Policy(policy) if policy.revision == 3));
    }

    #[tokio::test(start_paused = true)]
    async fn grace_deadline_wakes_without_waiting_for_or_triggering_a_fetch() {
        let now = fixed_now();
        let mut state = PollerLoopState::new(runtime_policy(9));
        state.on_snapshot(
            snapshot(vec![
                account(1, true, Some(95.0), None),
                account(2, false, Some(10.0), None),
            ]),
            now,
        );
        let deadline = state.daemon.pending.unwrap().deadline;
        let (_tx, mut rx) = tokio::sync::watch::channel(runtime_policy(9));
        let wake_at = tokio_deadline_for(deadline, now, tokio::time::Instant::now());
        let sleeper =
            tokio::spawn(async move { wait_for_policy_or_deadline(&mut rx, wake_at).await });
        tokio::task::yield_now().await;

        tokio::time::advance(Duration::from_secs(59)).await;
        assert!(!sleeper.is_finished());
        tokio::time::advance(Duration::from_secs(1)).await;

        assert_eq!(sleeper.await.unwrap(), LoopWake::Deadline);
        assert!(matches!(
            state.decision_at(deadline),
            Decision::Switch {
                policy_revision: 9,
                ..
            }
        ));
    }
}
