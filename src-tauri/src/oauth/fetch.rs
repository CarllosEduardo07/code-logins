//! Usage fetch (network) — requirements 3, 4.

use std::time::Duration;

use chrono::Utc;
use serde_json::{Map, Value};

use super::credentials::{extract_oauth_data, is_oauth_token_expired};
use super::endpoints::{
    endpoint, login_client, MESSAGES_URL, OAUTH_BETA_HEADER, PROBE_MODEL, USAGE_URL, USER_AGENT,
};
use super::network::{OAuthNetwork, ReqwestOAuthNetwork};
use super::refresh::RefreshError;
use super::usage::{normalize_usage_response, UsageResult};

/// Unclassified network-layer failure exposed only through the injectable
/// transport boundary. Product callers see [`UsageError`] instead.
#[derive(Debug, Clone, PartialEq)]
pub enum UsageFetchError {
    Http {
        status: u16,
        retry_after_s: Option<f64>,
    },
    Timeout,
    Network,
    BadResponse,
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<f64> {
    let raw = headers.get("Retry-After")?.to_str().ok()?;
    let secs: f64 = raw.trim().parse().ok()?;
    Some(secs.max(0.0))
}

/// Requirement 4: raw GET against the usage endpoint, 5s timeout. Non-2xx
/// responses carry the parsed `Retry-After` header (seconds form only — the
/// HTTP-date form is rare enough to ignore, matching the Python source).
async fn request_usage_data(access_token: &str) -> Result<Value, UsageFetchError> {
    ReqwestOAuthNetwork::default()
        .fetch_usage(access_token)
        .await
}

pub(super) async fn request_usage_data_direct(
    access_token: &str,
) -> Result<Value, UsageFetchError> {
    let client = login_client(Duration::from_secs(5)).map_err(|_| UsageFetchError::Network)?;

    let resp = client
        .get(endpoint(USAGE_URL))
        .bearer_auth(access_token)
        .header("anthropic-beta", OAUTH_BETA_HEADER)
        .header("User-Agent", USER_AGENT)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                UsageFetchError::Timeout
            } else {
                UsageFetchError::Network
            }
        })?;

    let status = resp.status();
    if !status.is_success() {
        let retry_after_s = parse_retry_after(resp.headers());
        return Err(UsageFetchError::Http {
            status: status.as_u16(),
            retry_after_s,
        });
    }

    resp.json::<Value>()
        .await
        .map_err(|_| UsageFetchError::BadResponse)
}

/// cswap's header probe: every model reply carries the 5-hour and weekly use
/// in its headers, so ask for a single token and read those.
pub(super) async fn request_usage_via_probe(access_token: &str) -> Result<Value, UsageFetchError> {
    let client = login_client(Duration::from_secs(5)).map_err(|_| UsageFetchError::Network)?;
    let resp = client
        .post(endpoint(MESSAGES_URL))
        .bearer_auth(access_token)
        .header("anthropic-beta", OAUTH_BETA_HEADER)
        .header("anthropic-version", "2023-06-01")
        .header("User-Agent", USER_AGENT)
        .json(&serde_json::json!({
            "model": PROBE_MODEL,
            "max_tokens": 1,
            "system": "You are Claude Code, Anthropic's official CLI for Claude.",
            "messages": [{"role": "user", "content": "hi"}],
        }))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                UsageFetchError::Timeout
            } else {
                UsageFetchError::Network
            }
        })?;
    let status = resp.status();
    let retry_after_s = parse_retry_after(resp.headers());
    let refused = status.as_u16() == 429
        && unified_header(resp.headers(), "status").as_deref() == Some("rejected");
    if !status.is_success() && !refused {
        return Err(UsageFetchError::Http {
            status: status.as_u16(),
            retry_after_s,
        });
    }
    Ok(usage_from_headers(resp.headers(), refused, retry_after_s))
}

fn unified_header(headers: &reqwest::header::HeaderMap, name: &str) -> Option<String> {
    let value = headers.get(format!("anthropic-ratelimit-unified-{name}"))?;
    Some(value.to_str().ok()?.trim().to_string())
}

/// The rate-limit headers in the usage endpoint's own shape. A refused
/// request means the limit it names is spent, whatever its percent says.
fn usage_from_headers(
    headers: &reqwest::header::HeaderMap,
    refused: bool,
    retry_after_s: Option<f64>,
) -> Value {
    let reset = |name: &str| {
        let at = unified_header(headers, name)?.parse::<f64>().ok()?;
        (at > 0.0)
            .then(|| chrono::DateTime::from_timestamp(at as i64, 0))
            .flatten()
    };
    let claim = unified_header(headers, "representative-claim");
    let mut data = Map::new();
    for (prefix, key) in [("5h", "five_hour"), ("7d", "seven_day")] {
        let used = unified_header(headers, &format!("{prefix}-utilization"));
        let spent = refused
            && match claim.as_deref() {
                Some("seven_day") => key == "seven_day",
                _ => key == "five_hour",
            };
        if used.is_none() && !spent {
            continue;
        }
        let pct = used
            .and_then(|used| used.parse::<f64>().ok())
            .filter(|used| used.is_finite() && *used >= 0.0)
            .map(|used| (used * 10_000.0).round() / 100.0);
        let pct = if spent {
            Some(pct.unwrap_or_default().max(100.0))
        } else {
            pct
        };
        let at = reset(&format!("{prefix}-reset")).or_else(|| {
            let wait = chrono::Duration::seconds(retry_after_s? as i64);
            spent.then(|| Utc::now() + wait)
        });
        data.insert(
            key.to_string(),
            serde_json::json!({
                "utilization": pct,
                "resets_at": at.map(|at| at.to_rfc3339()),
            }),
        );
    }
    Value::Object(data)
}

/// Outcome classification for a usage-API fetch attempt.
///
/// Mirrors Python's `UsageOutcome.error: str | None`, built from
/// `_classify_usage_error`'s `kind` (`"http-{code}"`, `"timeout"`,
/// `"network"`, `"bad-response"`, or an exception-type-name fallback) plus
/// the pre-request sentinels added by `try_fetch_usage_for_account`:
///
/// | Python sentinel               | Rust variant                 |
/// |----------------------------------|---------------------------------|
/// | `"no-access-token"`              | `UsageError::NoAccessToken`     |
/// | `"invalid_grant"`                | `UsageError::InvalidGrant`      |
/// | `"refresh-failed"`               | `UsageError::RefreshFailed`     |
/// | `"http-{code}"`                  | `UsageError::Http(code)`        |
/// | `"timeout"`                       | `UsageError::Timeout`           |
/// | `"network"`                       | `UsageError::Network`           |
/// | `"bad-response"`                  | `UsageError::BadResponse`       |
/// | exception-type-name fallback     | `UsageError::Other(String)`     |
#[derive(Debug, Clone, PartialEq)]
pub enum UsageError {
    NoAccessToken,
    InvalidGrant,
    RefreshFailed,
    Http(u16),
    Timeout,
    Network,
    BadResponse,
    Other(String),
}

fn classify_usage_fetch_error(e: &UsageFetchError) -> (UsageError, Option<f64>) {
    match e {
        UsageFetchError::Http {
            status,
            retry_after_s,
        } => (UsageError::Http(*status), *retry_after_s),
        UsageFetchError::Timeout => (UsageError::Timeout, None),
        UsageFetchError::Network => (UsageError::Network, None),
        UsageFetchError::BadResponse => (UsageError::BadResponse, None),
    }
}

fn kind_label(kind: &UsageError) -> String {
    match kind {
        UsageError::Http(code) => format!("http-{}", code),
        UsageError::Timeout => "timeout".to_string(),
        UsageError::Network => "network".to_string(),
        UsageError::BadResponse => "bad-response".to_string(),
        UsageError::Other(s) => s.clone(),
        UsageError::NoAccessToken => "no-access-token".to_string(),
        UsageError::InvalidGrant => "invalid_grant".to_string(),
        UsageError::RefreshFailed => "refresh-failed".to_string(),
    }
}

/// One WARNING-level line with the cause (issue #85 upstream was
/// undiagnosable with failures swallowed at DEBUG). `context` must never
/// carry an email — this is the line users paste into public issues. The
/// server's `Retry-After` rides along when present.
fn log_usage_failure(context: &str, kind: &UsageError, retry_after_s: Option<f64>) {
    let where_str = if context.is_empty() {
        String::new()
    } else {
        format!(" {}", context)
    };
    let mut cause = match retry_after_s {
        Some(s) => format!("{}, retry-after {:.0}s", kind_label(kind), s),
        None => kind_label(kind),
    };
    if matches!(kind, UsageError::Http(429)) {
        // Requirement 4: the endpoint budgets requests per access token;
        // cumulative polling can saturate it. Backoff is the recovery.
        cause.push_str(" (per-token usage budget reached; backing off)");
    }
    log::warn!("Usage fetch failed{}: {}", where_str, cause);
}

/// Fetch usage for a single, already-known-good access token. Never
/// refreshes — callers that need refresh-then-retry semantics use
/// [`try_fetch_usage_for_account`] instead. Errors are logged and folded to
/// `None`, matching the Python source's `fetch_usage`.
pub async fn fetch_usage(access_token: &str) -> Option<UsageResult> {
    match request_usage_data(access_token).await {
        Ok(data) => match normalize_usage_response(&data) {
            Ok(usage) => usage,
            Err(e) => {
                log::warn!("Usage fetch failed: {}", e);
                None
            }
        },
        Err(err) => {
            let (kind, retry_after) = classify_usage_fetch_error(&err);
            log_usage_failure("", &kind, retry_after);
            None
        }
    }
}

/// Result of a usage-API fetch attempt for one account. `usage` can be
/// `Some(None-equivalent)`... concretely, `usage: None` means either failure
/// (`error` set) or a successful round trip whose response carried no window
/// data at all.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageOutcome {
    pub usage: Option<UsageResult>,
    pub error: Option<UsageError>,
    pub retry_after_s: Option<f64>,
}

/// Writes a refreshed credential back to the account store.
///
/// Called as `(account_num, email, credentials)`. Passed in rather than called
/// directly so this module stays free of any dependency on the store layout —
/// `switcher` owns that, and the tests substitute a recorder.
pub type PersistCallback = dyn Fn(&str, &str, &str) -> Result<(), String> + Send + Sync;

fn persist(callback: Option<&PersistCallback>, account_num: &str, email: &str, credentials: &str) {
    let callback = match callback {
        Some(c) => c,
        None => return,
    };
    if let Err(e) = callback(account_num, email, credentials) {
        // No CLI surface here, so the GUI layer is expected to surface
        // persistence failures itself (e.g. a toast) if it cares.
        log::warn!(
            "Refreshed OAuth token for account {} but failed to persist it: {}. \
             The refresh token on disk may now be stale; if the next refresh fails \
             with invalid_grant, sign in to this account again from the Accounts screen.",
            account_num,
            e
        );
    }
}

/// Fetch usage for an account, refreshing an expired token for **inactive**
/// accounts only (requirement 2 — active accounts are never refreshed,
/// Claude Code owns those credentials) and retrying exactly once after a 401
/// for an inactive account (requirement 3).
///
/// `persist_credentials`, when given, is called synchronously with
/// `(account_num, email, rotated_credentials_json)` immediately after any
/// successful refresh, mirroring Python's `persist_credentials` callback.
pub async fn try_fetch_usage_for_account(
    account_num: &str,
    email: &str,
    credentials: &str,
    is_active: bool,
    persist_credentials: Option<&PersistCallback>,
) -> UsageOutcome {
    try_fetch_usage_for_account_with_network(
        &ReqwestOAuthNetwork::default(),
        account_num,
        email,
        credentials,
        is_active,
        persist_credentials,
    )
    .await
}

async fn try_fetch_usage_for_account_with_network(
    network: &dyn OAuthNetwork,
    account_num: &str,
    email: &str,
    credentials: &str,
    is_active: bool,
    persist_credentials: Option<&PersistCallback>,
) -> UsageOutcome {
    // No email in the log context: paste-safe for public issues.
    let context = format!("for account {}", account_num);

    let mut oauth = extract_oauth_data(credentials);
    let mut access_token = match oauth
        .as_ref()
        .and_then(|o| o.get("accessToken"))
        .and_then(|v| v.as_str())
    {
        Some(t) => t.to_string(),
        None => {
            return UsageOutcome {
                usage: None,
                error: Some(UsageError::NoAccessToken),
                retry_after_s: None,
            }
        }
    };

    let mut working_credentials = credentials.to_string();

    let refresh_token_present = oauth
        .as_ref()
        .and_then(|o| o.get("refreshToken"))
        .and_then(|v| v.as_str())
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    let expires_at = oauth
        .as_ref()
        .and_then(|o| o.get("expiresAt"))
        .and_then(|v| v.as_f64());

    if !is_active && refresh_token_present && is_oauth_token_expired(expires_at) {
        let refresh = network.refresh(&working_credentials).await;
        if let Some(new_creds) = refresh.credentials {
            working_credentials = new_creds;
            persist(
                persist_credentials,
                account_num,
                email,
                &working_credentials,
            );
            let new_oauth = extract_oauth_data(&working_credentials);
            if let Some(o) = &new_oauth {
                if let Some(t) = o.get("accessToken").and_then(|v| v.as_str()) {
                    access_token = t.to_string();
                }
            }
            if new_oauth.is_some() {
                oauth = new_oauth;
            }
        } else if refresh.error == Some(RefreshError::InvalidGrant) {
            // The refresh-token lineage is server-rejected: permanently
            // dead. Don't hit the usage endpoint with a token we know is
            // expired — report the permanent failure distinctly so the
            // store can quarantine the account.
            return UsageOutcome {
                usage: None,
                error: Some(UsageError::InvalidGrant),
                retry_after_s: None,
            };
        }
        // A transient refresh failure falls through to try the (expired)
        // token; the 401 path below retries the refresh.
    }

    match network.fetch_usage(&access_token).await {
        Ok(data) => match normalize_usage_response(&data) {
            Ok(usage) => UsageOutcome {
                usage,
                error: None,
                retry_after_s: None,
            },
            Err(e) => UsageOutcome {
                usage: None,
                error: Some(UsageError::Other(e.to_string())),
                retry_after_s: None,
            },
        },
        Err(fetch_err) => {
            let (kind, retry_after) = classify_usage_fetch_error(&fetch_err);
            let is_401 = matches!(fetch_err, UsageFetchError::Http { status: 401, .. });
            let has_refresh = oauth
                .as_ref()
                .and_then(|o| o.get("refreshToken"))
                .and_then(|v| v.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false);

            if !is_401 || is_active || oauth.is_none() || !has_refresh {
                log_usage_failure(&context, &kind, retry_after);
                return UsageOutcome {
                    usage: None,
                    error: Some(kind),
                    retry_after_s: retry_after,
                };
            }

            // Retry once after refreshing on 401 (inactive accounts only,
            // requirement 3). A server-rejected grant means this
            // refresh-token lineage is permanently dead — surface it
            // distinctly (not the generic "refresh-failed") so the store can
            // quarantine instead of retrying a dead token forever.
            let refresh = network.refresh(&working_credentials).await;
            let new_creds = match refresh.credentials {
                Some(c) => c,
                None => {
                    log_usage_failure(&context, &kind, None);
                    let dead = refresh.error == Some(RefreshError::InvalidGrant);
                    return UsageOutcome {
                        usage: None,
                        error: Some(if dead {
                            UsageError::InvalidGrant
                        } else {
                            UsageError::RefreshFailed
                        }),
                        retry_after_s: None,
                    };
                }
            };

            working_credentials = new_creds;
            persist(
                persist_credentials,
                account_num,
                email,
                &working_credentials,
            );
            let refreshed_oauth = extract_oauth_data(&working_credentials);
            let new_token = refreshed_oauth
                .as_ref()
                .and_then(|o| o.get("accessToken"))
                .and_then(|v| v.as_str());
            let new_token = match new_token {
                Some(t) => t.to_string(),
                None => {
                    return UsageOutcome {
                        usage: None,
                        error: Some(UsageError::RefreshFailed),
                        retry_after_s: None,
                    }
                }
            };

            match network.fetch_usage(&new_token).await {
                Ok(data) => match normalize_usage_response(&data) {
                    Ok(usage) => UsageOutcome {
                        usage,
                        error: None,
                        retry_after_s: None,
                    },
                    Err(e) => UsageOutcome {
                        usage: None,
                        error: Some(UsageError::Other(e.to_string())),
                        retry_after_s: None,
                    },
                },
                Err(retry_err) => {
                    let (kind2, retry_after2) = classify_usage_fetch_error(&retry_err);
                    log_usage_failure(&format!("{} after refresh", context), &kind2, retry_after2);
                    UsageOutcome {
                        usage: None,
                        error: Some(kind2),
                        retry_after_s: retry_after2,
                    }
                }
            }
        }
    }
}

/// Usage dict or `None` (see [`try_fetch_usage_for_account`] for the cause).
pub async fn fetch_usage_for_account(
    account_num: &str,
    email: &str,
    credentials: &str,
    is_active: bool,
    persist_credentials: Option<&PersistCallback>,
) -> Option<UsageResult> {
    try_fetch_usage_for_account(
        account_num,
        email,
        credentials,
        is_active,
        persist_credentials,
    )
    .await
    .usage
}

#[cfg(test)]
mod tests {
    use super::super::network::OAuthFuture;
    use super::super::refresh::RefreshOutcome;
    use super::*;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct ScriptedNetwork {
        refreshes: Mutex<VecDeque<RefreshOutcome>>,
        usages: Mutex<VecDeque<Result<Value, UsageFetchError>>>,
        calls: Mutex<Vec<String>>,
    }

    impl OAuthNetwork for ScriptedNetwork {
        fn refresh<'a>(&'a self, credentials: &'a str) -> OAuthFuture<'a, RefreshOutcome> {
            Box::pin(async move {
                let token = extract_oauth_data(credentials)
                    .and_then(|oauth| oauth.get("refreshToken").cloned())
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default();
                self.calls.lock().unwrap().push(format!("refresh:{token}"));
                self.refreshes.lock().unwrap().pop_front().unwrap()
            })
        }

        fn fetch_usage<'a>(
            &'a self,
            access_token: &'a str,
        ) -> OAuthFuture<'a, Result<Value, UsageFetchError>> {
            Box::pin(async move {
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("usage:{access_token}"));
                self.usages.lock().unwrap().pop_front().unwrap()
            })
        }
    }

    #[tokio::test]
    async fn scripted_network_exposes_401_and_preserves_exact_call_order() {
        let original = json!({
            "claudeAiOauth": {
                "accessToken": "a-old",
                "refreshToken": "r-old",
                "expiresAt": 9_999_999_999_999_f64
            }
        })
        .to_string();
        let successor = json!({
            "claudeAiOauth": {
                "accessToken": "a-new",
                "refreshToken": "r-new",
                "expiresAt": 9_999_999_999_999_f64
            }
        })
        .to_string();
        let network = ScriptedNetwork {
            refreshes: Mutex::new(VecDeque::from([RefreshOutcome {
                credentials: Some(successor.clone()),
                error: None,
                token_account: None,
            }])),
            usages: Mutex::new(VecDeque::from([
                Err(UsageFetchError::Http {
                    status: 401,
                    retry_after_s: None,
                }),
                Ok(json!({"five_hour":{"utilization":12.0}})),
            ])),
            calls: Mutex::new(Vec::new()),
        };
        let persisted = Arc::new(Mutex::new(Vec::new()));
        let persisted_for_callback = Arc::clone(&persisted);
        let persist = move |_: &str, _: &str, credentials: &str| {
            persisted_for_callback
                .lock()
                .unwrap()
                .push(credentials.to_string());
            Ok(())
        };

        let result = try_fetch_usage_for_account_with_network(
            &network,
            "2",
            "two@example.com",
            &original,
            false,
            Some(&persist),
        )
        .await;

        assert_eq!(result.usage.unwrap().five_hour.unwrap().pct, 12.0);
        assert_eq!(*persisted.lock().unwrap(), vec![successor]);
        assert_eq!(
            network.calls.into_inner().unwrap(),
            vec!["usage:a-old", "refresh:r-old", "usage:a-new"]
        );
    }

    #[test]
    fn usage_error_kind_labels_match_python_sentinels() {
        assert_eq!(kind_label(&UsageError::Http(429)), "http-429");
        assert_eq!(kind_label(&UsageError::Timeout), "timeout");
        assert_eq!(kind_label(&UsageError::Network), "network");
        assert_eq!(kind_label(&UsageError::BadResponse), "bad-response");
        assert_eq!(kind_label(&UsageError::InvalidGrant), "invalid_grant");
        assert_eq!(kind_label(&UsageError::RefreshFailed), "refresh-failed");
        assert_eq!(kind_label(&UsageError::NoAccessToken), "no-access-token");
    }
}
