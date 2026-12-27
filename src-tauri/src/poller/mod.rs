//! Background usage poller and (opt-in) auto-switch daemon.
//!
//! Ported from **claude-swap** (MIT), `claude_swap/poll_policy.py` (the
//! adaptive cadence) and `claude_swap/autoswitch.py` (the decision core of
//! `AutoSwitchEngine.tick`) — <https://github.com/realiti4/claude-swap>. This
//! is a behavioural port of the decision policy, not the CLI plumbing: no
//! JSONL event stream, no `--once` cron mode, no quarantine/freshen
//! machinery (that needs per-account credential mutation this module never
//! performs), no threading — this crate is already inside a Tokio runtime
//! via `tauri`.
//!
//! # Architecture note: one fetch, not two
//!
//! Upstream decouples *usage collection* (a persistent per-account store,
//! independently scheduled per `poll_policy`) from the *decision tick*
//! (`settings.interval_seconds`, mostly reading that store). This crate has
//! no such store: [`crate::switcher::read_snapshot`] is the only reused
//! read path, and it fetches **every** account's usage on every call — there
//! is no way to fetch just the active account, or just one stale candidate.
//! So this port fuses collection and decision into one tick, and
//! [`poll_policy`] governs the sleep *between* whole-snapshot fetches rather
//! than a per-account schedule. `PollerConfig::interval_seconds` (mirroring
//! `AutoSwitchSettings.interval_seconds`) is honoured as a seed and as the
//! floor for the "nothing to do, don't busy-loop" cases — exactly upstream's
//! role for that field, which even there never feeds `poll_policy`'s own
//! constants. The safety property this whole module exists to protect —
//! never sustain a request rate the usage endpoint will 429 — is carried
//! entirely by [`poll_policy`]'s own floor ([`poll_policy::MIN_INTERVAL_S`]),
//! independent of whatever `interval_seconds` is configured to.
//!
//! # LegacyDecision core is pure
//!
//! [`decide`] takes a snapshot, a config, and a small piece of carried-over
//! state, and returns a [`LegacyDecision`] — no I/O, no clock reads (the caller
//! passes `now`), no mutation. [`run`] is the only impure part: it fetches,
//! records history, paints the tray, emits events, mutates [`LegacyDaemonState`]
//! between ticks, and — gated by [`PollerConfig::auto_switch_enabled`] —
//! calls [`crate::switcher::switch_to`].
//!
//! # Rules this module enforces (see [`decide`]'s doc comment for detail)
//!
//! 1. An account with unknown usage is never auto-skipped, and never wins a
//!    comparison by having its unknown usage treated as zero (inherited for
//!    free from [`crate::model::Account::headroom`] and
//!    [`crate::switcher::pick_target`], both already built that way).
//! 2. Cooldown: no switch within `cooldown_seconds` of the last one.
//! 3. Hysteresis: the account just switched away from is excluded as a
//!    target until its utilisation has dropped `hysteresis_pct` below
//!    `threshold`.
//! 4. All-exhausted returns [`LegacyDecision::Exhausted`] with the earliest known
//!    recovery time — never spins on a genuinely stuck state.
//! 5. `unhealthy_ticks` consecutive ticks of unreadable active usage before
//!    failover is considered.
//! 6. A decided switch is announced via [`LegacyDecision::Warn`] for
//!    `grace_seconds` before [`LegacyDecision::Switch`] is ever returned for it
//!    (`grace_seconds: 0` switches on the same tick it is decided).
//! 7. [`run`] calls [`crate::switcher::switch_to`] only when
//!    `config.auto_switch_enabled` is `true`, which
//!    [`PollerConfig::default`] sets to `false`.
//!
//! # Never touches WSL
//!
//! [`crate::switcher::read_snapshot`] builds only the `Native` environment
//! (see its doc comment) — it never calls [`crate::wsl`] at all. This module
//! calls nothing else that could, so a sleeping WSL distro is never touched
//! by construction, not by a runtime check this module has to remember to
//! make.
//!
//! # Never panics
//!
//! A panic inside a spawned Tokio task is silently swallowed by the runtime
//! unless something awaits its `JoinHandle` — which would kill this daemon
//! with nothing in the UI to explain why. So the network fetch runs inside
//! its own `tokio::spawn`, whose `JoinError` on panic is caught and logged
//! instead of propagating; every synchronous, potentially-panicking step in
//! the tick ([`decide`], tray rendering, history recording, the switch call
//! itself) is additionally wrapped in `std::panic::catch_unwind`. Nothing in
//! this file calls `.unwrap()`/`.expect()`/indexes without a bounds check on
//! data this process doesn't control (network responses, disk state).

mod config;
mod decision;
mod history;
pub mod poll_policy;
mod run;
mod state;
#[cfg(test)]
mod test_fixtures;
mod tray_icon;

pub use config::PollerConfig;
pub use decision::{
    decide, next_unhealthy_ticks, LegacyDaemonState, LegacyDecision, LegacyPendingSwitch,
};
pub use run::run;
pub use state::{DaemonState, Decision, PendingSwitch, PollerLoopState};
pub(crate) use tray_icon::{paint_icon, repaint_in_current_language, TrayCache};
pub use tray_icon::{publish_daemon_status, publish_snapshot, publish_switching};
