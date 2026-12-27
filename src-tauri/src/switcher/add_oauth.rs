//! Registering the credential of an interactive sign-in, or replacing a slot's
//! with it.

use std::time::Duration;

use serde_json::{Map, Value};

use super::accounts::{accounts_with_active, current_account_number, live_owner_unknown};
use super::displaced::set_live_aside;
use super::error::SwitchError;
use super::generation_store::{clear_dead_login_record, clear_replaced_quarantine};
use super::identity::{
    default_identity_resolver, find_registered_slot_by_identity, identity_from_record,
    identity_matches, ResolvedIdentity,
};
use super::names::{check_alias, check_email};
use super::registry::{
    add_to_sequence, ensure_accounts_object, next_free_slot, read_sequence_data,
    read_sequence_data_to_extend, refuse_pending_recovery, vault_lock_path, write_account_config,
    write_sequence_data, GuiStoreHost,
};
use crate::credentials::{self, CredentialError, CredentialStore};
use crate::oauth;

/// Register a captured OAuth credential (from
/// [`crate::login::interactive_login`]) as a new managed slot, WITHOUT
/// activating it.
///
/// Mirrors [`add_current_account`] closely — same identity-based duplicate
/// detection ([`find_registered_slot_by_identity`]), same injectable-resolver
/// pattern so tests never touch the network, same lowest-free-slot
/// allocation via [`next_free_slot`], same "resolve identity before the lock"
/// discipline (rule 2). The input is a credential blob handed in by the
/// caller rather than whatever happens to be live in `~/.claude` — this is
/// what [`add_token`] can't do, since it explicitly refuses anything starting
/// with `{` as a paste mistake. Two differences from [`add_current_account`]
/// matter and are both deliberate:
///
/// 1. **Never touches the live credential or config.**
///    `add_current_account` reads `~/.claude/.credentials.json` and
///    `~/.claude.json` because it is capturing what is already active; the
///    credential handed to this function instead comes from an isolated
///    login flow (a throwaway temp `CLAUDE_CONFIG_DIR` — see `login.rs`)
///    that was never installed as the live login in the first place. There
///    is nothing live to read and nothing live to leave alone, so this
///    function simply never opens either path.
/// 2. **Never sets `activeAccountNumber`.** The user is adding an account,
///    not switching to it. `add_current_account`'s write to
///    `activeAccountNumber` only makes sense because it captures what is
///    already live and therefore already active on this machine; that
///    reasoning does not apply to a credential that was never installed
///    anywhere here.
///
/// `credentials_json` must parse as JSON and carry a non-empty
/// `claudeAiOauth.accessToken`, or this refuses with
/// [`SwitchError::InvalidCredential`] before taking any lock — same
/// "validate before the lock" discipline [`validate_token`] applies for
/// [`add_token`].
///
/// `email` is resolved in priority order: the caller's `email` argument,
/// else the identity resolved via [`oauth::fetch_oauth_profile`], else the
/// same `setup-token-{slot}@token.local` synthetic convention [`add_token`]
/// uses for a token carrying no email of its own (this credential is the
/// same `claudeAiOauth` JSON shape as that path's non-API-key branch). The
/// resolved `uuid` / `organizationUuid`, when known, are persisted onto the
/// new record — same reasoning as [`add_current_account`]'s doc comment:
/// that is what stops this class of duplicate recurring on a future add.
///
/// Never logs or echoes `credentials_json` itself — every error path below
/// carries only a fixed, content-free description, matching `login.rs`'s
/// "never logged" rule for credential bytes.
pub fn add_oauth_credential(
    credentials_json: &str,
    email: Option<&str>,
    alias: Option<&str>,
) -> Result<u32, SwitchError> {
    add_oauth_credential_with_timeout(
        credentials_json,
        email,
        alias,
        crate::locking::DEFAULT_TIMEOUT,
        &default_identity_resolver,
    )
}

/// Replace one existing slot's OAuth credential after an isolated re-login.
///
/// This mirrors cswap's add-existing-account behavior: keep the slot and all
/// registry metadata, replace only its credential generation, and clear the
/// obsolete dead-token verdict after the writes commit. Replacement is stricter
/// than a new add: an unresolved or mismatched identity fails closed because a
/// credential must never be written into a user-selected slot on guesswork.
pub fn replace_oauth_credential(
    account_number: u32,
    credentials_json: &str,
    uuid: Option<&str>,
    email: Option<&str>,
    organization_uuid: Option<&str>,
) -> Result<(), SwitchError> {
    replace_oauth_credential_with_timeout(
        account_number,
        credentials_json,
        uuid,
        email,
        organization_uuid,
        crate::locking::DEFAULT_TIMEOUT,
    )
}

fn replace_oauth_credential_with_timeout(
    account_number: u32,
    credentials_json: &str,
    uuid: Option<&str>,
    email: Option<&str>,
    organization_uuid: Option<&str>,
    timeout: Duration,
) -> Result<(), SwitchError> {
    let trimmed = credentials_json.trim();
    let oauth = oauth::extract_oauth_data(trimmed).ok_or_else(|| {
        SwitchError::InvalidCredential("credential is not valid OAuth JSON".to_string())
    })?;
    let has_token_pair = ["accessToken", "refreshToken"].into_iter().all(|field| {
        oauth
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    });
    if !has_token_pair {
        return Err(SwitchError::InvalidCredential(
            "credential lacks a complete OAuth token pair".to_string(),
        ));
    }

    let replacement_identity = ResolvedIdentity {
        uuid: uuid.filter(|value| !value.is_empty()).map(str::to_string),
        organization_uuid: organization_uuid
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        email: email.filter(|value| !value.is_empty()).map(str::to_string),
    };
    if replacement_identity.uuid.is_none()
        && (replacement_identity.organization_uuid.is_none()
            || replacement_identity.email.is_none())
    {
        return Err(SwitchError::InvalidCredential(
            "the signed-in account identity could not be verified; try again while online"
                .to_string(),
        ));
    }

    // This may update both the vault and Claude Code's active credential, so
    // use the complete canonical lock set even for an inactive target.
    let _locks = crate::switch_transaction::acquire_live_state_locks(timeout)?;
    if crate::switch_transaction::recovery_requirement().is_some() {
        return Err(crate::switch_transaction::TransactionError::RecoveryRequired.into());
    }

    let data = read_sequence_data().ok_or(SwitchError::NoAccountsManaged)?;
    let number = account_number.to_string();
    let record = data
        .get("accounts")
        .and_then(Value::as_object)
        .and_then(|accounts| accounts.get(&number))
        .and_then(Value::as_object)
        .ok_or_else(|| SwitchError::UnknownAccount(number.clone()))?;
    let existing_identity = identity_from_record(record);
    if !identity_matches(&replacement_identity, &existing_identity) {
        return Err(SwitchError::InvalidCredential(format!(
            "the signed-in account does not match account {number}"
        )));
    }
    let stored_email = record
        .get("email")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| SwitchError::InvalidCredential("stored account has no email".into()))?
        .to_string();
    let refresh_key = accounts_with_active(&data, None)
        .into_iter()
        .find(|account| account.number == account_number)
        .ok_or_else(|| SwitchError::UnknownAccount(number.clone()))?
        .refresh_key();

    let mut store = CredentialStore::new(GuiStoreHost);
    let previous = store.read_account_credentials(&number, &stored_email);
    store.write_account_credentials(&number, &stored_email, trimmed)?;

    if current_account_number(&data).as_deref() == Some(number.as_str()) {
        // MCP and plugin sign-ins belong to this computer, not to the login.
        let live = store.read_active_credentials().value;
        if let Some(live) = live.as_deref().filter(|_| live_owner_unknown(&data)) {
            set_live_aside(&mut store, live)?;
        }
        let login = match credentials::shared_credential_fields(live.as_deref()) {
            Some(shared) => credentials::merge_shared_credential_fields(trimmed, &shared),
            None => trimmed.to_string(),
        };
        if let Err(error) = store.write_refreshed_oauth_credentials(&login) {
            if !previous.is_empty() {
                if let Err(restore_error) =
                    store.write_account_credentials(&number, &stored_email, &previous)
                {
                    return Err(SwitchError::Credential(CredentialError::Write(format!(
                        "active re-login failed and the previous slot backup could not be restored: {restore_error}"
                    ))));
                }
            }
            return Err(error.into());
        }
    }

    clear_dead_login_record(&refresh_key, trimmed);
    Ok(())
}

fn add_oauth_credential_with_timeout(
    credentials_json: &str,
    email: Option<&str>,
    alias: Option<&str>,
    timeout: Duration,
    resolve_identity: &dyn Fn(&str) -> Option<oauth::TokenAccount>,
) -> Result<u32, SwitchError> {
    // Validate before anything else — a malformed blob must never block on
    // (or take) the vault lock, and must never appear verbatim in the error
    // it produces.
    let trimmed = credentials_json.trim();
    if trimmed.is_empty() {
        return Err(SwitchError::InvalidCredential(
            "credential is empty".to_string(),
        ));
    }
    if serde_json::from_str::<Value>(trimmed).is_err() {
        return Err(SwitchError::InvalidCredential(
            "credential is not valid JSON".to_string(),
        ));
    }
    let access_token = oauth::extract_access_token(trimmed)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| {
            SwitchError::InvalidCredential(
                "credential is missing a non-empty claudeAiOauth.accessToken".to_string(),
            )
        })?;

    check_alias(alias)?;

    // Resolve identity BEFORE any lock is taken — rule 2 (never hold a lock
    // across a network call), same as `add_current_account`/`add_token`.
    // Advisory: a failure here only degrades the duplicate check below, it
    // never blocks the add.
    let live_fingerprint = oauth::credential_fingerprint(trimmed);
    let resolved_account = resolve_identity(&access_token);
    let identity_resolved = resolved_account.is_some();
    let new_identity: ResolvedIdentity = resolved_account
        .map(ResolvedIdentity::from)
        .unwrap_or_default();

    // Vault-only write (the live credential/config are never touched here) —
    // vault lock alone suffices, same reasoning as
    // `add_current_account_with_timeout`.
    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;

    let mut data = read_sequence_data_to_extend()?;
    ensure_accounts_object(&mut data);

    let mut store = CredentialStore::new(GuiStoreHost);
    {
        let accounts_snapshot = data
            .get("accounts")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Some(existing_num) = find_registered_slot_by_identity(
            &mut store,
            &accounts_snapshot,
            &new_identity,
            live_fingerprint.as_deref(),
        ) {
            return Err(SwitchError::AlreadyRegistered(existing_num));
        }
    }
    if !identity_resolved {
        log::warn!(
            "add_oauth_credential: could not resolve account identity via the OAuth profile \
             lookup (offline, or the endpoint failed); duplicate check degraded to \
             credential-fingerprint comparison only"
        );
    }

    let slot = next_free_slot(&data);
    let num = slot.to_string();

    let resolved_email = match email.map(str::trim).filter(|s| !s.is_empty()) {
        Some(e) => e.to_string(),
        None => match new_identity.email.clone() {
            Some(e) => e,
            None => format!("setup-token-{slot}@token.local"),
        },
    };
    check_email(&resolved_email)?;

    // Install the backup before touching the registry — same ordering
    // discipline as `add_current_account`: the recoverable-on-retry part
    // happens before the registry commits to the new slot existing.
    store.write_account_credentials(&num, &resolved_email, trimmed)?;

    let config_payload = serde_json::json!({
        "oauthAccount": {
            "emailAddress": resolved_email,
            "accountUuid": new_identity.uuid.clone().unwrap_or_default(),
            "organizationUuid": new_identity
                .organization_uuid
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
            "organizationName": Value::Null,
        }
    })
    .to_string();
    write_account_config(&num, &resolved_email, &config_payload)?;

    let mut record = Map::new();
    record.insert("email".to_string(), Value::String(resolved_email.clone()));
    record.insert(
        "organizationUuid".to_string(),
        Value::String(new_identity.organization_uuid.clone().unwrap_or_default()),
    );
    record.insert("organizationName".to_string(), Value::String(String::new()));
    record.insert(
        "added".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    // Persist the resolved identity — same reasoning as `add_current_account`:
    // the absence of `uuid` on a slot is exactly what let the confirmed
    // duplicate through.
    if let Some(uuid) = new_identity.uuid.clone() {
        record.insert("uuid".to_string(), Value::String(uuid));
    }
    if let Some(a) = alias.map(str::trim).filter(|s| !s.is_empty()) {
        record.insert("alias".to_string(), Value::String(a.to_string()));
    }

    data.get_mut("accounts")
        .and_then(Value::as_object_mut)
        .expect("ensure_accounts_object guarantees this")
        .insert(num, Value::Object(record));
    add_to_sequence(&mut data, slot);
    // Deliberately NOT setting `activeAccountNumber` — see the doc comment
    // above: this registers the account, it does not switch to it.
    data.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    write_sequence_data(&data)?;
    clear_replaced_quarantine(
        &resolved_email,
        new_identity.organization_uuid.as_deref(),
        trimmed,
    );

    Ok(slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Account;
    use crate::oauth_quarantine::OAuthQuarantine;
    use crate::paths;
    use crate::switcher::accounts::read_accounts;
    use crate::switcher::names::REFUSED_EMAILS;
    use crate::switcher::registry::{accounts_file, read_account_config};
    use crate::switcher::test_fixtures::{
        no_identity, oauth_creds_json, setup_env, write_json_file,
    };

    // -- add_oauth_credential ---------------------------------------------------
    //
    // Same "inject a resolver, never touch the network" discipline as the
    // `add_current_account`/`add_token` tests above.

    #[test]
    fn add_oauth_credential_registers_a_slot_without_activating_or_touching_the_live_login() {
        let _env = setup_env();
        let creds = oauth_creds_json("refresh-1", "access-1");

        let slot = add_oauth_credential_with_timeout(
            &creds,
            Some("captured@example.com"),
            Some("  work  "),
            crate::locking::DEFAULT_TIMEOUT,
            &no_identity,
        )
        .unwrap();
        assert_eq!(slot, 1);

        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["accounts"]["1"]["email"], "captured@example.com");
        // Alias must be trimmed before storage, same as `add_current_account`.
        assert_eq!(seq["accounts"]["1"]["alias"], "work");
        assert!(
            seq.get("activeAccountNumber").is_none(),
            "adding an oauth credential must not activate it — the user is adding, not switching"
        );

        let mut store = CredentialStore::new(GuiStoreHost);
        assert_eq!(
            store.read_account_credentials("1", "captured@example.com"),
            creds
        );
        assert!(
            read_account_config("1", "captured@example.com").is_some(),
            "a config backup must exist so a future switch_to has something to install"
        );

        // Must never touch the live credential/config — this credential was
        // never installed as the live login anywhere on this machine.
        assert!(!paths::credentials_path().exists());
        assert!(!paths::global_config_path().exists());
    }

    #[test]
    fn successful_relogin_clears_only_the_replaced_generation_quarantine() {
        let _env = setup_env();
        let email = "recovered@example.com";
        let old = oauth_creds_json("dead-refresh", "dead-access");
        let replacement = oauth_creds_json("fresh-refresh", "fresh-access");
        let refresh_key = Account {
            email: email.to_string(),
            ..Account::default()
        }
        .refresh_key();
        let old_fingerprint = oauth::credential_fingerprint(&old).unwrap();
        let quarantine = OAuthQuarantine::new(paths::backup_root());
        quarantine
            .reject(&refresh_key, &old_fingerprint, chrono::Utc::now())
            .unwrap();

        add_oauth_credential_with_timeout(
            &replacement,
            Some(email),
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &no_identity,
        )
        .unwrap();

        assert!(
            !quarantine.is_rejected(&refresh_key, &old_fingerprint),
            "a committed replacement must release the prior dead-token lineage"
        );
    }

    #[test]
    fn relogin_replaces_the_selected_active_slot_and_preserves_its_registry_record() {
        let _env = setup_env();
        let email = "recovered@example.com";
        let old = oauth_creds_json("dead-refresh", "dead-access");
        let replacement = oauth_creds_json("fresh-refresh", "fresh-access");
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1],
                "activeAccountNumber": 1,
                "accounts": {
                    "1": {
                        "email": email,
                        "organizationUuid": "org-1",
                        "uuid": "uuid-1",
                        "alias": "Work",
                        "added": "2026-01-01T00:00:00Z"
                    }
                }
            }),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {"emailAddress": email, "organizationUuid": "org-1"}
            }),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store.write_account_credentials("1", email, &old).unwrap();
        store.write_refreshed_oauth_credentials(&old).unwrap();
        let account = read_accounts().unwrap().remove(0);
        let quarantine = OAuthQuarantine::new(paths::backup_root());
        let old_fingerprint = oauth::credential_fingerprint(&old).unwrap();
        quarantine
            .reject(&account.refresh_key(), &old_fingerprint, chrono::Utc::now())
            .unwrap();

        replace_oauth_credential_with_timeout(
            1,
            &replacement,
            Some("uuid-1"),
            Some(email),
            Some("org-1"),
            Duration::from_secs(1),
        )
        .unwrap();

        let registry: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(registry["accounts"]["1"]["alias"], "Work");
        assert_eq!(registry["accounts"]["1"]["added"], "2026-01-01T00:00:00Z");
        assert_eq!(registry["activeAccountNumber"], 1);
        assert_eq!(store.read_account_credentials("1", email), replacement);
        assert_eq!(
            store.read_active_credentials().value.as_deref(),
            Some(replacement.as_str())
        );
        assert!(!quarantine.is_rejected(&account.refresh_key(), &old_fingerprint));
    }

    #[test]
    fn relogin_keeps_a_live_login_nobody_could_name_after_a_crash() {
        let _env = setup_env();
        let email = "recovered@example.com";
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1],
                "activeAccountNumber": null,
                "accounts": {"1": {"email": email, "organizationUuid": "org-1", "uuid": "uuid-1"}}
            }),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {"emailAddress": email, "organizationUuid": "org-1"}
            }),
        );
        let unnamed = oauth_creds_json("unnamed-refresh", "unnamed-access");
        let mut store = CredentialStore::new(GuiStoreHost);
        store.write_refreshed_oauth_credentials(&unnamed).unwrap();

        replace_oauth_credential_with_timeout(
            1,
            &oauth_creds_json("fresh-refresh", "fresh-access"),
            Some("uuid-1"),
            Some(email),
            Some("org-1"),
            Duration::from_secs(1),
        )
        .unwrap();

        let live = store.read_active_credentials().value.unwrap();
        assert!(live.contains("fresh-refresh"));
        let kept = store.displaced_logins();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].login, unnamed);
    }

    #[test]
    fn relogin_of_the_active_slot_keeps_the_mcp_sign_ins() {
        let _env = setup_env();
        let email = "recovered@example.com";
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1],
                "activeAccountNumber": 1,
                "accounts": {
                    "1": {"email": email, "organizationUuid": "org-1", "uuid": "uuid-1"}
                }
            }),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {"emailAddress": email, "organizationUuid": "org-1"}
            }),
        );
        let with_mcp = |credentials: &str, mcp: Value| {
            let mut credentials: Value = serde_json::from_str(credentials).unwrap();
            credentials["mcpOAuth"] = mcp;
            credentials.to_string()
        };
        let live = with_mcp(
            &oauth_creds_json("dead-refresh", "dead-access"),
            serde_json::json!({"github": {"accessToken": "mcp-now"}}),
        );
        let replacement = with_mcp(
            &oauth_creds_json("fresh-refresh", "fresh-access"),
            serde_json::json!({"github": {"accessToken": "mcp-sign-in-folder"}}),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store.write_account_credentials("1", email, &live).unwrap();
        store.write_refreshed_oauth_credentials(&live).unwrap();

        replace_oauth_credential_with_timeout(
            1,
            &replacement,
            Some("uuid-1"),
            Some(email),
            Some("org-1"),
            Duration::from_secs(1),
        )
        .unwrap();

        let now = store.read_active_credentials().value.unwrap();
        let now: Value = serde_json::from_str(&now).unwrap();
        assert_eq!(now["claudeAiOauth"]["refreshToken"], "fresh-refresh");
        assert_eq!(now["mcpOAuth"]["github"]["accessToken"], "mcp-now");
    }

    #[test]
    fn relogin_replaces_an_inactive_slot_without_touching_the_live_credential() {
        let _env = setup_env();
        let active_email = "active@example.com";
        let inactive_email = "inactive@example.com";
        let live = oauth_creds_json("live-refresh", "live-access");
        let old = oauth_creds_json("old-refresh", "old-access");
        let replacement = oauth_creds_json("fresh-refresh", "fresh-access");
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1, 2],
                "activeAccountNumber": 1,
                "accounts": {
                    "1": {"email": active_email, "organizationUuid": "org-1", "uuid": "uuid-1"},
                    "2": {"email": inactive_email, "organizationUuid": "org-2", "uuid": "uuid-2", "alias": "Spare"}
                }
            }),
        );
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {"emailAddress": active_email, "organizationUuid": "org-1"}
            }),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("2", inactive_email, &old)
            .unwrap();
        store.write_refreshed_oauth_credentials(&live).unwrap();

        replace_oauth_credential_with_timeout(
            2,
            &replacement,
            Some("uuid-2"),
            Some(inactive_email),
            Some("org-2"),
            Duration::from_secs(1),
        )
        .unwrap();

        assert_eq!(
            store.read_account_credentials("2", inactive_email),
            replacement
        );
        assert_eq!(
            store.read_active_credentials().value.as_deref(),
            Some(live.as_str())
        );
        let registry: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(registry["accounts"]["2"]["alias"], "Spare");
        assert_eq!(registry["activeAccountNumber"], 1);
    }

    #[test]
    fn relogin_refuses_a_different_identity_without_changing_credentials() {
        let _env = setup_env();
        let email = "owner@example.com";
        let old = oauth_creds_json("old-refresh", "old-access");
        let replacement = oauth_creds_json("other-refresh", "other-access");
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1],
                "accounts": {
                    "1": {"email": email, "organizationUuid": "org-1", "uuid": "uuid-1"}
                }
            }),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        store.write_account_credentials("1", email, &old).unwrap();

        let error = replace_oauth_credential_with_timeout(
            1,
            &replacement,
            Some("uuid-2"),
            Some("other@example.com"),
            Some("org-2"),
            Duration::from_secs(1),
        )
        .unwrap_err();

        assert!(matches!(error, SwitchError::InvalidCredential(_)));
        assert_eq!(store.read_account_credentials("1", email), old);
    }

    #[test]
    fn add_oauth_credential_refuses_an_unsafe_email_from_either_source() {
        let _env = setup_env();
        let blob = oauth_creds_json("refresh", "access");
        for email in REFUSED_EMAILS {
            let named_by_the_server = |_: &str| {
                Some(oauth::TokenAccount {
                    uuid: "uuid-1".into(),
                    email: Some(email.into()),
                    organization_uuid: None,
                })
            };
            for (given, resolver) in [
                (Some(email), &no_identity as &dyn Fn(&str) -> _),
                (None, &named_by_the_server),
            ] {
                let refused = add_oauth_credential_with_timeout(
                    &blob,
                    given,
                    None,
                    crate::locking::DEFAULT_TIMEOUT,
                    resolver,
                );
                assert!(
                    matches!(refused, Err(SwitchError::InvalidInput(_))),
                    "{email:?}"
                );
            }
        }
        assert!(!accounts_file().exists());
        assert!(!paths::backup_root().join("credentials").exists());
    }

    #[test]
    fn add_oauth_credential_rejects_malformed_or_empty_blobs_as_a_strict_no_op() {
        let _env = setup_env();

        for bad in [
            "",
            "   ",
            "not json",
            r#"{"claudeAiOauth": {}}"#,
            r#"{"claudeAiOauth": {"accessToken": ""}}"#,
            r#"{"somethingElse": true}"#,
        ] {
            let err = add_oauth_credential_with_timeout(
                bad,
                None,
                None,
                crate::locking::DEFAULT_TIMEOUT,
                &no_identity,
            )
            .unwrap_err();
            assert!(
                matches!(err, SwitchError::InvalidCredential(_)),
                "input {bad:?} got {err:?}"
            );
        }

        assert!(
            read_accounts().unwrap().is_empty(),
            "no slot may be created by a rejected blob"
        );
    }

    #[test]
    fn add_oauth_credential_refuses_a_duplicate_registration_by_resolved_identity() {
        let _env = setup_env();
        let seq = serde_json::json!({
            "sequence": [1],
            "accounts": {
                "1": {"email": "org-owner@example.com", "organizationUuid": "org-1", "uuid": "acct-uuid-1"}
            }
        });
        write_json_file(&accounts_file(), &seq);

        let resolver = |_: &str| {
            Some(oauth::TokenAccount {
                uuid: "acct-uuid-1".to_string(),
                email: Some("org-owner@example.com".to_string()),
                organization_uuid: Some("org-1".to_string()),
            })
        };

        let creds = oauth_creds_json("dup-refresh", "dup-access");
        let err = add_oauth_credential_with_timeout(
            &creds,
            None,
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &resolver,
        )
        .unwrap_err();
        assert!(matches!(err, SwitchError::AlreadyRegistered(ref n) if n == "1"));

        // Strict no-op: no second slot created, nothing activated.
        let seq_after: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq_after["accounts"].as_object().unwrap().len(), 1);
        assert!(seq_after.get("activeAccountNumber").is_none());
    }

    #[test]
    fn add_oauth_credential_refuses_a_second_interactive_sign_in_to_the_same_account() {
        // The real-world shape of the interactive-login path, and the case the
        // fingerprint check provably CANNOT catch.
        //
        // Signing in again always mints a brand-new credential: a different
        // access token AND a different refresh token from whatever is already
        // stored for that account. So the fingerprints differ by construction,
        // and only the resolved account identity can tell that this is the
        // same account. This is the same failure that created a duplicate slot
        // on a real machine, reached through a different door.
        let _env = setup_env();
        let seq = serde_json::json!({
            "sequence": [1],
            "accounts": {
                "1": {
                    "email": "charlie@example.com",
                    "organizationUuid": "7f94011f-org",
                    "uuid": "acct-uuid-stable"
                }
            }
        });
        write_json_file(&accounts_file(), &seq);

        // Slot 1 has a stored credential on disk, so the fingerprint path has
        // something real to compare against — and must still not be what saves
        // us here.
        let stored = oauth_creds_json("original-refresh", "original-access");
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("1", "charlie@example.com", &stored)
            .unwrap();
        assert_ne!(
            oauth::credential_fingerprint(&stored),
            oauth::credential_fingerprint(&oauth_creds_json("fresh-refresh", "fresh-access")),
            "precondition: a fresh sign-in must fingerprint differently, or this \
             test would pass for the wrong reason"
        );

        let resolver = |_: &str| {
            Some(oauth::TokenAccount {
                uuid: "acct-uuid-stable".to_string(),
                email: Some("charlie@example.com".to_string()),
                organization_uuid: Some("7f94011f-org".to_string()),
            })
        };

        let err = add_oauth_credential_with_timeout(
            &oauth_creds_json("fresh-refresh", "fresh-access"),
            None,
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &resolver,
        )
        .unwrap_err();
        assert!(matches!(err, SwitchError::AlreadyRegistered(ref n) if n == "1"));

        let seq_after: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(
            seq_after["accounts"].as_object().unwrap().len(),
            1,
            "strict no-op: no second slot created"
        );
        // And the original stored credential must be untouched — a refused add
        // must not have overwritten the account it refused to duplicate.
        assert_eq!(
            store.read_account_credentials("1", "charlie@example.com"),
            stored
        );
    }

    #[test]
    fn add_oauth_credential_refuses_a_duplicate_via_org_and_email_when_the_slot_predates_uuids() {
        // Accounts registered before identity was persisted carry no `uuid`.
        // A fresh sign-in to one of those must still be caught, by falling
        // through to organizationUuid + email.
        let _env = setup_env();
        let seq = serde_json::json!({
            "sequence": [1],
            "accounts": {
                "1": {"email": "Charlie@Example.com", "organizationUuid": "7f94011f-org"}
            }
        });
        write_json_file(&accounts_file(), &seq);

        let resolver = |_: &str| {
            Some(oauth::TokenAccount {
                uuid: "acct-uuid-stable".to_string(),
                // Deliberately different casing and padding: the same address
                // typed differently is the same account.
                email: Some("  charlie@example.com  ".to_string()),
                organization_uuid: Some("7f94011f-org".to_string()),
            })
        };

        let err = add_oauth_credential_with_timeout(
            &oauth_creds_json("fresh-refresh", "fresh-access"),
            None,
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &resolver,
        )
        .unwrap_err();
        assert!(matches!(err, SwitchError::AlreadyRegistered(ref n) if n == "1"));
    }

    #[test]
    fn add_oauth_credential_prefers_caller_email_then_resolved_identity_then_synthetic() {
        let _env = setup_env();
        let creds = oauth_creds_json("r1", "a1");

        // No caller email, no resolved identity: falls back to the same
        // synthetic convention `add_token` uses for a bare setup-token.
        let slot1 = add_oauth_credential_with_timeout(
            &creds,
            None,
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &no_identity,
        )
        .unwrap();
        assert_eq!(slot1, 1);
        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["accounts"]["1"]["email"], "setup-token-1@token.local");

        // No caller email, but identity resolves one: that wins over synthetic.
        let creds2 = oauth_creds_json("r2", "a2");
        let resolver = |_: &str| {
            Some(oauth::TokenAccount {
                uuid: "uuid-2".to_string(),
                email: Some("resolved@example.com".to_string()),
                organization_uuid: Some("org-2".to_string()),
            })
        };
        let slot2 = add_oauth_credential_with_timeout(
            &creds2,
            None,
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &resolver,
        )
        .unwrap();
        assert_eq!(slot2, 2);
        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["accounts"]["2"]["email"], "resolved@example.com");
        assert_eq!(seq["accounts"]["2"]["uuid"], "uuid-2");
        assert_eq!(seq["accounts"]["2"]["organizationUuid"], "org-2");

        // An explicit caller email wins over both — resolved via a distinct
        // identity so this doesn't collide with the account just registered
        // above under `resolver`'s identity.
        let creds3 = oauth_creds_json("r3", "a3");
        let resolver3 = |_: &str| {
            Some(oauth::TokenAccount {
                uuid: "uuid-3".to_string(),
                email: Some("ignored-because-explicit@example.com".to_string()),
                organization_uuid: Some("org-3".to_string()),
            })
        };
        let slot3 = add_oauth_credential_with_timeout(
            &creds3,
            Some("explicit@example.com"),
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &resolver3,
        )
        .unwrap();
        assert_eq!(slot3, 3);
        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["accounts"]["3"]["email"], "explicit@example.com");
    }

    #[test]
    fn add_oauth_credential_allows_the_add_when_identity_cannot_be_resolved() {
        // Same degrade-to-fingerprint-only behavior as `add_current_account`
        // and `add_token`: an offline identity lookup must never block a
        // legitimate add.
        let _env = setup_env();
        let seq = serde_json::json!({
            "sequence": [1],
            "accounts": {
                "1": {"email": "someone-else@example.com", "organizationUuid": "org-other"}
            }
        });
        write_json_file(&accounts_file(), &seq);

        let creds = oauth_creds_json("fresh-refresh", "fresh-access");
        let slot = add_oauth_credential_with_timeout(
            &creds,
            None,
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &no_identity,
        )
        .unwrap();
        assert_eq!(slot, 2);
    }
}
