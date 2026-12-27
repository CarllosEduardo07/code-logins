//! Credential parsing (pure).

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::endpoints::OAUTH_EXPIRY_BUFFER_MS;
use super::reset_time::reset_strings;

/// Extract the OAuth access token from a credentials JSON string.
pub fn extract_access_token(credentials: &str) -> Option<String> {
    let data: Value = serde_json::from_str(credentials).ok()?;
    data.get("claudeAiOauth")?
        .get("accessToken")?
        .as_str()
        .map(|s| s.to_string())
}

/// Extract the `claudeAiOauth` payload from a credentials JSON string, if it
/// parses and the field is present and is itself an object.
pub fn extract_oauth_data(credentials: &str) -> Option<Map<String, Value>> {
    let data: Value = serde_json::from_str(credentials).ok()?;
    match data.get("claudeAiOauth") {
        Some(Value::Object(map)) => Some(map.clone()),
        _ => None,
    }
}

/// Stable identity fingerprint for a stored credential (requirement 8).
///
/// Refresh-token hash when one exists (survives access-token rotation, so two
/// generations of the same OAuth lineage compare equal); full-content hash
/// otherwise (API keys and setup-tokens rotate never, so content identity is
/// lineage identity). `None` only for empty input — a caller comparing "did
/// the credential change?" must never get `None` for real bytes, or every
/// comparison against it would degenerate to "changed".
pub fn credential_fingerprint(credentials: &str) -> Option<String> {
    if credentials.is_empty() {
        return None;
    }
    let refresh_token = extract_oauth_data(credentials).and_then(|oauth| {
        oauth
            .get("refreshToken")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    });
    if let Some(token) = refresh_token {
        if !token.is_empty() {
            return Some(format!("sha256:{}", sha256_hex(&token)));
        }
    }
    Some(format!("sha256-full:{}", sha256_hex(credentials)))
}

/// First 12 characters of the fingerprint: enough to follow one login through
/// the log, useless for anything else.
pub fn short_fingerprint(credentials: &str) -> String {
    let fingerprint = credential_fingerprint(credentials).unwrap_or_default();
    let hash = fingerprint.rsplit(':').next().unwrap_or_default();
    hash.chars().take(12).collect()
}

/// `(account, organisation)` ids Claude Code keeps inside the login itself.
/// `None` for an id that is absent or empty.
pub fn login_ids(credentials: &str) -> (Option<String>, Option<String>) {
    let Some(oauth) = extract_oauth_data(credentials) else {
        return (None, None);
    };
    let id = |key: &str| {
        oauth
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    (id("accountUuid"), id("organizationUuid"))
}

/// When the login itself runs out (`refreshTokenExpiresAt`), as an ISO time.
/// `None` means unknown, never expired.
pub fn login_expires_at(credentials: &str) -> Option<String> {
    let ms = extract_oauth_data(credentials)?
        .get("refreshTokenExpiresAt")?
        .as_f64()
        .filter(|ms| ms.is_finite() && *ms > 0.0)?;
    DateTime::<Utc>::from_timestamp_millis(ms as i64)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    crate::hex::lower(&hasher.finalize())
}

/// Return whether an OAuth token is expired or about to expire (5-minute
/// buffer, requirement 9). `None` (no `expiresAt`, or not numeric in the
/// source JSON) is treated as "not expired" — matching Python's
/// `isinstance(expires_at, (int, float))` guard. Zero or less is unknown too:
/// it is written beside logins that still work.
pub fn is_oauth_token_expired(expires_at: Option<f64>) -> bool {
    is_oauth_token_expired_at(expires_at, Utc::now().timestamp_millis() as f64)
}

/// Deterministic form of [`is_oauth_token_expired`] for coordinators and tests
/// that already have an authoritative clock reading.
pub fn is_oauth_token_expired_at(expires_at: Option<f64>, now_ms: f64) -> bool {
    let expires_at = match expires_at {
        Some(v) if v > 0.0 => v,
        _ => return false,
    };
    now_ms + OAUTH_EXPIRY_BUFFER_MS as f64 >= expires_at
}

/// Short debug summary of stored OAuth token state, e.g.
/// `"oauth: fresh, refresh token yes, expires 20:39 in 3h 12m"`.
pub fn build_token_status(credentials: &str) -> Option<String> {
    let oauth = extract_oauth_data(credentials)?;

    let has_refresh_token = oauth
        .get("refreshToken")
        .and_then(|v| v.as_str())
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    let refresh_str = if has_refresh_token { "yes" } else { "no" };

    let expires_at = match oauth.get("expiresAt").and_then(|v| v.as_f64()) {
        Some(v) if v > 0.0 => v,
        _ => {
            return Some(format!(
                "oauth: unknown expiry, refresh token {}",
                refresh_str
            ))
        }
    };

    let expires_utc = DateTime::<Utc>::from_timestamp_millis(expires_at as i64)?;
    let state = if is_oauth_token_expired(Some(expires_at)) {
        "expired"
    } else {
        "fresh"
    };
    let (countdown, clock) = reset_strings(expires_utc);

    Some(format!(
        "oauth: {}, refresh token {}, expires {} in {}",
        state, refresh_str, clock, countdown
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // -- credential fingerprinting (requirement 8) ---------------------------

    #[test]
    fn credential_fingerprint_empty_input_is_none() {
        assert_eq!(credential_fingerprint(""), None);
    }

    #[test]
    fn credential_fingerprint_prefers_refresh_token_hash() {
        let creds = json!({
            "claudeAiOauth": {"accessToken": "a1", "refreshToken": "r1"}
        })
        .to_string();
        let fp = credential_fingerprint(&creds).unwrap();
        assert!(fp.starts_with("sha256:"));
        assert!(!fp.starts_with("sha256-full:"));

        // Rotating just the access token doesn't change the fingerprint.
        let creds2 = json!({
            "claudeAiOauth": {"accessToken": "a2-rotated", "refreshToken": "r1"}
        })
        .to_string();
        assert_eq!(credential_fingerprint(&creds2), Some(fp));
    }

    #[test]
    fn credential_fingerprint_falls_back_to_full_content_hash() {
        let creds = json!({"claudeAiOauth": {"accessToken": "a1"}}).to_string();
        let fp = credential_fingerprint(&creds).unwrap();
        assert!(fp.starts_with("sha256-full:"));
    }

    // -- token expiry (requirement 9) -----------------------------------------

    #[test]
    fn token_expiry_uses_five_minute_buffer() {
        let now_ms = 1_700_000_000_000.0;
        assert!(!is_oauth_token_expired_at(None, now_ms));
        assert!(!is_oauth_token_expired_at(
            Some(now_ms + 10.0 * 60_000.0),
            now_ms
        ));
        assert!(is_oauth_token_expired_at(
            Some(now_ms + 1.0 * 60_000.0),
            now_ms
        ));
        assert!(is_oauth_token_expired_at(Some(now_ms - 60_000.0), now_ms));
        assert!(is_oauth_token_expired_at(
            Some(now_ms + OAUTH_EXPIRY_BUFFER_MS as f64),
            now_ms
        ));
    }
}
