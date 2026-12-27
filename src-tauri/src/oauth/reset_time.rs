//! Reset-time formatting (pure).

use std::fmt;

use chrono::{DateTime, Datelike, Local, Utc};

use crate::i18n::Lang;

/// Error parsing an ISO-8601 timestamp string (`resets_at` / similar fields).
#[derive(Debug, Clone, PartialEq)]
pub struct TimestampParseError(pub String);

impl fmt::Display for TimestampParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid timestamp: {}", self.0)
    }
}

impl std::error::Error for TimestampParseError {}

fn parse_iso8601(s: &str) -> Result<DateTime<Utc>, TimestampParseError> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| TimestampParseError(e.to_string()))
}

/// `(countdown, clock)` for a reset time, e.g. `("3h 12m", "20:39")`.
/// `countdown` and `clock` are always computed against the current instant
/// (`Utc::now()`), matching the Python source — neither this nor
/// `build_token_status` accept an injectable clock.
pub fn format_reset(resets_at: &str) -> Result<(String, String), TimestampParseError> {
    let reset_utc = parse_iso8601(resets_at)?;
    Ok(reset_strings(reset_utc))
}

pub(super) fn reset_strings(reset_utc: DateTime<Utc>) -> (String, String) {
    let now = Utc::now();
    let remaining_seconds = (reset_utc - now).num_seconds().max(0);

    let days = remaining_seconds / 86_400;
    let rem = remaining_seconds % 86_400;
    let hours = rem / 3_600;
    let minutes = (rem % 3_600) / 60;

    let countdown = if days > 0 {
        format!("{}d {}h", days, hours)
    } else if hours > 0 {
        format!("{}h {}m", hours, minutes)
    } else {
        format!("{}m", minutes)
    };

    (countdown, reset_clock_string(reset_utc, now))
}

/// Absolute reset time in local time: `"20:39"` same local day as `now_utc`,
/// else `"Jul 5 08:59"` (day not zero-padded, matching Python's `str(day)`).
/// Pure and fully deterministic given both instants — unlike [`format_reset`]
/// this takes no implicit `now`, so it is directly unit-testable.
pub fn reset_clock_string(reset_utc: DateTime<Utc>, now_utc: DateTime<Utc>) -> String {
    let reset_local = reset_utc.with_timezone(&Local);
    let now_local = now_utc.with_timezone(&Local);
    if reset_local.date_naive() == now_local.date_naive() {
        reset_local.format("%H:%M").to_string()
    } else {
        let month = reset_local.format("%b").to_string();
        let time = reset_local.format("%H:%M").to_string();
        format!("{} {} {}", month, reset_local.day(), time)
    }
}

/// `(countdown, clock)` for one usage window, or `None` when unknown.
///
/// Recomputed from `resets_at` at render time: strings cached at fetch time
/// drift as the measurement ages. Falls back to the caller-supplied
/// `cached_countdown` / `cached_clock` (persisted alongside a window without a
/// usable `resets_at`) — stale beats blank.
pub fn fresh_reset_strings(
    resets_at: Option<&str>,
    cached_countdown: Option<&str>,
    cached_clock: Option<&str>,
) -> Option<(String, String)> {
    if let Some(resets_at) = resets_at {
        if !resets_at.is_empty() {
            if let Ok(pair) = format_reset(resets_at) {
                return Some(pair);
            }
        }
    }
    cached_clock.map(|clock| {
        (
            cached_countdown.unwrap_or("?").to_string(),
            clock.to_string(),
        )
    })
}

/// A stored countdown (`"3h 12m"`) as `lang` writes it. The functions above
/// always answer in English, because their answers are cached on disk.
pub fn countdown_in(stored: &str, lang: Lang) -> String {
    match (lang, stored.strip_suffix('m')) {
        (Lang::PtBr, Some(minutes)) => format!("{minutes}min"),
        (Lang::PtBr, None) | (Lang::En, _) => stored.to_string(),
    }
}

/// A stored clock (`"20:39"`, `"Jul 5 08:59"`) as `lang` writes it. Anything
/// in another shape is left as it is.
pub fn clock_in(stored: &str, lang: Lang) -> String {
    let months = match lang {
        Lang::En => return stored.to_string(),
        Lang::PtBr => [
            ("Jan", "jan"),
            ("Feb", "fev"),
            ("Mar", "mar"),
            ("Apr", "abr"),
            ("May", "mai"),
            ("Jun", "jun"),
            ("Jul", "jul"),
            ("Aug", "ago"),
            ("Sep", "set"),
            ("Oct", "out"),
            ("Nov", "nov"),
            ("Dec", "dez"),
        ],
    };
    let parts: Vec<&str> = stored.split(' ').collect();
    if let [month, day, time] = parts[..] {
        if let Some((_, month)) = months.iter().find(|(english, _)| *english == month) {
            return format!("{day} de {month}. {time}");
        }
    }
    stored.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- reset-time formatting (pure, deterministic given both instants) -----

    #[test]
    fn reset_clock_string_same_local_day_is_time_only() {
        // chrono::Local reads TZ from the environment on unix, so this counts
        // as touching it — without the lock it races the suite's set_var calls.
        let _lock = crate::test_support::env_lock();
        let now = Utc::now();
        let clock = reset_clock_string(now, now);
        assert_eq!(clock.len(), 5);
        assert!(clock.contains(':'));
    }

    #[test]
    fn format_reset_far_future_yields_day_granularity_countdown() {
        let _lock = crate::test_support::env_lock();
        let far_future = Utc::now() + chrono::Duration::days(4) + chrono::Duration::hours(2);
        let (countdown, clock) = format_reset(&far_future.to_rfc3339()).unwrap();
        assert!(countdown.contains('d'));
        assert!(!clock.is_empty());
    }

    #[test]
    fn stored_reset_strings_are_translated_and_unknown_shapes_left_alone() {
        for (stored, portuguese) in [
            ("4d 2h", "4d 2h"),
            ("3h 12m", "3h 12min"),
            ("0m", "0min"),
            ("?", "?"),
        ] {
            assert_eq!(countdown_in(stored, Lang::En), stored);
            assert_eq!(countdown_in(stored, Lang::PtBr), portuguese);
        }
        for (stored, portuguese) in [
            ("20:39", "20:39"),
            ("Jul 5 08:59", "5 de jul. 08:59"),
            ("Dec 31 23:00", "31 de dez. 23:00"),
            ("Foo 5 08:59", "Foo 5 08:59"),
            ("", ""),
        ] {
            assert_eq!(clock_in(stored, Lang::En), stored);
            assert_eq!(clock_in(stored, Lang::PtBr), portuguese);
        }
    }

    #[test]
    fn every_month_the_clock_can_write_has_a_translation() {
        let _lock = crate::test_support::env_lock();
        let now = Utc::now();
        for days in (30..=360).step_by(30) {
            let clock = reset_clock_string(now + chrono::Duration::days(days), now);
            assert_ne!(clock_in(&clock, Lang::PtBr), clock);
        }
    }

    #[test]
    fn format_reset_rejects_unparseable_timestamp() {
        assert!(format_reset("not-a-timestamp").is_err());
    }
}
