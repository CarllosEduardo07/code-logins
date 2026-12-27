//! Switching the live login to another account.

use std::time::Duration;

use serde_json::{Map, Value};

use super::accounts::{accounts_with_active, current_account_number, live_owner_unknown};
use super::active_usage::backup_is_newer;
use super::console_keys::wraps_console_key;
use super::error::SwitchError;
use super::generation_store::production_refresh_coordinator;
#[cfg(test)]
use super::generation_store::GuiGenerationStore;
use super::registry::{
    account_config_path, accounts_file, read_account_config, read_sequence_data, vault_lock_path,
    GuiStoreHost,
};
use crate::credentials::{self, CredentialStore};
use crate::model::Account;
use crate::oauth;
#[cfg(test)]
use crate::oauth_refresh::GenerationStore;
use crate::oauth_refresh::{self, AccountIdentity, RefreshCoordinator, ValidatedCredential};
use crate::paths;

// ---------------------------------------------------------------------------
// Switch.
// ---------------------------------------------------------------------------

/// Switch the live login to `target`'s stored credential.
///
/// Holds the complete Claude/vault lock set for the whole mutation —
/// see `crate::switch_transaction` for the canonical order.
/// OAuth freshening is the only network phase and completes before those
/// mutation locks are acquired. Order of operations:
///
/// 1. Re-resolve the target and freshen its latest stored generation.
/// 2. Acquire mutation locks, re-resolve the target, and require the exact
///    validated full-content generation plus a valid config backup.
/// 3. Read and **back up the outgoing login** — the account currently live (resolved
///    from `~/.claude.json`'s `oauthAccount`, not from a possibly-stale
///    `activeAccountNumber`) has its credential and config snapshot written
///    to its backup slot before anything about the target is installed. An unmanaged/unattributable live credential (no
///    resolvable slot) is preserved via
///    [`CredentialStore::write_unclaimed_credential`] instead of a normal
///    slot backup, so a fresh-machine or drifted-login switch still never
///    silently destroys it.
/// 4. **Install** the target credential (composed with the machine's live
///    shared OAuth fields, mirroring `_prepare_credentials_for_activation`)
///    and splice its `oauthAccount` block into the global config.
/// 5. Update `sequence.json`'s `activeAccountNumber`.
///
/// CLI-only self-switch and `--force` modes are not reproduced. The normal GUI
/// path does reproduce upstream's foreign-credential classification and adds a
/// durable cross-file journal through [`crate::switch_transaction`].
pub async fn switch_to(target: &Account) -> Result<(), SwitchError> {
    let timeout = crate::locking::DEFAULT_TIMEOUT;
    let coordinator = production_refresh_coordinator(timeout);
    switch_to_with_coordinator(target, &coordinator, timeout).await
}

/// A linked account's login lives in its own folder and stays there.
pub(super) fn refuse_linked(num: &str, email: &str) -> Result<(), SwitchError> {
    if crate::links::login_home(num, email).is_none() {
        return Ok(());
    }
    Err(SwitchError::InvalidInput(
        "that account is linked to a folder; unlink it in Folders and close its chats first".into(),
    ))
}

async fn switch_to_with_coordinator(
    target: &Account,
    coordinator: &RefreshCoordinator,
    timeout: Duration,
) -> Result<(), SwitchError> {
    // A refresh winner may land between network validation and acquisition of
    // the complete mutation lock set. Re-resolve and retry from that winner;
    // never activate the stale callback's bytes.
    for _ in 0..3 {
        let identity = target_identity_with_timeout(target.number, timeout)?;
        refuse_linked(&identity.number, &identity.email)?;
        let validated = coordinator.freshen_for_activation(&identity).await?;
        let provenance = prefetch_live_provenance().await;
        match switch_to_validated_with_timeout(target, &validated, &provenance, timeout) {
            Err(SwitchError::TargetGenerationChanged(_)) => continue,
            result => return result,
        }
    }
    Err(SwitchError::TargetGenerationChanged(
        target.number.to_string(),
    ))
}

#[derive(Clone, Default)]
struct LiveProvenance {
    live: String,
    resolved: Option<oauth::TokenAccount>,
}

/// Never prints the login or whose it is.
impl std::fmt::Debug for LiveProvenance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveProvenance")
            .field("has_live", &!self.live.is_empty())
            .field("resolved", &self.resolved.is_some())
            .finish()
    }
}

async fn prefetch_live_provenance() -> LiveProvenance {
    let mut store = CredentialStore::new(GuiStoreHost);
    let live = store.read_active_credentials().value.unwrap_or_default();
    let resolved = match oauth::extract_access_token(&live) {
        Some(token) => oauth::fetch_oauth_profile(&token).await,
        None => None,
    };
    LiveProvenance { live, resolved }
}

/// Whether `live` is a Claude login that holds neither token any more.
pub(super) fn tokens_wiped(live: &str) -> bool {
    oauth::extract_oauth_data(live).is_some_and(|oauth| {
        ["accessToken", "refreshToken"].into_iter().all(|field| {
            oauth
                .get(field)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .is_empty()
        })
    })
}

fn classify_outgoing_destination(
    store: &mut CredentialStore<GuiStoreHost>,
    data: &mut Map<String, Value>,
    current_num: &str,
    current_email: &str,
    live: &str,
    provenance: &LiveProvenance,
) -> crate::switch_transaction::OutgoingDestination {
    if crate::links::login_home(current_num, current_email).is_some() {
        return crate::switch_transaction::OutgoingDestination::Unclaimed;
    }
    let own_backup = store.read_account_credentials(current_num, current_email);
    if !own_backup.is_empty()
        && (own_backup == live
            || oauth::credential_fingerprint(&own_backup) == oauth::credential_fingerprint(live))
    {
        return crate::switch_transaction::OutgoingDestination::Managed {
            number: current_num.to_string(),
            email: current_email.to_string(),
            config_backup_path: account_config_path(current_num, current_email),
        };
    }

    if tokens_wiped(live) {
        log::warn!(
            "live credential tokens are wiped; preserving them outside account {current_num}"
        );
        return crate::switch_transaction::OutgoingDestination::Unclaimed;
    }
    // No Claude login in the live store (only MCP sign-ins, or a key) while the
    // slot has one: the backup is the only copy.
    if oauth::extract_oauth_data(live).is_none() && oauth::extract_oauth_data(&own_backup).is_some()
    {
        log::warn!("live store holds no Claude login; keeping account {current_num}'s backup");
        return crate::switch_transaction::OutgoingDestination::Unclaimed;
    }
    let holds_key = |credentials: &str| {
        credentials::looks_like_api_key(Some(credentials)) || wraps_console_key(credentials)
    };
    if holds_key(&own_backup) && !holds_key(live) {
        log::warn!("live store holds no API key; keeping account {current_num}'s stored key");
        return crate::switch_transaction::OutgoingDestination::Unclaimed;
    }
    if backup_is_newer(&own_backup, live) {
        log::warn!("live login is older than account {current_num}'s backup; keeping the backup");
        return crate::switch_transaction::OutgoingDestination::Unclaimed;
    }

    let Some(resolved) = provenance
        .resolved
        .as_ref()
        .filter(|_| provenance.live == live)
    else {
        if live_owner_unknown(data) {
            log::warn!("nobody can tell whose live login this is; keeping it aside");
            return crate::switch_transaction::OutgoingDestination::Unclaimed;
        }
        // Same fail-open rule as current cswap: an unavailable/advisory
        // identity oracle must not discard a legitimate local rotation.
        return crate::switch_transaction::OutgoingDestination::Managed {
            number: current_num.to_string(),
            email: current_email.to_string(),
            config_backup_path: account_config_path(current_num, current_email),
        };
    };

    let accounts = data.get("accounts").and_then(Value::as_object);
    let own = accounts.and_then(|accounts| accounts.get(current_num));
    let own_uuid = own
        .and_then(|record| record.get("uuid"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let own_org = own
        .and_then(|record| record.get("organizationUuid"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let resolved_org = resolved.organization_uuid.as_deref().unwrap_or_default();
    if !own_uuid.is_empty()
        && resolved.uuid == own_uuid
        && (resolved_org.is_empty() || own_org.is_empty() || resolved_org == own_org)
    {
        return crate::switch_transaction::OutgoingDestination::Managed {
            number: current_num.to_string(),
            email: current_email.to_string(),
            config_backup_path: account_config_path(current_num, current_email),
        };
    }

    let mut matched_slot = accounts.and_then(|accounts| {
        resolved.email.as_deref().and_then(|resolved_email| {
            accounts.iter().find_map(|(number, record)| {
                let email = record.get("email")?.as_str()?;
                let org = record
                    .get("organizationUuid")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                (email.trim().eq_ignore_ascii_case(resolved_email.trim()) && org == resolved_org)
                    .then(|| number.clone())
            })
        })
    });
    if !resolved.uuid.is_empty() {
        if let Some(stored_uuid) = matched_slot.as_deref().and_then(|slot| {
            accounts
                .and_then(|accounts| accounts.get(slot))
                .and_then(|record| record.get("uuid"))
                .and_then(Value::as_str)
                .filter(|uuid| !uuid.is_empty())
        }) {
            if stored_uuid != resolved.uuid {
                // Same email/org with a conflicting account UUID is a
                // recycled identity, never ownership of that slot.
                matched_slot = None;
            }
        }
    }
    if matched_slot.is_none() && !resolved.uuid.is_empty() {
        matched_slot = accounts.and_then(|accounts| {
            accounts.iter().find_map(|(number, record)| {
                let uuid = record.get("uuid")?.as_str()?;
                let org = record
                    .get("organizationUuid")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                (uuid == resolved.uuid && org == resolved_org).then(|| number.clone())
            })
        });
    }

    if matched_slot.as_deref() == Some(current_num) {
        if own_uuid.is_empty() && !resolved.uuid.is_empty() {
            if let Some(record) = data
                .get_mut("accounts")
                .and_then(Value::as_object_mut)
                .and_then(|accounts| accounts.get_mut(current_num))
                .and_then(Value::as_object_mut)
            {
                record.insert("uuid".to_string(), Value::String(resolved.uuid.clone()));
            }
        }
        return crate::switch_transaction::OutgoingDestination::Managed {
            number: current_num.to_string(),
            email: current_email.to_string(),
            config_backup_path: account_config_path(current_num, current_email),
        };
    }

    let structurally_complete = resolved.email.is_some() && resolved.organization_uuid.is_some();
    let foreign_uuid_confirmed = matched_slot.as_deref().is_some_and(|slot| {
        accounts
            .and_then(|accounts| accounts.get(slot))
            .and_then(|record| record.get("uuid"))
            .and_then(Value::as_str)
            .is_some_and(|uuid| !uuid.is_empty() && uuid == resolved.uuid)
    });
    if foreign_uuid_confirmed || structurally_complete {
        log::warn!(
            "live credential identity does not belong to configured account {current_num}; \
             preserving it in the unclaimed safety store"
        );
        crate::switch_transaction::OutgoingDestination::Unclaimed
    } else {
        crate::switch_transaction::OutgoingDestination::Managed {
            number: current_num.to_string(),
            email: current_email.to_string(),
            config_backup_path: account_config_path(current_num, current_email),
        }
    }
}

fn target_identity_with_timeout(
    target_number: u32,
    timeout: Duration,
) -> Result<AccountIdentity, SwitchError> {
    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    let account = accounts_with_active(&read_sequence_data().unwrap_or_default(), None)
        .into_iter()
        .find(|account| account.number == target_number)
        .ok_or_else(|| SwitchError::UnknownAccount(target_number.to_string()))?;
    Ok(AccountIdentity {
        number: target_number.to_string(),
        email: account.email.clone(),
        stable_key: account.stable_key(),
    })
}

fn switch_to_validated_with_timeout(
    target: &Account,
    validated: &ValidatedCredential,
    provenance: &LiveProvenance,
    timeout: Duration,
) -> Result<(), SwitchError> {
    let num = target.number.to_string();

    // Rule 1: lock before touching anything, for the whole mutation. This
    // function writes Claude Code's official files (step 4 below), so it
    // needs the complete cross-process lock set.
    let _locks = crate::switch_transaction::acquire_live_state_locks(timeout)?;

    let mut data = read_sequence_data().ok_or(SwitchError::NoAccountsManaged)?;

    // Source of truth for the target's email is the registry, not whatever
    // the caller's (possibly stale) `Account` says.
    let target_account = accounts_with_active(&data, None)
        .into_iter()
        .find(|account| account.number == target.number)
        .ok_or_else(|| SwitchError::UnknownAccount(num.clone()))?;
    let email = data
        .get("accounts")
        .and_then(Value::as_object)
        .and_then(|accounts| accounts.get(&num))
        .and_then(|record| record.get("email"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| SwitchError::UnknownAccount(num.clone()))?;

    // It may have been linked while the login was being checked.
    refuse_linked(&num, &email)?;
    let mut store = CredentialStore::new(GuiStoreHost);

    // Validate every target artifact, including the exact credential
    // generation returned by the network phase, before reading or backing up
    // the outgoing login. This is the mutation boundary's core invariant.
    if validated.identity.number != num
        || validated.identity.email != email
        || validated.identity.stable_key != target_account.stable_key()
    {
        return Err(SwitchError::TargetGenerationChanged(num));
    }
    let target_creds = store.read_account_credentials(&num, &email);
    if target_creds.is_empty() {
        return Err(SwitchError::NoStoredCredentials(num));
    }
    if oauth_refresh::credential_generation(&target_creds) != validated.generation
        || target_creds != validated.credentials
    {
        return Err(SwitchError::TargetGenerationChanged(num));
    }
    let target_config_text = read_account_config(&num, &email)
        .ok_or_else(|| SwitchError::NoStoredConfig(num.clone()))?;
    let target_config_value: Value = serde_json::from_str(&target_config_text)?;
    let target_oauth = target_config_value
        .get("oauthAccount")
        .cloned()
        .ok_or_else(|| SwitchError::InvalidBackupConfig(num.clone()))?;

    let current_num = current_account_number(&data);
    let outgoing = match &current_num {
        Some(cur_num) => {
            let cur_email = data
                .get("accounts")
                .and_then(Value::as_object)
                .and_then(|accounts| accounts.get(cur_num))
                .and_then(|record| record.get("email"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let live = store
                .read_active_credentials()
                .value
                .ok_or(SwitchError::CredentialRead)?;
            classify_outgoing_destination(
                &mut store, &mut data, cur_num, &cur_email, &live, provenance,
            )
        }
        None => crate::switch_transaction::OutgoingDestination::Unclaimed,
    };

    crate::switch_transaction::execute_locked(
        &mut store,
        crate::switch_transaction::SwitchPlan {
            target: crate::switch_journal::JournalTarget {
                number: num,
                email,
                stable_key: target_account.stable_key(),
                credential_generation: validated.generation.clone(),
            },
            target_credentials: validated.credentials.clone(),
            target_oauth,
            sequence: data,
            sequence_path: accounts_file(),
            global_config_path: paths::global_config_path(),
            outgoing,
        },
        &crate::switch_transaction::NoFaults,
    )?;
    Ok(())
}

#[cfg(test)]
fn switch_to_with_timeout(target: &Account, timeout: Duration) -> Result<(), SwitchError> {
    let identity = target_identity_with_timeout(target.number, timeout)?;
    let stored = GuiGenerationStore::new(timeout)
        .read(&identity)
        .map_err(oauth_refresh::RefreshCoordinatorError::PersistenceFailed)?
        .ok_or(oauth_refresh::RefreshCoordinatorError::Missing)?;
    let validated = ValidatedCredential {
        identity,
        credentials: stored.credentials,
        generation: stored.generation,
    };
    let mut active_store = CredentialStore::new(GuiStoreHost);
    let provenance = LiveProvenance {
        live: active_store
            .read_active_credentials()
            .value
            .unwrap_or_default(),
        resolved: None,
    };
    switch_to_validated_with_timeout(target, &validated, &provenance, timeout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use crate::oauth::{OAuthFuture, OAuthNetwork, RefreshOutcome, UsageFetchError};
    use crate::oauth_refresh::{Clock, LeaseGuard, RefreshLeaseProvider};
    use crate::switcher::registry::write_sequence_data;
    use crate::switcher::test_fixtures::{
        bravo_identity, bravo_target, oauth_creds_json, seed_two_accounts, setup_env,
    };

    #[test]
    fn a_login_is_wiped_only_when_neither_token_is_left() {
        let states = [
            (serde_json::json!("token"), true),
            (serde_json::json!(""), false),
            (serde_json::json!(null), false),
            (serde_json::json!(7), false),
        ];
        for (access, has_access) in &states {
            for (refresh, has_refresh) in &states {
                let live = serde_json::json!({
                    "claudeAiOauth": {"accessToken": access, "refreshToken": refresh}
                })
                .to_string();
                assert_eq!(tokens_wiped(&live), !has_access && !has_refresh, "{live}");
            }
        }
        assert!(tokens_wiped(r#"{"claudeAiOauth":{}}"#));
        for no_login in ["", "not json", "{}", r#"{"mcpOAuth":{}}"#, "sk-ant-api03-k"] {
            assert!(!tokens_wiped(no_login), "{no_login:?}");
        }
    }

    struct ActivationNetwork {
        successor: String,
        refresh_calls: AtomicUsize,
    }

    impl OAuthNetwork for ActivationNetwork {
        fn refresh<'a>(&'a self, _: &'a str) -> OAuthFuture<'a, RefreshOutcome> {
            Box::pin(async move {
                self.refresh_calls.fetch_add(1, Ordering::SeqCst);
                RefreshOutcome {
                    credentials: Some(self.successor.clone()),
                    error: None,
                    token_account: None,
                }
            })
        }

        fn fetch_usage<'a>(
            &'a self,
            _: &'a str,
        ) -> OAuthFuture<'a, Result<Value, UsageFetchError>> {
            Box::pin(async { panic!("activation validation must not fetch usage") })
        }
    }

    struct ImmediateLease;
    struct ImmediateLeaseGuard;
    impl RefreshLeaseProvider for ImmediateLease {
        fn acquire<'a>(
            &'a self,
            _: &'a str,
        ) -> OAuthFuture<'a, Result<Box<dyn LeaseGuard>, String>> {
            Box::pin(async { Ok(Box::new(ImmediateLeaseGuard) as Box<dyn LeaseGuard>) })
        }
    }

    struct ActivationClock(f64);
    impl Clock for ActivationClock {
        fn now_ms(&self) -> f64 {
            self.0
        }
    }

    // -- switch_to --------------------------------------------------------------
    //
    // These exercise real filesystem state under a temp HOME/CLAUDE_CONFIG_DIR,
    // the same isolation pattern `paths.rs` and `credentials.rs` already use.
    // Env vars are process-global, so every test here is serialized on
    // `crate::test_support::ENV_LOCK`.

    #[test]
    fn switch_to_installs_the_target_and_backs_up_the_outgoing_account() {
        let _env = setup_env();
        seed_two_accounts();

        switch_to_with_timeout(&bravo_target(), Duration::from_secs(5)).unwrap();

        assert_eq!(
            std::fs::read_to_string(paths::credentials_path()).unwrap(),
            "target-creds-2"
        );
        let cfg: Value =
            serde_json::from_str(&std::fs::read_to_string(paths::global_config_path()).unwrap())
                .unwrap();
        assert_eq!(cfg["oauthAccount"]["emailAddress"], "bravo@example.com");
        assert_eq!(
            cfg["someLocalSetting"], true,
            "untouched keys must survive the splice"
        );

        let mut store = CredentialStore::new(GuiStoreHost);
        assert_eq!(
            store.read_account_credentials("1", "alpha@example.com"),
            "original-active-creds-for-account-1"
        );

        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["activeAccountNumber"], 2);
    }

    #[test]
    fn target_validation_failure_is_a_strict_no_op_before_outgoing_backup() {
        let _env = setup_env();
        seed_two_accounts();
        std::fs::remove_file(account_config_path("2", "bravo@example.com")).unwrap();

        let err = switch_to_with_timeout(&bravo_target(), Duration::from_secs(5)).unwrap_err();
        assert!(matches!(err, SwitchError::NoStoredConfig(_)));

        let mut store = CredentialStore::new(GuiStoreHost);
        assert_eq!(
            store.read_account_credentials("1", "alpha@example.com"),
            "",
            "an invalid target must abort before mutating the outgoing backup"
        );

        assert_eq!(
            std::fs::read_to_string(paths::credentials_path()).unwrap(),
            "original-active-creds-for-account-1",
            "the live login must never be touched when the switch fails"
        );
        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["activeAccountNumber"], 1);
    }

    #[test]
    fn generation_change_after_freshening_aborts_before_outgoing_backup() {
        let _env = setup_env();
        seed_two_accounts();
        let identity = bravo_identity();
        let mut store = CredentialStore::new(GuiStoreHost);
        let stale_credentials = store.read_account_credentials(&identity.number, &identity.email);
        let validated = ValidatedCredential {
            identity,
            generation: oauth_refresh::credential_generation(&stale_credentials),
            credentials: stale_credentials,
        };
        store
            .write_account_credentials("2", "bravo@example.com", "newer-winner")
            .unwrap();

        let error = switch_to_validated_with_timeout(
            &bravo_target(),
            &validated,
            &LiveProvenance::default(),
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(matches!(error, SwitchError::TargetGenerationChanged(ref n) if n == "2"));
        assert_eq!(
            store.read_account_credentials("1", "alpha@example.com"),
            "",
            "a stale validation must never back up or otherwise mutate the outgoing slot"
        );
        assert_eq!(
            std::fs::read_to_string(paths::credentials_path()).unwrap(),
            "original-active-creds-for-account-1"
        );
    }

    #[test]
    fn proven_foreign_live_credential_is_never_routed_into_the_configured_slot() {
        let _env = setup_env();
        seed_two_accounts();
        let mut data = read_sequence_data().unwrap();
        data.get_mut("accounts")
            .and_then(Value::as_object_mut)
            .and_then(|accounts| accounts.get_mut("2"))
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert("uuid".to_string(), Value::String("uuid-bravo".to_string()));
        let mut store = CredentialStore::new(GuiStoreHost);
        let live = store.read_active_credentials().value.unwrap();
        let provenance = LiveProvenance {
            live: live.clone(),
            resolved: Some(oauth::TokenAccount {
                uuid: "uuid-bravo".to_string(),
                email: Some("bravo@example.com".to_string()),
                organization_uuid: Some("org-2".to_string()),
            }),
        };

        assert!(matches!(
            classify_outgoing_destination(
                &mut store,
                &mut data,
                "1",
                "alpha@example.com",
                &live,
                &provenance,
            ),
            crate::switch_transaction::OutgoingDestination::Unclaimed
        ));
    }

    #[test]
    fn switch_stashes_proven_foreign_live_bytes_without_poisoning_any_slot() {
        let _env = setup_env();
        seed_two_accounts();
        let mut data = read_sequence_data().unwrap();
        data.get_mut("accounts")
            .and_then(Value::as_object_mut)
            .and_then(|accounts| accounts.get_mut("2"))
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert("uuid".to_string(), Value::String("uuid-bravo".to_string()));
        write_sequence_data(&data).unwrap();
        let identity = bravo_identity();
        let mut store = CredentialStore::new(GuiStoreHost);
        let target = store.read_account_credentials("2", "bravo@example.com");
        let validated = ValidatedCredential {
            identity,
            generation: oauth_refresh::credential_generation(&target),
            credentials: target,
        };
        let live = store.read_active_credentials().value.unwrap();
        let provenance = LiveProvenance {
            live: live.clone(),
            resolved: Some(oauth::TokenAccount {
                uuid: "uuid-bravo".to_string(),
                email: Some("bravo@example.com".to_string()),
                organization_uuid: Some("org-2".to_string()),
            }),
        };

        switch_to_validated_with_timeout(
            &bravo_target(),
            &validated,
            &provenance,
            Duration::from_secs(5),
        )
        .unwrap();

        assert_eq!(
            store.read_account_credentials("1", "alpha@example.com"),
            "",
            "foreign live bytes must never overwrite the configured outgoing slot"
        );
        assert_eq!(store.list_unclaimed_credentials().len(), 1);
        assert!(!account_config_path("1", "alpha@example.com").exists());
        assert_eq!(
            std::fs::read_to_string(paths::credentials_path()).unwrap(),
            "target-creds-2"
        );
    }

    #[test]
    fn unresolved_or_moved_live_credential_keeps_cswaps_fail_open_backup_rule() {
        let _env = setup_env();
        seed_two_accounts();
        let mut data = read_sequence_data().unwrap();
        let mut store = CredentialStore::new(GuiStoreHost);
        let live = store.read_active_credentials().value.unwrap();
        for provenance in [
            LiveProvenance::default(),
            LiveProvenance {
                live: "older-prefetch-generation".to_string(),
                resolved: Some(oauth::TokenAccount {
                    uuid: "foreign".to_string(),
                    email: Some("foreign@example.com".to_string()),
                    organization_uuid: Some("foreign-org".to_string()),
                }),
            },
        ] {
            assert!(matches!(
                classify_outgoing_destination(
                    &mut store,
                    &mut data,
                    "1",
                    "alpha@example.com",
                    &live,
                    &provenance,
                ),
                crate::switch_transaction::OutgoingDestination::Managed { .. }
            ));
        }
    }

    #[test]
    fn a_live_login_nobody_could_name_after_a_crash_goes_to_no_slot_unconfirmed() {
        let _env = setup_env();
        seed_two_accounts();
        let mut data = read_sequence_data().unwrap();
        data.insert("activeAccountNumber".to_string(), Value::Null);
        let mut store = CredentialStore::new(GuiStoreHost);
        let live = store.read_active_credentials().value.unwrap();

        assert!(matches!(
            classify_outgoing_destination(
                &mut store,
                &mut data,
                "1",
                "alpha@example.com",
                &live,
                &LiveProvenance::default(),
            ),
            crate::switch_transaction::OutgoingDestination::Unclaimed
        ));
    }

    #[test]
    fn recycled_email_with_conflicting_uuid_is_treated_as_alien_not_own() {
        let _env = setup_env();
        seed_two_accounts();
        let mut data = read_sequence_data().unwrap();
        data.get_mut("accounts")
            .and_then(Value::as_object_mut)
            .and_then(|accounts| accounts.get_mut("1"))
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert(
                "uuid".to_string(),
                Value::String("uuid-original".to_string()),
            );
        let mut store = CredentialStore::new(GuiStoreHost);
        let live = store.read_active_credentials().value.unwrap();
        let provenance = LiveProvenance {
            live: live.clone(),
            resolved: Some(oauth::TokenAccount {
                uuid: "uuid-recycled".to_string(),
                email: Some("alpha@example.com".to_string()),
                organization_uuid: Some("org-1".to_string()),
            }),
        };
        assert!(matches!(
            classify_outgoing_destination(
                &mut store,
                &mut data,
                "1",
                "alpha@example.com",
                &live,
                &provenance,
            ),
            crate::switch_transaction::OutgoingDestination::Unclaimed
        ));
    }

    #[test]
    fn wiped_live_tokens_are_not_allowed_to_replace_a_slot_backup() {
        let _env = setup_env();
        seed_two_accounts();
        let wiped = serde_json::json!({"claudeAiOauth": {
            "accessToken": "",
            "refreshToken": "",
            "expiresAt": 1
        }})
        .to_string();
        let mut data = read_sequence_data().unwrap();
        let mut store = CredentialStore::new(GuiStoreHost);
        assert!(matches!(
            classify_outgoing_destination(
                &mut store,
                &mut data,
                "1",
                "alpha@example.com",
                &wiped,
                &LiveProvenance::default(),
            ),
            crate::switch_transaction::OutgoingDestination::Unclaimed
        ));
    }

    #[tokio::test]
    async fn switch_to_refreshes_an_expired_target_before_installing_it() {
        let _env = setup_env();
        seed_two_accounts();
        let expired = oauth_creds_json("old-refresh", "old-access");
        let mut expired_value: Value = serde_json::from_str(&expired).unwrap();
        expired_value["claudeAiOauth"]["expiresAt"] = Value::from(1);
        let expired = expired_value.to_string();
        let successor = serde_json::json!({"claudeAiOauth": {
            "accessToken": "fresh-access",
            "refreshToken": "fresh-refresh",
            "expiresAt": 9_999_999_999_999_f64
        }})
        .to_string();
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("2", "bravo@example.com", &expired)
            .unwrap();
        // The login in use must be readable: an unreadable one might be this one.
        let live = oauth_creds_json("alpha-refresh", "alpha-access");
        store
            .write_account_credentials("1", "alpha@example.com", &live)
            .unwrap();
        std::fs::write(paths::credentials_path(), &live).unwrap();
        let network = Arc::new(ActivationNetwork {
            successor: successor.clone(),
            refresh_calls: AtomicUsize::new(0),
        });
        let coordinator = RefreshCoordinator::new(
            network.clone(),
            Arc::new(GuiGenerationStore::new(Duration::from_secs(5))),
            Arc::new(ImmediateLease),
            Arc::new(ActivationClock(10_000.0)),
        );

        switch_to_with_coordinator(&bravo_target(), &coordinator, Duration::from_secs(5))
            .await
            .unwrap();

        assert_eq!(network.refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            store.read_account_credentials("2", "bravo@example.com"),
            successor,
            "the consumed refresh generation must be persisted before activation"
        );
        assert!(std::fs::read_to_string(paths::credentials_path())
            .unwrap()
            .contains("fresh-access"));
    }

    #[test]
    fn switch_fails_cleanly_rather_than_half_applying_when_the_vault_lock_cannot_be_acquired() {
        let _env = setup_env();
        seed_two_accounts();
        // The pre-network target-identity read uses only our vault lock and
        // therefore fails before the complete mutation lock set is entered.

        let _held =
            crate::locking::acquire_or_err(vault_lock_path(), Duration::from_secs(5)).unwrap();

        let err = switch_to_with_timeout(&bravo_target(), Duration::from_millis(200)).unwrap_err();
        assert!(matches!(err, SwitchError::Locking(_)));

        // Nothing was touched: the lock guards the whole mutation, so a
        // failed acquire must be a strict no-op on every file.
        assert_eq!(
            std::fs::read_to_string(paths::credentials_path()).unwrap(),
            "original-active-creds-for-account-1"
        );
        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["activeAccountNumber"], 1);
        let mut store = CredentialStore::new(GuiStoreHost);
        assert_eq!(store.read_account_credentials("1", "alpha@example.com"), "");
    }

    // -- lock ordering: Claude Code's locks, then ours, always ------------------

    #[test]
    fn switch_to_is_blocked_by_an_externally_held_claude_credential_lock() {
        let _env = setup_env();
        seed_two_accounts();

        // Claude Code's credential lock is acquired FIRST, so failing to get
        // it must short-circuit before any effect on OUR vault or the live
        // login — proving the ordering, not just that both locks exist.
        std::fs::create_dir_all(paths::oauth_refresh_lock_dir()).unwrap();

        let err = switch_to_with_timeout(&bravo_target(), Duration::from_millis(200)).unwrap_err();
        assert!(matches!(err, SwitchError::LiveStateLock(_)));

        assert_eq!(
            std::fs::read_to_string(paths::credentials_path()).unwrap(),
            "original-active-creds-for-account-1",
            "the live login must never be touched when Claude's lock can't be acquired"
        );
        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["activeAccountNumber"], 1);
        let mut store = CredentialStore::new(GuiStoreHost);
        assert_eq!(
            store.read_account_credentials("1", "alpha@example.com"),
            "",
            "our vault must be untouched — the vault lock is acquired last"
        );
    }
}
