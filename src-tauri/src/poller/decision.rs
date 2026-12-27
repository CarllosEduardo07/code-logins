//! Carried-over state and the pure decision core.

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::config::PollerConfig;
use crate::model::{Account, Snapshot};
use crate::switcher;

/// State carried from one [`decide`] call to the next by [`run`]. Everything
/// here is plain data — no I/O, no interior mutability — so tests can
/// construct any point in the state machine directly without simulating the
/// ticks that would normally produce it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LegacyDaemonState {
    /// Epoch seconds of the last completed switch, or `None` if none yet
    /// this run.
    pub last_switch_at: Option<f64>,
    /// The account most recently switched *away* from — the hysteresis
    /// target (rule 3).
    pub last_switch_from: Option<u32>,
    /// Where that switch landed. Rule 3 ends once the user moves on by hand.
    pub last_switch_to: Option<u32>,
    /// Consecutive ticks (through and including the one about to be
    /// decided) where the active account's usage has been unreadable.
    /// [`run`] updates this via [`next_unhealthy_ticks`] before calling
    /// [`decide`] each tick.
    pub unhealthy_ticks: u32,
    /// A switch decided but not yet carried out — the in-progress grace
    /// countdown (rule 6).
    pub pending: Option<LegacyPendingSwitch>,
}

/// A switch [`decide`] has committed to but is still counting down before
/// performing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LegacyPendingSwitch {
    pub from: u32,
    pub to: u32,
    /// Epoch seconds when this countdown started.
    pub decided_at: f64,
}

/// What [`decide`] recommends this tick. Carries no side effects of its own
/// — [`run`] is what turns a `Switch` into an actual call to
/// [`crate::switcher::switch_to`], gated by
/// [`PollerConfig::auto_switch_enabled`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum LegacyDecision {
    /// Nothing to do this tick.
    Hold,
    /// A switch to `account` has been decided and is counting down;
    /// `seconds_left` is how much of `grace_seconds` remains.
    Warn { account: u32, seconds_left: f64 },
    /// Perform the switch now (grace has elapsed, or `grace_seconds == 0`).
    Switch { from: u32, to: u32 },
    /// Every account that could plausibly be used is known to be at its
    /// limit. `earliest_reset` is the RFC 3339 timestamp of the soonest
    /// moment any of them recovers, when provable.
    Exhausted { earliest_reset: Option<String> },
}

/// Advance the unhealthy-tick counter for *this* tick's observation.
/// Resets to 0 the moment usage is readable again — a single good reading
/// clears the streak, matching upstream's `_unhealthy_ticks = 0` on any
/// known headroom.
pub fn next_unhealthy_ticks(previous: u32, active_usage_known_this_tick: bool) -> u32 {
    if active_usage_known_this_tick {
        0
    } else {
        previous.saturating_add(1)
    }
}

/// cswap's `at-limit` and `failover`: the account in use is empty or can't be
/// read, so neither the cooldown nor rule 3 may keep Claude on it.
pub(super) fn must_leave(active: &Account) -> bool {
    active.headroom().is_none_or(|left| left <= 0.0)
}

/// Rule 3 (hysteresis), scoped to exactly the account named by
/// `state.last_switch_from`. Every other account — including one with
/// unknown usage — is unaffected: rule 1 (unknown is never auto-skipped) is
/// about candidate selection in general, and this is a narrower, different
/// exclusion (anti-flap on the one account just vacated), not a
/// reinterpretation of "unknown" as disqualifying.
fn hysteresis_ok(
    account: &Account,
    active: Option<&Account>,
    state: &LegacyDaemonState,
    config: &PollerConfig,
) -> bool {
    if state
        .last_switch_to
        .is_some_and(|to| Some(to) != active.map(|a| a.number))
    {
        return true;
    }
    // Leaving an account that is empty or can't be read is never flapping.
    if active.is_some_and(must_leave) {
        return true;
    }
    // An API account is only ever chosen once every subscription is spent,
    // so there is no flapping to damp.
    if state.last_switch_from != Some(account.number) || account.is_pay_as_you_go() {
        return true;
    }
    let floor = config.threshold - config.hysteresis_pct;
    matches!(account.headroom(), Some(h) if (100.0 - h) <= floor)
}

/// cswap's landing rule: move to an account below the switch line or, when
/// there is none, to one with clearly more left than the active account.
fn worth_moving_to(account: &Account, active_headroom: Option<f64>, config: &PollerConfig) -> bool {
    let (Some(active), Some(left)) = (active_headroom, account.headroom()) else {
        return true;
    };
    active <= 0.0 || 100.0 - left < config.threshold || left - active >= config.hysteresis_pct
}

/// `(pct, resets_at)` for every window that limits `account`, for the
/// exhaustion/recovery math below: the same windows as
/// [`crate::model::Account::binding_windows`].
pub(super) fn account_reset_windows(account: &Account) -> Vec<(f64, Option<&str>)> {
    let mut out = Vec::new();
    if let Some(usage) = &account.usage {
        if let Some(w) = &usage.five_hour {
            out.push((w.pct, w.resets_at.as_deref()));
        }
        if let Some(w) = &usage.seven_day {
            out.push((w.pct, w.resets_at.as_deref()));
        }
        for w in usage.limiting_scoped() {
            out.push((w.pct, w.resets_at.as_deref()));
        }
        // Enterprise accounts are gated by the spend cap and nothing else, so
        // omitting it made them look permanently unblocked — never exhausted,
        // and never recovering, because they never appeared to hit anything.
        if let Some(sp) = usage.limiting_spend() {
            out.push((sp.pct, sp.resets_at.as_deref()));
        }
    }
    out
}

pub(super) fn parse_rfc3339_epoch(s: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|dt| dt.timestamp())
}

/// Epoch when `account` becomes usable again — the *latest* reset among its
/// `>= 100%` windows (it isn't usable until every blocking window clears) —
/// or `None` when the account isn't blocked at all, or when it is blocked by
/// a window with no (or unparseable) reset time, which makes the recovery
/// instant unprovable. Mirrors `AutoSwitchEngine._earliest_recovery`'s
/// per-account step.
fn account_recovery_ts(account: &Account) -> Option<i64> {
    let mut latest: Option<i64> = None;
    let mut any_blocking = false;
    for (pct, resets_at) in account_reset_windows(account) {
        if pct >= 100.0 {
            any_blocking = true;
            let ts = resets_at.and_then(parse_rfc3339_epoch)?;
            latest = Some(latest.map_or(ts, |l| l.max(ts)));
        }
    }
    if !any_blocking {
        return None;
    }
    latest
}

/// The earliest moment any of `accounts` becomes usable again, or `None`
/// when that can't be proven (any one of them blocked with an unknown reset
/// makes the whole answer unprovable — see [`account_recovery_ts`]).
fn earliest_recovery_ts(accounts: &[&Account]) -> Option<i64> {
    let mut earliest: Option<i64> = None;
    for account in accounts {
        let ts = account_recovery_ts(account)?;
        earliest = Some(earliest.map_or(ts, |e| e.min(ts)));
    }
    earliest
}

/// The pure decision core. See the module doc comment for the full rule
/// list; in short:
///
/// - No active account → [`LegacyDecision::Hold`] (nothing to warn about or
///   switch away from).
/// - The active account's binding utilisation below `threshold` (and
///   readable) → [`LegacyDecision::Hold`].
/// - Unreadable active usage only triggers failover after
///   `config.unhealthy_ticks` consecutive ticks (`state.unhealthy_ticks`,
///   which [`run`] updates via [`next_unhealthy_ticks`] *before* calling
///   this) — one blip never ejects the active account.
/// - A switch is needed but the last one was within `cooldown_seconds` →
///   [`LegacyDecision::Hold`] (rule 2), unless [`must_leave`].
/// - Candidates are ranked by `config.strategy` via
///   [`crate::switcher::pick_target`] (which already never treats unknown
///   usage as zero — rule 1), after excluding the hysteresis-blocked
///   account (rule 3, [`hysteresis_ok`]).
/// - A candidate found: counts down via [`LegacyDecision::Warn`] for
///   `grace_seconds`, then [`LegacyDecision::Switch`] (rule 6). `state.pending`
///   carries the countdown's start time across ticks; a different target
///   winning mid-countdown restarts the countdown for the new target rather
///   than inheriting the old elapsed time.
/// - No candidate found: [`LegacyDecision::Exhausted`] only when every account
///   that could plausibly be used (the active one, plus every account
///   [`crate::model::Account::is_switchable`] would allow) is *known* to be
///   at its limit — an unknown reading anywhere means "not yet", never
///   "give up" (rule 4). Otherwise [`LegacyDecision::Hold`] — blocked this tick,
///   but not proven stuck.
///
/// `now` is epoch seconds, passed in rather than read from a clock so this
/// function is fully deterministic and needs no fixture beyond its
/// arguments.
pub fn decide(
    snapshot: &Snapshot,
    config: &PollerConfig,
    state: &LegacyDaemonState,
    now: f64,
) -> LegacyDecision {
    let Some(active) = snapshot.active_account() else {
        return LegacyDecision::Hold;
    };
    let active_number = active.number;
    let active_headroom = active.headroom();

    let all_accounts: Vec<Account> = snapshot
        .environments
        .iter()
        .flat_map(|e| e.accounts.iter().cloned())
        .collect();

    // On an API account the only reason to move is to stop paying: leave as
    // soon as a subscription has quota again, or when the credit runs out.
    if active.is_pay_as_you_go() {
        let target = switcher::pick_target(&all_accounts, config.strategy)
            .filter(|target| !target.is_pay_as_you_go());
        return match target {
            Some(target) => LegacyDecision::Switch {
                from: active_number,
                to: target.number,
            },
            None => LegacyDecision::Hold,
        };
    }

    let need_switch = match active_headroom {
        Some(h) => 100.0 - h >= config.threshold,
        None => state.unhealthy_ticks >= config.unhealthy_ticks,
    };
    if !need_switch {
        return LegacyDecision::Hold;
    }

    // Rule 2: cooldown, except when the active account has to be left.
    if let Some(last) = state.last_switch_at.filter(|_| !must_leave(active)) {
        if now - last < config.cooldown_seconds {
            return LegacyDecision::Hold;
        }
    }

    // Rule 3: hysteresis pre-filter, scoped to `last_switch_from` only.
    let candidates: Vec<Account> = all_accounts
        .iter()
        .filter(|a| hysteresis_ok(a, Some(active), state, config))
        .filter(|a| a.active || worth_moving_to(a, active_headroom, config))
        .cloned()
        .collect();

    // Rule 1 lives in `pick_target`/`Account::headroom`: unknown usage is
    // never treated as zero and never auto-skipped.
    if let Some(target) = switcher::pick_target(&candidates, config.strategy) {
        let to = target.number;

        if config.grace_seconds <= 0.0 {
            return LegacyDecision::Switch {
                from: active_number,
                to,
            };
        }

        return match &state.pending {
            Some(p) if p.to == to => {
                let elapsed = (now - p.decided_at).max(0.0);
                if elapsed >= config.grace_seconds {
                    LegacyDecision::Switch {
                        from: p.from,
                        to: p.to,
                    }
                } else {
                    LegacyDecision::Warn {
                        account: to,
                        seconds_left: config.grace_seconds - elapsed,
                    }
                }
            }
            // No countdown in progress, or it was counting down for a
            // different target — (re)start the countdown fresh.
            _ => LegacyDecision::Warn {
                account: to,
                seconds_left: config.grace_seconds,
            },
        };
    }

    // Rule 4: no viable candidate. Only declare Exhausted when every
    // account that could plausibly be used — the active one, plus every
    // manually switchable account, hysteresis exclusion NOT applied
    // here (a healthy-but-hysteresis-blocked account means we are merely
    // blocked this tick, not stuck) — is *known* to be at its limit.
    let relevant: Vec<&Account> = all_accounts
        .iter()
        .filter(|a| (a.active || a.is_switchable()) && !a.is_pay_as_you_go())
        .collect();
    let any_unknown = relevant.iter().any(|a| a.headroom().is_none());
    let all_at_limit = !relevant.is_empty()
        && !any_unknown
        && relevant
            .iter()
            .all(|a| matches!(a.headroom(), Some(h) if h <= 0.0));

    if all_at_limit {
        let earliest_reset = earliest_recovery_ts(&relevant)
            .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0))
            .map(|dt| dt.to_rfc3339());
        LegacyDecision::Exhausted { earliest_reset }
    } else {
        LegacyDecision::Hold
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_fixtures::{account, cfg, snapshot, T0};
    use super::*;
    use crate::switcher::Strategy;

    // -- basic hold / no-active-account ----------------------------------------

    #[test]
    fn hold_when_no_active_account() {
        let snap = snapshot(vec![account(1, false, Some(10.0), None)]);
        let decision = decide(&snap, &cfg(), &LegacyDaemonState::default(), T0);
        assert_eq!(decision, LegacyDecision::Hold);
    }

    #[test]
    fn hold_when_active_usage_below_threshold() {
        let snap = snapshot(vec![
            account(1, true, Some(50.0), None),
            account(2, false, Some(10.0), None),
        ]);
        let decision = decide(&snap, &cfg(), &LegacyDaemonState::default(), T0);
        assert_eq!(decision, LegacyDecision::Hold);
    }

    #[test]
    fn hold_when_active_usage_unknown_and_under_the_unhealthy_tick_count() {
        let snap = snapshot(vec![
            account(1, true, None, None),
            account(2, false, Some(10.0), None),
        ]);
        let config = cfg();
        let state = LegacyDaemonState {
            unhealthy_ticks: config.unhealthy_ticks - 1,
            ..Default::default()
        };
        assert_eq!(decide(&snap, &config, &state, T0), LegacyDecision::Hold);
    }

    // -- rule 1: unknown usage is never auto-skipped or treated as zero -------

    #[test]
    fn unknown_usage_candidate_is_not_chosen_over_a_known_one() {
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),  // active, over threshold
            account(2, false, None, None),       // unknown usage — must not win by default
            account(3, false, Some(20.0), None), // headroom 80 — the real winner
        ]);
        let decision = decide(&snap, &cfg(), &LegacyDaemonState::default(), T0);
        assert_eq!(decision, LegacyDecision::Switch { from: 1, to: 3 });
    }

    #[test]
    fn unknown_usage_active_account_triggers_failover_after_enough_unhealthy_ticks() {
        let snap = snapshot(vec![
            account(1, true, None, None),
            account(2, false, Some(20.0), None),
        ]);
        let config = cfg();
        let state = LegacyDaemonState {
            unhealthy_ticks: config.unhealthy_ticks,
            ..Default::default()
        };
        assert_eq!(
            decide(&snap, &config, &state, T0),
            LegacyDecision::Switch { from: 1, to: 2 }
        );
    }

    #[test]
    fn unknown_only_candidates_hold_rather_than_pick_or_declare_exhausted() {
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, None, None),
            account(3, false, None, None),
        ]);
        // No known-headroom candidate exists, but not everyone is *known*
        // to be at their limit either — this must never resolve to
        // Exhausted (that would be a false "give up").
        assert_eq!(
            decide(&snap, &cfg(), &LegacyDaemonState::default(), T0),
            LegacyDecision::Hold
        );
    }

    // -- rule 2: cooldown -------------------------------------------------------

    #[test]
    fn cooldown_blocks_a_switch_within_the_window() {
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None),
        ]);
        let config = cfg();
        let state = LegacyDaemonState {
            last_switch_at: Some(T0 - 10.0),
            ..Default::default()
        };
        assert_eq!(decide(&snap, &config, &state, T0), LegacyDecision::Hold);
    }

    #[test]
    fn cooldown_expires_and_allows_the_switch() {
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None),
        ]);
        let config = cfg();
        let state = LegacyDaemonState {
            last_switch_at: Some(T0 - config.cooldown_seconds - 1.0),
            ..Default::default()
        };
        assert_eq!(
            decide(&snap, &config, &state, T0),
            LegacyDecision::Switch { from: 1, to: 2 }
        );
    }

    #[test]
    fn cooldown_boundary_is_exclusive() {
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None),
        ]);
        let config = cfg();
        // Exactly cooldown_seconds ago: no longer "within" the window.
        let state = LegacyDaemonState {
            last_switch_at: Some(T0 - config.cooldown_seconds),
            ..Default::default()
        };
        assert_eq!(
            decide(&snap, &config, &state, T0),
            LegacyDecision::Switch { from: 1, to: 2 }
        );
    }

    // -- rule 3: hysteresis ------------------------------------------------------

    #[test]
    fn hysteresis_blocks_switching_back_to_the_account_just_left() {
        let config = cfg(); // threshold 90, hysteresis 10 -> floor 80
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(85.0), None), // utilisation 85 > floor 80: still blocked
            account(3, false, Some(50.0), None), // headroom 50 — should win instead
        ]);
        let state = LegacyDaemonState {
            last_switch_from: Some(2),
            ..Default::default()
        };
        assert_eq!(
            decide(&snap, &config, &state, T0),
            LegacyDecision::Switch { from: 1, to: 3 }
        );
    }

    #[test]
    fn hysteresis_releases_once_dropped_far_enough_below_threshold() {
        let config = cfg();
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(75.0), None), // utilisation 75 <= floor 80: eligible again
        ]);
        let state = LegacyDaemonState {
            last_switch_from: Some(2),
            ..Default::default()
        };
        assert_eq!(
            decide(&snap, &config, &state, T0),
            LegacyDecision::Switch { from: 1, to: 2 }
        );
    }

    #[test]
    fn hysteresis_does_not_affect_unrelated_accounts_with_unknown_usage() {
        let config = cfg();
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(85.0), None), // still hysteresis-blocked
            account(3, false, None, None),       // unrelated, unknown — fine to remain eligible
        ]);
        let state = LegacyDaemonState {
            last_switch_from: Some(2),
            ..Default::default()
        };
        // Only account 3 is left after excluding 2, but its usage is
        // unknown, so pick_target can't prove it's the best target either —
        // this must stay Hold, not Exhausted (rule 4/1 interaction) and
        // must never silently re-pick account 2.
        assert_eq!(decide(&snap, &config, &state, T0), LegacyDecision::Hold);
    }

    #[test]
    fn hysteresis_blocked_account_with_headroom_prevents_a_false_exhausted() {
        let config = cfg();
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(85.0), None), // hysteresis-blocked, but has real headroom
        ]);
        let state = LegacyDaemonState {
            last_switch_from: Some(2),
            ..Default::default()
        };
        // Not a valid *target* this tick, but the situation is not
        // exhausted — a real option exists, just temporarily blocked.
        assert_eq!(decide(&snap, &config, &state, T0), LegacyDecision::Hold);
    }

    // -- rule 4: all-exhausted ----------------------------------------------------

    #[test]
    fn exhausted_when_every_relevant_account_is_known_to_be_at_its_limit() {
        let snap = snapshot(vec![
            account(1, true, Some(100.0), Some("2026-08-01T00:00:00Z")),
            account(2, false, Some(100.0), Some("2026-08-02T00:00:00Z")),
        ]);
        let decision = decide(&snap, &cfg(), &LegacyDaemonState::default(), T0);
        assert_eq!(
            decision,
            LegacyDecision::Exhausted {
                earliest_reset: Some("2026-08-01T00:00:00+00:00".to_string())
            }
        );
    }

    #[test]
    fn exhausted_reset_is_none_when_unprovable() {
        let snap = snapshot(vec![
            account(1, true, Some(100.0), None), // at limit, no reset time known
            account(2, false, Some(100.0), Some("2026-08-02T00:00:00Z")),
        ]);
        let decision = decide(&snap, &cfg(), &LegacyDaemonState::default(), T0);
        assert_eq!(
            decision,
            LegacyDecision::Exhausted {
                earliest_reset: None
            }
        );
    }

    #[test]
    fn not_exhausted_while_any_relevant_account_usage_is_unknown() {
        let snap = snapshot(vec![
            account(1, true, Some(100.0), Some("2026-08-01T00:00:00Z")),
            account(2, false, None, None), // unknown — can't prove it's also at its limit
        ]);
        assert_eq!(
            decide(&snap, &cfg(), &LegacyDaemonState::default(), T0),
            LegacyDecision::Hold
        );
    }

    #[test]
    fn never_spins_repeated_ticks_on_a_fully_exhausted_state_stay_exhausted() {
        let snap = snapshot(vec![
            account(1, true, Some(100.0), Some("2026-08-01T00:00:00Z")),
            account(2, false, Some(100.0), Some("2026-08-02T00:00:00Z")),
        ]);
        let config = cfg();
        let mut state = LegacyDaemonState::default();
        for tick in 0..5 {
            let decision = decide(&snap, &config, &state, T0 + tick as f64 * 60.0);
            assert!(
                matches!(decision, LegacyDecision::Exhausted { .. }),
                "tick {tick} was {decision:?}"
            );
            state.pending = None; // what `run` would do after an Exhausted tick
        }
    }

    // -- rule 5: unhealthy ticks ---------------------------------------------------

    #[test]
    fn unhealthy_tick_counter_resets_on_a_known_reading() {
        assert_eq!(next_unhealthy_ticks(2, true), 0);
        assert_eq!(next_unhealthy_ticks(0, false), 1);
        assert_eq!(next_unhealthy_ticks(2, false), 3);
    }

    #[test]
    fn failover_does_not_trigger_before_the_configured_tick_count() {
        let snap = snapshot(vec![
            account(1, true, None, None),
            account(2, false, Some(10.0), None),
        ]);
        let config = PollerConfig {
            unhealthy_ticks: 3,
            ..cfg()
        };
        for n in 0..config.unhealthy_ticks {
            let state = LegacyDaemonState {
                unhealthy_ticks: n,
                ..Default::default()
            };
            assert_eq!(
                decide(&snap, &config, &state, T0),
                LegacyDecision::Hold,
                "unhealthy_ticks={n}"
            );
        }
        let state = LegacyDaemonState {
            unhealthy_ticks: config.unhealthy_ticks,
            ..Default::default()
        };
        assert_eq!(
            decide(&snap, &config, &state, T0),
            LegacyDecision::Switch { from: 1, to: 2 }
        );
    }

    // -- rule 6: grace countdown ----------------------------------------------------

    #[test]
    fn grace_zero_switches_on_the_same_tick() {
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None),
        ]);
        let config = PollerConfig {
            grace_seconds: 0.0,
            ..PollerConfig::default()
        };
        assert_eq!(
            decide(&snap, &config, &LegacyDaemonState::default(), T0),
            LegacyDecision::Switch { from: 1, to: 2 }
        );
    }

    #[test]
    fn grace_warns_first_then_switches_once_elapsed() {
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None),
        ]);
        let config = PollerConfig {
            grace_seconds: 60.0,
            ..PollerConfig::default()
        };

        // Tick 1: nothing pending yet -> full countdown starts.
        let decision = decide(&snap, &config, &LegacyDaemonState::default(), T0);
        assert_eq!(
            decision,
            LegacyDecision::Warn {
                account: 2,
                seconds_left: 60.0
            }
        );

        // Caller records the pending countdown (mirrors what `run` does).
        let state = LegacyDaemonState {
            pending: Some(LegacyPendingSwitch {
                from: 1,
                to: 2,
                decided_at: T0,
            }),
            ..Default::default()
        };

        // Tick 2, 30s later: half the countdown remains.
        let decision = decide(&snap, &config, &state, T0 + 30.0);
        assert_eq!(
            decision,
            LegacyDecision::Warn {
                account: 2,
                seconds_left: 30.0
            }
        );

        // Tick 3, grace fully elapsed: switch.
        let decision = decide(&snap, &config, &state, T0 + 60.0);
        assert_eq!(decision, LegacyDecision::Switch { from: 1, to: 2 });

        // Comfortably past grace: still switches (not stuck waiting for an
        // exact tick boundary).
        let decision = decide(&snap, &config, &state, T0 + 120.0);
        assert_eq!(decision, LegacyDecision::Switch { from: 1, to: 2 });
    }

    #[test]
    fn grace_countdown_restarts_when_the_target_changes_mid_countdown() {
        let config = PollerConfig {
            grace_seconds: 60.0,
            ..PollerConfig::default()
        };
        // Initially account 3 has the most headroom.
        let snap1 = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(50.0), None),
            account(3, false, Some(10.0), None), // headroom 90 — best
        ]);
        let decision = decide(&snap1, &config, &LegacyDaemonState::default(), T0);
        assert_eq!(
            decision,
            LegacyDecision::Warn {
                account: 3,
                seconds_left: 60.0
            }
        );

        let pending = LegacyPendingSwitch {
            from: 1,
            to: 3,
            decided_at: T0,
        };
        let state = LegacyDaemonState {
            pending: Some(pending),
            ..Default::default()
        };

        // Now account 2 pulls ahead before the countdown finished.
        let snap2 = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(5.0), None), // headroom 95 — new best
            account(3, false, Some(10.0), None),
        ]);
        let decision = decide(&snap2, &config, &state, T0 + 40.0);
        // Restarts at the full grace period for the new target, not
        // inheriting the old target's elapsed time.
        assert_eq!(
            decision,
            LegacyDecision::Warn {
                account: 2,
                seconds_left: 60.0
            }
        );
    }

    #[test]
    fn hold_after_recovery_cancels_an_in_progress_warn() {
        // The `run` loop clears `state.pending` whenever `decide` returns
        // Hold; this test documents/exercises the decide()-side half of
        // that contract: once utilisation drops back under threshold,
        // decide() itself no longer asks for a Warn/Switch regardless of
        // what was pending.
        let config = PollerConfig {
            grace_seconds: 60.0,
            ..PollerConfig::default()
        };
        let pending = LegacyPendingSwitch {
            from: 1,
            to: 2,
            decided_at: T0,
        };
        let state = LegacyDaemonState {
            pending: Some(pending),
            ..Default::default()
        };

        let recovered = snapshot(vec![
            account(1, true, Some(40.0), None),
            account(2, false, Some(10.0), None),
        ]);
        assert_eq!(
            decide(&recovered, &config, &state, T0 + 10.0),
            LegacyDecision::Hold
        );
    }

    // -- strategy pass-through -------------------------------------------------------

    #[test]
    fn decide_honours_the_configured_strategy() {
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None), // first in order, headroom 90
            account(3, false, Some(5.0), None),  // more headroom (95), but not first
        ]);
        let config = PollerConfig {
            grace_seconds: 0.0,
            strategy: Strategy::NextAvailable,
            ..PollerConfig::default()
        };
        assert_eq!(
            decide(&snap, &config, &LegacyDaemonState::default(), T0),
            LegacyDecision::Switch { from: 1, to: 2 }
        );

        let config = PollerConfig {
            grace_seconds: 0.0,
            strategy: Strategy::MostHeadroom,
            ..PollerConfig::default()
        };
        assert_eq!(
            decide(&snap, &config, &LegacyDaemonState::default(), T0),
            LegacyDecision::Switch { from: 1, to: 3 }
        );
    }

    // -- disabled/re-login accounts never targeted or counted ------------------------

    #[test]
    fn disabled_and_relogin_accounts_are_ignored_for_targeting_and_exhaustion() {
        let mut disabled = account(2, false, Some(0.0), None);
        disabled.usage_status = crate::model::UsageStatus::Disabled;
        let mut dead = account(3, false, Some(0.0), None);
        dead.usage_status = crate::model::UsageStatus::ReloginRequired;
        let snap = snapshot(vec![
            account(1, true, Some(100.0), Some("2026-08-01T00:00:00Z")),
            disabled,
            dead,
        ]);
        // Only the active account is "relevant" (the disabled one is
        // excluded from is_switchable), and it's known at-limit with a
        // reset time -> Exhausted, not blocked forever by the disabled seat.
        let decision = decide(&snap, &cfg(), &LegacyDaemonState::default(), T0);
        assert_eq!(
            decision,
            LegacyDecision::Exhausted {
                earliest_reset: Some("2026-08-01T00:00:00+00:00".to_string())
            }
        );
    }
}
