//! Profile lookup (network).

use std::time::Duration;

use serde_json::Value;

use super::endpoints::{endpoint, login_client, PROFILE_URL, USER_AGENT};
use super::refresh::TokenAccount;

/// Resolve an OAuth access token to its account identity, or `None`. 5s
/// timeout. Strictly advisory — callers treat `None` as "unresolvable", never
/// as an error, and must not call this while holding a credential/config lock.
pub async fn fetch_oauth_profile(access_token: &str) -> Option<TokenAccount> {
    let client = login_client(Duration::from_secs(5)).ok()?;

    let resp = client
        .get(endpoint(PROFILE_URL))
        .bearer_auth(access_token)
        .header("Content-Type", "application/json")
        .header("User-Agent", USER_AGENT)
        .send()
        .await;

    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            log::debug!("OAuth profile fetch failed: {:?}", e);
            return None;
        }
    };

    let status = resp.status();
    if !status.is_success() {
        if status.as_u16() == 401 {
            // Evidence, not proof: the live access token can't authenticate.
            // Falls back to pre-fix behavior (proceed without identity).
            log::warn!(
                "OAuth profile returned 401 while resolving credential ownership; \
                 proceeding without identity (pre-fix behavior)."
            );
        } else {
            log::debug!("OAuth profile fetch failed: HTTP {}", status.as_u16());
        }
        return None;
    }

    let data: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            log::debug!("OAuth profile fetch failed: {:?}", e);
            return None;
        }
    };

    let account = data.get("account")?.as_object()?;
    let uuid = account.get("uuid")?.as_str()?.trim();
    if uuid.is_empty() {
        log::debug!("OAuth profile response missing account.uuid");
        return None;
    }
    let email = account
        .get("email")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let organization_uuid = data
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
