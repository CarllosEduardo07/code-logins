//! Cadence policy for the `/api/oauth/usage` endpoint — every number in one
//! place, ported faithfully from `claude_swap/poll_policy.py`.
//!
//! # Why this exists: the endpoint has a per-token budget
//!
//! The endpoint enforces a per-access-token budget on non-first-party
//! clients: a **rolling ~60-minute window of ~28-30 requests per token**
//! (measured against the real endpoint, two runs: a rested token admitted 30
//! requests before the first HTTP 429; the post-drain 429 oscillation ended
//! exactly when the drain burst aged 60 minutes; steady 1-request/180s
//! polling then ran 96 minutes with zero 429s). It is **not** a bucket with
//! a refill rate — capacity returns only as old requests age out of the
//! trailing hour, so a burst saturates the token for up to a full hour, and
//! pausing does not restore headroom early. The exact edge algorithm is
//! undocumented and Anthropic can retune it, so the constants below lean
//! only on the robust parts: a sustained rate safely under the cap, and an
//! ~hour recovery horizon. Target: an **average of at most ~1
//! request/3 minutes per token** (20/hour vs. the ~28-30/hour cap), leaving
//! headroom for manual commands and the bounded urgent mode below.
//!
//! Every account has its own token, so this budget applies per account, not
//! per machine — but [`crate::switcher::read_snapshot`] fetches every
//! account in one call (see the module doc comment), so in *this* port the
//! floor below effectively governs the tightest of every account's budgets
//! at once: one snapshot fetch spends one request against N tokens
//! simultaneously, so N never changes the sustainable cadence, only the
//! tightest single account does.

/// Normal cadence floor: movement can halve an interval down to this,
/// never below. ~1 request/3 minutes per token, well under the ~28-30/
/// hour saturation point.
pub const MIN_INTERVAL_S: f64 = 180.0;

/// The baseline cadence the daemon starts from.
///
/// This used to be a user-facing setting ("Check usage at most every…").
/// It is fixed here instead, because the range a user could safely pick
/// from was never actually theirs to choose: anything below
/// [`MIN_INTERVAL_S`] was silently overridden by this module, and anything
/// above it was immediately overruled in the other direction by the
/// adaptive logic below, which tightens on movement and backs off when
/// nothing is happening. A control whose value is discarded at both ends
/// is a lie about who is in charge.
///
/// 300s: comfortably above the measured 180s floor rather than sitting on
/// it, and the same cadence the Claude Code status-line tools use against
/// this identical endpoint, so the number means the same thing here as it
/// does elsewhere in the ecosystem.
///
/// Users who want a fresher reading press Refresh, which is bounded
/// separately by `commands::MANUAL_REFRESH_COOLDOWN`.
pub const DEFAULT_INTERVAL_S: f64 = 300.0;

/// Urgent mode: the active account, within [`ESCALATION_MARGIN_PCT`] of
/// the switch threshold, with movement observed this tick (i.e.
/// actually burning toward the limit). Bounded by construction: either
/// the threshold is crossed (the engine switches away) or the movement
/// stops (the next tick decays back to [`MIN_INTERVAL_S`]).
pub const URGENT_INTERVAL_S: f64 = 60.0;

/// Decay ceiling for an account whose usage is not moving.
pub const ACTIVE_MAX_INTERVAL_S: f64 = 300.0;

/// The longest wait while an account is at its limit. Not until its reset:
/// quota can come back early, and this one timer also reads every other
/// account.
pub const EXHAUSTED_INTERVAL_S: f64 = 600.0;

/// Default interval for a not-yet-measured account.
pub const CANDIDATE_DEFAULT_INTERVAL_S: f64 = 300.0;

/// A window whose binding pct moved at least this much between polls is
/// being consumed somewhere (this machine, another PC, session mode) →
/// tighten; an unmoved one backs off toward its ceiling.
pub const MOVEMENT_DELTA_PCT: f64 = 1.0;

/// ±fraction applied to each scheduled interval so independent poll
/// loops (this daemon, a `cswap` CLI on the same machine, ...) drift
/// apart instead of fetching in lockstep.
pub const JITTER_FRAC: f64 = 0.1;

/// AIMD floor for the first observed 429: probe no more often than this
/// once any 429 has been seen recently, so capacity aging out of the
/// trailing hour (up to ~30/hour) outpaces the probing.
pub const POST_429_MIN_INTERVAL_S: f64 = 360.0;

/// AIMD multiplicative-increase factor applied to the previous interval
/// while 429s keep recurring on this token.
pub const POST_429_BACKOFF_MULT: f64 = 1.5;

/// AIMD ceiling — wider than the normal ceiling so a contended token
/// (shared across several machines with no coordination between them)
/// gets fair-shared by reaction alone.
pub const POST_429_MAX_INTERVAL_S: f64 = 1800.0;

/// The engine escalates to urgent cadence when the active account is
/// within this margin of the switch threshold.
pub const ESCALATION_MARGIN_PCT: f64 = 15.0;

/// Never schedule a poll later than a known window reset (+ slack):
/// stored usage is obsolete the moment the window rolls over.
pub const RESET_SLACK_S: f64 = 60.0;

/// Inputs to [`plan_after_fetch`] for one just-completed fetch.
#[derive(Debug, Clone, Copy)]
pub struct FetchOutcome {
    /// The interval this fetch was scheduled under, or `None` on the
    /// very first fetch (falls back to [`MIN_INTERVAL_S`] /
    /// [`CANDIDATE_DEFAULT_INTERVAL_S`]).
    pub prev_interval_s: Option<f64>,
    /// Binding utilisation (0..=100) as of the *previous* fetch, or
    /// `None` if unknown.
    pub prev_binding_pct: Option<f64>,
    /// Binding utilisation as of *this* fetch, or `None` if unknown.
    pub new_binding_pct: Option<f64>,
    /// Whether this fetch was for the account currently in use. This
    /// port only ever calls this with `true` — see the module doc
    /// comment for why there is no separate "candidate" schedule here.
    pub is_active: bool,
    /// The configured switch threshold (0..=100), for urgent-mode
    /// escalation.
    pub threshold: f64,
    /// Whether any account's fetch showed evidence of a 429 within
    /// [`RECENT_429_WINDOW_S`] — for the exact 3600s window this
    /// constant names, callers track "was there a 429 recently" over
    /// time themselves and pass the boolean in.
    pub recent_429: bool,
    /// Whether *this* fetch was refused. Only a refusal widens the cadence.
    pub refused: bool,
}

/// `(next_poll_at, interval_s)` for a just-completed fetch. `now`,
/// `jitter_sample` (expected uniform in `[0, 1)`), and the two resolved
/// reset timestamps (already computed by the caller from whatever usage
/// windows it has) are all explicit parameters rather than read from a
/// clock or an RNG, so this stays a pure, exhaustively testable
/// function — mirrors `plan_after_fetch` in the Python source.
///
/// Movement (binding pct changed ≥ [`MOVEMENT_DELTA_PCT`] since the
/// previous fetch) halves the interval, floored at [`MIN_INTERVAL_S`] —
/// or drops to [`URGENT_INTERVAL_S`] when active and moving inside the
/// escalation band. No movement backs off ×1.5 toward the ceiling;
/// unknown utilisation uses the default. A recent 429 floors the
/// cadence at [`POST_429_MIN_INTERVAL_S`]; each further refusal grows it
/// toward [`POST_429_MAX_INTERVAL_S`] and each fetch that gets through
/// halves it again. The scheduled time gets
/// [`JITTER_FRAC`] noise, is never later than the next known window
/// reset (+ [`RESET_SLACK_S`]), and a known-at-limit account skips
/// straight to the reset that frees it (the learned interval is kept
/// for its return).
pub fn plan_after_fetch(
    outcome: &FetchOutcome,
    now: f64,
    jitter_sample: f64,
    earliest_future_reset_ts: Option<f64>,
    limiting_reset_ts: Option<f64>,
) -> (f64, f64) {
    let default = if outcome.is_active {
        MIN_INTERVAL_S
    } else {
        CANDIDATE_DEFAULT_INTERVAL_S
    };
    let ceiling = ACTIVE_MAX_INTERVAL_S;
    let base = outcome.prev_interval_s.unwrap_or(default);

    let (moving, mut interval) = match (outcome.prev_binding_pct, outcome.new_binding_pct) {
        (Some(prev), Some(new)) if (new - prev).abs() >= MOVEMENT_DELTA_PCT => {
            (true, (base / 2.0).max(MIN_INTERVAL_S))
        }
        (Some(_), Some(_)) => (false, (base * 1.5).max(MIN_INTERVAL_S).min(ceiling)),
        _ => (false, default),
    };

    if outcome.is_active
        && moving
        && !outcome.recent_429
        && matches!(outcome.new_binding_pct, Some(p) if p >= outcome.threshold - ESCALATION_MARGIN_PCT)
    {
        interval = URGENT_INTERVAL_S;
    }

    if outcome.recent_429 {
        let backed_off = if outcome.refused {
            base * POST_429_BACKOFF_MULT
        } else {
            base / 2.0
        };
        interval = interval
            .max(backed_off)
            .clamp(POST_429_MIN_INTERVAL_S, POST_429_MAX_INTERVAL_S);
    }

    let jitter = 1.0 + JITTER_FRAC * (2.0 * jitter_sample - 1.0);
    let mut next_poll = now + interval * jitter;

    let at_limit_known = matches!(outcome.new_binding_pct, Some(p) if p >= 100.0);
    if at_limit_known {
        if let Some(reset_ts) = limiting_reset_ts {
            if reset_ts > next_poll {
                next_poll = reset_ts + RESET_SLACK_S;
            }
        }
    } else if let Some(reset_ts) = earliest_future_reset_ts {
        next_poll = next_poll.min(reset_ts + RESET_SLACK_S);
    }

    (next_poll, interval)
}

/// Inputs to [`sleep_before_next_poll`], all in seconds from now.
#[derive(Debug, Clone, Copy)]
pub struct SleepPlan {
    /// The wait [`plan_after_fetch`] or the exhausted state asked for.
    pub wanted_s: f64,
    /// The learned interval.
    pub interval_s: f64,
    /// Nobody is looking and the switch line is far: keep it slow.
    pub quiet: bool,
    /// Until the first limit of any account refills, when one is known.
    pub until_reset_s: Option<f64>,
    /// What is left of a backoff after a 429.
    pub backoff_s: f64,
}

/// How long the loop sleeps before it reads usage again.
///
/// A reset overrides every reason to wait longer, because from then on the
/// figures on screen describe a window that is over. Only a backoff overrides
/// the reset: asking during one is refused and shows nothing new.
pub fn sleep_before_next_poll(plan: SleepPlan) -> f64 {
    let mut sleep_s = plan.wanted_s.min(plan.interval_s.max(EXHAUSTED_INTERVAL_S));
    if plan.quiet {
        sleep_s = sleep_s.max(ACTIVE_MAX_INTERVAL_S);
    }
    if let Some(until_reset_s) = plan.until_reset_s {
        sleep_s = sleep_s.min(until_reset_s + RESET_SLACK_S);
    }
    sleep_s.max(plan.backoff_s).max(0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> SleepPlan {
        SleepPlan {
            wanted_s: 300.0,
            interval_s: 300.0,
            quiet: false,
            until_reset_s: None,
            backoff_s: 0.0,
        }
    }

    #[test]
    fn a_reset_ends_the_longest_backed_off_sleep() {
        // The reported failure: at the limit, backed off to half an hour, and
        // the 5-hour window renewed seven minutes into the sleep.
        let sleep = sleep_before_next_poll(SleepPlan {
            wanted_s: 1_800.0,
            interval_s: POST_429_MAX_INTERVAL_S,
            quiet: true,
            until_reset_s: Some(374.0),
            backoff_s: 360.0,
        });
        assert_eq!(sleep, 374.0 + RESET_SLACK_S);
    }

    #[test]
    fn a_backoff_outlasts_a_reset() {
        let sleep = sleep_before_next_poll(SleepPlan {
            until_reset_s: Some(10.0),
            backoff_s: 360.0,
            ..plan()
        });
        assert_eq!(sleep, 360.0);
    }

    #[test]
    fn a_distant_reset_changes_nothing() {
        let sleep = sleep_before_next_poll(SleepPlan {
            until_reset_s: Some(86_400.0),
            ..plan()
        });
        assert_eq!(sleep, 300.0);
    }

    #[test]
    fn quiet_slows_an_urgent_pace_and_the_exhausted_ceiling_still_holds() {
        let quiet = SleepPlan {
            wanted_s: URGENT_INTERVAL_S,
            quiet: true,
            ..plan()
        };
        assert_eq!(sleep_before_next_poll(quiet), ACTIVE_MAX_INTERVAL_S);
        let exhausted = SleepPlan {
            wanted_s: 9_000.0,
            ..plan()
        };
        assert_eq!(sleep_before_next_poll(exhausted), EXHAUSTED_INTERVAL_S);
    }

    #[test]
    fn a_fetch_that_gets_through_narrows_the_backed_off_cadence() {
        // One refusal used to keep widening the gap for an hour, through every
        // fetch that succeeded after it.
        let outcome = FetchOutcome {
            prev_interval_s: Some(POST_429_MAX_INTERVAL_S),
            recent_429: true,
            ..base_outcome()
        };
        let (_, interval) = plan_after_fetch(&outcome, 0.0, 0.5, None, None);
        assert_eq!(interval, POST_429_MAX_INTERVAL_S / 2.0);

        let settled = FetchOutcome {
            prev_interval_s: Some(POST_429_MIN_INTERVAL_S),
            ..outcome
        };
        let (_, interval) = plan_after_fetch(&settled, 0.0, 0.5, None, None);
        assert_eq!(interval, POST_429_MIN_INTERVAL_S);
    }

    fn base_outcome() -> FetchOutcome {
        FetchOutcome {
            prev_interval_s: Some(MIN_INTERVAL_S),
            prev_binding_pct: Some(50.0),
            new_binding_pct: Some(50.0),
            is_active: true,
            threshold: 90.0,
            recent_429: false,
            refused: false,
        }
    }

    #[test]
    fn no_movement_backs_off_by_half_again_capped_at_ceiling() {
        let outcome = FetchOutcome {
            prev_interval_s: Some(ACTIVE_MAX_INTERVAL_S),
            ..base_outcome()
        };
        let (_, interval) = plan_after_fetch(&outcome, 0.0, 0.5, None, None);
        assert_eq!(
            interval, ACTIVE_MAX_INTERVAL_S,
            "must not exceed the ceiling"
        );
    }

    #[test]
    fn movement_halves_the_interval_floored_at_min() {
        let outcome = FetchOutcome {
            prev_interval_s: Some(200.0),
            new_binding_pct: Some(55.0),
            ..base_outcome()
        };
        let (_, interval) = plan_after_fetch(&outcome, 0.0, 0.5, None, None);
        assert_eq!(interval, 100.0f64.max(MIN_INTERVAL_S));
    }

    #[test]
    fn movement_never_drops_below_the_floor() {
        let outcome = FetchOutcome {
            prev_interval_s: Some(MIN_INTERVAL_S),
            new_binding_pct: Some(55.0),
            ..base_outcome()
        };
        let (_, interval) = plan_after_fetch(&outcome, 0.0, 0.5, None, None);
        assert_eq!(interval, MIN_INTERVAL_S);
    }

    #[test]
    fn urgent_mode_when_active_moving_and_near_threshold() {
        let outcome = FetchOutcome {
            prev_interval_s: Some(200.0),
            prev_binding_pct: Some(74.0),
            new_binding_pct: Some(76.0), // within ESCALATION_MARGIN_PCT(15) of threshold 90
            ..base_outcome()
        };
        let (_, interval) = plan_after_fetch(&outcome, 0.0, 0.5, None, None);
        assert_eq!(interval, URGENT_INTERVAL_S);
    }

    #[test]
    fn urgent_mode_does_not_trigger_when_not_moving() {
        let outcome = FetchOutcome {
            prev_interval_s: Some(200.0),
            prev_binding_pct: Some(76.0),
            new_binding_pct: Some(76.0), // near threshold but unchanged
            ..base_outcome()
        };
        let (_, interval) = plan_after_fetch(&outcome, 0.0, 0.5, None, None);
        assert_ne!(interval, URGENT_INTERVAL_S);
    }

    #[test]
    fn recent_429_floors_the_interval_even_on_the_first_backoff() {
        let outcome = FetchOutcome {
            prev_interval_s: Some(MIN_INTERVAL_S),
            recent_429: true,
            ..base_outcome()
        };
        let (_, interval) = plan_after_fetch(&outcome, 0.0, 0.5, None, None);
        assert!(interval >= POST_429_MIN_INTERVAL_S);
    }

    #[test]
    fn recent_429_grows_multiplicatively_and_caps_at_the_429_ceiling() {
        let outcome = FetchOutcome {
            prev_interval_s: Some(POST_429_MIN_INTERVAL_S),
            recent_429: true,
            refused: true,
            ..base_outcome()
        };
        let (_, interval) = plan_after_fetch(&outcome, 0.0, 0.5, None, None);
        assert_eq!(interval, POST_429_MIN_INTERVAL_S * POST_429_BACKOFF_MULT);

        let widest = FetchOutcome {
            prev_interval_s: Some(POST_429_MAX_INTERVAL_S),
            ..outcome
        };
        let (_, interval) = plan_after_fetch(&widest, 0.0, 0.5, None, None);
        assert_eq!(interval, POST_429_MAX_INTERVAL_S);
    }

    #[test]
    fn jitter_moves_the_next_poll_time_within_the_configured_fraction() {
        let outcome = base_outcome();
        let (low, interval_low) = plan_after_fetch(&outcome, 1000.0, 0.0, None, None);
        let (high, interval_high) = plan_after_fetch(&outcome, 1000.0, 1.0, None, None);
        assert_eq!(
            interval_low, interval_high,
            "jitter must not change the learned interval"
        );
        assert!(
            low < 1000.0 + interval_low,
            "min jitter sample pulls the schedule earlier"
        );
        assert!(
            high > 1000.0 + interval_high * 0.99,
            "max jitter sample pushes the schedule later"
        );
    }

    #[test]
    fn known_at_limit_pushes_next_poll_out_to_a_later_reset_time() {
        // An account known to be at its limit cannot change before its
        // reset, so a reset further out than the normal schedule pushes
        // the next poll out to it — no point polling in between.
        let outcome = FetchOutcome {
            new_binding_pct: Some(100.0),
            ..base_outcome()
        };
        let (next_poll, interval) = plan_after_fetch(&outcome, 0.0, 0.5, None, Some(1_000_000.0));
        assert!(
            interval < 1_000_000.0,
            "sanity: the reset is far beyond the normal cadence"
        );
        assert_eq!(next_poll, 1_000_000.0 + RESET_SLACK_S);
    }

    #[test]
    fn known_at_limit_does_not_move_the_schedule_earlier_than_planned() {
        let outcome = FetchOutcome {
            new_binding_pct: Some(100.0),
            ..base_outcome()
        };
        let (next_poll, interval) = plan_after_fetch(&outcome, 0.0, 0.5, None, Some(1.0));
        // reset_ts (1.0) is earlier than the planned poll -> ignored,
        // the normal interval-based schedule wins.
        assert_eq!(next_poll, interval);
    }

    #[test]
    fn unknown_utilisation_never_consults_the_at_limit_reset_clamp() {
        let outcome = FetchOutcome {
            new_binding_pct: None,
            ..base_outcome()
        };
        let (next_poll, _) = plan_after_fetch(&outcome, 1000.0, 0.5, None, Some(1.0));
        assert!(
            next_poll > 1000.0,
            "must not clamp to a reset time when utilisation is unknown"
        );
    }

    #[test]
    fn earliest_future_reset_pulls_the_next_poll_in_with_slack() {
        let outcome = FetchOutcome {
            new_binding_pct: Some(50.0),
            ..base_outcome()
        };
        let (next_poll, interval) = plan_after_fetch(&outcome, 0.0, 0.5, Some(10.0), None);
        assert_eq!(next_poll, 10.0 + RESET_SLACK_S);
        assert!(interval > 0.0);
    }
}
