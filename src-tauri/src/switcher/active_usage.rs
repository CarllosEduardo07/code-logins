//! Reading the live account's usage: whose login the live credential is, and
//! renewing it without racing Claude Code.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::Value;

use super::accounts::{accounts_with_active, current_account_number, live_owner_unknown};
use super::displaced::set_live_aside;
use super::registry::{read_sequence_data, write_sequence_data, GuiStoreHost};
use crate::credentials::{self, CredentialStore};
use crate::model::Account;
use crate::oauth;
use crate::oauth_quarantine::OAuthQuarantine;
use crate::oauth_refresh::{self, RefreshLeaseProvider};
use crate::paths;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProvenanceVerdict {
    Owned,
    Foreign,
    Unresolved,
}

fn active_provenance_cache() -> &'static Mutex<HashMap<String, ProvenanceVerdict>> {
    static VERDICTS: OnceLock<Mutex<HashMap<String, ProvenanceVerdict>>> = OnceLock::new();
    VERDICTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn active_provenance_cache_key(account: &Account, credentials: &str) -> Option<String> {
    let fingerprint = oauth::credential_fingerprint(credentials)?;
    Some(format!(
        "{}|{}|{}|{}|{}",
        account.number,
        account.email.trim().to_ascii_lowercase(),
        account.organization_uuid.as_deref().unwrap_or_default(),
        account.uuid.as_deref().unwrap_or_default(),
        fingerprint
    ))
}

fn cached_active_usage_provenance(
    account: &Account,
    credentials: &str,
) -> Option<ProvenanceVerdict> {
    let key = active_provenance_cache_key(account, credentials)?;
    active_provenance_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&key)
        .copied()
}

fn cache_active_usage_provenance(account: &Account, credentials: &str, verdict: ProvenanceVerdict) {
    if verdict == ProvenanceVerdict::Unresolved {
        return;
    }
    let Some(key) = active_provenance_cache_key(account, credentials) else {
        return;
    };
    active_provenance_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(key, verdict);
}

/// Mirrors cswap's uuid-first, tri-state profile-oracle decision. A partial
/// profile can prove ownership through UUID, but a UUID-less slot needs the
/// complete `(email, organization)` pair before either affirmation or
/// condemnation is safe.
fn active_usage_provenance(account: &Account, resolved: &oauth::TokenAccount) -> ProvenanceVerdict {
    let own_uuid = account.uuid.as_deref().unwrap_or_default().trim();
    let own_org = account.organization_uuid.as_deref().unwrap_or_default();
    let resolved_org = resolved.organization_uuid.as_deref();

    if !own_uuid.is_empty() {
        let compatible_org = match resolved_org {
            None => true,
            Some(org) => org.is_empty() || own_org.is_empty() || org == own_org,
        };
        return if resolved.uuid == own_uuid && compatible_org {
            ProvenanceVerdict::Owned
        } else {
            ProvenanceVerdict::Foreign
        };
    }

    match (resolved.email.as_deref(), resolved_org) {
        (Some(email), Some(org))
            if email.trim().eq_ignore_ascii_case(account.email.trim()) && org == own_org =>
        {
            ProvenanceVerdict::Owned
        }
        (Some(_), Some(_)) => ProvenanceVerdict::Foreign,
        _ => ProvenanceVerdict::Unresolved,
    }
}

async fn verify_active_usage_provenance(
    account: &Account,
    live: &str,
    backup: &str,
) -> ProvenanceVerdict {
    if !backup.is_empty()
        && (backup == live
            || oauth::credential_fingerprint(backup) == oauth::credential_fingerprint(live))
    {
        return ProvenanceVerdict::Owned;
    }
    let Some(token) = oauth::extract_access_token(live) else {
        return ProvenanceVerdict::Unresolved;
    };
    let Some(cache_key) = active_provenance_cache_key(account, live) else {
        return ProvenanceVerdict::Unresolved;
    };
    let verdicts = active_provenance_cache();
    if let Some(verdict) = verdicts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&cache_key)
        .copied()
    {
        return verdict;
    }

    let verdict = oauth::fetch_oauth_profile(&token)
        .await
        .map_or(ProvenanceVerdict::Unresolved, |resolved| {
            active_usage_provenance(account, &resolved)
        });
    // Exactly like cswap, only definitive verdicts are memoized. An endpoint
    // failure or partial schema must be retried on a later collection pass.
    if verdict != ProvenanceVerdict::Unresolved {
        verdicts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(cache_key, verdict);
    }
    verdict
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActiveUsageError {
    Missing,
    ForeignCredential,
    ReloginRequired,
    /// Claude refused the usage request itself; the login is fine.
    RateLimited,
    Unavailable,
}

impl From<oauth::UsageFetchError> for ActiveUsageError {
    fn from(error: oauth::UsageFetchError) -> Self {
        match error {
            oauth::UsageFetchError::Http { status: 429, .. } => Self::RateLimited,
            _ => Self::Unavailable,
        }
    }
}

pub(crate) fn complete_oauth(credentials: &str) -> bool {
    let Some(oauth) = oauth::extract_oauth_data(credentials) else {
        return false;
    };
    ["accessToken", "refreshToken"].into_iter().all(|field| {
        oauth
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    })
}

pub(super) fn oauth_expired(credentials: &str) -> bool {
    match oauth::extract_oauth_data(credentials) {
        Some(data) => oauth::is_oauth_token_expired(data.get("expiresAt").and_then(Value::as_f64)),
        None => true,
    }
}

pub(super) fn same_oauth_lineage(left: &str, right: &str) -> bool {
    !left.is_empty()
        && !right.is_empty()
        && oauth::credential_fingerprint(left) == oauth::credential_fingerprint(right)
}

/// Whether `backup` is a later login than `live`. An old Claude window can
/// write its older login back; that must not replace the newer backup.
pub(crate) fn backup_is_newer(backup: &str, live: &str) -> bool {
    let expiry = |credentials: &str| {
        oauth::extract_oauth_data(credentials)?
            .get("expiresAt")?
            .as_f64()
            .filter(|at| *at > 0.0)
    };
    complete_oauth(backup)
        && !same_oauth_lineage(backup, live)
        && matches!((expiry(backup), expiry(live)), (Some(backup), Some(live)) if backup > live)
}

async fn fetch_normalized_usage(
    network: &dyn oauth::OAuthNetwork,
    credentials: &str,
) -> Result<oauth::UsageResult, oauth::UsageFetchError> {
    let value = oauth::fetch_usage_for(network, credentials).await?;
    oauth::normalize_usage_response(&value)
        .ok()
        .flatten()
        .ok_or(oauth::UsageFetchError::BadResponse)
}

async fn resync_active_backup_if_current(
    account: &Account,
    expected_live: &str,
    timeout: Duration,
) -> Result<(), ActiveUsageError> {
    let locks = tokio::task::spawn_blocking(move || {
        crate::switch_transaction::acquire_active_refresh_locks(timeout)
    })
    .await
    .map_err(|_| ActiveUsageError::Unavailable)?
    .map_err(|_| ActiveUsageError::Unavailable)?;
    let mut sequence = read_sequence_data().ok_or(ActiveUsageError::Unavailable)?;
    if current_account_number(&sequence).as_deref() != Some(account.number.to_string().as_str()) {
        return Err(ActiveUsageError::Unavailable);
    }
    let current = accounts_with_active(&sequence, None)
        .into_iter()
        .find(|current| {
            current.number == account.number
                && current.email == account.email
                && current.stable_key() == account.stable_key()
        })
        .ok_or(ActiveUsageError::Unavailable)?;
    {
        let mut store = CredentialStore::new(GuiStoreHost);
        if store.read_active_credentials().value.as_deref() != Some(expected_live) {
            return Err(ActiveUsageError::Unavailable);
        }
        let backup = store
            .read_account_credentials_checked(&current.number.to_string(), &current.email)
            .map_err(|_| ActiveUsageError::Unavailable)?;
        if backup_is_newer(&backup, expected_live) {
            return Ok(());
        }
        store
            .write_account_credentials(&current.number.to_string(), &current.email, expected_live)
            .map_err(|_| ActiveUsageError::Unavailable)?;
    }
    if live_owner_unknown(&sequence) {
        sequence.insert("activeAccountNumber".to_string(), current.number.into());
        write_sequence_data(&sequence).map_err(|_| ActiveUsageError::Unavailable)?;
    }
    drop(locks);
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveWrite {
    Written,
    /// A different login is there now. It was left alone.
    Changed,
    /// The live login could not be read for certain, so nothing was written.
    Unseen,
    Failed,
}

/// Write `login` over the live login only while that is still `expected`: a new
/// sign-in may have landed since it was read. `write_unseen` is for a login
/// that could not be saved anywhere else.
fn write_live_if_unchanged(
    store: &mut CredentialStore<GuiStoreHost>,
    expected: &str,
    login: &str,
    write_unseen: bool,
) -> LiveWrite {
    let now = store.read_active_credentials_certain();
    let login = match now.as_deref() {
        None if write_unseen => login.to_string(),
        None => return LiveWrite::Unseen,
        Some(now) if now == expected || same_oauth_lineage(now, expected) => {
            match credentials::shared_credential_fields(Some(now)) {
                Some(shared) => credentials::merge_shared_credential_fields(login, &shared),
                None => login.to_string(),
            }
        }
        Some(_) => return LiveWrite::Changed,
    };
    match store.write_refreshed_oauth_credentials(&login) {
        Ok(()) => LiveWrite::Written,
        Err(_) => LiveWrite::Failed,
    }
}

/// Finish an earlier renewal of the account in use whose new login was kept
/// aside. Returns the live login and backup as they are now.
fn adopt_active_successor(
    store: &mut CredentialStore<GuiStoreHost>,
    account: &Account,
    live: String,
    backup: String,
) -> Result<(String, String), ActiveUsageError> {
    let number = account.number.to_string();
    let live_is_login = complete_oauth(&live);
    let spent = if live_is_login { &live } else { &backup };
    if spent.is_empty() {
        return Ok((live, backup));
    }
    let Some((entry, successor)) = store
        .stashed_successor_of(&number, spent)
        .map_err(|_| ActiveUsageError::Unavailable)?
    else {
        return Ok((live, backup));
    };
    if backup_is_newer(&backup, &successor) {
        return Ok((live, backup));
    }
    store
        .write_account_credentials(&number, &account.email, &successor)
        .map_err(|_| ActiveUsageError::Unavailable)?;
    if live_is_login {
        if write_live_if_unchanged(store, &live, &successor, false) != LiveWrite::Written {
            return Err(ActiveUsageError::Unavailable);
        }
        cache_active_usage_provenance(account, &successor, ProvenanceVerdict::Owned);
    }
    log::info!("Account {number}: put the new login kept aside earlier in place");
    if store.remove_stashed_successor(&entry).is_err() {
        log::warn!("Account {number}: could not remove a used kept login");
    }
    let live = if live_is_login {
        successor.clone()
    } else {
        live
    };
    Ok((live, successor))
}

/// Fetch active usage while preserving cswap/Claude refresh-token ownership.
/// The refresh POST is the sole bounded network exception inside the narrow
/// active-refresh lock set; the final usage request happens after release.
async fn fetch_active_usage_with_network(
    account: &Account,
    observed_live: &str,
    observed_backup: &str,
    network: &dyn oauth::OAuthNetwork,
    lock_timeout: Duration,
) -> Result<oauth::UsageResult, ActiveUsageError> {
    if oauth::is_setup_token(observed_live) {
        // Nothing to renew and no profile to ask: it is ours when it is the one we saved.
        if oauth::extract_access_token(observed_live)
            != oauth::extract_access_token(observed_backup)
        {
            return Err(ActiveUsageError::Missing);
        }
        return fetch_normalized_usage(network, observed_live)
            .await
            .map_err(ActiveUsageError::from);
    }
    // Signed in by hand to an account whose own login lives in its folder: only
    // look, or this login would be copied over that one.
    if account.linked {
        return fetch_normalized_usage(network, observed_live)
            .await
            .map_err(ActiveUsageError::from);
    }
    let observed_is_recoverable_wipe = observed_live.is_empty()
        || (oauth::extract_oauth_data(observed_live).is_some() && !complete_oauth(observed_live));
    if !complete_oauth(observed_live)
        && (!observed_is_recoverable_wipe || !complete_oauth(observed_backup))
    {
        return Err(ActiveUsageError::Missing);
    }
    let mut force_refresh = false;
    if complete_oauth(observed_live) {
        let observed_fingerprint = oauth::credential_fingerprint(observed_live)
            .unwrap_or_else(|| oauth_refresh::credential_generation(observed_live));
        if OAuthQuarantine::new(paths::backup_root())
            .is_rejected(&account.refresh_key(), &observed_fingerprint)
        {
            return Err(ActiveUsageError::ReloginRequired);
        }
    }
    if complete_oauth(observed_live) && !oauth_expired(observed_live) {
        match fetch_normalized_usage(network, observed_live).await {
            Ok(usage) => {
                let verdict =
                    verify_active_usage_provenance(account, observed_live, observed_backup).await;
                if verdict == ProvenanceVerdict::Foreign {
                    return Err(ActiveUsageError::ForeignCredential);
                }
                if verdict == ProvenanceVerdict::Owned
                    && !same_oauth_lineage(observed_live, observed_backup)
                {
                    if let Err(error) =
                        resync_active_backup_if_current(account, observed_live, lock_timeout).await
                    {
                        log::warn!(
                            "active OAuth usage was attributable but its slot backup could not be resynced: {error:?}"
                        );
                    }
                }
                return Ok(usage);
            }
            Err(oauth::UsageFetchError::Http { status: 401, .. }) => {
                force_refresh = true;
            }
            Err(error) => return Err(error.into()),
        }
    }

    let cached = cached_active_usage_provenance(account, observed_live);
    if !same_oauth_lineage(observed_live, observed_backup)
        && !complete_oauth(observed_backup)
        && cached != Some(ProvenanceVerdict::Owned)
    {
        return Err(if cached == Some(ProvenanceVerdict::Foreign) {
            ActiveUsageError::ForeignCredential
        } else {
            ActiveUsageError::Unavailable
        });
    }

    // Both active and inactive refresh paths take this per-account lease
    // before any vault/Claude lock. A snapshot that classified this account
    // as inactive can therefore finish and persist its successor before the
    // active path re-reads live state, preventing duplicate grant use.
    let refresh_leases = oauth_refresh::FileRefreshLeases::new(paths::backup_root(), lock_timeout);
    let refresh_key = account.refresh_key();
    let refresh_lease = refresh_leases
        .acquire(&refresh_key)
        .await
        .map_err(|_| ActiveUsageError::Unavailable)?;

    let timeout = lock_timeout;
    let locks = tokio::task::spawn_blocking(move || {
        crate::switch_transaction::acquire_active_refresh_locks(timeout)
    })
    .await
    .map_err(|_| ActiveUsageError::Unavailable)?
    .map_err(|_| ActiveUsageError::Unavailable)?;

    let sequence = read_sequence_data().ok_or(ActiveUsageError::Unavailable)?;
    if current_account_number(&sequence).as_deref() != Some(account.number.to_string().as_str()) {
        return Err(ActiveUsageError::Unavailable);
    }
    let current_account = accounts_with_active(&sequence, None)
        .into_iter()
        .find(|current| {
            current.number == account.number
                && current.email == account.email
                && current.stable_key() == account.stable_key()
        })
        .ok_or(ActiveUsageError::Unavailable)?;
    let (live, backup) = {
        let mut store = CredentialStore::new(GuiStoreHost);
        let live = store
            .read_active_credentials_certain()
            .ok_or(ActiveUsageError::Unavailable)?;
        let backup = store
            .read_account_credentials_checked(
                &current_account.number.to_string(),
                &current_account.email,
            )
            .map_err(|_| ActiveUsageError::Unavailable)?;
        adopt_active_successor(&mut store, &current_account, live, backup)?
    };

    let live_changed = live != observed_live;
    let live_is_older = backup_is_newer(&backup, &live);
    if live_changed && complete_oauth(&live) && !oauth_expired(&live) && !live_is_older {
        let licensed = same_oauth_lineage(&live, &backup)
            || cached_active_usage_provenance(&current_account, &live)
                == Some(ProvenanceVerdict::Owned);
        if !licensed {
            return Err(
                if cached_active_usage_provenance(&current_account, &live)
                    == Some(ProvenanceVerdict::Foreign)
                {
                    ActiveUsageError::ForeignCredential
                } else {
                    ActiveUsageError::Unavailable
                },
            );
        }
        CredentialStore::new(GuiStoreHost)
            .write_account_credentials(
                &current_account.number.to_string(),
                &current_account.email,
                &live,
            )
            .map_err(|_| ActiveUsageError::Unavailable)?;
        drop(locks);
        drop(refresh_lease);
        return fetch_normalized_usage(network, &live)
            .await
            .map_err(ActiveUsageError::from);
    }

    if live_changed && !live.is_empty() {
        let live_verdict = cached_active_usage_provenance(&current_account, &live);
        let attributable = complete_oauth(&live)
            && (same_oauth_lineage(&live, &backup)
                || live_verdict == Some(ProvenanceVerdict::Owned));
        if !attributable {
            return Err(if live_verdict == Some(ProvenanceVerdict::Foreign) {
                ActiveUsageError::ForeignCredential
            } else {
                ActiveUsageError::Unavailable
            });
        }
    }

    // From here on the backup may take the place of the live login.
    let live_verdict = cached_active_usage_provenance(&current_account, &live);
    let live_unproven = complete_oauth(&live)
        && !same_oauth_lineage(&live, &backup)
        && live_verdict != Some(ProvenanceVerdict::Owned);
    if live_unproven && live_verdict == Some(ProvenanceVerdict::Foreign) {
        return Err(ActiveUsageError::ForeignCredential);
    }
    if live_unproven && live_owner_unknown(&sequence) {
        return Err(ActiveUsageError::Unavailable);
    }

    let expected_live = live.clone();
    let (working, restore_live) = if complete_oauth(&backup) && !oauth_expired(&backup) {
        let restore_live = live != backup;
        (backup, restore_live)
    } else if complete_oauth(&live)
        && !live_is_older
        && (same_oauth_lineage(&live, &backup)
            || cached_active_usage_provenance(&current_account, &live)
                == Some(ProvenanceVerdict::Owned))
    {
        (live, false)
    } else if complete_oauth(&backup) {
        (backup, false)
    } else {
        return Err(ActiveUsageError::Unavailable);
    };

    let working_fingerprint = oauth::credential_fingerprint(&working)
        .unwrap_or_else(|| oauth_refresh::credential_generation(&working));
    if OAuthQuarantine::new(paths::backup_root())
        .is_rejected(&current_account.refresh_key(), &working_fingerprint)
    {
        return Err(ActiveUsageError::ReloginRequired);
    }
    if live_unproven {
        set_live_aside(&mut CredentialStore::new(GuiStoreHost), &expected_live)
            .map_err(|_| ActiveUsageError::Unavailable)?;
    }
    let expected_live = if restore_live {
        let mut store = CredentialStore::new(GuiStoreHost);
        if write_live_if_unchanged(&mut store, &expected_live, &working, false)
            != LiveWrite::Written
        {
            return Err(ActiveUsageError::Unavailable);
        }
        working.clone()
    } else {
        expected_live
    };

    if !oauth_expired(&working) && !force_refresh {
        drop(locks);
        drop(refresh_lease);
        return fetch_normalized_usage(network, &working)
            .await
            .map_err(ActiveUsageError::from);
    }

    // The renewal uses the old login up, so its replacement must have somewhere
    // to go.
    credentials::check_protection().map_err(|error| {
        log::warn!("Account {}: not renewed: {error}", current_account.number);
        ActiveUsageError::Unavailable
    })?;
    let permit = oauth_refresh::RenewalPermit::begin().ok_or(ActiveUsageError::Unavailable)?;
    let number = current_account.number.to_string();
    let login = oauth::short_fingerprint(&working);
    log::info!("Refresh starting for account {number}, in use (login {login})");
    let refresh = network.refresh(&working).await;
    let Some(successor) = refresh.credentials else {
        log::info!(
            "Refresh ended for account {number} (login {login}): no new login, {:?}",
            refresh.error
        );
        if refresh.error == Some(oauth::RefreshError::InvalidGrant) {
            let fingerprint = oauth::credential_fingerprint(&working)
                .unwrap_or_else(|| oauth_refresh::credential_generation(&working));
            OAuthQuarantine::new(paths::backup_root())
                .reject(
                    &current_account.refresh_key(),
                    &fingerprint,
                    chrono::Utc::now(),
                )
                .map_err(|_| ActiveUsageError::Unavailable)?;
            return Err(ActiveUsageError::ReloginRequired);
        }
        return Err(ActiveUsageError::Unavailable);
    };
    log::info!(
        "Refresh ended for account {number} (login {login}): new login {}",
        oauth::short_fingerprint(&successor)
    );
    if !complete_oauth(&successor) {
        return Err(ActiveUsageError::Unavailable);
    }

    // The old login is used up: keep the new one somewhere first, then put it
    // in the live store unless a new sign-in got there meanwhile.
    let live_write = {
        let mut store = CredentialStore::new(GuiStoreHost);
        let mut kept = store
            .write_account_credentials(&number, &current_account.email, &successor)
            .is_ok();
        if !kept {
            kept = store.stash_successor(&number, &working, &successor).is_ok();
            log::warn!("Account {number}: its backup could not take the new login (kept: {kept})");
        }
        let live_write = write_live_if_unchanged(&mut store, &expected_live, &successor, !kept);
        if live_write != LiveWrite::Written {
            log::warn!("Account {number}: new login not put in the live store: {live_write:?}");
            if !kept {
                log::error!("Account {number}: new login could not be saved anywhere");
            }
        }
        live_write
    };
    drop(permit);
    if live_write != LiveWrite::Written {
        return Err(ActiveUsageError::Unavailable);
    }
    // This process consumed the predecessor grant, so the returned
    // successor is definitively this slot's lineage. Keep that evidence even
    // if the backup write failed; it licenses safe recovery at the next
    // expiry, matching cswap's in-memory ownership memo.
    cache_active_usage_provenance(&current_account, &successor, ProvenanceVerdict::Owned);
    let successor_fingerprint = oauth::credential_fingerprint(&successor)
        .unwrap_or_else(|| oauth_refresh::credential_generation(&successor));
    if let Err(error) = OAuthQuarantine::new(paths::backup_root())
        .clear_obsolete(&current_account.refresh_key(), &successor_fingerprint)
    {
        log::warn!("could not clear obsolete OAuth quarantine after active refresh: {error}");
    }
    drop(locks);
    drop(refresh_lease);
    fetch_normalized_usage(network, &successor)
        .await
        .map_err(ActiveUsageError::from)
}

pub(super) async fn fetch_active_usage(
    account: &Account,
    observed_live: &str,
    observed_backup: &str,
) -> Result<oauth::UsageResult, ActiveUsageError> {
    // In its own task: once the request is sent, saving the reply must finish
    // even if whoever asked for this reading has gone away.
    let account = account.clone();
    let (live, backup) = (observed_live.to_string(), observed_backup.to_string());
    oauth_refresh::run_to_completion(async move {
        let network = oauth::ReqwestOAuthNetwork::with_refresh_timeout(Duration::from_secs(6));
        let timeout = Duration::from_secs(10);
        fetch_active_usage_with_network(&account, &live, &backup, &network, timeout).await
    })
    .await
    .unwrap_or(Err(ActiveUsageError::Unavailable))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    use crate::oauth::{OAuthFuture, OAuthNetwork, RefreshError, RefreshOutcome, UsageFetchError};
    use crate::switcher::accounts::read_accounts;
    use crate::switcher::registry::accounts_file;
    use crate::switcher::test_fixtures::{
        active_account, expiring_oauth_creds_json, setup_env, write_json_file,
    };

    struct ActiveUsageNetwork {
        refreshes: Mutex<VecDeque<RefreshOutcome>>,
        usages: Mutex<VecDeque<Result<Value, UsageFetchError>>>,
        calls: Mutex<Vec<String>>,
    }

    impl OAuthNetwork for ActiveUsageNetwork {
        fn refresh<'a>(&'a self, credentials: &'a str) -> OAuthFuture<'a, RefreshOutcome> {
            let refresh = oauth::extract_oauth_data(credentials)
                .and_then(|data| {
                    data.get("refreshToken")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            Box::pin(async move {
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("refresh:{refresh}"));
                self.refreshes.lock().unwrap().pop_front().unwrap()
            })
        }

        fn fetch_usage<'a>(
            &'a self,
            access_token: &'a str,
        ) -> OAuthFuture<'a, Result<Value, UsageFetchError>> {
            let access_token = access_token.to_string();
            Box::pin(async move {
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("usage:{access_token}"));
                self.usages.lock().unwrap().pop_front().unwrap()
            })
        }
    }

    #[test]
    fn active_usage_provenance_rejects_a_conflicting_uuid() {
        let account = Account {
            uuid: Some("slot-uuid".into()),
            organization_uuid: Some("org-1".into()),
            ..active_account(1)
        };
        let resolved = oauth::TokenAccount {
            uuid: "foreign-uuid".into(),
            email: Some(account.email.clone()),
            organization_uuid: Some("org-1".into()),
        };

        assert_eq!(
            active_usage_provenance(&account, &resolved),
            ProvenanceVerdict::Foreign
        );
    }

    #[test]
    fn active_usage_provenance_accepts_uuid_with_a_partial_profile() {
        let account = Account {
            uuid: Some("slot-uuid".into()),
            organization_uuid: Some("org-1".into()),
            ..active_account(1)
        };
        let resolved = oauth::TokenAccount {
            uuid: "slot-uuid".into(),
            email: None,
            organization_uuid: None,
        };

        assert_eq!(
            active_usage_provenance(&account, &resolved),
            ProvenanceVerdict::Owned
        );
    }

    #[test]
    fn active_usage_provenance_is_unresolved_without_uuid_or_complete_identity() {
        let account = active_account(1);
        let resolved = oauth::TokenAccount {
            uuid: "resolved-uuid".into(),
            email: Some(account.email.clone()),
            organization_uuid: None,
        };

        assert_eq!(
            active_usage_provenance(&account, &resolved),
            ProvenanceVerdict::Unresolved
        );
    }

    #[tokio::test]
    async fn active_expired_owned_lineage_refreshes_and_persists_both_stores() {
        let _env = setup_env();
        let original = expiring_oauth_creds_json("old-refresh", "old-access", 1.0);
        let successor =
            expiring_oauth_creds_json("new-refresh", "new-access", 9_999_999_999_999_f64);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1],
                "accounts": {"1": {"email": "alpha@example.com", "organizationUuid": "org-1"}}
            }),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount": {"emailAddress": "alpha@example.com", "organizationUuid": "org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store.write_refreshed_oauth_credentials(&original).unwrap();
        store
            .write_account_credentials("1", "alpha@example.com", &original)
            .unwrap();
        let account = read_accounts().unwrap().remove(0);
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::from([RefreshOutcome {
                credentials: Some(successor.clone()),
                error: None,
                token_account: None,
            }])),
            usages: Mutex::new(VecDeque::from([Ok(
                serde_json::json!({"five_hour":{"utilization":17.0}}),
            )])),
            calls: Mutex::new(Vec::new()),
        };

        let usage = fetch_active_usage_with_network(
            &account,
            &original,
            &original,
            &network,
            Duration::from_secs(1),
        )
        .await
        .unwrap();

        assert_eq!(usage.five_hour.unwrap().pct, 17.0);
        let mut store = CredentialStore::new(GuiStoreHost);
        assert_eq!(store.read_active_credentials().value.unwrap(), successor);
        assert_eq!(
            store.read_account_credentials("1", "alpha@example.com"),
            successor
        );
        assert_eq!(
            *network.calls.lock().unwrap(),
            vec!["refresh:old-refresh", "usage:new-access"]
        );
        assert_eq!(
            cached_active_usage_provenance(&account, &successor),
            Some(ProvenanceVerdict::Owned)
        );
    }

    #[test]
    fn active_refresh_never_starts_when_the_new_login_could_not_be_encrypted() {
        let _env = setup_env();
        let original = expiring_oauth_creds_json("old-refresh", "old-access", 1.0);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1],
                "accounts": {"1": {"email": "alpha@example.com", "organizationUuid": "org-1"}}
            }),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount": {"emailAddress": "alpha@example.com", "organizationUuid": "org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store.write_refreshed_oauth_credentials(&original).unwrap();
        store
            .write_account_credentials("1", "alpha@example.com", &original)
            .unwrap();
        let account = read_accounts().unwrap().remove(0);
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::new()),
            usages: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
        };

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = credentials::with_failing_protection(|| {
            runtime.block_on(fetch_active_usage_with_network(
                &account,
                &original,
                &original,
                &network,
                Duration::from_secs(1),
            ))
        });

        assert_eq!(result.unwrap_err(), ActiveUsageError::Unavailable);
        assert!(network.calls.lock().unwrap().is_empty());
        assert_eq!(store.read_active_credentials().value.unwrap(), original);
    }

    #[tokio::test]
    async fn active_wiped_live_credentials_restore_a_usable_slot_backup() {
        let _env = setup_env();
        let backup =
            expiring_oauth_creds_json("backup-refresh", "backup-access", 9_999_999_999_999_f64);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({"sequence":[1],"accounts":{"1":{"email":"alpha@example.com","organizationUuid":"org-1"}}}),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount":{"emailAddress":"alpha@example.com","organizationUuid":"org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("1", "alpha@example.com", &backup)
            .unwrap();
        let account = read_accounts().unwrap().remove(0);
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::new()),
            usages: Mutex::new(VecDeque::from([Ok(
                serde_json::json!({"five_hour":{"utilization":13.0}}),
            )])),
            calls: Mutex::new(Vec::new()),
        };

        let usage = fetch_active_usage_with_network(
            &account,
            "",
            &backup,
            &network,
            Duration::from_secs(1),
        )
        .await
        .unwrap();

        assert_eq!(usage.five_hour.unwrap().pct, 13.0);
        assert_eq!(*network.calls.lock().unwrap(), vec!["usage:backup-access"]);
        assert_eq!(
            CredentialStore::new(GuiStoreHost)
                .read_active_credentials()
                .value
                .unwrap(),
            backup
        );
    }

    #[tokio::test]
    async fn active_non_oauth_live_value_is_never_replaced_from_an_oauth_backup() {
        let _env = setup_env();
        let account = active_account(1);
        let backup =
            expiring_oauth_creds_json("backup-refresh", "backup-access", 9_999_999_999_999_f64);
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::new()),
            usages: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
        };

        assert_eq!(
            fetch_active_usage_with_network(
                &account,
                "sk-ant-api03-managed",
                &backup,
                &network,
                Duration::from_secs(1),
            )
            .await,
            Err(ActiveUsageError::Missing)
        );
        assert!(network.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn active_refresh_never_overwrites_a_managed_key_that_landed_while_waiting() {
        let _env = setup_env();
        let observed = expiring_oauth_creds_json("old-refresh", "old-access", 1.0);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({"sequence":[1],"accounts":{"1":{"email":"alpha@example.com","organizationUuid":"org-1"}}}),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount":{"emailAddress":"alpha@example.com","organizationUuid":"org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("1", "alpha@example.com", &observed)
            .unwrap();
        std::fs::create_dir_all(paths::credentials_path().parent().unwrap()).unwrap();
        std::fs::write(paths::credentials_path(), "sk-ant-api03-concurrent").unwrap();
        let account = read_accounts().unwrap().remove(0);
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::new()),
            usages: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
        };

        assert_eq!(
            fetch_active_usage_with_network(
                &account,
                &observed,
                &observed,
                &network,
                Duration::from_secs(1),
            )
            .await,
            Err(ActiveUsageError::Unavailable)
        );
        assert!(network.calls.lock().unwrap().is_empty());
        assert_eq!(
            CredentialStore::new(GuiStoreHost)
                .read_active_credentials()
                .value,
            Some("sk-ant-api03-concurrent".into())
        );
    }

    #[tokio::test]
    async fn active_wipe_never_restores_a_quarantined_backup_generation() {
        let _env = setup_env();
        let backup =
            expiring_oauth_creds_json("dead-refresh", "backup-access", 9_999_999_999_999_f64);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({"sequence":[1],"accounts":{"1":{"email":"alpha@example.com","organizationUuid":"org-1"}}}),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount":{"emailAddress":"alpha@example.com","organizationUuid":"org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("1", "alpha@example.com", &backup)
            .unwrap();
        let account = read_accounts().unwrap().remove(0);
        OAuthQuarantine::new(paths::backup_root())
            .reject(
                &account.refresh_key(),
                &oauth::credential_fingerprint(&backup).unwrap(),
                chrono::Utc::now(),
            )
            .unwrap();
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::new()),
            usages: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
        };

        assert_eq!(
            fetch_active_usage_with_network(
                &account,
                "",
                &backup,
                &network,
                Duration::from_secs(1),
            )
            .await,
            Err(ActiveUsageError::ReloginRequired)
        );
        assert!(network.calls.lock().unwrap().is_empty());
        assert_eq!(
            CredentialStore::new(GuiStoreHost)
                .read_active_credentials()
                .value,
            Some(String::new())
        );
    }

    #[tokio::test]
    async fn active_refresh_waits_for_the_same_per_account_lease_as_inactive_refresh() {
        let _env = setup_env();
        let original = expiring_oauth_creds_json("old-refresh", "old-access", 1.0);
        let successor =
            expiring_oauth_creds_json("new-refresh", "new-access", 9_999_999_999_999_f64);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({"sequence":[1],"accounts":{"1":{"email":"alpha@example.com","organizationUuid":"org-1"}}}),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount":{"emailAddress":"alpha@example.com","organizationUuid":"org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store.write_refreshed_oauth_credentials(&original).unwrap();
        store
            .write_account_credentials("1", "alpha@example.com", &original)
            .unwrap();
        let account = read_accounts().unwrap().remove(0);
        let leases =
            oauth_refresh::FileRefreshLeases::new(paths::backup_root(), Duration::from_secs(1));
        let held = leases.acquire(&account.refresh_key()).await.unwrap();
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::from([RefreshOutcome {
                credentials: Some(successor),
                error: None,
                token_account: None,
            }])),
            usages: Mutex::new(VecDeque::from([Ok(
                serde_json::json!({"five_hour":{"utilization":29.0}}),
            )])),
            calls: Mutex::new(Vec::new()),
        };
        let refresh = fetch_active_usage_with_network(
            &account,
            &original,
            &original,
            &network,
            Duration::from_secs(1),
        );
        tokio::pin!(refresh);

        tokio::select! {
            result = &mut refresh => panic!("active refresh bypassed the held account lease: {result:?}"),
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        assert!(network.calls.lock().unwrap().is_empty());

        let vault_path = paths::backup_root().join(".lock");
        let vault_guard = tokio::time::timeout(
            Duration::from_secs(1),
            tokio::task::spawn_blocking(move || {
                crate::locking::acquire_or_err(vault_path, Duration::from_millis(250))
            }),
        )
        .await
        .expect("active refresh held the vault while waiting for the account lease")
        .unwrap()
        .expect("inactive persistence could not acquire the vault behind the active waiter");
        drop(vault_guard);

        drop(held);
        assert_eq!(refresh.await.unwrap().five_hour.unwrap().pct, 29.0);
        assert_eq!(
            *network.calls.lock().unwrap(),
            vec!["refresh:old-refresh", "usage:new-access"]
        );
    }

    #[tokio::test]
    async fn active_usage_401_forces_refresh_of_locally_fresh_owned_generation() {
        let _env = setup_env();
        let original =
            expiring_oauth_creds_json("old-refresh", "old-access", 9_999_999_999_999_f64);
        let successor =
            expiring_oauth_creds_json("new-refresh", "new-access", 9_999_999_999_999_f64);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({"sequence":[1],"accounts":{"1":{"email":"alpha@example.com","organizationUuid":"org-1"}}}),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount":{"emailAddress":"alpha@example.com","organizationUuid":"org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store.write_refreshed_oauth_credentials(&original).unwrap();
        store
            .write_account_credentials("1", "alpha@example.com", &original)
            .unwrap();
        let account = read_accounts().unwrap().remove(0);
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::from([RefreshOutcome {
                credentials: Some(successor),
                error: None,
                token_account: None,
            }])),
            usages: Mutex::new(VecDeque::from([
                Err(UsageFetchError::Http {
                    status: 401,
                    retry_after_s: None,
                }),
                Ok(serde_json::json!({"five_hour":{"utilization":19.0}})),
            ])),
            calls: Mutex::new(Vec::new()),
        };

        let usage = fetch_active_usage_with_network(
            &account,
            &original,
            &original,
            &network,
            Duration::from_secs(1),
        )
        .await
        .unwrap();

        assert_eq!(usage.five_hour.unwrap().pct, 19.0);
        assert_eq!(
            *network.calls.lock().unwrap(),
            vec![
                "usage:old-access",
                "refresh:old-refresh",
                "usage:new-access"
            ]
        );
    }

    #[tokio::test]
    async fn active_invalid_grant_quarantines_only_the_current_owned_generation() {
        let _env = setup_env();
        let original = expiring_oauth_creds_json("dead-refresh", "old-access", 1.0);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({"sequence":[1],"accounts":{"1":{"email":"alpha@example.com","organizationUuid":"org-1"}}}),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount":{"emailAddress":"alpha@example.com","organizationUuid":"org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store.write_refreshed_oauth_credentials(&original).unwrap();
        store
            .write_account_credentials("1", "alpha@example.com", &original)
            .unwrap();
        let account = read_accounts().unwrap().remove(0);
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::from([RefreshOutcome {
                credentials: None,
                error: Some(RefreshError::InvalidGrant),
                token_account: None,
            }])),
            usages: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
        };

        let result = fetch_active_usage_with_network(
            &account,
            &original,
            &original,
            &network,
            Duration::from_secs(1),
        )
        .await;

        assert_eq!(result, Err(ActiveUsageError::ReloginRequired));
        let fingerprint = oauth::credential_fingerprint(&original).unwrap();
        assert!(OAuthQuarantine::new(paths::backup_root())
            .is_rejected(&account.refresh_key(), &fingerprint));
        assert_eq!(*network.calls.lock().unwrap(), vec!["refresh:dead-refresh"]);

        let no_retry_network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::new()),
            usages: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
        };
        assert_eq!(
            fetch_active_usage_with_network(
                &account,
                &original,
                &original,
                &no_retry_network,
                Duration::from_secs(1),
            )
            .await,
            Err(ActiveUsageError::ReloginRequired)
        );
        assert!(no_retry_network.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn active_refresh_never_consumes_a_known_foreign_lineage() {
        let _env = setup_env();
        let foreign = expiring_oauth_creds_json("foreign-refresh", "foreign-access", 1.0);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({"sequence":[1],"accounts":{"1":{"email":"alpha@example.com","organizationUuid":"org-1"}}}),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount":{"emailAddress":"alpha@example.com","organizationUuid":"org-1"}}),
        );
        let account = read_accounts().unwrap().remove(0);
        let key = active_provenance_cache_key(&account, &foreign).unwrap();
        active_provenance_cache()
            .lock()
            .unwrap()
            .insert(key, ProvenanceVerdict::Foreign);
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::new()),
            usages: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
        };

        let result = fetch_active_usage_with_network(
            &account,
            &foreign,
            "",
            &network,
            Duration::from_secs(1),
        )
        .await;

        assert_eq!(result, Err(ActiveUsageError::ForeignCredential));
        assert!(network.calls.lock().unwrap().is_empty());
    }

    /// The settings name account 1, which has `backup`, while `live` is in use.
    fn seed_live_and_backup(active: Value, live: &str, backup: &str) -> Account {
        write_json_file(
            &accounts_file(),
            &serde_json::json!({"sequence":[1],"activeAccountNumber":active,"accounts":{"1":{"email":"alpha@example.com","organizationUuid":"org-1"}}}),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount":{"emailAddress":"alpha@example.com","organizationUuid":"org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("1", "alpha@example.com", backup)
            .unwrap();
        store.write_refreshed_oauth_credentials(live).unwrap();
        read_accounts().unwrap().remove(0)
    }

    fn live_now() -> String {
        std::fs::read_to_string(paths::credentials_path()).unwrap()
    }

    /// Answers one renewal and one reading.
    fn willing_network() -> ActiveUsageNetwork {
        ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::from([RefreshOutcome {
                credentials: Some(expiring_oauth_creds_json(
                    "next-refresh",
                    "next-access",
                    9_999_999_999_999_f64,
                )),
                error: None,
                token_account: None,
            }])),
            usages: Mutex::new(VecDeque::from([Ok(
                serde_json::json!({"five_hour":{"utilization":13.0}}),
            )])),
            calls: Mutex::new(Vec::new()),
        }
    }

    #[tokio::test]
    async fn a_backup_never_replaces_a_live_login_known_to_be_anothers() {
        for backup_expiry in [9_999_999_999_999_f64, 2.0] {
            let _env = setup_env();
            let live = expiring_oauth_creds_json("foreign-2", "foreign-access", 1.0);
            let backup = expiring_oauth_creds_json("own-refresh", "own-access", backup_expiry);
            let account = seed_live_and_backup(1.into(), &live, &backup);
            cache_active_usage_provenance(&account, &live, ProvenanceVerdict::Foreign);
            let network = willing_network();

            let result = fetch_active_usage_with_network(
                &account,
                &live,
                &backup,
                &network,
                Duration::from_secs(1),
            )
            .await;

            assert_eq!(result, Err(ActiveUsageError::ForeignCredential));
            assert!(network.calls.lock().unwrap().is_empty());
            assert_eq!(live_now(), live);
        }
    }

    #[tokio::test]
    async fn a_live_login_nobody_could_name_after_a_crash_is_never_replaced() {
        let _env = setup_env();
        let live = expiring_oauth_creds_json("unnamed-refresh", "unnamed-access", 1.0);
        let backup = expiring_oauth_creds_json("own-refresh", "own-access", 9_999_999_999_999_f64);
        let account = seed_live_and_backup(Value::Null, &live, &backup);
        let network = willing_network();

        let result = fetch_active_usage_with_network(
            &account,
            &live,
            &backup,
            &network,
            Duration::from_secs(1),
        )
        .await;

        assert_eq!(result, Err(ActiveUsageError::Unavailable));
        assert_eq!(live_now(), live);
    }

    #[tokio::test]
    async fn a_live_login_proven_after_a_crash_is_saved_and_named() {
        let _env = setup_env();
        let live = expiring_oauth_creds_json("renewed-refresh", "renewed-access", 9e12);
        let backup = expiring_oauth_creds_json("own-refresh", "own-access", 2.0);
        let account = seed_live_and_backup(Value::Null, &live, &backup);

        resync_active_backup_if_current(&account, &live, Duration::from_secs(1))
            .await
            .unwrap();

        let mut store = CredentialStore::new(GuiStoreHost);
        let saved = store.read_account_credentials("1", "alpha@example.com");
        assert_eq!(saved, live);
        assert_eq!(read_sequence_data().unwrap()["activeAccountNumber"], 1);
    }

    #[tokio::test]
    async fn a_live_login_not_known_to_be_ours_is_set_aside_before_it_is_replaced() {
        for backup_expiry in [9_999_999_999_999_f64, 2.0] {
            let _env = setup_env();
            let live = expiring_oauth_creds_json("older-refresh", "older-access", 1.0);
            let backup = expiring_oauth_creds_json("own-refresh", "own-access", backup_expiry);
            let account = seed_live_and_backup(1.into(), &live, &backup);

            for _ in 0..2 {
                let store = &mut CredentialStore::new(GuiStoreHost);
                store.write_refreshed_oauth_credentials(&live).unwrap();
                fetch_active_usage_with_network(
                    &account,
                    &live,
                    &backup,
                    &willing_network(),
                    Duration::from_secs(1),
                )
                .await
                .unwrap();
            }

            assert_ne!(live_now(), live);
            let kept = CredentialStore::new(GuiStoreHost).displaced_logins();
            let kept: Vec<_> = kept.into_iter().map(|kept| kept.login).collect();
            assert_eq!(kept, [live], "one copy, however often it comes back");
        }
    }

    #[tokio::test]
    async fn active_refresh_rechecks_whose_login_is_live_before_consuming_a_grant() {
        let _env = setup_env();
        let observed = expiring_oauth_creds_json("owned-refresh", "owned-access", 1.0);
        let other = expiring_oauth_creds_json("other-refresh", "other-access", 1.0);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({"sequence":[1,2],"accounts":{
                "1":{"email":"alpha@example.com","organizationUuid":"org-1"},
                "2":{"email":"bravo@example.com","organizationUuid":"org-2"}
            }}),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount":{"emailAddress":"alpha@example.com","organizationUuid":"org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("1", "alpha@example.com", &observed)
            .unwrap();
        store
            .write_account_credentials("2", "bravo@example.com", &other)
            .unwrap();
        // Another program put account 2's login in place after `observed` was read.
        store.write_refreshed_oauth_credentials(&other).unwrap();
        let account = read_accounts().unwrap().remove(0);
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::new()),
            usages: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
        };

        let result = fetch_active_usage_with_network(
            &account,
            &observed,
            &observed,
            &network,
            Duration::from_secs(1),
        )
        .await;

        assert_eq!(result, Err(ActiveUsageError::Unavailable));
        assert!(network.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn active_refresh_adopts_a_concurrent_fresh_generation_without_a_post() {
        let _env = setup_env();
        let observed = expiring_oauth_creds_json("same-refresh", "old-access", 1.0);
        let concurrent =
            expiring_oauth_creds_json("same-refresh", "fresh-access", 9_999_999_999_999_f64);
        write_json_file(
            &accounts_file(),
            &serde_json::json!({"sequence":[1],"accounts":{"1":{"email":"alpha@example.com","organizationUuid":"org-1"}}}),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount":{"emailAddress":"alpha@example.com","organizationUuid":"org-1"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_refreshed_oauth_credentials(&concurrent)
            .unwrap();
        store
            .write_account_credentials("1", "alpha@example.com", &observed)
            .unwrap();
        let account = read_accounts().unwrap().remove(0);
        let network = ActiveUsageNetwork {
            refreshes: Mutex::new(VecDeque::new()),
            usages: Mutex::new(VecDeque::from([Ok(
                serde_json::json!({"five_hour":{"utilization":23.0}}),
            )])),
            calls: Mutex::new(Vec::new()),
        };

        let usage = fetch_active_usage_with_network(
            &account,
            &observed,
            &observed,
            &network,
            Duration::from_secs(1),
        )
        .await
        .unwrap();

        assert_eq!(usage.five_hour.unwrap().pct, 23.0);
        assert_eq!(*network.calls.lock().unwrap(), vec!["usage:fresh-access"]);
        assert_eq!(
            CredentialStore::new(GuiStoreHost).read_account_credentials("1", "alpha@example.com"),
            concurrent
        );
    }
}
