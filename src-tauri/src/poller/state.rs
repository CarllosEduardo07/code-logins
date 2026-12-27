//! The revision-aware state the poller loop carries, and its decisions.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::config::PollerConfig;
use super::decision::{
    decide, must_leave, next_unhealthy_ticks, LegacyDaemonState, LegacyDecision,
};
use super::poll_policy;
use crate::model::Snapshot;

/// An automatic switch committed under one immutable policy revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingSwitch {
    pub from: u32,
    pub to: u32,
    pub deadline: DateTime<Utc>,
    pub policy_revision: u64,
}

/// Revision-aware daemon state. Wall-clock instants are absolute so a grace
/// deadline can wake independently from the network polling cadence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DaemonState {
    pub last_switch_at: Option<DateTime<Utc>>,
    pub last_switch_from: Option<u32>,
    pub last_switch_to: Option<u32>,
    pub unhealthy_ticks: u32,
    pub pending: Option<PendingSwitch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum Decision {
    Disabled,
    Paused {
        until: DateTime<Utc>,
    },
    Monitoring,
    Cooldown {
        until: DateTime<Utc>,
    },
    Warning {
        from: u32,
        to: u32,
        deadline: DateTime<Utc>,
    },
    Switch {
        from: u32,
        to: u32,
        policy_revision: u64,
    },
    Exhausted {
        earliest_reset: Option<DateTime<Utc>>,
    },
    Degraded {
        reason: crate::runtime::DegradedReason,
    },
}

impl Decision {
    pub fn phase(&self) -> crate::runtime::DaemonPhase {
        match self {
            Self::Disabled => crate::runtime::DaemonPhase::Disabled,
            Self::Paused { until } => crate::runtime::DaemonPhase::Paused { until: *until },
            Self::Monitoring => crate::runtime::DaemonPhase::Monitoring,
            Self::Cooldown { until } => crate::runtime::DaemonPhase::Cooldown { until: *until },
            Self::Warning { from, to, deadline } => crate::runtime::DaemonPhase::Warning {
                from: *from,
                to: *to,
                deadline: *deadline,
            },
            Self::Switch { from, to, .. } => crate::runtime::DaemonPhase::Switching {
                from: *from,
                to: *to,
            },
            Self::Exhausted { earliest_reset } => crate::runtime::DaemonPhase::Exhausted {
                earliest_reset: *earliest_reset,
            },
            Self::Degraded { reason } => crate::runtime::DaemonPhase::Degraded { reason: *reason },
        }
    }
}

/// Complete state owned by the interruptible poller loop.
#[derive(Debug, Clone)]
pub struct PollerLoopState {
    pub policy: crate::runtime::RuntimePolicy,
    pub daemon: DaemonState,
    pub last_trusted_snapshot: Option<Snapshot>,
    pub requires_fresh_snapshot: bool,
    /// Accounts a switch just failed for, and until when to try others first.
    failed_targets: Vec<(u32, DateTime<Utc>)>,
}

impl PollerLoopState {
    pub fn new(policy: crate::runtime::RuntimePolicy) -> Self {
        Self {
            policy,
            daemon: DaemonState::default(),
            last_trusted_snapshot: None,
            requires_fresh_snapshot: true,
            failed_targets: Vec::new(),
        }
    }

    /// Apply only a newer complete policy. Every accepted revision cancels a
    /// decision produced under the old one and requires one fresh snapshot
    /// before automatic switching can resume.
    pub fn apply_policy(
        &mut self,
        policy: crate::runtime::RuntimePolicy,
        _now: DateTime<Utc>,
    ) -> bool {
        if policy.revision <= self.policy.revision {
            return false;
        }
        self.policy = policy;
        self.daemon.pending = None;
        self.requires_fresh_snapshot = true;
        true
    }

    pub fn decision_at(&self, now: DateTime<Utc>) -> Decision {
        if !self.policy.auto_switch_enabled {
            return Decision::Disabled;
        }
        if let Some(until) = self.policy.paused_until.filter(|until| *until > now) {
            return Decision::Paused { until };
        }
        if self.requires_fresh_snapshot {
            return Decision::Monitoring;
        }
        match self.daemon.pending {
            Some(pending) if pending.policy_revision == self.policy.revision => {
                if now >= pending.deadline {
                    Decision::Switch {
                        from: pending.from,
                        to: pending.to,
                        policy_revision: pending.policy_revision,
                    }
                } else {
                    Decision::Warning {
                        from: pending.from,
                        to: pending.to,
                        deadline: pending.deadline,
                    }
                }
            }
            _ => Decision::Monitoring,
        }
    }

    pub fn on_fetch_failed(&self, now: DateTime<Utc>) -> Decision {
        match self.policy_gate(now) {
            Some(decision) => decision,
            None => Decision::Degraded {
                reason: crate::runtime::DegradedReason::FetchFailed,
            },
        }
    }

    pub fn on_snapshot(&mut self, snapshot: Snapshot, now: DateTime<Utc>) -> Decision {
        self.last_trusted_snapshot = Some(snapshot.clone());
        self.requires_fresh_snapshot = false;

        if let Some(decision) = self.policy_gate(now) {
            self.daemon.pending = None;
            return decision;
        }

        // An API account is never "unknown": it has no quota to measure.
        let active_known = snapshot
            .active_account()
            .is_some_and(|a| a.is_pay_as_you_go() || a.has_no_limit() || a.headroom().is_some());
        self.daemon.unhealthy_ticks =
            next_unhealthy_ticks(self.daemon.unhealthy_ticks, active_known);

        let Some(active) = snapshot.active_account() else {
            self.daemon.pending = None;
            return Decision::Monitoring;
        };
        let needs_switch = if active.is_pay_as_you_go() {
            // Leaving is decided by `decide`: only when a subscription is back.
            true
        } else {
            match active.headroom() {
                Some(headroom) => 100.0 - headroom >= self.policy.threshold,
                None => self.daemon.unhealthy_ticks >= self.policy.unhealthy_ticks,
            }
        };
        if !needs_switch {
            self.daemon.pending = None;
            return if active_known {
                Decision::Monitoring
            } else {
                Decision::Degraded {
                    reason: crate::runtime::DegradedReason::UsageUnknown,
                }
            };
        }

        let cooling = self.daemon.last_switch_at.filter(|_| !must_leave(active));
        if let Some(last_switch_at) = cooling {
            let until = add_std_duration(last_switch_at, self.policy.cooldown);
            if now < until {
                self.daemon.pending = None;
                return Decision::Cooldown { until };
            }
        }

        let legacy_config = PollerConfig {
            threshold: self.policy.threshold,
            interval_seconds: poll_policy::DEFAULT_INTERVAL_S,
            cooldown_seconds: 0.0,
            hysteresis_pct: self.policy.hysteresis_pct,
            strategy: self.policy.strategy,
            unhealthy_ticks: self.policy.unhealthy_ticks,
            grace_seconds: 0.0,
            auto_switch_enabled: self.policy.auto_switch_enabled,
        };
        let legacy_state = LegacyDaemonState {
            last_switch_at: None,
            last_switch_from: self.daemon.last_switch_from,
            last_switch_to: self.daemon.last_switch_to,
            unhealthy_ticks: self.daemon.unhealthy_ticks,
            pending: None,
        };
        // An unknown reading is never picked, and never counts as empty.
        self.failed_targets.retain(|(_, until)| *until > now);
        let mut choices = snapshot.clone();
        for account in choices
            .environments
            .iter_mut()
            .flat_map(|environment| &mut environment.accounts)
            .filter(|account| !account.active)
        {
            if self
                .failed_targets
                .iter()
                .any(|(number, _)| *number == account.number)
            {
                account.usage = None;
            }
        }
        match decide(
            &choices,
            &legacy_config,
            &legacy_state,
            datetime_epoch_seconds(now),
        ) {
            LegacyDecision::Switch { from, to } => self.commit_candidate(from, to, now),
            LegacyDecision::Exhausted { earliest_reset } => {
                self.daemon.pending = None;
                Decision::Exhausted {
                    earliest_reset: earliest_reset
                        .as_deref()
                        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                        .map(|value| value.with_timezone(&Utc)),
                }
            }
            LegacyDecision::Hold => {
                self.daemon.pending = None;
                let has_unknown = snapshot
                    .environments
                    .iter()
                    .flat_map(|environment| environment.accounts.iter())
                    .filter(|account| account.active || account.is_switchable())
                    .filter(|account| !account.is_pay_as_you_go())
                    .any(|account| account.headroom().is_none());
                if has_unknown {
                    Decision::Degraded {
                        reason: crate::runtime::DegradedReason::UsageUnknown,
                    }
                } else {
                    Decision::Monitoring
                }
            }
            // Grace is forced to zero above, so the legacy selector can never
            // produce a relative countdown.
            LegacyDecision::Warn { .. } => Decision::Monitoring,
        }
    }

    /// Try other accounts before `to` for a while.
    pub(super) fn switch_failed(&mut self, to: u32, at: DateTime<Utc>) {
        let wait = Duration::from_secs_f64(poll_policy::EXHAUSTED_INTERVAL_S);
        self.failed_targets.push((to, add_std_duration(at, wait)));
        self.daemon.pending = None;
    }

    pub fn complete_switch(&mut self, from: u32, to: u32, at: DateTime<Utc>) {
        self.daemon.last_switch_at = Some(at);
        self.daemon.last_switch_from = Some(from);
        self.daemon.last_switch_to = Some(to);
        self.daemon.pending = None;
        self.requires_fresh_snapshot = true;
    }

    fn policy_gate(&self, now: DateTime<Utc>) -> Option<Decision> {
        if !self.policy.auto_switch_enabled {
            Some(Decision::Disabled)
        } else {
            self.policy
                .paused_until
                .filter(|until| *until > now)
                .map(|until| Decision::Paused { until })
        }
    }

    fn commit_candidate(&mut self, from: u32, to: u32, now: DateTime<Utc>) -> Decision {
        if self.policy.grace.is_zero() {
            self.daemon.pending = None;
            return Decision::Switch {
                from,
                to,
                policy_revision: self.policy.revision,
            };
        }

        let pending = match self.daemon.pending {
            Some(pending)
                if pending.from == from
                    && pending.to == to
                    && pending.policy_revision == self.policy.revision =>
            {
                pending
            }
            _ => PendingSwitch {
                from,
                to,
                deadline: add_std_duration(now, self.policy.grace),
                policy_revision: self.policy.revision,
            },
        };
        self.daemon.pending = Some(pending);
        if now >= pending.deadline {
            Decision::Switch {
                from,
                to,
                policy_revision: pending.policy_revision,
            }
        } else {
            Decision::Warning {
                from,
                to,
                deadline: pending.deadline,
            }
        }
    }
}

fn add_std_duration(at: DateTime<Utc>, duration: Duration) -> DateTime<Utc> {
    chrono::Duration::from_std(duration)
        .ok()
        .and_then(|offset| at.checked_add_signed(offset))
        .unwrap_or(DateTime::<Utc>::MAX_UTC)
}

pub(super) fn datetime_epoch_seconds(at: DateTime<Utc>) -> f64 {
    at.timestamp() as f64 + f64::from(at.timestamp_subsec_nanos()) / 1_000_000_000.0
}

#[cfg(test)]
mod tests {
    use super::super::test_fixtures::{account, fixed_now, runtime_policy, snapshot};
    use super::*;
    use crate::settings::{Settings, Strategy as SettingsStrategy};

    #[test]
    fn policy_change_disabled_and_active_pause_short_circuit_decisions() {
        let now = fixed_now();
        let disabled = crate::runtime::RuntimePolicy::from_settings(0, &Settings::default(), now);
        let mut state = PollerLoopState::new(disabled);
        assert_eq!(state.decision_at(now), Decision::Disabled);

        let until = now + chrono::Duration::hours(1);
        let paused = crate::runtime::RuntimePolicy::from_settings(
            1,
            &Settings {
                auto_switch_enabled: true,
                auto_switch_paused_until: Some(until),
                ..Settings::default()
            },
            now,
        );
        assert!(state.apply_policy(paused, now));
        assert_eq!(state.decision_at(now), Decision::Paused { until });
        assert_eq!(
            state.decision_at(until),
            Decision::Monitoring,
            "the pause boundary is exclusive"
        );
    }

    #[test]
    fn grace_uses_an_absolute_deadline_and_switches_at_the_exact_boundary() {
        let now = fixed_now();
        let mut state = PollerLoopState::new(runtime_policy(4));
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None),
        ]);
        let deadline = now + chrono::Duration::seconds(60);

        assert_eq!(
            state.on_snapshot(snap, now),
            Decision::Warning {
                from: 1,
                to: 2,
                deadline
            }
        );
        assert_eq!(
            state.decision_at(deadline - chrono::Duration::milliseconds(1)),
            Decision::Warning {
                from: 1,
                to: 2,
                deadline
            }
        );
        assert_eq!(
            state.decision_at(deadline),
            Decision::Switch {
                from: 1,
                to: 2,
                policy_revision: 4
            }
        );
    }

    #[test]
    fn policy_change_cancels_pending_and_requires_a_fresh_snapshot() {
        let now = fixed_now();
        let mut state = PollerLoopState::new(runtime_policy(1));
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None),
        ]);
        state.on_snapshot(snap.clone(), now);

        assert!(state.apply_policy(runtime_policy(2), now + chrono::Duration::seconds(10)));
        assert!(state.daemon.pending.is_none());
        assert!(state.requires_fresh_snapshot);
        assert_eq!(
            state.decision_at(now + chrono::Duration::minutes(5)),
            Decision::Monitoring,
            "an old-policy deadline cannot fire through the fresh-data barrier"
        );

        assert!(matches!(
            state.on_snapshot(snap, now + chrono::Duration::minutes(5)),
            Decision::Warning { .. }
        ));
        assert!(!state.requires_fresh_snapshot);
    }

    #[test]
    fn policy_change_rejects_older_or_duplicate_revisions() {
        let now = fixed_now();
        let mut state = PollerLoopState::new(runtime_policy(7));

        assert!(!state.apply_policy(runtime_policy(7), now));
        assert!(!state.apply_policy(runtime_policy(6), now));
        assert_eq!(state.policy.revision, 7);
    }

    #[test]
    fn grace_strategy_change_restarts_with_a_new_target_and_deadline() {
        let now = fixed_now();
        let mut state = PollerLoopState::new(runtime_policy(1));
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None),
            account(3, false, Some(5.0), None),
        ]);
        assert!(matches!(
            state.on_snapshot(snap.clone(), now),
            Decision::Warning { to: 3, .. }
        ));

        let changed = crate::runtime::RuntimePolicy::from_settings(
            2,
            &Settings {
                auto_switch_enabled: true,
                strategy: SettingsStrategy::NextAvailable,
                grace_seconds: 60,
                ..Settings::default()
            },
            now,
        );
        state.apply_policy(changed, now + chrono::Duration::seconds(30));
        let restarted_at = now + chrono::Duration::seconds(31);

        assert_eq!(
            state.on_snapshot(snap, restarted_at),
            Decision::Warning {
                from: 1,
                to: 2,
                deadline: restarted_at + chrono::Duration::seconds(60)
            }
        );
    }

    #[test]
    fn grace_zero_switches_without_creating_a_pending_deadline() {
        let now = fixed_now();
        let mut settings = Settings {
            auto_switch_enabled: true,
            grace_seconds: 0,
            ..Settings::default()
        };
        settings.threshold = 90;
        let policy = crate::runtime::RuntimePolicy::from_settings(5, &settings, now);
        let mut state = PollerLoopState::new(policy);
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None),
        ]);

        assert_eq!(
            state.on_snapshot(snap, now),
            Decision::Switch {
                from: 1,
                to: 2,
                policy_revision: 5
            }
        );
        assert!(state.daemon.pending.is_none());
    }

    #[test]
    fn grace_exact_cooldown_boundary_releases_the_candidate() {
        let now = fixed_now();
        let mut state = PollerLoopState::new(runtime_policy(1));
        state.daemon.last_switch_at = Some(now);
        let snap = snapshot(vec![
            account(1, true, Some(95.0), None),
            account(2, false, Some(10.0), None),
        ]);
        let until = now + chrono::Duration::seconds(300);

        assert_eq!(
            state.on_snapshot(snap.clone(), until - chrono::Duration::milliseconds(1)),
            Decision::Cooldown { until }
        );
        assert!(matches!(
            state.on_snapshot(snap, until),
            Decision::Warning { .. }
        ));
    }

    #[test]
    fn policy_change_unknown_usage_is_degraded_and_failed_fetch_keeps_the_barrier() {
        let now = fixed_now();
        let mut state = PollerLoopState::new(runtime_policy(1));
        let unknown = snapshot(vec![
            account(1, true, None, None),
            account(2, false, Some(10.0), None),
        ]);

        assert_eq!(
            state.on_snapshot(unknown, now),
            Decision::Degraded {
                reason: crate::runtime::DegradedReason::UsageUnknown
            }
        );
        state.apply_policy(runtime_policy(2), now);
        assert_eq!(
            state.on_fetch_failed(now),
            Decision::Degraded {
                reason: crate::runtime::DegradedReason::FetchFailed
            }
        );
        assert!(state.requires_fresh_snapshot);
    }

    #[test]
    fn policy_change_proven_exhaustion_carries_the_earliest_reset() {
        let now = fixed_now();
        let mut state = PollerLoopState::new(runtime_policy(1));
        let snap = snapshot(vec![
            account(1, true, Some(100.0), Some("2026-08-01T00:00:00Z")),
            account(2, false, Some(100.0), Some("2026-08-02T00:00:00Z")),
        ]);

        assert_eq!(
            state.on_snapshot(snap, now),
            Decision::Exhausted {
                earliest_reset: Some(
                    DateTime::parse_from_rfc3339("2026-08-01T00:00:00Z")
                        .unwrap()
                        .with_timezone(&Utc)
                )
            }
        );
    }

    #[tokio::test(start_paused = true)]
    async fn policy_update_disable_and_pause_cancel_pending_before_the_old_deadline() {
        let now = fixed_now();
        let mut state = PollerLoopState::new(runtime_policy(1));
        state.on_snapshot(
            snapshot(vec![
                account(1, true, Some(95.0), None),
                account(2, false, Some(10.0), None),
            ]),
            now,
        );
        assert!(state.daemon.pending.is_some());

        let disabled = crate::runtime::RuntimePolicy::from_settings(2, &Settings::default(), now);
        state.apply_policy(disabled, now);
        assert!(state.daemon.pending.is_none());
        assert_eq!(
            state.decision_at(now + chrono::Duration::hours(1)),
            Decision::Disabled
        );

        let until = now + chrono::Duration::hours(2);
        let paused = crate::runtime::RuntimePolicy::from_settings(
            3,
            &Settings {
                auto_switch_enabled: true,
                auto_switch_paused_until: Some(until),
                ..Settings::default()
            },
            now,
        );
        state.apply_policy(paused, now);
        assert_eq!(state.decision_at(now), Decision::Paused { until });
    }

    #[tokio::test(start_paused = true)]
    async fn policy_update_enable_and_resume_keep_the_fresh_snapshot_barrier() {
        let now = fixed_now();
        let disabled = crate::runtime::RuntimePolicy::from_settings(1, &Settings::default(), now);
        let mut state = PollerLoopState::new(disabled);

        state.apply_policy(runtime_policy(2), now);

        assert!(state.requires_fresh_snapshot);
        assert_eq!(
            state.decision_at(now + chrono::Duration::hours(1)),
            Decision::Monitoring
        );
        assert_eq!(
            state.on_fetch_failed(now),
            Decision::Degraded {
                reason: crate::runtime::DegradedReason::FetchFailed
            }
        );
        assert!(state.requires_fresh_snapshot);
    }
}
