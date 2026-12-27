//! Registering a pasted API key or setup token.

use std::time::Duration;

use serde_json::{Map, Value};

use super::error::SwitchError;
use super::generation_store::clear_replaced_quarantine;
use super::identity::{
    default_identity_resolver, find_registered_slot_by_identity, ResolvedIdentity,
};
use super::names::{check_alias, check_email};
use super::registry::{
    add_to_sequence, ensure_accounts_object, next_free_slot, read_sequence_data_to_extend,
    refuse_pending_recovery, vault_lock_path, write_account_config, write_sequence_data,
    GuiStoreHost,
};
use crate::credentials::{self, CredentialStore};
use crate::oauth;

/// Reject a token that is obviously not a Claude credential, returning the
/// trimmed token on success.
///
/// Every real Claude API key and OAuth setup-token upstream ever issues
/// starts with `sk-ant-` (`sk-ant-api...` / `sk-ant-oat...`); this is a
/// coarse sanity check, not a full format validator, so it only rejects
/// input that is empty, obviously JSON (a common paste mistake — pasting a
/// whole credentials blob instead of just the token), or missing that
/// prefix/short enough to be garbage.
fn validate_token(token: &str) -> Result<String, SwitchError> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err(SwitchError::InvalidToken("token is empty".to_string()));
    }
    if trimmed.starts_with('{') {
        return Err(SwitchError::InvalidToken(
            "expected a raw token, not a JSON credentials blob".to_string(),
        ));
    }
    if !trimmed.starts_with("sk-ant-") {
        return Err(SwitchError::InvalidToken(
            "does not look like a Claude API key or setup token (expected a value starting \
             with \"sk-ant-\")"
                .to_string(),
        ));
    }
    if trimmed.len() < 20 {
        return Err(SwitchError::InvalidToken(
            "token is too short to be valid".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Register a setup-token or managed API key as a new slot.
///
/// Useful without any prior Claude Code login on this machine — e.g. a
/// headless install, or a token copied from another machine. The kind is
/// auto-detected via [`credentials::looks_like_api_key`]: an `sk-ant-api...`
/// value is stored raw and activated on Claude Code's managed-key axis;
/// anything else is treated as an OAuth setup-token and wrapped in the same
/// `claudeAiOauth` JSON shape Claude Code itself uses. The token itself is
/// trusted as given for its *content* — exactly like upstream
/// `add_account_from_token` — but is now also tried, as-is, as a bearer token
/// against [`oauth::fetch_oauth_profile`] purely to resolve duplicate-account
/// identity (see below); this never rejects or alters the token.
///
/// `email` defaults to `setup-token-{slot}@token.local` /
/// `api-key-{slot}@token.local` when omitted, mirroring the CLI's own
/// convention for tokens that carry no real identity metadata. Returns the
/// newly allocated slot number.
///
/// A setup-token for an already-registered account is the same duplicate
/// situation [`add_current_account`] guards against, so the same identity
/// comparison applies here (see [`find_registered_slot_by_identity`]):
/// account `uuid`/`organizationUuid` + email first, credential fingerprint
/// only as a fallback. A raw token has no previously-installed backup to
/// fingerprint against its own bytes, so that fallback only ever catches
/// literally re-pasting the same token twice. Many tokens — API keys
/// especially — resolve no identity at all (the profile endpoint expects an
/// OAuth bearer token); that degrades exactly like an offline
/// [`add_current_account`] does: allow the add, log at `warn`. The resolved
/// identity, when there is one, is persisted onto the new record the same
/// way. Identity resolution runs before the vault lock is taken (rule 2).
pub fn add_token(
    token: &str,
    email: Option<&str>,
    alias: Option<&str>,
) -> Result<u32, SwitchError> {
    add_token_with_timeout(
        token,
        email,
        alias,
        crate::locking::DEFAULT_TIMEOUT,
        &default_identity_resolver,
    )
}

fn add_token_with_timeout(
    token: &str,
    email: Option<&str>,
    alias: Option<&str>,
    timeout: Duration,
    resolve_identity: &dyn Fn(&str) -> Option<oauth::TokenAccount>,
) -> Result<u32, SwitchError> {
    // Validated before the lock is taken: a malformed token should never
    // block on (or take) the cross-process lock at all.
    let trimmed = validate_token(token)?;
    check_alias(alias)?;
    check_email(email.unwrap_or_default().trim())?;
    let is_api_key = credentials::looks_like_api_key(Some(&trimmed));

    // Resolve identity BEFORE the lock (rule 2 — never hold a lock across a
    // network call). Advisory: a failure here (or an API key that simply
    // can't authenticate against the profile endpoint) only degrades the
    // duplicate check below to the fingerprint fallback.
    let resolved_account = resolve_identity(&trimmed);
    let identity_resolved = resolved_account.is_some();
    let new_identity: ResolvedIdentity = resolved_account
        .map(ResolvedIdentity::from)
        .unwrap_or_default();

    let credentials_payload = if is_api_key {
        trimmed.clone()
    } else {
        serde_json::json!({
            "claudeAiOauth": {
                "accessToken": trimmed,
                "scopes": ["user:inference"],
            }
        })
        .to_string()
    };
    let live_fingerprint = oauth::credential_fingerprint(&credentials_payload);

    // Vault-only write (never touches the official files) — vault lock alone
    // suffices, same reasoning as `add_current_account_with_timeout`.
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
            "add_token: could not resolve account identity via the OAuth profile lookup \
             (offline, an API key, or the endpoint failed); duplicate check degraded to \
             credential-fingerprint comparison only"
        );
    }

    let slot = next_free_slot(&data);
    let num = slot.to_string();

    let resolved_email = match email.map(str::trim).filter(|s| !s.is_empty()) {
        Some(e) => e.to_string(),
        None => {
            let label = if is_api_key { "api-key" } else { "setup-token" };
            format!("{label}-{slot}@token.local")
        }
    };

    let config_payload = serde_json::json!({
        "oauthAccount": {
            "emailAddress": resolved_email,
            "accountUuid": "",
            "organizationUuid": Value::Null,
            "organizationName": Value::Null,
        }
    })
    .to_string();

    store.write_account_credentials(&num, &resolved_email, &credentials_payload)?;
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
    // Persist the resolved identity — same reasoning as `add_current_account`.
    if let Some(uuid) = new_identity.uuid.clone() {
        record.insert("uuid".to_string(), Value::String(uuid));
    }
    if is_api_key {
        record.insert("kind".to_string(), Value::String("api_key".to_string()));
    } else if credentials::is_console_key(&trimmed) {
        record.insert("consoleKey".to_string(), Value::Bool(true));
    }
    if let Some(a) = alias.map(str::trim).filter(|s| !s.is_empty()) {
        record.insert("alias".to_string(), Value::String(a.to_string()));
    }

    data.get_mut("accounts")
        .and_then(Value::as_object_mut)
        .expect("ensure_accounts_object guarantees this")
        .insert(num, Value::Object(record));
    add_to_sequence(&mut data, slot);
    // Unlike `add_current_account`, this does not become the active account —
    // it is only registered, not activated, mirroring upstream
    // `add_account_from_token` (which never touches `activeAccountNumber`).
    data.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    write_sequence_data(&data)?;
    clear_replaced_quarantine(
        &resolved_email,
        new_identity.organization_uuid.as_deref(),
        &credentials_payload,
    );

    Ok(slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AccountKind, UsageStatus};
    use crate::switcher::accounts::read_accounts;
    use crate::switcher::names::REFUSED_EMAILS;
    use crate::switcher::registry::accounts_file;
    use crate::switcher::test_fixtures::{no_identity, setup_env, write_json_file};

    // -- add_token ------------------------------------------------------------

    #[test]
    fn add_token_rejects_empty_json_and_unrecognised_input() {
        let _env = setup_env();
        assert!(matches!(
            add_token("", None, None).unwrap_err(),
            SwitchError::InvalidToken(_)
        ));
        assert!(matches!(
            add_token("   ", None, None).unwrap_err(),
            SwitchError::InvalidToken(_)
        ));
        assert!(matches!(
            add_token(r#"{"claudeAiOauth": {}}"#, None, None).unwrap_err(),
            SwitchError::InvalidToken(_)
        ));
        assert!(matches!(
            add_token("not-a-real-token", None, None).unwrap_err(),
            SwitchError::InvalidToken(_)
        ));
        assert!(matches!(
            add_token("sk-ant-short", None, None).unwrap_err(),
            SwitchError::InvalidToken(_)
        ));
    }

    #[test]
    fn add_token_detects_api_key_vs_setup_token_and_applies_default_emails() {
        let _env = setup_env();

        let api_slot = add_token_with_timeout(
            "sk-ant-api03-abcdefghijklmnopqrstuvwxyz",
            None,
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &no_identity,
        )
        .unwrap();
        assert_eq!(api_slot, 1);
        let setup_slot = add_token_with_timeout(
            "sk-ant-oat01-abcdefghijklmnopqrstuvwxyz",
            None,
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &no_identity,
        )
        .unwrap();
        assert_eq!(setup_slot, 2);

        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["accounts"]["1"]["email"], "api-key-1@token.local");
        assert_eq!(seq["accounts"]["1"]["kind"], "api_key");
        assert_eq!(seq["accounts"]["2"]["email"], "setup-token-2@token.local");
        assert!(seq["accounts"]["2"].get("kind").is_none());

        let mut store = CredentialStore::new(GuiStoreHost);
        assert_eq!(
            store.read_account_credentials("1", "api-key-1@token.local"),
            "sk-ant-api03-abcdefghijklmnopqrstuvwxyz"
        );
        let setup_creds = store.read_account_credentials("2", "setup-token-2@token.local");
        let parsed: Value = serde_json::from_str(&setup_creds).unwrap();
        assert_eq!(
            parsed["claudeAiOauth"]["accessToken"],
            "sk-ant-oat01-abcdefghijklmnopqrstuvwxyz"
        );

        // add_token never activates the token — it only registers it.
        assert!(seq.get("activeAccountNumber").is_none());
    }

    #[test]
    fn add_token_keeps_a_console_key_wrapped_and_tags_it() {
        let _env = setup_env();
        let key = "sk-ant-usr01-abcdefghijklmnopqrstuvwxyz";
        let slot =
            add_token_with_timeout(key, None, None, crate::locking::DEFAULT_TIMEOUT, &|_| None)
                .unwrap();

        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["accounts"]["1"]["email"], "setup-token-1@token.local");
        assert_eq!(seq["accounts"]["1"]["consoleKey"], true);
        assert!(seq["accounts"]["1"].get("kind").is_none());
        let mut store = CredentialStore::new(GuiStoreHost);
        let stored = store.read_account_credentials(&slot.to_string(), "setup-token-1@token.local");
        assert_eq!(oauth::extract_access_token(&stored).as_deref(), Some(key));

        let account = read_accounts().unwrap().remove(0);
        assert_eq!(account.kind, AccountKind::ApiKey);
        assert_eq!(account.usage_status, UsageStatus::PayAsYouGo);
    }

    #[test]
    fn add_token_honours_an_explicit_email_over_the_default_convention() {
        let _env = setup_env();
        let slot = add_token_with_timeout(
            "sk-ant-api03-abcdefghijklmnopqrstuvwxyz",
            Some("custom@example.com"),
            Some("ci-key"),
            crate::locking::DEFAULT_TIMEOUT,
            &no_identity,
        )
        .unwrap();
        assert_eq!(slot, 1);

        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["accounts"]["1"]["email"], "custom@example.com");
        assert_eq!(seq["accounts"]["1"]["alias"], "ci-key");
    }

    #[test]
    fn add_token_refuses_an_email_that_is_not_safe_in_a_file_name() {
        let _env = setup_env();
        for email in REFUSED_EMAILS {
            let refused = add_token_with_timeout(
                "sk-ant-api03-abcdefghijklmnopqrstuvwxyz",
                Some(email),
                None,
                crate::locking::DEFAULT_TIMEOUT,
                &no_identity,
            );
            assert!(
                matches!(refused, Err(SwitchError::InvalidInput(_))),
                "{email:?}"
            );
        }
        let written = std::fs::read_dir(crate::paths::backup_root()).unwrap();
        assert_eq!(written.count(), 0, "nothing was written");
    }

    #[test]
    fn add_token_refuses_a_duplicate_registration_by_resolved_identity() {
        // A setup-token for an already-registered account is the same
        // duplicate situation as `add_current_account` — the same identity
        // comparison must apply.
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

        let err = add_token_with_timeout(
            "sk-ant-oat01-abcdefghijklmnopqrstuvwxyz",
            None,
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &resolver,
        )
        .unwrap_err();
        assert!(matches!(err, SwitchError::AlreadyRegistered(ref n) if n == "1"));

        let seq_after: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq_after["accounts"].as_object().unwrap().len(), 1);
    }

    #[test]
    fn add_token_allows_the_add_when_identity_cannot_be_resolved() {
        // Tokens routinely resolve no identity at all (an API key isn't an
        // OAuth bearer token the profile endpoint understands) — that must
        // degrade to "allow the add", exactly like the offline
        // `add_current_account` path.
        let _env = setup_env();
        let seq = serde_json::json!({
            "sequence": [1],
            "accounts": {
                "1": {"email": "org-owner@example.com", "organizationUuid": "org-1", "uuid": "acct-uuid-1"}
            }
        });
        write_json_file(&accounts_file(), &seq);

        let slot = add_token_with_timeout(
            "sk-ant-api03-zzzzzzzzzzzzzzzzzzzzzz",
            None,
            None,
            crate::locking::DEFAULT_TIMEOUT,
            &no_identity,
        )
        .unwrap();
        assert_eq!(slot, 2);
    }
}
