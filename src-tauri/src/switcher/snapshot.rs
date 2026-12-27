//! Every account with its usage, as the UI and the poller read it.

use std::time::Duration;

use super::accounts::read_accounts;
use super::active_usage::{complete_oauth, fetch_active_usage, ActiveUsageError};
use super::error::SwitchError;
use super::generation_store::production_refresh_coordinator;
use super::registry::GuiStoreHost;
use crate::credentials::{self, CredentialStore};
use crate::model::{
    Account, EnvKind, EnvStatus, Environment, OpenSpend, Snapshot, SpendWindow, Usage, UsageStatus,
    UsageWindow,
};
use crate::oauth;
use crate::oauth_refresh::{self, AccountIdentity};
use crate::paths;

// ---------------------------------------------------------------------------
// Snapshot (accounts + freshly-fetched usage).
// ---------------------------------------------------------------------------

/// Accounts plus freshly-fetched usage, wrapped in the single `Native`
/// [`Environment`] this port produces (WSL/profile environments are out of
/// scope here; see `crate::wsl`).
///
/// No credential store is carried across an await. Profile and final usage
/// requests run unlocked; the active refresh grant uses the bounded lease and
/// credential-lock exception documented above. A per-account usage-fetch
/// failure degrades that account to [`UsageStatus::Stale`] rather than
/// failing the whole snapshot; a disabled account's status is left alone
/// either way. (This port has no persistent usage cache — `oauth.rs` and
/// `credentials.rs` are the only reused modules in scope — so "last-known"
/// degrades to "no reading, marked Stale" rather than serving a genuinely
/// cached prior measurement; see the port report.)
/// A snapshot, plus what the usage fetch behind it actually did.
///
/// The snapshot alone collapses every fetch failure into
/// [`UsageStatus::Stale`]/[`UsageStatus::Unavailable`], which is right for the
/// UI — a reader does not care whether the network dropped or the endpoint
/// refused — and wrong for the request budget, which has to back off for one
/// of those and not the other.
#[derive(Debug)]
pub struct SnapshotFetch {
    pub snapshot: Snapshot,
    /// Any account's usage fetch came back HTTP 429.
    pub rate_limited: bool,
}

/// How long one idle account may hold up everybody's numbers.
const IDLE_READING_WAIT: Duration = Duration::from_secs(6);

pub async fn read_snapshot() -> Result<SnapshotFetch, SwitchError> {
    let mut rate_limited = false;
    // Last-good readings, so a failed fetch shows what was true a moment ago
    // rather than a screen of blanks. See usage_cache for the trust model.
    let mut cache = crate::usage_cache::UsageCache::load();
    let accounts = read_accounts()?;
    let coordinator = production_refresh_coordinator(Duration::from_secs(10));

    // Phase 1 — read every credential up front, then DROP the store before any
    // network call happens.
    //
    // Two reasons, and they point the same way. It mirrors the rule inherited
    // from upstream that no store or lock may be held across I/O. And
    // `CredentialStore` is not `Send`, so holding it across an `.await` makes
    // this future non-`Send`, which Tauri rejects outright for async commands.
    let mut pending: Vec<(Account, Option<credentials::ActiveCredentials>, String)> =
        Vec::with_capacity(accounts.len());
    {
        let mut store = CredentialStore::new(GuiStoreHost);
        for mut account in accounts {
            if account.is_pay_as_you_go() {
                pending.push((account, None, String::new()));
                continue;
            }
            let backup =
                store.read_account_credentials(&account.number.to_string(), &account.email);
            let creds = account.active.then(|| store.read_active_credentials());
            let live = creds.as_ref().and_then(|active| active.value.as_deref());
            let login = live.filter(|live| complete_oauth(live)).unwrap_or(&backup);
            account.login_expires_at = oauth::login_expires_at(login);
            pending.push((account, creds, backup));
        }
    }

    // Phase 2 — network work, with no credential store held.
    let mut measured = Vec::with_capacity(pending.len());
    for (mut account, creds, backup) in pending {
        // An API key has no quota to measure: it is billed per request, and
        // its dollar figures are attached below from the billing cache.
        if account.is_pay_as_you_go() {
            measured.push(account);
            continue;
        }
        let num = account.number.to_string();

        let result = if account.active {
            match creds {
                None => Some(Err(oauth_refresh::RefreshCoordinatorError::RefreshFailed(
                    None,
                ))),
                Some(active)
                    if active.value.is_none()
                        || (active.keychain_unavailable
                            && active.value.as_deref().unwrap_or_default().is_empty()) =>
                {
                    Some(Err(oauth_refresh::RefreshCoordinatorError::RefreshFailed(
                        None,
                    )))
                }
                Some(active) => {
                    let creds = active.value.unwrap_or_default();
                    match fetch_active_usage(&account, &creds, &backup).await {
                        Err(ActiveUsageError::ForeignCredential) => {
                            account.usage_status = UsageStatus::ForeignCredential;
                            log::warn!(
                            "active credential resolves to a different account than slot {num}; usage attribution suppressed"
                        );
                            None
                        }
                        Ok(usage) => Some(Ok(usage)),
                        Err(ActiveUsageError::Missing) => None,
                        Err(ActiveUsageError::ReloginRequired) => {
                            Some(Err(oauth_refresh::RefreshCoordinatorError::ReloginRequired))
                        }
                        Err(ActiveUsageError::RateLimited) => {
                            Some(Err(oauth_refresh::RefreshCoordinatorError::Usage(
                                oauth::UsageError::Http(429),
                            )))
                        }
                        Err(ActiveUsageError::Unavailable) => Some(Err(
                            oauth_refresh::RefreshCoordinatorError::RefreshFailed(None),
                        )),
                    }
                }
            }
        } else {
            let identity = AccountIdentity {
                number: num,
                email: account.email.clone(),
                stable_key: account.stable_key(),
            };
            // A slow renewal carries on and saves by itself; the next poll reads it.
            let reading = coordinator.fetch_inactive_usage(&identity);
            Some(
                tokio::time::timeout(IDLE_READING_WAIT, reading)
                    .await
                    .unwrap_or(Err(oauth_refresh::RefreshCoordinatorError::RefreshFailed(
                        Some(oauth::RefreshError::Transient),
                    ))),
            )
        };

        match result {
            Some(Ok(result)) => {
                let usage = to_model_usage(&result);
                cache.record_success(&account.refresh_key(), &usage, chrono::Utc::now());
                account.usage = Some(usage);
                account.usage_fetched_at = Some(chrono::Utc::now().to_rfc3339());
                account.usage_age_seconds = Some(0.0);
                if account.usage_status != UsageStatus::Disabled {
                    account.usage_status = UsageStatus::Ok;
                }
            }
            Some(Err(oauth_refresh::RefreshCoordinatorError::ReloginRequired)) => {
                if account.usage_status != UsageStatus::Disabled {
                    account.usage_status = UsageStatus::ReloginRequired;
                }
            }
            Some(Err(oauth_refresh::RefreshCoordinatorError::Missing)) | None => {}
            Some(Err(err)) => {
                // Why it failed decides two things: whether the cadence backs
                // off, and how long the cached reading stays believable. A 429
                // said nothing about the quota; a timeout said nothing at all.
                let throttled = matches!(
                    err,
                    oauth_refresh::RefreshCoordinatorError::Usage(oauth::UsageError::Http(429))
                );
                if throttled {
                    rate_limited = true;
                }
                account.checks_refused = throttled;
                let key = account.refresh_key();
                cache.record_failure(
                    &key,
                    if throttled {
                        crate::usage_cache::RATE_LIMITED
                    } else {
                        "fetch-failed"
                    },
                );

                // Serve what was true a moment ago rather than nothing. Stale
                // is documented to mean "showing you the last known values";
                // until now there were none to show, which is why a cold start
                // read as a broken app.
                match cache.serve(&key, chrono::Utc::now()) {
                    Some((usage, age_s)) => {
                        account.usage = Some(usage);
                        account.usage_age_seconds = Some(age_s);
                        if account.usage_status != UsageStatus::Disabled {
                            account.usage_status = UsageStatus::Stale;
                        }
                    }
                    None => {
                        if let Some((usage, age_s)) = cache.last_known(&key, chrono::Utc::now()) {
                            account.usage = Some(usage);
                            account.usage_age_seconds = Some(age_s);
                        }
                        if account.usage_status != UsageStatus::Disabled {
                            account.usage_status = UsageStatus::Unavailable;
                        }
                    }
                }
            }
        }
        measured.push(account);
    }
    let mut measured = onto_current_accounts(measured, read_accounts()?);
    crate::billing::attach(&mut measured);

    let environment = Environment {
        id: "native".to_string(),
        label: "Native".to_string(),
        path: paths::claude_config_home().display().to_string(),
        kind: EnvKind::Native,
        status: EnvStatus::Live,
        accounts: measured,
        last_seen_seconds: None,
        // Probed, so first run can tell "you have not added an account yet"
        // apart from "you have no Claude login at all". Those read identically
        // on an empty vault, and conflating them told a user who was signed
        // into Claude Code that no account existed.
        has_credentials: paths::claude_login_present(),
    };

    cache.save();

    Ok(SnapshotFetch {
        snapshot: Snapshot::new(vec![environment]),
        rate_limited,
    })
}

/// Put finished readings on the accounts as they are now: a switch, rename or
/// removal made while the requests were out must not be shown undone.
fn onto_current_accounts(mut measured: Vec<Account>, current: Vec<Account>) -> Vec<Account> {
    current
        .into_iter()
        .map(|mut account| {
            let key = account.refresh_key();
            let Some(at) = measured.iter().position(|m| m.refresh_key() == key) else {
                return account;
            };
            let read = measured.swap_remove(at);
            account.usage = read.usage;
            account.usage_fetched_at = read.usage_fetched_at;
            account.usage_age_seconds = read.usage_age_seconds;
            account.checks_refused = read.checks_refused;
            account.login_expires_at = read.login_expires_at;
            if account.usage_status != UsageStatus::Disabled
                && read.usage_status != UsageStatus::Disabled
            {
                account.usage_status = read.usage_status;
            }
            account
        })
        .collect()
}

fn to_usage_window(w: &oauth::Window) -> UsageWindow {
    UsageWindow {
        pct: w.pct,
        resets_at: w.resets_at.clone(),
        countdown: w.countdown.clone(),
        clock: w.clock.clone(),
        ..Default::default()
    }
}

fn to_scoped_window(w: &oauth::ScopedWindow) -> UsageWindow {
    UsageWindow {
        pct: w.pct,
        resets_at: w.resets_at.clone(),
        countdown: w.countdown.clone(),
        clock: w.clock.clone(),
        name: Some(w.name.clone()),
        ..Default::default()
    }
}

fn to_model_usage(u: &oauth::UsageResult) -> Usage {
    Usage {
        five_hour: u.five_hour.as_ref().map(to_usage_window),
        seven_day: u.seven_day.as_ref().map(to_usage_window),
        scoped: if u.scoped.is_empty() {
            None
        } else {
            Some(u.scoped.iter().map(to_scoped_window).collect())
        },
        // Parsed since the port was written and dropped on this line ever
        // since, so an enterprise account reached the UI with no usage at all.
        spend: u.spend.as_ref().map(|sp| SpendWindow {
            used: sp.used,
            limit: sp.limit,
            pct: sp.pct,
            currency: sp.currency.clone(),
            severity: sp.severity.clone(),
            resets_at: sp.resets_at.clone(),
            countdown: sp.countdown.clone(),
            clock: sp.clock.clone(),
        }),
        open_spend: u.open_spend.as_ref().map(|open| OpenSpend {
            used: open.used,
            currency: open.currency.clone(),
            resets_at: open.resets_at.clone(),
        }),
        unread: (!u.unread.is_empty()).then(|| u.unread.clone()),
    }
}
