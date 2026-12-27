//! Configuration.

use super::poll_policy;
use crate::switcher::Strategy;

/// Poller settings, deliberately named and defaulted to agree with
/// `claude_swap.settings.AutoSwitchSettings` so a machine running both this
/// app and the `cswap` CLI sees the same policy from either.
#[derive(Debug, Clone)]
pub struct PollerConfig {
    /// Switch when the active account's binding utilisation reaches this
    /// percentage (0..=100).
    pub threshold: f64,
    /// Baseline tick interval in seconds. See the module doc comment for why
    /// this does *not* drive the usage-fetch cadence directly — that is
    /// [`poll_policy`]'s job — but is honoured as the seed interval and as
    /// the floor for "nothing to do" backoff, exactly its role upstream.
    pub interval_seconds: f64,
    /// Minimum time between two switches.
    pub cooldown_seconds: f64,
    /// How far below `threshold` the account just switched away from must
    /// drop before it is eligible to be switched back to.
    pub hysteresis_pct: f64,
    /// Target-selection strategy — see [`crate::switcher::Strategy`].
    pub strategy: Strategy,
    /// Consecutive ticks of unreadable active-account usage before failover
    /// is considered. Absorbs a single blip.
    pub unhealthy_ticks: u32,
    /// Seconds a decided switch is announced via [`LegacyDecision::Warn`] before
    /// it is carried out. `0` switches on the same tick it is decided.
    pub grace_seconds: f64,
    /// Whether [`run`] is allowed to actually call
    /// [`crate::switcher::switch_to`]. **Must default to `false`** — see the
    /// module doc comment, rule 7.
    pub auto_switch_enabled: bool,
}

impl Default for PollerConfig {
    fn default() -> Self {
        Self {
            threshold: 90.0,
            interval_seconds: poll_policy::DEFAULT_INTERVAL_S,
            cooldown_seconds: 300.0,
            hysteresis_pct: 10.0,
            strategy: Strategy::MostHeadroom,
            unhealthy_ticks: 3,
            grace_seconds: 60.0,
            // A tool that starts moving credentials before being asked is
            // not trustworthy. This is the load-bearing default: nothing in
            // this module may ever construct a `PollerConfig` with this
            // flag flipped on implicitly.
            auto_switch_enabled: false,
        }
    }
}
