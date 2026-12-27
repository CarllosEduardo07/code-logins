//! Constants, and the HTTP client every login request goes through.

use std::time::Duration;

pub const OAUTH_BETA_HEADER: &str = "oauth-2025-04-20";
/// Requirement 9: tokens are treated as expired 5 minutes before they actually are.
pub const OAUTH_EXPIRY_BUFFER_MS: i64 = 5 * 60 * 1000;
pub const OAUTH_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
pub const OAUTH_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
pub const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
pub const PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
pub(super) const MESSAGES_URL: &str = "https://api.anthropic.com/v1/messages";
/// The cheapest current model, asked for one word; see [`fetch_usage_for`].
pub(super) const PROBE_MODEL: &str = "claude-haiku-5-5";

/// Identifies this app to Anthropic on every OAuth, usage and profile call.
/// Tracks the crate version so a request can be traced to the build that made it.
pub(super) const USER_AGENT: &str = concat!("code-logins/", env!("CARGO_PKG_VERSION"));

/// How long to wait for an idle account's new login. Generous: a reply that
/// arrives after we gave up costs the account its login.
pub const IDLE_REFRESH_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(debug_assertions)]
static CHECK_SERVER_PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

/// Send every login request to a fake server on this machine. Debug builds
/// only, for throwaway check programs: it does not exist in a release build.
#[cfg(debug_assertions)]
pub fn use_local_server_for_checks(port: u16) {
    let _ = CHECK_SERVER_PORT.set(port);
}

pub(super) fn endpoint(url: &'static str) -> String {
    #[cfg(debug_assertions)]
    if let Some(port) = CHECK_SERVER_PORT.get() {
        let path = url.splitn(4, '/').nth(3).unwrap_or_default();
        return format!("http://127.0.0.1:{port}/{path}");
    }
    url.to_string()
}

/// The client for every request that carries a login. It never follows a
/// redirect, so a login can only ever reach the address it was meant for.
pub(super) fn login_client(timeout: Duration) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
}
