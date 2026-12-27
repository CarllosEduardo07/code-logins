//! OAuth token refresh and usage-API client for Claude Code accounts.
//!
//! Ported from **claude-swap** (MIT License), <https://github.com/realiti4/claude-swap>,
//! module `oauth.py` (v0.23.0). This is a behavioural port, not a line-for-line
//! transliteration: Python's `str | None` sentinel values become typed Rust
//! enums here (`RefreshError`, `UsageError` — see their doc comments for the
//! exact mapping table). Every non-obvious branch below exists because of a
//! real bug filed against the upstream project; the comments explain why, not
//! just what.
//!
//! Endpoints:
//! - `GET  {USAGE_URL}`       — `anthropic-beta: oauth-2025-04-20`
//! - `POST {OAUTH_TOKEN_URL}` — `refresh_token` grant
//! - `GET  {PROFILE_URL}`
//!
//! Design: network I/O (`try_refresh_oauth_credentials`, `fetch_oauth_profile`,
//! `fetch_usage`, `try_fetch_usage_for_account`) is kept separate from the pure
//! functions (`normalize_usage_response`, `relevant_windows`, `account_headroom`,
//! `format_reset`, `reset_clock_string`, `credential_fingerprint`,
//! `classify_refresh_failure`, ...) so the latter are unit-testable without a
//! server. See the `tests` module of each file.

mod credentials;
mod endpoints;
mod fetch;
mod network;
mod profile;
mod refresh;
mod reset_time;
mod usage;

pub use credentials::{
    build_token_status, credential_fingerprint, extract_access_token, extract_oauth_data,
    is_oauth_token_expired, is_oauth_token_expired_at, login_expires_at, login_ids,
    short_fingerprint,
};
#[cfg(debug_assertions)]
pub use endpoints::use_local_server_for_checks;
pub use endpoints::{
    IDLE_REFRESH_TIMEOUT, OAUTH_BETA_HEADER, OAUTH_CLIENT_ID, OAUTH_EXPIRY_BUFFER_MS,
    OAUTH_TOKEN_URL, PROFILE_URL, USAGE_URL,
};
pub use fetch::{
    fetch_usage, fetch_usage_for_account, try_fetch_usage_for_account, PersistCallback, UsageError,
    UsageFetchError, UsageOutcome,
};
pub use network::{
    fetch_usage_for, is_setup_token, OAuthFuture, OAuthNetwork, ReqwestOAuthNetwork,
};
pub use profile::fetch_oauth_profile;
pub use refresh::{
    classify_refresh_failure, refresh_oauth_credentials, try_refresh_oauth_credentials,
    RefreshError, RefreshOutcome, TokenAccount,
};
pub use reset_time::{
    clock_in, countdown_in, format_reset, fresh_reset_strings, reset_clock_string,
    TimestampParseError,
};
pub use usage::{
    account_headroom, normalize_usage_response, relevant_windows, NormalizeError, OpenSpend,
    ScopedWindow, SpendEntry, UsageResult, Window,
};
