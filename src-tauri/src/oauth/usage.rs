//! Usage-response normalisation (pure) — requirements 5, 6, 7.

use std::fmt;

use chrono::{DateTime, Datelike, Utc};
use serde::Serialize;
use serde_json::Value;

use super::reset_time::format_reset;

/// One 5-hour or 7-day utilization window.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Window {
    pub pct: f64,
    pub resets_at: Option<String>,
    pub countdown: Option<String>,
    pub clock: Option<String>,
}

/// Pay-as-you-go extra-usage spend (requirement 6). A separate axis from the
/// rate-limit windows — deliberately excluded from [`relevant_windows`] /
/// [`account_headroom`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpendEntry {
    /// Major currency units spent, scaled from the API's minor units.
    pub used: f64,
    pub limit: f64,
    pub pct: f64,
    pub currency: String,
    /// The API's own word for how close the cap is — "normal" and so on.
    /// Carried rather than re-derived so the app and the web UI agree.
    pub severity: Option<String>,
    pub resets_at: Option<String>,
    pub countdown: Option<String>,
    pub clock: Option<String>,
}

/// Spend on an account that has no limit set. Money only: there is no percent,
/// so it never takes part in limit logic.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OpenSpend {
    /// Major currency units spent, scaled from the API's minor units.
    pub used: f64,
    pub currency: String,
    pub resets_at: Option<String>,
}

/// The API sends no percent while nothing is spent yet, so work it out from
/// the money. `None` when the limit is zero.
fn spend_percent(sent: Option<&Value>, used: f64, limit: f64) -> Option<f64> {
    match sent.filter(|v| !v.is_null()) {
        Some(pct) => as_finite_f64(pct),
        None if limit > 0.0 => Some(used / limit * 100.0),
        None => None,
    }
}

/// Start of the next calendar month, UTC, as an RFC-3339 instant.
///
/// The usage response carries no reset time for a spend cap — `daily` and
/// `weekly` are null and neither `spend` nor `extra_usage` has a `resets_at`.
/// The cap is a `monthly_limit`, and the web UI shows the same boundary this
/// computes (an "Aug 1, 5:30 AM GMT+5:30" reading is midnight UTC on the 1st),
/// so the instant is derived from the documented monthly cycle rather than
/// invented. If a cap ever resets on a billing anniversary instead, this is
/// the one place that would need to change.
fn next_month_start_utc(now: DateTime<Utc>) -> Option<String> {
    let (year, month) = if now.month() == 12 {
        (now.year().checked_add(1)?, 1)
    } else {
        (now.year(), now.month() + 1)
    };
    chrono::NaiveDate::from_ymd_opt(year, month, 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|dt| {
            DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
}

/// A money amount as the newer `spend` object reports it: minor units plus the
/// exponent that scales them. Reading the exponent rather than dividing by a
/// hard-coded 100 is what makes this right for currencies that do not have two
/// decimal places.
fn money_amount(v: &Value) -> Option<(f64, Option<String>)> {
    let minor = as_finite_f64(v.get("amount_minor")?)?;
    let exponent = v.get("exponent").and_then(|e| e.as_i64()).unwrap_or(2);
    let scale = 10_f64.powi(i32::try_from(exponent).ok()?);
    if scale == 0.0 {
        return None;
    }
    let currency = v
        .get("currency")
        .and_then(|c| c.as_str())
        .map(str::to_string);
    Some((minor / scale, currency))
}

/// The top-level `spend` object → [`SpendEntry`].
///
/// Preferred over `extra_usage`, which carries the same figures in a flatter,
/// older shape: this one states its own minor-unit exponent and its severity,
/// where the other requires assuming cents. Returns `None` when spend is not
/// enabled or any figure is missing, and the caller then falls back.
fn build_spend_from_spend_object(spend: &Value, now: DateTime<Utc>) -> Option<SpendEntry> {
    if !spend
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return None;
    }

    let (used, used_currency) = money_amount(spend.get("used")?)?;
    let (limit, limit_currency) = money_amount(spend.get("limit")?)?;
    let pct = spend_percent(spend.get("percent"), used, limit)?;

    let resets_at = next_month_start_utc(now);
    let (countdown, clock) = match resets_at.as_deref() {
        Some(ra) => match format_reset(ra) {
            Ok((c, cl)) => (Some(c), Some(cl)),
            Err(_) => (None, None),
        },
        None => (None, None),
    };

    Some(SpendEntry {
        used,
        limit,
        pct,
        currency: limit_currency
            .or(used_currency)
            .unwrap_or_else(|| "USD".into()),
        severity: spend
            .get("severity")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        resets_at,
        countdown,
        clock,
    })
}

/// Spend with no limit set, from the `spend` object or, failing that, from
/// `extra_usage` (where a null `monthly_limit` means unlimited).
fn build_open_spend(data: &Value, now: DateTime<Utc>) -> Option<OpenSpend> {
    let is_on = |v: &Value, key: &str| v.get(key).and_then(Value::as_bool).unwrap_or(false);
    let no_limit = |v: &Value, key: &str| v.get(key).is_none_or(Value::is_null);

    let from_spend = || {
        let spend = data.get("spend")?;
        if !is_on(spend, "enabled") || !no_limit(spend, "limit") {
            return None;
        }
        money_amount(spend.get("used")?)
    };
    let from_extra_usage = || {
        let extra = data.get("extra_usage")?;
        if !is_on(extra, "is_enabled") || !no_limit(extra, "monthly_limit") {
            return None;
        }
        let used = as_finite_f64(extra.get("used_credits")?)? / 100.0;
        let currency = extra.get("currency").and_then(Value::as_str);
        Some((used, currency.map(str::to_string)))
    };

    let (used, currency) = from_spend().or_else(from_extra_usage)?;
    Some(OpenSpend {
        used,
        currency: currency.unwrap_or_else(|| "USD".into()),
        resets_at: next_month_start_utc(now),
    })
}

/// One per-model weekly window from the newer `limits[]` array (requirement 5).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScopedWindow {
    pub name: String,
    pub pct: f64,
    pub resets_at: Option<String>,
    pub countdown: Option<String>,
    pub clock: Option<String>,
}

/// Normalised usage-API response. Mirrors the dict `build_usage_result`
/// returns in the Python source.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageResult {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    pub spend: Option<SpendEntry>,
    pub scoped: Vec<ScopedWindow>,
    /// Spend with no limit. Never set together with `spend`.
    pub open_spend: Option<OpenSpend>,
    /// Windows the API sent without a number: `"fiveHour"` / `"sevenDay"`.
    pub unread: Vec<String>,
}

/// Error normalising a raw usage-API response.
///
/// Mirrors the *unguarded* exceptions the Python source lets propagate out of
/// `build_usage_result` for `five_hour` / `seven_day` / `limits[]` entries
/// (a malformed `resets_at` there is not caught locally, unlike inside
/// `extra_usage`; see [`normalize_usage_response`]).
#[derive(Debug, Clone, PartialEq)]
pub enum NormalizeError {
    /// A `resets_at` field on `five_hour`, `seven_day`, or a `limits[]` entry
    /// did not parse. (Python: an uncaught `ValueError` from `format_reset`.)
    Timestamp(String),
    /// `five_hour` / `seven_day` was truthy but had no numeric `utilization`.
    /// (Python: an uncaught `KeyError` indexing `h5["utilization"]`.)
    MissingField(String),
}

impl fmt::Display for NormalizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NormalizeError::Timestamp(msg) => write!(f, "invalid resets_at timestamp: {}", msg),
            NormalizeError::MissingField(field) => write!(f, "missing field: {}", field),
        }
    }
}

impl std::error::Error for NormalizeError {}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

fn as_finite_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse::<f64>().ok(),
        _ => None,
    }
}

/// The window is there but the API has no number for it.
fn has_null_utilization(v: &Value) -> bool {
    v.get("utilization").is_some_and(Value::is_null)
}

/// `five_hour` / `seven_day` → [`Window`]. A missing/non-numeric `utilization`
/// fails the whole normalisation, matching the Python source's unguarded
/// `h5["utilization"]` indexing (an uncaught `KeyError` there propagates all
/// the way out of `build_usage_result`).
fn parse_window(v: &Value) -> Result<Window, NormalizeError> {
    let pct = v
        .get("utilization")
        .and_then(|x| x.as_f64())
        .ok_or_else(|| NormalizeError::MissingField("utilization".to_string()))?;

    let resets_at = v
        .get("resets_at")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty());

    match resets_at {
        Some(ra) => {
            let (countdown, clock) =
                format_reset(ra).map_err(|e| NormalizeError::Timestamp(e.0))?;
            Ok(Window {
                pct,
                resets_at: Some(ra.to_string()),
                countdown: Some(countdown),
                clock: Some(clock),
            })
        }
        None => Ok(Window {
            pct,
            resets_at: None,
            countdown: None,
            clock: None,
        }),
    }
}

/// `extra_usage` → [`SpendEntry`] (requirement 6). `used_credits`,
/// `monthly_limit`, and `utilization` are all nullable: a null `utilization`
/// is worked out from the other two; if either of those is null, missing, or
/// non-numeric, the whole spend entry is skipped — silently,
/// same as the Python source's `except (TypeError, ValueError)` — while the
/// caller keeps whatever `five_hour` / `seven_day` / `scoped` data it already
/// built. A malformed `resets_at` on the spend entry *itself* is caught here
/// too (unlike the top-level windows, see [`parse_window`]) and only drops
/// the spend entry, not the whole response.
fn build_spend_entry(eu: &Value) -> Option<SpendEntry> {
    let used_credits = eu.get("used_credits").filter(|v| !v.is_null());
    let monthly_limit = eu.get("monthly_limit").filter(|v| !v.is_null());

    let used_credits = as_finite_f64(used_credits?)?;
    let monthly_limit = as_finite_f64(monthly_limit?)?;
    let utilization = spend_percent(eu.get("utilization"), used_credits, monthly_limit)?;

    let currency = eu
        .get("currency")
        .and_then(|v| v.as_str())
        .unwrap_or("USD")
        .to_string();

    let resets_at = eu
        .get("resets_at")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let (resets_at, countdown, clock) = match resets_at {
        Some(ra) => match format_reset(ra) {
            Ok((c, cl)) => (Some(ra.to_string()), Some(c), Some(cl)),
            Err(_) => return None,
        },
        None => (None, None, None),
    };

    // No reset field exists on `extra_usage` either, so the monthly boundary is
    // derived here too rather than leaving the entry without one.
    let (resets_at, countdown, clock) = match resets_at {
        Some(_) => (resets_at, countdown, clock),
        None => {
            let derived = next_month_start_utc(Utc::now());
            match derived.as_deref().map(format_reset) {
                Some(Ok((c, cl))) => (derived, Some(c), Some(cl)),
                _ => (derived, None, None),
            }
        }
    };

    Some(SpendEntry {
        used: used_credits / 100.0,
        limit: monthly_limit / 100.0,
        pct: utilization,
        currency,
        severity: None,
        resets_at,
        countdown,
        clock,
    })
}

/// Normalise a raw `/api/oauth/usage` response into [`UsageResult`].
///
/// Mirrors `build_usage_result` in the Python source. Handles both the
/// legacy `five_hour` / `seven_day` keys and the newer `limits[]` array
/// (requirement 5): entries there need a non-empty `scope.model.display_name`
/// and numeric `percent`, everything else is skipped; an absent `limits` key
/// simply yields an empty `scoped` list, never an error. Returns `Ok(None)`
/// when the response carries no window data at all.
pub fn normalize_usage_response(data: &Value) -> Result<Option<UsageResult>, NormalizeError> {
    let mut five_hour = None;
    let mut seven_day = None;
    let mut spend = None;
    let mut scoped = Vec::new();
    let mut unread = Vec::new();

    if let Some(h5) = data.get("five_hour") {
        if has_null_utilization(h5) {
            unread.push("fiveHour".to_string());
        } else if truthy(h5) {
            five_hour = Some(parse_window(h5)?);
        }
    }

    if let Some(d7) = data.get("seven_day") {
        if has_null_utilization(d7) {
            unread.push("sevenDay".to_string());
        } else if truthy(d7) {
            seven_day = Some(parse_window(d7)?);
        }
    }

    // The newer top-level object first — it states its own minor-unit exponent
    // and severity, where `extra_usage` requires assuming cents. Both carry the
    // same figures on a live enterprise account; only the older one is
    // guaranteed present on older responses.
    if let Some(s) = data.get("spend") {
        spend = build_spend_from_spend_object(s, Utc::now());
    }

    if spend.is_none() {
        if let Some(eu) = data.get("extra_usage") {
            if truthy(eu) {
                let is_enabled = eu
                    .get("is_enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if is_enabled {
                    spend = build_spend_entry(eu);
                }
            }
        }
    }

    let open_spend = match spend {
        Some(_) => None,
        None => build_open_spend(data, Utc::now()),
    };

    if let Some(Value::Array(limits)) = data.get("limits") {
        for lim in limits {
            let lim_obj = match lim.as_object() {
                Some(o) => o,
                None => continue,
            };
            let name = lim_obj
                .get("scope")
                .and_then(|s| s.as_object())
                .and_then(|s| s.get("model"))
                .and_then(|m| m.as_object())
                .and_then(|m| m.get("display_name"))
                .and_then(|v| v.as_str());
            let pct = lim_obj.get("percent").and_then(|v| v.as_f64());
            let (name, pct) = match (name, pct) {
                (Some(n), Some(p)) if !n.is_empty() => (n, p),
                _ => continue,
            };
            let resets_at = lim_obj
                .get("resets_at")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());
            let (resets_at, countdown, clock) = match resets_at {
                Some(ra) => {
                    let (c, cl) = format_reset(ra).map_err(|e| NormalizeError::Timestamp(e.0))?;
                    (Some(ra.to_string()), Some(c), Some(cl))
                }
                None => (None, None, None),
            };
            scoped.push(ScopedWindow {
                name: name.to_string(),
                pct,
                resets_at,
                countdown,
                clock,
            });
        }
    }

    let has_any = five_hour.is_some()
        || seven_day.is_some()
        || spend.is_some()
        || open_spend.is_some()
        || !scoped.is_empty()
        || !unread.is_empty();
    if has_any {
        Ok(Some(UsageResult {
            five_hour,
            seven_day,
            spend,
            scoped,
            open_spend,
            unread,
        }))
    } else {
        Ok(None)
    }
}

/// Every `(label, pct, resets_at)` window that gates this account.
///
/// Always the 5-hour (`"5h"`) and 7-day (`"7d"`) windows. When `models` is
/// non-empty, each named per-model weekly `scoped` window is included too
/// (matched case-insensitively on display name; the sentinel `"all"` matches
/// every scoped window). `spend` is a separate axis and is deliberately
/// excluded.
pub fn relevant_windows(
    usage: Option<&UsageResult>,
    models: &[&str],
) -> Vec<(String, f64, Option<String>)> {
    let mut windows = Vec::new();
    let usage = match usage {
        Some(u) => u,
        None => return windows,
    };

    if let Some(w) = &usage.five_hour {
        windows.push(("5h".to_string(), w.pct, w.resets_at.clone()));
    }
    if let Some(w) = &usage.seven_day {
        windows.push(("7d".to_string(), w.pct, w.resets_at.clone()));
    }

    if !models.is_empty() {
        let wanted: std::collections::HashSet<String> =
            models.iter().map(|m| m.to_lowercase()).collect();
        let match_all = wanted.contains("all");
        for s in &usage.scoped {
            if match_all || wanted.contains(&s.name.to_lowercase()) {
                windows.push((s.name.clone(), s.pct, s.resets_at.clone()));
            }
        }
    }

    windows
}

/// Remaining percentage before this account hits a rate-limit window
/// (requirement 7). Returns the headroom of the *binding* window
/// (`100 - max(pct)`), so `<= 0` means the account is at or over a limit.
/// Returns `None` when usage is unavailable or carries no window data —
/// callers must treat that as "unknown", never auto-skip the account.
pub fn account_headroom(usage: Option<&UsageResult>, models: &[&str]) -> Option<f64> {
    let pcts: Vec<f64> = relevant_windows(usage, models)
        .into_iter()
        .map(|(_, pct, _)| pct)
        .collect();
    if pcts.is_empty() {
        return None;
    }
    let max_pct = pcts.into_iter().fold(f64::MIN, f64::max);
    Some(100.0 - max_pct)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // -- usage-response normaliser: legacy shape -----------------------------

    #[test]
    fn normalize_legacy_five_hour_seven_day_shape() {
        // Reaches format_reset -> chrono::Local -> getenv("TZ") on unix.
        let _lock = crate::test_support::env_lock();
        let data = json!({
            "five_hour": {"utilization": 42.5, "resets_at": "2026-07-28T23:00:00Z"},
            "seven_day": {"utilization": 10.0}
        });
        let result = normalize_usage_response(&data).unwrap().unwrap();

        let h5 = result.five_hour.unwrap();
        assert_eq!(h5.pct, 42.5);
        assert!(h5.resets_at.is_some());
        assert!(h5.countdown.is_some());
        assert!(h5.clock.is_some());

        let d7 = result.seven_day.unwrap();
        assert_eq!(d7.pct, 10.0);
        assert!(d7.resets_at.is_none());
        assert!(d7.countdown.is_none());

        assert!(result.scoped.is_empty());
        assert!(result.spend.is_none());
    }

    #[test]
    fn normalize_empty_five_hour_dict_is_skipped() {
        // Python's `if h5:` is false for an empty dict.
        let data = json!({ "five_hour": {}, "seven_day": {"utilization": 5.0} });
        let result = normalize_usage_response(&data).unwrap().unwrap();
        assert!(result.five_hour.is_none());
        assert_eq!(result.seven_day.unwrap().pct, 5.0);
    }

    #[test]
    fn normalize_missing_utilization_is_an_error() {
        // Mirrors the Python source's uncaught KeyError from h5["utilization"].
        let data = json!({ "five_hour": {"resets_at": "2026-07-28T23:00:00Z"} });
        let err = normalize_usage_response(&data).unwrap_err();
        assert!(matches!(err, NormalizeError::MissingField(_)));
    }

    // -- usage-response normaliser: limits[] shape ---------------------------

    #[test]
    fn normalize_limits_array_shape() {
        let _lock = crate::test_support::env_lock();
        let data = json!({
            "limits": [
                {
                    "scope": {"model": {"display_name": "Fable"}},
                    "percent": 55.0,
                    "resets_at": "2026-08-01T00:00:00Z"
                },
                {"scope": {"model": {"display_name": ""}}, "percent": 10.0},
                {"scope": {}, "percent": 5.0},
                {"percent": 5.0},
                "not-an-object"
            ]
        });
        let result = normalize_usage_response(&data).unwrap().unwrap();
        assert_eq!(result.scoped.len(), 1);
        assert_eq!(result.scoped[0].name, "Fable");
        assert_eq!(result.scoped[0].pct, 55.0);
        assert!(result.scoped[0].resets_at.is_some());
    }

    #[test]
    fn normalize_absent_limits_yields_no_scoped_and_is_not_an_error() {
        let data = json!({ "five_hour": {"utilization": 1.0} });
        let result = normalize_usage_response(&data).unwrap().unwrap();
        assert!(result.scoped.is_empty());
    }

    #[test]
    fn normalize_no_window_data_at_all_yields_none() {
        let data = json!({});
        let result = normalize_usage_response(&data).unwrap();
        assert!(result.is_none());
    }

    // -- nullable extra_usage / spend (requirement 6) ------------------------

    /// The exact shape a live enterprise account returns, captured from a real
    /// response. Every figure here was observed, not assumed: `amount_minor`
    /// with an `exponent`, no reset field anywhere, and no rate-limit windows
    /// at all. If the API changes, this is the test that should fail first.
    #[test]
    fn live_enterprise_shape_reads_from_the_spend_object() {
        let data = json!({
            "five_hour": null,
            "seven_day": null,
            "limits": [],
            "extra_usage": {
                "credits_ever_enabled": true, "currency": "USD", "decimal_places": 2,
                "is_enabled": true, "monthly_limit": 20000, "spend_limit_reached": false,
                "used_credits": 308.0, "user_disabled": false, "utilization": 1.54
            },
            "spend": {
                "enabled": true,
                "percent": 2,
                "severity": "normal",
                "limit": {"amount_minor": 20000, "currency": "USD", "exponent": 2},
                "used": {"amount_minor": 308, "currency": "USD", "exponent": 2}
            }
        });

        let result = normalize_usage_response(&data).unwrap().unwrap();
        // No rate-limit windows: the cap is the account's only limit.
        assert!(result.five_hour.is_none());
        assert!(result.seven_day.is_none());
        assert!(result.scoped.is_empty());

        let spend = result
            .spend
            .expect("spend must survive with no windows present");
        assert_eq!(spend.used, 3.08);
        assert_eq!(spend.limit, 200.0);
        assert_eq!(spend.currency, "USD");
        assert_eq!(spend.severity.as_deref(), Some("normal"));
        // Derived: the response carries no reset for a spend cap at all.
        assert!(
            spend.resets_at.is_some(),
            "monthly boundary must be derived"
        );
    }

    /// `exponent` is read rather than assumed. A currency with no minor unit
    /// would otherwise be divided by 100 and reported at a hundredth of itself.
    #[test]
    fn spend_object_honours_a_non_two_exponent() {
        let data = json!({
            "spend": {
                "enabled": true,
                "percent": 50,
                "limit": {"amount_minor": 5000, "currency": "JPY", "exponent": 0},
                "used": {"amount_minor": 2500, "currency": "JPY", "exponent": 0}
            }
        });
        let spend = normalize_usage_response(&data)
            .unwrap()
            .unwrap()
            .spend
            .unwrap();
        assert_eq!(spend.used, 2500.0);
        assert_eq!(spend.limit, 5000.0);
        assert_eq!(spend.currency, "JPY");
    }

    /// Disabled spend is not a cap, and must not become a binding window.
    #[test]
    fn disabled_spend_object_falls_through() {
        let data = json!({
            "five_hour": {"utilization": 12.0},
            "spend": {"enabled": false, "percent": 0, "limit": null, "used": null}
        });
        let result = normalize_usage_response(&data).unwrap().unwrap();
        assert!(result.spend.is_none());
        assert!(result.five_hour.is_some());
    }

    #[test]
    fn extra_usage_all_fields_present_yields_spend_in_dollars() {
        let data = json!({
            "extra_usage": {
                "is_enabled": true,
                "used_credits": 1234,
                "monthly_limit": 5000,
                "utilization": 24.68,
                "currency": "USD"
            }
        });
        let result = normalize_usage_response(&data).unwrap().unwrap();
        let spend = result.spend.unwrap();
        assert_eq!(spend.used, 12.34);
        assert_eq!(spend.limit, 50.0);
        assert_eq!(spend.pct, 24.68);
        assert_eq!(spend.currency, "USD");
    }

    #[test]
    fn extra_usage_null_used_credits_skips_only_spend() {
        let data = json!({
            "five_hour": {"utilization": 1.0},
            "extra_usage": {
                "is_enabled": true,
                "used_credits": null,
                "monthly_limit": 5000,
                "utilization": 24.68
            }
        });
        let result = normalize_usage_response(&data).unwrap().unwrap();
        assert!(result.spend.is_none());
        assert!(result.five_hour.is_some());
    }

    #[test]
    fn extra_usage_null_monthly_limit_is_spend_without_a_limit() {
        let data = json!({
            "extra_usage": {
                "is_enabled": true,
                "used_credits": 100,
                "monthly_limit": null,
                "utilization": 10.0
            }
        });
        let result = normalize_usage_response(&data).unwrap().unwrap();
        assert!(result.spend.is_none());
        // No limit set: the money used is still shown, with nothing to compare it to.
        assert_eq!(result.open_spend.unwrap().used, 1.0);
    }

    #[test]
    fn extra_usage_not_enabled_yields_no_spend() {
        let data = json!({
            "extra_usage": {
                "is_enabled": false,
                "used_credits": 100,
                "monthly_limit": 5000,
                "utilization": 10.0
            }
        });
        let result = normalize_usage_response(&data).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn extra_usage_missing_utilization_is_worked_out_from_the_money() {
        let data = json!({
            "extra_usage": {
                "is_enabled": true,
                "used_credits": 100,
                "monthly_limit": 5000
            }
        });
        let result = normalize_usage_response(&data).unwrap().unwrap();
        // $1 of a $50 limit.
        assert_eq!(result.spend.unwrap().pct, 2.0);
        assert!(result.open_spend.is_none());
    }

    // -- headroom math (requirement 7) ---------------------------------------

    #[test]
    fn headroom_is_100_minus_max_binding_window() {
        let usage = UsageResult {
            five_hour: Some(Window {
                pct: 80.0,
                resets_at: None,
                countdown: None,
                clock: None,
            }),
            seven_day: Some(Window {
                pct: 30.0,
                resets_at: None,
                countdown: None,
                clock: None,
            }),
            spend: None,
            open_spend: None,
            unread: vec![],
            scoped: vec![],
        };
        assert_eq!(account_headroom(Some(&usage), &[]), Some(20.0));
    }

    #[test]
    fn headroom_is_none_when_usage_unknown() {
        assert_eq!(account_headroom(None, &[]), None);
    }

    #[test]
    fn headroom_is_none_when_usage_has_no_windows() {
        let usage = UsageResult {
            five_hour: None,
            seven_day: None,
            spend: None,
            open_spend: None,
            unread: vec![],
            scoped: vec![],
        };
        assert_eq!(account_headroom(Some(&usage), &[]), None);
    }

    #[test]
    fn headroom_folds_in_named_scoped_models_only_when_requested() {
        let usage = UsageResult {
            five_hour: Some(Window {
                pct: 10.0,
                resets_at: None,
                countdown: None,
                clock: None,
            }),
            seven_day: None,
            spend: None,
            open_spend: None,
            unread: vec![],
            scoped: vec![ScopedWindow {
                name: "Fable".to_string(),
                pct: 95.0,
                resets_at: None,
                countdown: None,
                clock: None,
            }],
        };
        // Not requested: scoped window ignored, 5h binds.
        assert_eq!(account_headroom(Some(&usage), &[]), Some(90.0));
        // Requested by name (case-insensitive): scoped window binds instead.
        assert_eq!(account_headroom(Some(&usage), &["fable"]), Some(5.0));
        // "all" sentinel matches every scoped window.
        assert_eq!(account_headroom(Some(&usage), &["all"]), Some(5.0));
    }
}
