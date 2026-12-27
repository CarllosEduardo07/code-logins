//! The injectable transport for refresh and usage requests, and its real
//! implementation.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde_json::Value;

use super::credentials::{extract_access_token, extract_oauth_data};
use super::endpoints::IDLE_REFRESH_TIMEOUT;
use super::fetch::{request_usage_data_direct, request_usage_via_probe, UsageFetchError};
use super::refresh::{try_refresh_oauth_credentials_direct, RefreshOutcome};

pub type OAuthFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait OAuthNetwork: Send + Sync {
    fn refresh<'a>(&'a self, credentials: &'a str) -> OAuthFuture<'a, RefreshOutcome>;

    fn fetch_usage<'a>(
        &'a self,
        access_token: &'a str,
    ) -> OAuthFuture<'a, Result<Value, UsageFetchError>>;

    /// The same numbers for a setup token, which the usage endpoint refuses.
    fn probe_usage<'a>(
        &'a self,
        _access_token: &'a str,
    ) -> OAuthFuture<'a, Result<Value, UsageFetchError>> {
        Box::pin(async { Err(UsageFetchError::BadResponse) })
    }
}

/// Whether this is a `claude setup-token` login. Console keys are stored the
/// same way but are billed per request, so they never count as one.
pub fn is_setup_token(credentials: &str) -> bool {
    let Some(oauth) = extract_oauth_data(credentials) else {
        return false;
    };
    let text = |field| oauth.get(field).and_then(Value::as_str).unwrap_or_default();
    text("refreshToken").is_empty() && text("accessToken").starts_with("sk-ant-oat")
}

/// Ask for a login's usage the way that login allows.
pub async fn fetch_usage_for(
    network: &dyn OAuthNetwork,
    credentials: &str,
) -> Result<Value, UsageFetchError> {
    let token = extract_access_token(credentials).ok_or(UsageFetchError::BadResponse)?;
    if is_setup_token(credentials) {
        network.probe_usage(&token).await
    } else {
        network.fetch_usage(&token).await
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ReqwestOAuthNetwork {
    refresh_timeout: Duration,
}

impl ReqwestOAuthNetwork {
    pub fn with_refresh_timeout(refresh_timeout: Duration) -> Self {
        Self { refresh_timeout }
    }
}

impl Default for ReqwestOAuthNetwork {
    fn default() -> Self {
        Self::with_refresh_timeout(IDLE_REFRESH_TIMEOUT)
    }
}

impl OAuthNetwork for ReqwestOAuthNetwork {
    fn refresh<'a>(&'a self, credentials: &'a str) -> OAuthFuture<'a, RefreshOutcome> {
        Box::pin(try_refresh_oauth_credentials_direct(
            credentials,
            self.refresh_timeout,
        ))
    }

    fn fetch_usage<'a>(
        &'a self,
        access_token: &'a str,
    ) -> OAuthFuture<'a, Result<Value, UsageFetchError>> {
        Box::pin(request_usage_data_direct(access_token))
    }

    fn probe_usage<'a>(
        &'a self,
        access_token: &'a str,
    ) -> OAuthFuture<'a, Result<Value, UsageFetchError>> {
        Box::pin(request_usage_via_probe(access_token))
    }
}
