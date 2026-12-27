//! Registering the login Claude Code is using now.

use std::time::Duration;

use serde_json::{Map, Value};

use super::active_usage::same_oauth_lineage;
use super::config_copy::save_config_copy;
use super::error::SwitchError;
use super::generation_store::clear_replaced_quarantine;
use super::identity::{
    default_identity_resolver, find_registered_slot_by_identity, ResolvedIdentity,
};
use super::names::{check_alias, check_email};
use super::registry::{
    account_config_path, add_to_sequence, ensure_accounts_object, next_free_slot,
    read_sequence_data_to_extend, refuse_pending_recovery, vault_lock_path, write_sequence_data,
    GuiStoreHost,
};
use super::switch::refuse_linked;
use crate::credentials::{self, CredentialStore};
use crate::oauth;
use crate::paths;

/// Register the currently active Claude Code login as a new managed slot.
///
/// This needs no interactive auth from us: the user logs in with Claude Code
/// normally (outside this app), and this call captures whatever is live right
/// now into the store — mirroring `cswap add`. Returns the newly allocated
/// slot number.
///
/// Refuses via [`SwitchError::NoLiveCredential`] if there is no live
/// credential (or it reads empty). If the live login denotes the same Claude
/// account as an already registered slot (see
/// [`find_registered_slot_by_identity`]), that slot's saved login is refreshed
/// instead of adding a second one, see [`refresh_registered_slot`].
///
/// Duplicate detection prefers account identity (`uuid`, then
/// `organizationUuid` + email) resolved via [`oauth::fetch_oauth_profile`],
/// falling back to [`oauth::credential_fingerprint`] only when identity can't
/// be resolved for a given comparison. This matters because the fingerprint
/// hashes the refresh token when one is present, and
/// `oauth::try_refresh_oauth_credentials` rotates that token whenever the
/// server issues a new one — fingerprint-only comparison therefore misses
/// the same account across a refresh-token rotation (a confirmed real-world
/// bug; see the module section above [`find_registered_slot_by_identity`]).
/// The resolved identity (`uuid`, `organizationUuid`) is also persisted onto
/// the new record so a future add has something stable to match on even
/// without reaching the network.
///
/// The identity lookup is advisory and network-bound, and runs BEFORE the
/// vault lock is taken (rule 2 — never hold a lock across a network call).
/// Failure to resolve it (offline, timeout, ...) never blocks a legitimate
/// add — it only degrades the duplicate check down to the fingerprint
/// comparison, logged at `warn`. Holds the lock (rule 1) for the
/// read-check-write sequence once that starts.
pub fn add_current_account(alias: Option<&str>) -> Result<u32, SwitchError> {
    add_current_account_with_timeout(
        alias,
        crate::locking::DEFAULT_TIMEOUT,
        &default_identity_resolver,
    )
}

/// The account `~/.claude.json` names.
fn named_identity(config: &Value) -> ResolvedIdentity {
    let text = |key: &str| {
        let value = config.get("oauthAccount")?.get(key)?.as_str()?.trim();
        (!value.is_empty()).then(|| value.to_string())
    };
    ResolvedIdentity {
        uuid: text("accountUuid"),
        organization_uuid: text("organizationUuid"),
        email: text("emailAddress"),
    }
}

/// Whether the login's owner is known and is not the account the settings
/// name: by id, else by email, and by organisation either way.
fn owner_contradicts(named: &ResolvedIdentity, owner: &ResolvedIdentity) -> bool {
    let other_account = match (&named.uuid, &owner.uuid) {
        (Some(named), Some(owner)) => named != owner,
        _ => match (&named.email, &owner.email) {
            (Some(named), Some(owner)) => !named.eq_ignore_ascii_case(owner.trim()),
            _ => false,
        },
    };
    let other_org =
        owner.organization_uuid.is_some() && owner.organization_uuid != named.organization_uuid;
    other_account || other_org
}

/// Adding an account that is already here saves its newest login in place, as
/// `cswap add` does. An owner nobody could confirm never replaces a saved login.
#[allow(clippy::too_many_arguments)]
fn refresh_registered_slot(
    store: &mut CredentialStore<GuiStoreHost>,
    mut data: Map<String, Value>,
    num: &str,
    live_creds: &str,
    config_text: &str,
    alias: Option<&str>,
    uuid: Option<String>,
    verified: bool,
) -> Result<u32, SwitchError> {
    let slot: u32 = num
        .parse()
        .map_err(|_| SwitchError::UnknownAccount(num.to_string()))?;
    let record = data
        .get_mut("accounts")
        .and_then(Value::as_object_mut)
        .and_then(|accounts| accounts.get_mut(num))
        .and_then(Value::as_object_mut)
        .ok_or_else(|| SwitchError::UnknownAccount(num.to_string()))?;
    let text = |record: &Map<String, Value>, key: &str| {
        let value = record.get(key).and_then(Value::as_str);
        value.unwrap_or_default().to_string()
    };
    let (email, org) = (text(record, "email"), text(record, "organizationUuid"));
    refuse_linked(num, &email)?;
    if !verified && !same_oauth_lineage(&store.read_account_credentials(num, &email), live_creds) {
        return Err(SwitchError::AlreadyRegistered(num.to_string()));
    }

    store.write_account_credentials(num, &email, live_creds)?;
    save_config_copy(&account_config_path(num, &email), config_text.as_bytes())?;
    if let (true, Some(uuid)) = (text(record, "uuid").is_empty(), uuid) {
        record.insert("uuid".to_string(), Value::String(uuid));
    }
    if let Some(alias) = alias.map(str::trim).filter(|s| !s.is_empty()) {
        record.insert("alias".to_string(), Value::String(alias.to_string()));
    }
    data.insert("activeAccountNumber".to_string(), Value::from(slot));
    data.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    write_sequence_data(&data)?;
    clear_replaced_quarantine(&email, Some(&org), live_creds);
    Ok(slot)
}

fn add_current_account_with_timeout(
    alias: Option<&str>,
    timeout: Duration,
    resolve_identity: &dyn Fn(&str) -> Option<oauth::TokenAccount>,
) -> Result<u32, SwitchError> {
    check_alias(alias)?;
    // Rule 2: the identity lookup below goes over the network, so it runs
    // before any lock and everything it relied on is read again under the lock.
    let mut store = CredentialStore::new(GuiStoreHost);
    let live_creds = store.read_active_credentials_certain().ok_or_else(|| {
        SwitchError::InvalidCredential(
            "the sign-in can't be read right now; unlock this computer, then try again".into(),
        )
    })?;
    if live_creds.is_empty() {
        return Err(SwitchError::NoLiveCredential);
    }
    if credentials::looks_like_api_key(Some(&live_creds)) {
        return Err(SwitchError::InvalidCredential(
            "Claude Code uses an API key here; add it with \"Paste a key or token\"".into(),
        ));
    }
    let has_token = oauth::extract_oauth_data(&live_creds).is_some_and(|oauth| {
        ["accessToken", "refreshToken"].iter().any(|key| {
            oauth
                .get(*key)
                .and_then(Value::as_str)
                .is_some_and(|token| !token.is_empty())
        })
    });
    if !has_token {
        return Err(SwitchError::InvalidCredential(
            "Claude Code's sign-in has ended; sign in to Claude Code again, then add it".into(),
        ));
    }
    let named = named_identity(&serde_json::from_str(&std::fs::read_to_string(
        paths::global_config_path(),
    )?)?);
    let resolved = oauth::extract_access_token(&live_creds)
        .as_deref()
        .and_then(resolve_identity)
        .map(ResolvedIdentity::from);
    let (login_uuid, login_org) = oauth::login_ids(&live_creds);
    let owner = ResolvedIdentity {
        uuid: login_uuid.or_else(|| resolved.as_ref()?.uuid.clone()),
        organization_uuid: login_org.or_else(|| resolved.as_ref()?.organization_uuid.clone()),
        email: resolved.as_ref().and_then(|found| found.email.clone()),
    };
    if owner_contradicts(&named, &owner) {
        return Err(SwitchError::InvalidCredential(
            "Claude Code's settings name a different account than its login; \
             sign in to Claude Code again, then add the account"
                .to_string(),
        ));
    }
    let verified = owner.uuid.is_some() || owner.email.is_some();
    if !verified {
        log::warn!(
            "add_current_account: could not verify whose login this is (offline, or the \
             profile lookup failed); using the name in Claude Code's settings"
        );
    }

    // Only our own vault is written here (the live login is read, never
    // written) — no Claude Code lock needed, see the module-level locking
    // section above.
    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;

    let config_text = std::fs::read_to_string(paths::global_config_path())?;
    let config_value: Value = serde_json::from_str(&config_text)?;
    let moved = store
        .read_active_credentials_certain()
        .is_some_and(|now| !now.is_empty() && !same_oauth_lineage(&now, &live_creds));
    if moved || named_identity(&config_value) != named {
        return Err(SwitchError::InvalidCredential(
            "the signed-in account changed just now, so nothing was added; try again".into(),
        ));
    }
    let new_identity = ResolvedIdentity {
        uuid: owner.uuid.or(named.uuid),
        organization_uuid: owner.organization_uuid.or(named.organization_uuid),
        email: owner.email.or(named.email),
    };

    let mut data = read_sequence_data_to_extend()?;
    ensure_accounts_object(&mut data);

    let accounts_snapshot = data
        .get("accounts")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(num) = find_registered_slot_by_identity(
        &mut store,
        &accounts_snapshot,
        &new_identity,
        oauth::credential_fingerprint(&live_creds).as_deref(),
    ) {
        return refresh_registered_slot(
            &mut store,
            data,
            &num,
            &live_creds,
            &config_text,
            alias,
            new_identity.uuid,
            verified,
        );
    }

    let oauth_account = config_value
        .get("oauthAccount")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let email = oauth_account
        .get("emailAddress")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    check_email(&email)?;
    let organization_uuid = oauth_account
        .get("organizationUuid")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let organization_name = oauth_account
        .get("organizationName")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let slot = next_free_slot(&data);
    let num = slot.to_string();

    // Install the backup before touching the registry (same ordering
    // discipline as `switch_to`: the credential/config write is the
    // recoverable-on-retry part, so it happens before the registry commits
    // to the new slot existing).
    store.write_account_credentials(&num, &email, &live_creds)?;
    save_config_copy(&account_config_path(&num, &email), config_text.as_bytes())?;

    let mut record = Map::new();
    record.insert("email".to_string(), Value::String(email.clone()));
    record.insert(
        "organizationUuid".to_string(),
        Value::String(organization_uuid.clone()),
    );
    record.insert(
        "organizationName".to_string(),
        Value::String(organization_name),
    );
    record.insert(
        "added".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    // Persist the resolved identity so a future add — even one that can't
    // reach the network — has something stable to match this slot on. The
    // absence of `uuid` on a slot is precisely what let the confirmed
    // duplicate through; every newly added slot must carry it when known.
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
    // The captured login is what's live right now, so it is also the
    // registry's notion of "active" — mirrors upstream `add_account` setting
    // `activeAccountNumber` to the freshly added slot.
    data.insert("activeAccountNumber".to_string(), Value::from(slot));
    data.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    write_sequence_data(&data)?;
    clear_replaced_quarantine(&email, Some(&organization_uuid), &live_creds);

    Ok(slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::switcher::names::REFUSED_EMAILS;
    use crate::switcher::registry::accounts_file;
    use crate::switcher::test_fixtures::{
        no_identity, oauth_creds_json, setup_env, write_json_file,
    };

    // -- add_current_account --------------------------------------------------
    //
    // Every test below injects a resolver instead of calling the public
    // `add_current_account`/`add_token` (which default to
    // `default_identity_resolver`, a REAL network call): this module must
    // never make a network call in a test. `no_identity` stands in for a
    // resolver that couldn't determine anything (offline, or — for the
    // pre-existing tests below that predate identity resolution — simply
    // "no resolver was wired up yet"), which is also what makes those
    // pre-existing tests keep exercising exactly the fingerprint-only
    // behavior they always did.

    #[test]
    fn add_current_account_captures_the_live_login_into_a_new_slot() {
        let _env = setup_env();
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {
                    "emailAddress": "fresh@example.com",
                    "organizationUuid": "org-fresh",
                    "organizationName": "Fresh Org"
                },
                "mcpServers": {"x": {"env": {"TOKEN": "mcp-secret"}}}
            }),
        );
        std::fs::create_dir_all(paths::claude_config_home()).unwrap();
        let live = oauth_creds_json("refresh-fresh", "access-fresh");
        std::fs::write(paths::credentials_path(), &live).unwrap();

        let slot = add_current_account_with_timeout(
            Some("  work  "),
            crate::locking::DEFAULT_TIMEOUT,
            &no_identity,
        )
        .unwrap();
        assert_eq!(slot, 1);

        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["activeAccountNumber"], 1);
        assert_eq!(seq["accounts"]["1"]["email"], "fresh@example.com");
        assert_eq!(seq["accounts"]["1"]["organizationUuid"], "org-fresh");
        // Alias must be trimmed before storage.
        assert_eq!(seq["accounts"]["1"]["alias"], "work");
        // Identity was unresolved (`no_identity`), so nothing fabricated.
        assert!(seq["accounts"]["1"].get("uuid").is_none());

        let mut store = CredentialStore::new(GuiStoreHost);
        assert_eq!(
            store.read_account_credentials("1", "fresh@example.com"),
            live
        );
        let copy = std::fs::read_to_string(account_config_path("1", "fresh@example.com")).unwrap();
        assert!(copy.contains("Fresh Org"));
        assert!(!copy.contains("mcp-secret"), "{copy}");
    }

    #[test]
    fn add_current_account_reuses_a_freed_slot() {
        let _env = setup_env();
        // Seed a registry where slot 1 is occupied but slot 2 is free (never
        // allocated), so the newly captured login should land in slot 2, not 3.
        let seq = serde_json::json!({
            "sequence": [1],
            "accounts": {
                "1": {"email": "alpha@example.com", "organizationUuid": "org-1"}
            }
        });
        write_json_file(&accounts_file(), &seq);

        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {"emailAddress": "second@example.com", "organizationUuid": "org-2"}
            }),
        );
        std::fs::create_dir_all(paths::claude_config_home()).unwrap();
        std::fs::write(
            paths::credentials_path(),
            oauth_creds_json("refresh-2", "access-2"),
        )
        .unwrap();

        let slot =
            add_current_account_with_timeout(None, crate::locking::DEFAULT_TIMEOUT, &no_identity)
                .unwrap();
        assert_eq!(slot, 2);
    }

    #[test]
    fn add_current_account_refuses_an_email_that_is_not_safe_in_a_file_name() {
        let _env = setup_env();
        std::fs::create_dir_all(paths::claude_config_home()).unwrap();
        let live = oauth_creds_json("refresh", "access");
        std::fs::write(paths::credentials_path(), &live).unwrap();
        for email in REFUSED_EMAILS {
            write_json_file(
                &paths::global_config_path(),
                &serde_json::json!({"oauthAccount": {"emailAddress": email}}),
            );
            let refused = add_current_account_with_timeout(
                None,
                crate::locking::DEFAULT_TIMEOUT,
                &no_identity,
            );
            assert!(
                matches!(refused, Err(SwitchError::InvalidInput(_))),
                "{email:?}"
            );
        }
        assert!(!accounts_file().exists());
        assert!(!paths::backup_root().join("credentials").exists());
        assert_eq!(
            std::fs::read_to_string(paths::credentials_path()).unwrap(),
            live
        );
    }

    #[test]
    fn add_current_account_refuses_when_no_live_credential() {
        let _env = setup_env();
        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({"oauthAccount": {"emailAddress": "nobody@example.com"}}),
        );
        // Deliberately no .credentials.json written: nothing is live.

        let err =
            add_current_account_with_timeout(None, crate::locking::DEFAULT_TIMEOUT, &no_identity)
                .unwrap_err();
        assert!(matches!(err, SwitchError::NoLiveCredential));
    }

    #[test]
    fn add_current_account_refuses_a_duplicate_registration_by_credential_identity() {
        let _env = setup_env();
        // Account 1 is already registered, with a stored backup carrying the
        // same refresh-token lineage as what is about to be captured — even
        // though the access token differs (simulating a token that has
        // since rotated), the fingerprint must still recognise it. Identity
        // resolution is offline here (`no_identity`), so this exercises the
        // fingerprint fallback exactly as before this fix.
        let seq = serde_json::json!({
            "activeAccountNumber": 1,
            "sequence": [1],
            "accounts": {
                "1": {"email": "alpha@example.com", "organizationUuid": "org-1"}
            }
        });
        write_json_file(&accounts_file(), &seq);

        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials(
                "1",
                "alpha@example.com",
                &oauth_creds_json("shared-refresh", "old-access"),
            )
            .unwrap();

        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {"emailAddress": "alpha@example.com", "organizationUuid": "org-1"}
            }),
        );
        std::fs::create_dir_all(paths::claude_config_home()).unwrap();
        std::fs::write(
            paths::credentials_path(),
            oauth_creds_json("shared-refresh", "new-rotated-access"),
        )
        .unwrap();

        let slot =
            add_current_account_with_timeout(None, crate::locking::DEFAULT_TIMEOUT, &no_identity)
                .unwrap();
        assert_eq!(
            slot, 1,
            "the account already here is refreshed, not added twice"
        );

        // No second slot created.
        let seq_after: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq_after["accounts"].as_object().unwrap().len(), 1);
    }

    // -- add_current_account: identity-based duplicate detection (the fix) ----
    //
    // These reproduce the confirmed real bug and lock in the fix's exact
    // priority order: account `uuid` first, then `organizationUuid` + email,
    // then the credential fingerprint only as a last resort — plus the
    // "advisory, never block on a network failure" degrade path.

    #[test]
    fn add_current_account_refuses_duplicate_when_refresh_token_rotated_but_uuid_resolves() {
        // THE regression test: a live login whose refresh token has rotated
        // server-side (`oauth::try_refresh_oauth_credentials` overwrites
        // `refreshToken` whenever the server issues a new one) fingerprints
        // completely differently from anything on record — under the old,
        // fingerprint-only check this exact case slipped through and created
        // a real duplicate slot on a real machine. It must now be refused
        // because the account's `uuid` is known and matches on both sides,
        // regardless of what the credential bytes look like.
        let _env = setup_env();
        let seq = serde_json::json!({
            "activeAccountNumber": 1,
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

        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {"emailAddress": "charlie@example.com", "organizationUuid": "7f94011f-org"}
            }),
        );
        std::fs::create_dir_all(paths::claude_config_home()).unwrap();
        // A brand-new refresh token: the fingerprint of this credential is
        // provably different from whatever slot 1 was originally registered
        // with (no stored backup for slot 1 even exists in this test — the
        // fix must not need one to catch this).
        std::fs::write(
            paths::credentials_path(),
            oauth_creds_json("rotated-refresh-token", "rotated-access-token"),
        )
        .unwrap();

        let resolver = |_: &str| {
            Some(oauth::TokenAccount {
                uuid: "acct-uuid-stable".to_string(),
                email: Some("charlie@example.com".to_string()),
                organization_uuid: Some("7f94011f-org".to_string()),
            })
        };

        let slot =
            add_current_account_with_timeout(None, crate::locking::DEFAULT_TIMEOUT, &resolver)
                .unwrap();
        assert_eq!(
            slot, 1,
            "the account already here is refreshed, not added twice"
        );

        let seq_after: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(
            seq_after["accounts"].as_object().unwrap().len(),
            1,
            "no second slot created"
        );
    }

    #[test]
    fn add_current_account_refuses_duplicate_matched_by_org_and_email_when_existing_slot_has_no_uuid(
    ) {
        // A record written before this fix carries
        // `organizationUuid` + email but no `uuid` at all — this is exactly
        // the gap the confirmed bug exploited ("slot 1 carries a `uuid`
        // field, slot 2 has none"). The duplicate check must still catch it
        // via the `organizationUuid` + email fallback.
        let _env = setup_env();
        let seq = serde_json::json!({
            "activeAccountNumber": 1,
            "sequence": [1],
            "accounts": {
                "1": {"email": "Alpha@Example.com", "organizationUuid": "org-1"}
            }
        });
        write_json_file(&accounts_file(), &seq);

        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {"emailAddress": "alpha@example.com", "organizationUuid": "org-1"}
            }),
        );
        std::fs::create_dir_all(paths::claude_config_home()).unwrap();
        std::fs::write(
            paths::credentials_path(),
            oauth_creds_json("fresh-refresh", "fresh-access"),
        )
        .unwrap();

        // Resolves a brand-new uuid — the existing side has none to compare
        // against, so this can't match on `uuid` — but the SAME org + email,
        // differing only in case/whitespace, which must still be recognised.
        let resolver = |_: &str| {
            Some(oauth::TokenAccount {
                uuid: "brand-new-uuid".to_string(),
                email: Some("  alpha@example.com  ".to_string()),
                organization_uuid: Some("org-1".to_string()),
            })
        };

        let slot =
            add_current_account_with_timeout(None, crate::locking::DEFAULT_TIMEOUT, &resolver)
                .unwrap();
        assert_eq!(
            slot, 1,
            "the account already here is refreshed, not added twice"
        );
    }

    #[test]
    fn add_current_account_allows_the_add_when_identity_is_unresolved_and_fingerprint_does_not_match(
    ) {
        // Simulates a total network outage during identity resolution: the
        // resolver always returns `None`, exactly like `fetch_oauth_profile`
        // degrading on a failure. With no identity to compare and no
        // fingerprint match against the one registered account, this must be
        // treated as a legitimate new registration — refusing it would be the
        // worse failure (blocking a real login because the network hiccuped).
        let _env = setup_env();
        let seq = serde_json::json!({
            "activeAccountNumber": 1,
            "sequence": [1],
            "accounts": {
                "1": {"email": "someone-else@example.com", "organizationUuid": "org-other"}
            }
        });
        write_json_file(&accounts_file(), &seq);

        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {"emailAddress": "new-person@example.com", "organizationUuid": "org-new"}
            }),
        );
        std::fs::create_dir_all(paths::claude_config_home()).unwrap();
        std::fs::write(
            paths::credentials_path(),
            oauth_creds_json("new-refresh", "new-access"),
        )
        .unwrap();

        let slot =
            add_current_account_with_timeout(None, crate::locking::DEFAULT_TIMEOUT, &no_identity)
                .unwrap();
        assert_eq!(
            slot, 2,
            "the add must proceed rather than being blocked by a degraded check"
        );
    }

    #[test]
    fn add_current_account_accepts_a_genuinely_different_account() {
        // A fully resolved identity that simply doesn't match anything on
        // record must not be refused — and the newly resolved `uuid` must be
        // persisted onto the new slot for next time.
        let _env = setup_env();
        let seq = serde_json::json!({
            "activeAccountNumber": 1,
            "sequence": [1],
            "accounts": {
                "1": {"email": "alpha@example.com", "organizationUuid": "org-1", "uuid": "uuid-alpha"}
            }
        });
        write_json_file(&accounts_file(), &seq);

        write_json_file(
            &paths::global_config_path(),
            &serde_json::json!({
                "oauthAccount": {"emailAddress": "beta@example.com", "organizationUuid": "org-2"}
            }),
        );
        std::fs::create_dir_all(paths::claude_config_home()).unwrap();
        std::fs::write(
            paths::credentials_path(),
            oauth_creds_json("beta-refresh", "beta-access"),
        )
        .unwrap();

        let resolver = |_: &str| {
            Some(oauth::TokenAccount {
                uuid: "uuid-beta".to_string(),
                email: Some("beta@example.com".to_string()),
                organization_uuid: Some("org-2".to_string()),
            })
        };

        let slot =
            add_current_account_with_timeout(None, crate::locking::DEFAULT_TIMEOUT, &resolver)
                .unwrap();
        assert_eq!(slot, 2);

        let seq_after: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq_after["accounts"]["2"]["uuid"], "uuid-beta");
    }
}
