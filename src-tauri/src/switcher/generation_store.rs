//! The vault as [`crate::oauth_refresh`] sees it: one stored login generation per
//! account, compared before it is replaced.

use std::sync::Arc;
use std::time::Duration;

use super::accounts::accounts_with_active;
use super::active_usage::{oauth_expired, same_oauth_lineage};
use super::registry::{read_sequence_data, refuse_pending_recovery, vault_lock_path, GuiStoreHost};
use crate::credentials::CredentialStore;
use crate::model::Account;
use crate::oauth;
use crate::oauth_quarantine::OAuthQuarantine;
use crate::oauth_refresh::{
    self, AccountIdentity, CompareAndStore, GenerationStore, RefreshCoordinator, StoredGeneration,
};
use crate::paths;

pub(super) struct GuiGenerationStore {
    timeout: Duration,
}

pub(super) fn production_refresh_coordinator(timeout: Duration) -> RefreshCoordinator {
    RefreshCoordinator::new(
        Arc::new(oauth::ReqwestOAuthNetwork::default()),
        Arc::new(GuiGenerationStore::new(timeout)),
        // Long enough to outlast a renewal already running for the account.
        Arc::new(oauth_refresh::FileRefreshLeases::new(
            paths::backup_root(),
            timeout + oauth::IDLE_REFRESH_TIMEOUT,
        )),
        Arc::new(oauth_refresh::SystemClock),
    )
}

impl GuiGenerationStore {
    pub(super) fn new(timeout: Duration) -> Self {
        Self { timeout }
    }

    fn with_current<T>(
        &self,
        identity: &AccountIdentity,
        operation: impl FnOnce(&mut CredentialStore<GuiStoreHost>, &Account) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        let _lock = crate::locking::acquire_or_err(vault_lock_path(), self.timeout)
            .map_err(|error| error.to_string())?;
        let account = accounts_with_active(&read_sequence_data().unwrap_or_default(), None)
            .into_iter()
            .find(|account| {
                account.number.to_string() == identity.number
                    && account.email == identity.email
                    && account.stable_key() == identity.stable_key
            });
        let Some(account) = account else {
            return Ok(None);
        };
        let mut store = CredentialStore::new(GuiStoreHost);
        operation(&mut store, &account).map(Some)
    }
}

impl GenerationStore for GuiGenerationStore {
    fn only_claude_renews(&self, identity: &AccountIdentity) -> bool {
        crate::links::login_home(&identity.number, &identity.email)
            .is_some_and(|home| crate::links::has_open_chat(&home))
    }

    fn hold_for_renewal(
        &self,
        identity: &AccountIdentity,
    ) -> Result<Option<Box<dyn Send>>, String> {
        match crate::links::login_home(&identity.number, &identity.email) {
            Some(home) => crate::links::hold_for_renewal(&home, self.timeout),
            // The renewal uses the old login up, so its replacement must have
            // somewhere to go.
            None => crate::credentials::check_protection()
                .map(|()| Some(Box::new(()) as Box<dyn Send>))
                .map_err(|error| error.to_string()),
        }
    }

    fn read(&self, identity: &AccountIdentity) -> Result<Option<StoredGeneration>, String> {
        self.with_current(identity, |store, account| {
            let home = crate::links::login_home(&account.number.to_string(), &account.email);
            if home.is_some_and(|home| !crate::links::holds_own_login(&home, account)) {
                return Err("another account was signed in to in its folder".to_string());
            }
            let credentials = store
                .read_account_credentials_checked(&account.number.to_string(), &account.email)
                .map_err(|error| error.to_string())?;
            Ok((!credentials.is_empty()).then(|| StoredGeneration::new(credentials)))
        })
        .map(Option::flatten)
    }

    fn compare_and_store(
        &self,
        identity: &AccountIdentity,
        expected_generation: &str,
        successor: &str,
    ) -> Result<CompareAndStore, String> {
        self.with_current(identity, |store, account| {
            let number = account.number.to_string();
            let current = store
                .read_account_credentials_checked(&number, &account.email)
                .map_err(|error| error.to_string())?;
            if current.is_empty() {
                return Ok(CompareAndStore::Missing);
            }
            let current = StoredGeneration::new(current);
            let successor = StoredGeneration::new(successor.to_string());
            if current.generation == successor.generation {
                return Ok(CompareAndStore::AlreadyCurrent(current));
            }
            if current.generation != expected_generation {
                return Ok(CompareAndStore::Superseded(current));
            }
            store
                .write_account_credentials(&number, &account.email, &successor.credentials)
                .map_err(|error| error.to_string())?;
            clear_dead_login_record(&identity.refresh_key(), &successor.credentials);
            Ok(CompareAndStore::Persisted(successor))
        })
        .map(|result| result.unwrap_or(CompareAndStore::Missing))
    }

    fn is_rejected(&self, identity: &AccountIdentity, credentials: &str) -> Result<bool, String> {
        let fingerprint = oauth::credential_fingerprint(credentials)
            .unwrap_or_else(|| oauth_refresh::credential_generation(credentials));
        self.with_current(identity, |_, _| {
            Ok(OAuthQuarantine::new(paths::backup_root())
                .is_rejected(&identity.refresh_key(), &fingerprint))
        })
        .map(|value| value.unwrap_or(false))
    }

    fn reject_if_current(
        &self,
        identity: &AccountIdentity,
        expected_generation: &str,
        credentials: &str,
    ) -> Result<bool, String> {
        self.with_current(identity, |store, account| {
            let current =
                store.read_account_credentials(&account.number.to_string(), &account.email);
            if current.is_empty()
                || oauth_refresh::credential_generation(&current) != expected_generation
            {
                return Ok(false);
            }
            let fingerprint = oauth::credential_fingerprint(credentials)
                .unwrap_or_else(|| expected_generation.to_string());
            OAuthQuarantine::new(paths::backup_root())
                .reject(&identity.refresh_key(), &fingerprint, chrono::Utc::now())
                .map_err(|error| error.to_string())?;
            Ok(true)
        })
        .map(|value| value.unwrap_or(false))
    }

    fn adopt_stashed(&self, identity: &AccountIdentity) -> Result<(), String> {
        let list = |store: &CredentialStore<GuiStoreHost>| {
            store
                .stashed_successors(&identity.number)
                .map_err(|error| error.to_string())
        };
        if list(&CredentialStore::new(GuiStoreHost))?.is_empty() {
            return Ok(());
        }
        self.with_current(identity, |store, account| {
            let number = account.number.to_string();
            let backup = store
                .read_account_credentials_checked(&number, &account.email)
                .map_err(|error| error.to_string())?;
            if backup.is_empty() {
                return Ok(());
            }
            let kept = store
                .stashed_successor_of(&number, &backup)
                .map_err(|error| error.to_string())?;
            if let Some((entry, successor)) = kept {
                store
                    .write_account_credentials(&number, &account.email, &successor)
                    .map_err(|error| error.to_string())?;
                clear_dead_login_record(&identity.refresh_key(), &successor);
                log::info!("Account {number}: put the new login kept aside earlier in place");
                if store.remove_stashed_successor(&entry).is_err() {
                    log::warn!("Account {number}: could not remove a used kept login");
                }
                return Ok(());
            }

            // Kept logins for something this slot no longer holds. Dropped only
            // once the slot has a working login and Claude Code isn't on theirs.
            if oauth_expired(&backup) || refuse_pending_recovery().is_err() {
                return Ok(());
            }
            let Some(live) = store.read_active_credentials_certain() else {
                return Ok(());
            };
            for entry in list(store)? {
                if !entry.is_for(&live) && store.remove_stashed_successor(&entry).is_ok() {
                    log::info!("Account {number}: dropped an out-of-date kept login");
                }
            }
            Ok(())
        })
        .map(|_| ())
    }

    fn stash_successor(
        &self,
        identity: &AccountIdentity,
        spent: &str,
        successor: &str,
    ) -> Result<(), String> {
        CredentialStore::new(GuiStoreHost)
            .stash_successor(&identity.number, spent, successor)
            .map_err(|error| error.to_string())
    }

    fn live_login_holds(&self, credentials: &str) -> Option<bool> {
        let has_refresh_token = oauth::extract_oauth_data(credentials)
            .and_then(|oauth| Some(!oauth.get("refreshToken")?.as_str()?.is_empty()))
            .unwrap_or(false);
        if !has_refresh_token {
            return Some(false);
        }
        CredentialStore::new(GuiStoreHost)
            .read_active_credentials_certain()
            .map(|live| same_oauth_lineage(&live, credentials))
    }
}

/// Forget that an account's old login was dead, now that it holds
/// `credentials`. Not fatal: a record for another login no longer matches.
pub(super) fn clear_dead_login_record(refresh_key: &str, credentials: &str) {
    let fingerprint = oauth::credential_fingerprint(credentials)
        .unwrap_or_else(|| oauth_refresh::credential_generation(credentials));
    if let Err(error) =
        OAuthQuarantine::new(paths::backup_root()).clear_obsolete(refresh_key, &fingerprint)
    {
        log::warn!("could not clear obsolete OAuth quarantine: {error}");
    }
}

/// Release a dead-token verdict only when a successful credential-ingress
/// operation proved that the account now carries a different generation.
///
/// Current cswap performs the same recovery after add/re-login and also drops
/// autoswitch quarantines when the stored credential fingerprint changes. A
/// cleanup failure is deliberately non-fatal here: the credential and registry
/// write have already committed, and the generation mismatch means the stale
/// verdict no longer matches even if its file entry remains on disk.
pub(super) fn clear_replaced_quarantine(
    email: &str,
    organization_uuid: Option<&str>,
    credentials: &str,
) {
    let identity = Account {
        email: email.to_string(),
        organization_uuid: organization_uuid.map(str::to_string),
        ..Account::default()
    }
    .refresh_key();
    clear_dead_login_record(&identity, credentials);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::switcher::test_fixtures::{bravo_identity, seed_two_accounts, setup_env};

    #[test]
    fn generation_store_compare_and_store_never_overwrites_a_newer_winner() {
        let _env = setup_env();
        seed_two_accounts();
        let store = GuiGenerationStore::new(Duration::from_secs(5));
        let identity = bravo_identity();
        let first = store.read(&identity).unwrap().unwrap();

        let persisted = store
            .compare_and_store(&identity, &first.generation, "successor-creds")
            .unwrap();
        assert!(matches!(persisted, CompareAndStore::Persisted(_)));

        let stale = store
            .compare_and_store(&identity, &first.generation, "stale-callback-creds")
            .unwrap();
        let CompareAndStore::Superseded(winner) = stale else {
            panic!("stale callback must observe the winner");
        };
        assert_eq!(winner.credentials, "successor-creds");
        assert_eq!(
            store.read(&identity).unwrap().unwrap().credentials,
            "successor-creds"
        );
    }

    #[test]
    fn no_renewal_starts_when_its_new_login_could_not_be_encrypted() {
        let _env = setup_env();
        seed_two_accounts();
        let store = GuiGenerationStore::new(Duration::from_secs(5));
        let identity = bravo_identity();

        let held = crate::credentials::with_failing_protection(|| {
            store.hold_for_renewal(&identity).map(|held| held.is_some())
        });

        assert!(held.is_err());
        assert!(store.hold_for_renewal(&identity).unwrap().is_some());
    }

    #[test]
    fn generation_store_quarantines_only_the_exact_current_generation() {
        let _env = setup_env();
        seed_two_accounts();
        let store = GuiGenerationStore::new(Duration::from_secs(5));
        let identity = bravo_identity();
        let first = store.read(&identity).unwrap().unwrap();

        assert!(store
            .reject_if_current(&identity, &first.generation, &first.credentials)
            .unwrap());
        assert!(store.is_rejected(&identity, &first.credentials).unwrap());
        assert!(!store
            .reject_if_current(&identity, "sha256-full:stale", &first.credentials)
            .unwrap());
    }
}
