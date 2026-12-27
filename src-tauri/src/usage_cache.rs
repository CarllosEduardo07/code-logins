//! Last-good usage readings, kept across runs.
//!
//! # Why this exists
//!
//! [`crate::switcher::read_snapshot`] degrades a failed usage fetch to
//! [`UsageStatus::Stale`], which is documented to mean "showing you the last
//! known values". There were no last known values: nothing was ever kept, so
//! the status meant "showing you nothing" and the whole screen read as broken.
//! Opening the app during a cold start, a network blip, or a rate-limit
//! backoff produced a wall of `··` with no explanation.
//!
//! # The trust model is the interesting part
//!
//! A cached reading cannot be served forever — quota moves whether or not this
//! app is watching — but *how long* it stays believable depends on why the
//! fetch failed, not just on its age:
//!
//! - **A 429 is a throttle, not news about the account.** The endpoint refused
//!   to talk to us; it said nothing about the quota, and the numbers we already
//!   have are as true as they were a moment ago. So the reading stays trusted
//!   until the window it describes actually rolls over.
//! - **A limit that has refilled since is never served.** Each window ends on
//!   its own: a week that is days from its reset says nothing about a 5-hour
//!   figure whose window is already over.
//! - **Any other failure is no evidence at all.** A timeout means we do not
//!   know what happened, so the reading gets a much shorter horizon.
//!
//! Collapsing those two into one fixed expiry is what upstream tried first,
//! and their own notes record the result: a throttled account flipped to
//! unknown, became an ineligible switch target, and the fleet flapped.
//!
//! Past its horizon a reading is dropped rather than shown, because a stale
//! figure that looks live is worse than an honest absence — it can send the
//! switcher to an account that is actually spent.

use std::collections::HashMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::model::Usage;

const SCHEMA_VERSION: u32 = 1;

/// How long any reading may be served after a non-429 failure. A timeout tells
/// us nothing about whether the reading still holds.
const TRUST_MAX_AGE_S: i64 = 3_600;

/// Ceiling for a reading held through a rate-limit backoff, used when the
/// reading carries no reset of its own to expire against, or for what is left
/// of it once one of its limits has refilled unseen.
const RATE_LIMIT_TRUST_MAX_AGE_S: i64 = 7_200;

/// The error kind that means "throttled", as classified in `oauth.rs`.
pub const RATE_LIMITED: &str = "http-429";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    last_good: Usage,
    fetched_at: String,
    /// Kind of the most recent *failed* attempt, or `None` if the last attempt
    /// succeeded. Decides which trust horizon applies.
    last_error: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Persisted {
    schema_version: u32,
    /// Keyed by `Account::refresh_key()` — never by email or slot, both of
    /// which change over an account's life.
    rows: HashMap<String, Row>,
}

#[derive(Debug)]
pub struct UsageCache {
    path: Option<PathBuf>,
    rows: HashMap<String, Row>,
}

impl UsageCache {
    /// Read the cache, or start empty. A malformed file is discarded rather
    /// than surfaced: the cost is one screen of honest unknowns, where
    /// refusing to start would be worse than the problem.
    pub fn load() -> Self {
        let path = crate::paths::usage_cache_path();
        let rows = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Persisted>(&bytes).ok())
            .filter(|p| p.schema_version == SCHEMA_VERSION)
            .map(|p| p.rows)
            .unwrap_or_default();
        Self {
            path: Some(path),
            rows,
        }
    }

    /// An in-memory cache that never touches disk. For tests.
    pub fn ephemeral() -> Self {
        Self {
            path: None,
            rows: HashMap::new(),
        }
    }

    /// A fresh reading. Replaces whatever was held and clears the error mark.
    pub fn record_success(&mut self, key: &str, usage: &Usage, at: DateTime<Utc>) {
        self.rows.insert(
            key.to_string(),
            Row {
                last_good: usage.clone(),
                fetched_at: at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                last_error: None,
            },
        );
    }

    /// A failed attempt. The held reading is untouched — only the reason it is
    /// being served changes, and with it how long it stays believable.
    pub fn record_failure(&mut self, key: &str, kind: &str) {
        if let Some(row) = self.rows.get_mut(key) {
            row.last_error = Some(kind.to_string());
        }
    }

    /// The last good reading and its age in seconds, when it is still worth
    /// believing. `None` once it is past its horizon, or was never recorded.
    pub fn serve(&self, key: &str, now: DateTime<Utc>) -> Option<(Usage, f64)> {
        let row = self.rows.get(key)?;
        let fetched_at = DateTime::parse_from_rfc3339(&row.fetched_at)
            .ok()?
            .with_timezone(&Utc);
        let age_s = now.signed_duration_since(fetched_at).num_seconds();
        let usage = open_limits(&row.last_good, now, true)?;
        // A clock that moved backwards leaves a future timestamp; treat that
        // as fresh rather than as an expired reading.
        if age_s < 0 {
            return Some((usage, 0.0));
        }

        let trusted = if row.last_error.as_deref() == Some(RATE_LIMITED) {
            match first_reset(&row.last_good) {
                // Every window it describes is still open.
                Some(reset) if reset > now => true,
                Some(reset) => {
                    now.signed_duration_since(reset).num_seconds() < RATE_LIMIT_TRUST_MAX_AGE_S
                }
                None => age_s < RATE_LIMIT_TRUST_MAX_AGE_S,
            }
        } else {
            age_s < TRUST_MAX_AGE_S
        };

        trusted.then_some((usage, age_s as f64))
    }

    /// The last good reading however old, for showing with its age and never
    /// for deciding a switch. Limits that have refilled since are left out.
    pub fn last_known(&self, key: &str, now: DateTime<Utc>) -> Option<(Usage, f64)> {
        let row = self.rows.get(key)?;
        let fetched_at = DateTime::parse_from_rfc3339(&row.fetched_at).ok()?;
        let age_s = now.signed_duration_since(fetched_at).num_seconds().max(0);
        let usage = open_limits(&row.last_good, now, false)?;
        Some((usage, age_s as f64))
    }

    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let body = Persisted {
            schema_version: SCHEMA_VERSION,
            rows: self.rows.clone(),
        };
        let Ok(bytes) = serde_json::to_vec_pretty(&body) else {
            return;
        };
        match crate::durable_fs::stage_sibling(path, &bytes, Some(0o600))
            .and_then(|staged| staged.commit())
        {
            Ok(()) => {}
            Err(e) => log::debug!("usage cache: could not persist ({e})"),
        }
    }
}

/// The reading without the limits that have refilled since, or `None` when
/// nothing is left. `keep_undated` decides about limits whose reset is unknown.
fn open_limits(usage: &Usage, now: DateTime<Utc>, keep_undated: bool) -> Option<Usage> {
    let open = |resets_at: &Option<String>| match parse_reset(resets_at) {
        Some(at) => at > now,
        None => keep_undated,
    };
    let mut usage = usage.clone();
    // The account still has the limit, so it stays listed as not read. Without
    // that an account with credits would be judged by its credits alone.
    let mut unread = usage.unread.take().unwrap_or_default();
    for (window, name) in [
        (&mut usage.five_hour, "fiveHour"),
        (&mut usage.seven_day, "sevenDay"),
    ] {
        if window.as_ref().is_some_and(|w| !open(&w.resets_at)) {
            *window = None;
            unread.push(name.to_string());
        }
    }
    usage.unread = (!unread.is_empty()).then_some(unread);
    usage.spend = usage.spend.filter(|w| open(&w.resets_at));
    usage.open_spend = usage.open_spend.filter(|w| open(&w.resets_at));
    usage.scoped = usage
        .scoped
        .map(|all| {
            all.into_iter()
                .filter(|w| open(&w.resets_at))
                .collect::<Vec<_>>()
        })
        .filter(|all| !all.is_empty());
    let any = usage.five_hour.is_some()
        || usage.seven_day.is_some()
        || usage.spend.is_some()
        || usage.open_spend.is_some()
        || usage.scoped.is_some();
    any.then_some(usage)
}

/// When the first of this reading's windows resets. From then on it no longer
/// describes the whole account.
fn first_reset(usage: &Usage) -> Option<DateTime<Utc>> {
    let windows = usage
        .five_hour
        .iter()
        .chain(&usage.seven_day)
        .chain(usage.scoped.iter().flatten())
        .map(|w| &w.resets_at);
    windows
        .chain(usage.spend.iter().map(|s| &s.resets_at))
        .filter_map(parse_reset)
        .min()
}

fn parse_reset(resets_at: &Option<String>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(resets_at.as_deref()?)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::UsageWindow;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-07-30T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn usage_with_reset(resets_at: Option<&str>) -> Usage {
        Usage {
            five_hour: Some(UsageWindow {
                pct: 42.0,
                resets_at: resets_at.map(str::to_string),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_is_served_before_anything_is_recorded() {
        assert!(UsageCache::ephemeral().serve("k", now()).is_none());
    }

    #[test]
    fn a_fresh_reading_comes_back_with_its_age() {
        let mut cache = UsageCache::ephemeral();
        cache.record_success(
            "k",
            &usage_with_reset(None),
            now() - chrono::Duration::seconds(90),
        );
        let (usage, age) = cache.serve("k", now()).expect("still fresh");
        assert_eq!(usage.five_hour.unwrap().pct, 42.0);
        assert!((age - 90.0).abs() < 1.0);
    }

    #[test]
    fn an_ordinary_failure_keeps_the_reading_for_an_hour_and_no_longer() {
        // A timeout is no evidence the reading still holds.
        let mut cache = UsageCache::ephemeral();
        cache.record_success("k", &usage_with_reset(None), now());
        cache.record_failure("k", "timeout");

        assert!(cache
            .serve("k", now() + chrono::Duration::seconds(TRUST_MAX_AGE_S - 60))
            .is_some());
        assert!(cache
            .serve("k", now() + chrono::Duration::seconds(TRUST_MAX_AGE_S + 60))
            .is_none());
    }

    #[test]
    fn a_throttle_keeps_the_reading_until_its_window_actually_resets() {
        // A 429 said nothing about the quota, so the figures are as true as
        // they were — until the window they describe rolls over.
        let mut cache = UsageCache::ephemeral();
        cache.record_success("k", &usage_with_reset(Some("2026-07-30T16:00:00Z")), now());
        cache.record_failure("k", RATE_LIMITED);

        // Three hours later, well past the ordinary hour, still trusted.
        assert!(cache
            .serve("k", now() + chrono::Duration::hours(3))
            .is_some());
        // Past the reset, the numbers describe a window that no longer exists.
        assert!(cache
            .serve("k", now() + chrono::Duration::hours(5))
            .is_none());
    }

    fn five_hour_spent_and_week_open(five_hour_resets_at: &str) -> Usage {
        Usage {
            five_hour: Some(UsageWindow {
                pct: 100.0,
                resets_at: Some(five_hour_resets_at.to_string()),
                ..Default::default()
            }),
            seven_day: Some(UsageWindow {
                pct: 89.0,
                resets_at: Some("2026-08-02T12:00:00Z".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn a_throttle_never_keeps_a_limit_that_has_since_refilled() {
        // The week is days from its reset. That must not vouch for a 5-hour
        // figure whose own window is already over.
        let mut cache = UsageCache::ephemeral();
        cache.record_success(
            "k",
            &five_hour_spent_and_week_open("2026-07-30T12:10:00Z"),
            now(),
        );
        cache.record_failure("k", RATE_LIMITED);

        let before = now() + chrono::Duration::minutes(9);
        let (usage, _) = cache.serve("k", before).expect("both windows are open");
        assert_eq!(usage.five_hour.unwrap().pct, 100.0);

        let after = now() + chrono::Duration::minutes(12);
        let (usage, _) = cache.serve("k", after).expect("the week still holds");
        assert!(usage.five_hour.is_none(), "served a window that is over");
        assert_eq!(usage.seven_day.unwrap().pct, 89.0);
        assert_eq!(usage.unread.unwrap(), ["fiveHour"]);
    }

    #[test]
    fn a_refilled_plan_is_not_judged_by_its_credits() {
        // Credits used up say nothing about a plan that is full again.
        let mut reading = usage_with_reset(Some("2026-07-30T12:10:00Z"));
        reading.spend = Some(crate::model::SpendWindow {
            used: 20.0,
            limit: 20.0,
            pct: 100.0,
            currency: "USD".into(),
            severity: None,
            resets_at: Some("2026-08-01T00:00:00Z".into()),
            countdown: None,
            clock: None,
        });
        let mut cache = UsageCache::ephemeral();
        cache.record_success("k", &reading, now());
        cache.record_failure("k", RATE_LIMITED);

        let after = now() + chrono::Duration::minutes(12);
        let (usage, _) = cache.serve("k", after).expect("the credits still hold");
        assert!(usage.limiting_spend().is_none());
    }

    #[test]
    fn an_ordinary_failure_never_keeps_a_limit_that_has_since_refilled() {
        let mut cache = UsageCache::ephemeral();
        cache.record_success(
            "k",
            &five_hour_spent_and_week_open("2026-07-30T12:10:00Z"),
            now(),
        );
        cache.record_failure("k", "timeout");

        let after = now() + chrono::Duration::minutes(12);
        let (usage, _) = cache.serve("k", after).expect("the week still holds");
        assert!(usage.five_hour.is_none(), "served a window that is over");
        assert!(usage.seven_day.is_some());
    }

    #[test]
    fn what_is_left_after_a_refill_is_not_trusted_for_days() {
        // Nobody has seen the refilled window, so the rest gets the ordinary
        // throttle ceiling rather than the week's own distant reset.
        let mut cache = UsageCache::ephemeral();
        cache.record_success(
            "k",
            &five_hour_spent_and_week_open("2026-07-30T16:00:00Z"),
            now(),
        );
        cache.record_failure("k", RATE_LIMITED);
        let refilled = now() + chrono::Duration::hours(4);
        let ceiling = chrono::Duration::seconds(RATE_LIMIT_TRUST_MAX_AGE_S);
        let minute = chrono::Duration::minutes(1);

        assert!(cache.serve("k", refilled + ceiling - minute).is_some());
        assert!(cache.serve("k", refilled + ceiling + minute).is_none());
    }

    #[test]
    fn a_throttled_reading_with_no_reset_falls_back_to_a_ceiling() {
        let mut cache = UsageCache::ephemeral();
        cache.record_success("k", &usage_with_reset(None), now());
        cache.record_failure("k", RATE_LIMITED);

        assert!(cache
            .serve(
                "k",
                now() + chrono::Duration::seconds(RATE_LIMIT_TRUST_MAX_AGE_S - 60)
            )
            .is_some());
        assert!(cache
            .serve(
                "k",
                now() + chrono::Duration::seconds(RATE_LIMIT_TRUST_MAX_AGE_S + 60)
            )
            .is_none());
    }

    #[test]
    fn a_throttle_outlives_an_ordinary_failure_on_the_same_reading() {
        // The distinction upstream records: collapsing these into one expiry
        // made a throttled account an ineligible switch target and the fleet
        // flapped.
        let recorded = now();
        let mut throttled = UsageCache::ephemeral();
        throttled.record_success("k", &usage_with_reset(None), recorded);
        throttled.record_failure("k", RATE_LIMITED);

        let mut timed_out = UsageCache::ephemeral();
        timed_out.record_success("k", &usage_with_reset(None), recorded);
        timed_out.record_failure("k", "timeout");

        let later = recorded + chrono::Duration::seconds(TRUST_MAX_AGE_S + 600);
        assert!(throttled.serve("k", later).is_some());
        assert!(timed_out.serve("k", later).is_none());
    }

    #[test]
    fn a_later_success_clears_the_failure_mark() {
        let mut cache = UsageCache::ephemeral();
        cache.record_success(
            "k",
            &usage_with_reset(None),
            now() - chrono::Duration::hours(3),
        );
        cache.record_failure("k", RATE_LIMITED);
        // Recovered: the reading is fresh again and back on the short horizon.
        cache.record_success("k", &usage_with_reset(None), now());
        assert!(cache
            .serve("k", now() + chrono::Duration::seconds(TRUST_MAX_AGE_S + 60))
            .is_none());
    }

    #[test]
    fn a_failure_for_an_account_never_recorded_stores_nothing() {
        let mut cache = UsageCache::ephemeral();
        cache.record_failure("never-seen", RATE_LIMITED);
        assert!(cache.serve("never-seen", now()).is_none());
    }

    #[test]
    fn a_clock_that_moved_backwards_reads_as_fresh_rather_than_expired() {
        let mut cache = UsageCache::ephemeral();
        cache.record_success(
            "k",
            &usage_with_reset(None),
            now() + chrono::Duration::hours(2),
        );
        let (_, age) = cache
            .serve("k", now())
            .expect("a future stamp is not an expiry");
        assert_eq!(age, 0.0);
    }
}
