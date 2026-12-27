//! Refresh-token grant (network) — requirement 1.

use std::fmt;
use std::time::Duration;

use chrono::Utc;
use serde::Serialize;
use serde_json::{Map, Value};

use super::credentials::short_fingerprint;
use super::endpoints::{endpoint, login_client, OAUTH_CLIENT_ID, OAUTH_TOKEN_URL, USER_AGENT};
use super::network::{OAuthNetwork, ReqwestOAuthNetwork};

/// Account identity optionally carried alongside a token-endpoint response or
/// an `/api/oauth/profile` fetch. `organization_uuid` and `email` are
/// opportunistic (`str | None` in Python); `uuid` is the only field a caller
/// may rely on, and it is only ever `Some` for a non-empty string.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TokenAccount {
    pub uuid: String,
    pub email: Option<String>,
    pub organization_uuid: Option<String>,
}

/// Outcome classification for a refresh-token grant attempt.
///
/// Mirrors Python's `RefreshOutcome.error: str | None`:
///
/// | Python sentinel      | Rust variant                   |
/// |-----------------------|----------------------------------|
/// | `None` (success)      | `RefreshOutcome.error = None`   |
/// | `"invalid_grant"`     | `RefreshError::InvalidGrant`    |
/// | `"no_refresh_token"`  | `RefreshError::NoRefreshToken`  |
/// | `"transient"`         | `RefreshError::Transient`       |
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshError {
    /// The token endpoint itself rejected the grant (see
    /// [`classify_refresh_failure`]): this refresh token is dead and
    /// re-login is required. Permanent — quarantine, stop retrying.
    InvalidGrant,
    /// The stored credential carries no usable refresh token. Also permanent.
    NoRefreshToken,
    /// Network/server error; the refresh token may still be valid. Retry later.
    Transient,
}

/// Result of a refresh-token grant attempt. `credentials` is the full
/// rotated credentials JSON on success, else `None`.
#[derive(Clone)]
pub struct RefreshOutcome {
    pub credentials: Option<String>,
    pub error: Option<RefreshError>,
    /// Opportunistic identity for the account the rotated token belongs to;
    /// `None` when the server omitted it or on failure.
    pub token_account: Option<TokenAccount>,
}

/// Never prints the login.
impl fmt::Debug for RefreshOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RefreshOutcome")
            .field("has_credentials", &self.credentials.is_some())
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// Classify a non-2xx refresh-token response (requirement 1).
///
/// Permanent (`InvalidGrant`) only when the token endpoint returns the exact
/// OAuth JSON error on HTTP 400. Everything else stays `Transient`. A
/// misclassified transient costs one retry; a misclassified permanent would
/// wrongly quarantine a live token.
pub fn classify_refresh_failure(status: u16, body: &str) -> RefreshError {
    let error = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value.get("error")?.as_str().map(str::to_owned));
    if status == 400 && error.as_deref() == Some("invalid_grant") {
        RefreshError::InvalidGrant
    } else {
        RefreshError::Transient
    }
}

fn parse_token_account(resp_data: &Value) -> Option<TokenAccount> {
    let account = resp_data.get("account")?.as_object()?;
    let uuid = account.get("uuid")?.as_str()?.trim();
    if uuid.is_empty() {
        return None;
    }
    let email = account
        .get("email_address")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let organization_uuid = resp_data
        .get("organization")
        .and_then(|o| o.as_object())
        .and_then(|o| o.get("uuid"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Some(TokenAccount {
        uuid: uuid.to_string(),
        email,
        organization_uuid,
    })
}

/// The request may have used up the login while its replacement never reached
/// us. Says so in the log, because the next refresh may then be refused.
fn log_fate_unknown(login: &str, cause: &str) {
    log::warn!("Refresh of login {login}: fate unknown ({cause}); it may have been used up");
}

/// Refresh an OAuth access token via a direct token-endpoint POST, waiting up
/// to [`IDLE_REFRESH_TIMEOUT`].
///
/// Never call this for the ACTIVE account's credentials (requirement 2) —
/// that is a caller-side rule (Claude Code owns those bytes), not something
/// this function can enforce, since it has no notion of "active".
pub async fn try_refresh_oauth_credentials(credentials: &str) -> RefreshOutcome {
    ReqwestOAuthNetwork::default().refresh(credentials).await
}

pub(super) async fn try_refresh_oauth_credentials_direct(
    credentials: &str,
    refresh_timeout: Duration,
) -> RefreshOutcome {
    let data: Value = match serde_json::from_str(credentials) {
        Ok(v) => v,
        Err(_) => {
            return RefreshOutcome {
                credentials: None,
                error: Some(RefreshError::NoRefreshToken),
                token_account: None,
            }
        }
    };

    let oauth: Map<String, Value> = match data.get("claudeAiOauth") {
        Some(Value::Object(map)) => map.clone(),
        _ => {
            return RefreshOutcome {
                credentials: None,
                error: Some(RefreshError::NoRefreshToken),
                token_account: None,
            }
        }
    };

    let refresh_token = match oauth.get("refreshToken").and_then(|v| v.as_str()) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => {
            return RefreshOutcome {
                credentials: None,
                error: Some(RefreshError::NoRefreshToken),
                token_account: None,
            }
        }
    };

    let body = serde_json::json!({
        "grant_type": "refresh_token",
        "refresh_token": refresh_token,
        "client_id": OAUTH_CLIENT_ID,
    });

    let login = short_fingerprint(credentials);

    let client = match login_client(refresh_timeout) {
        Ok(c) => c,
        Err(_) => {
            return RefreshOutcome {
                credentials: None,
                error: Some(RefreshError::Transient),
                token_account: None,
            }
        }
    };

    let send_result = client
        .post(endpoint(OAUTH_TOKEN_URL))
        .header("Content-Type", "application/json")
        .header("User-Agent", USER_AGENT)
        .json(&body)
        .send()
        .await;

    let resp = match send_result {
        Ok(r) => r,
        Err(e) => {
            if e.is_connect() || e.is_builder() {
                log::debug!("Refresh of login {login} was not sent: no connection");
            } else if e.is_timeout() {
                log_fate_unknown(&login, "timeout");
            } else {
                log_fate_unknown(&login, "connection lost");
            }
            return RefreshOutcome {
                credentials: None,
                error: Some(RefreshError::Transient),
                token_account: None,
            };
        }
    };

    let status = resp.status();
    if !status.is_success() {
        let body_text = resp.text().await.unwrap_or_default();
        if status.is_server_error() {
            log_fate_unknown(&login, &format!("http-{}", status.as_u16()));
        } else {
            log::debug!("Refresh of login {login} refused: http-{}", status.as_u16());
        }
        let error = classify_refresh_failure(status.as_u16(), &body_text);
        return RefreshOutcome {
            credentials: None,
            error: Some(error),
            token_account: None,
        };
    }

    let resp_data: Value = match resp.json().await {
        Ok(v) => v,
        Err(_) => {
            log_fate_unknown(&login, "unreadable reply");
            return RefreshOutcome {
                credentials: None,
                error: Some(RefreshError::Transient),
                token_account: None,
            };
        }
    };

    let token_account = parse_token_account(&resp_data);
    let credentials_out =
        apply_refresh_response(credentials, &resp_data, Utc::now().timestamp_millis());
    if credentials_out.is_none() {
        log_fate_unknown(&login, "incomplete reply");
    }

    RefreshOutcome {
        credentials: credentials_out,
        error: None,
        token_account,
    }
}

fn apply_refresh_response(credentials: &str, response: &Value, now_ms: i64) -> Option<String> {
    let mut data: Value = serde_json::from_str(credentials).ok()?;
    let oauth = data.get_mut("claudeAiOauth")?.as_object_mut()?;
    let access_token = response.get("access_token")?.as_str()?;
    let expires_in = response.get("expires_in")?.as_f64()? as i64;

    oauth.insert(
        "accessToken".to_string(),
        Value::String(access_token.to_string()),
    );
    oauth.insert(
        "expiresAt".to_string(),
        Value::Number(serde_json::Number::from(now_ms + expires_in * 1000)),
    );
    if let Some(refresh_token) = response
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        oauth.insert(
            "refreshToken".to_string(),
            Value::String(refresh_token.to_string()),
        );
    }
    if let Some(scope) = response
        .get("scope")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        oauth.insert(
            "scopes".to_string(),
            Value::Array(
                scope
                    .split_whitespace()
                    .map(|value| Value::String(value.to_string()))
                    .collect(),
            ),
        );
    }
    serde_json::to_string(&data).ok()
}

/// Refresh an OAuth access token; `None` on any failure (see [`RefreshOutcome`]
/// for the failure cause).
pub async fn refresh_oauth_credentials(credentials: &str) -> Option<String> {
    try_refresh_oauth_credentials(credentials).await.credentials
}

#[cfg(test)]
mod tests {
    use super::super::credentials::extract_oauth_data;
    use super::*;
    use serde_json::json;

    #[test]
    fn scripted_network_refresh_response_rotates_or_preserves_refresh_token() {
        let original = json!({
            "claudeAiOauth": {
                "accessToken": "a-old",
                "refreshToken": "r-old",
                "expiresAt": 1
            }
        })
        .to_string();
        let rotated = apply_refresh_response(
            &original,
            &json!({"access_token":"a-new","refresh_token":"r-new","expires_in":3600}),
            10_000,
        )
        .unwrap();
        assert_eq!(
            extract_oauth_data(&rotated)
                .unwrap()
                .get("refreshToken")
                .and_then(Value::as_str),
            Some("r-new")
        );

        let preserved = apply_refresh_response(
            &original,
            &json!({"access_token":"a-new","expires_in":3600}),
            10_000,
        )
        .unwrap();
        assert_eq!(
            extract_oauth_data(&preserved)
                .unwrap()
                .get("refreshToken")
                .and_then(Value::as_str),
            Some("r-old")
        );
    }

    // -- error classification -------------------------------------------------

    #[test]
    fn classify_refresh_failure_requires_exact_structured_invalid_grant() {
        assert_eq!(
            classify_refresh_failure(400, r#"{"error":"invalid_grant"}"#),
            RefreshError::InvalidGrant
        );
        assert_eq!(
            classify_refresh_failure(
                400,
                r#"{"error":"invalid_grant","error_description":"expired"}"#
            ),
            RefreshError::InvalidGrant
        );
    }

    #[test]
    fn classify_refresh_failure_never_quarantines_ambiguous_responses() {
        // A marker in prose is not the OAuth token error field.
        assert_eq!(
            classify_refresh_failure(400, "invalid_grant later"),
            RefreshError::Transient
        );
        // Client configuration failures do not prove the grant is dead.
        assert_eq!(
            classify_refresh_failure(400, r#"{"error":"invalid_client"}"#),
            RefreshError::Transient
        );
        // A resource-server status is not a token-endpoint invalid_grant.
        assert_eq!(
            classify_refresh_failure(401, r#"{"error":"invalid_grant"}"#),
            RefreshError::Transient
        );
        assert_eq!(
            classify_refresh_failure(403, r#"{"error":"invalid_grant"}"#),
            RefreshError::Transient
        );
        // Right status, unrelated body.
        assert_eq!(
            classify_refresh_failure(400, "internal error"),
            RefreshError::Transient
        );
        // Marker present but on a status that doesn't mean "grant rejected".
        assert_eq!(
            classify_refresh_failure(500, "invalid_grant"),
            RefreshError::Transient
        );
        // Neither status nor marker.
        assert_eq!(classify_refresh_failure(503, ""), RefreshError::Transient);
        assert_eq!(classify_refresh_failure(401, ""), RefreshError::Transient);
        assert_eq!(
            classify_refresh_failure(400, "{not-json"),
            RefreshError::Transient
        );
    }
}
