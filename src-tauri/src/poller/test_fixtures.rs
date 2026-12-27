//! Fixtures shared by the poller tests.

use chrono::{DateTime, Utc};

use super::config::PollerConfig;
use crate::model::{Account, EnvKind, EnvStatus, Environment, Snapshot, Usage, UsageWindow};
use crate::settings::{Settings, Strategy as SettingsStrategy};

fn window(pct: f64, resets_at: Option<&str>) -> UsageWindow {
    UsageWindow {
        pct,
        resets_at: resets_at.map(str::to_string),
        ..Default::default()
    }
}

pub(super) fn account(
    number: u32,
    active: bool,
    seven_day_pct: Option<f64>,
    resets_at: Option<&str>,
) -> Account {
    let usage = seven_day_pct.map(|p| Usage {
        spend: None,
        open_spend: None,
        unread: None,
        five_hour: None,
        seven_day: Some(window(p, resets_at)),
        scoped: None,
    });
    Account {
        number,
        email: format!("acct{number}@example.com"),
        active,
        usage_status: if usage.is_some() {
            crate::model::UsageStatus::Ok
        } else {
            crate::model::UsageStatus::Unknown
        },
        usage,
        ..Default::default()
    }
}

pub(super) fn snapshot(accounts: Vec<Account>) -> Snapshot {
    Snapshot::new(vec![Environment {
        id: "native".into(),
        label: "Native".into(),
        path: String::new(),
        kind: EnvKind::Native,
        status: EnvStatus::Live,
        accounts,
        last_seen_seconds: None,
        has_credentials: None,
    }])
}

pub(super) fn cfg() -> PollerConfig {
    PollerConfig {
        grace_seconds: 0.0,
        ..PollerConfig::default()
    }
}

pub(super) const T0: f64 = 1_800_000_000.0;

pub(super) fn fixed_now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-07-28T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

pub(super) fn runtime_policy(revision: u64) -> crate::runtime::RuntimePolicy {
    crate::runtime::RuntimePolicy::from_settings(
        revision,
        &Settings {
            auto_switch_enabled: true,
            threshold: 90,
            cooldown_seconds: 300,
            hysteresis_pct: 10,
            unhealthy_ticks: 3,
            strategy: SettingsStrategy::MostHeadroom,
            grace_seconds: 60,
            ..Settings::default()
        },
        fixed_now(),
    )
}
