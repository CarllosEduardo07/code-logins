//! Whether two logins are the same Claude account.

use serde_json::{Map, Value};

use super::registry::GuiStoreHost;
use crate::credentials::CredentialStore;
use crate::oauth;

// ---------------------------------------------------------------------------
// Duplicate detection by account identity (not credential bytes).
//
// Comparing raw credential bytes is not enough on its own:
// `oauth::try_refresh_oauth_credentials`
// rotates the refresh token whenever the server issues a new one, and
// `oauth::credential_fingerprint` hashes the refresh token when one is
// present — so the SAME account's fingerprint changes across a refresh-token
// rotation. This caused a confirmed real duplicate registration: two stored
// credentials for one real account (`charlie@example.com`, one
// `organizationUuid`) fingerprinted as `e9938586d217fcad` (slot 1) and
// `0b3c888d8bf0b1b9` (slot 2, added later) — different enough that the old
// fingerprint-only check let the second slot through.
//
// [`find_registered_slot_by_identity`] is the fix: it compares account
// identity (`uuid`, then `organizationUuid` + email) resolved via
// [`oauth::fetch_oauth_profile`], and only falls back to a fingerprint
// comparison when neither side of a given pair has resolvable identity at
// all.
// ---------------------------------------------------------------------------

/// Identity used to detect a duplicate account registration, independent of
/// credential bytes. `None` fields mean "unknown", not "empty" — two
/// identities that are each entirely unknown must never be treated as
/// matching each other (see [`identity_matches`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ResolvedIdentity {
    pub(super) uuid: Option<String>,
    pub(super) organization_uuid: Option<String>,
    pub(super) email: Option<String>,
}

impl From<oauth::TokenAccount> for ResolvedIdentity {
    fn from(account: oauth::TokenAccount) -> Self {
        ResolvedIdentity {
            uuid: Some(account.uuid).filter(|s| !s.is_empty()),
            organization_uuid: account.organization_uuid.filter(|s| !s.is_empty()),
            email: account.email.filter(|s| !s.is_empty()),
        }
    }
}

/// The identity a registry record already carries, read straight out of its
/// `sequence.json` fields (`uuid`, `organizationUuid`, `email`) — the same
/// shape as [`ResolvedIdentity`] so both sides of a comparison line up. A
/// record written before this fix may have no `uuid` key at all; that gap
/// is exactly why [`find_registered_slot_by_identity`] falls back to
/// `organizationUuid` + email rather than requiring `uuid` on both sides.
pub(super) fn identity_from_record(record: &Map<String, Value>) -> ResolvedIdentity {
    ResolvedIdentity {
        uuid: record
            .get("uuid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        organization_uuid: record
            .get("organizationUuid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        email: record
            .get("email")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    }
}

/// Whether `new` and `existing` denote the same Claude account, using the
/// most specific signal both sides actually have:
///
/// 1. Account `uuid`, when both sides have one. One person's accounts in two
///    organisations share it, so two known organisations must agree too.
/// 2. Else `organization_uuid` + email (case-insensitive, trimmed), when both
///    sides have an `organization_uuid`.
///
/// Returns `false` (no opinion, not "match") when neither pairing is
/// available — the caller ([`find_registered_slot_by_identity`]) falls back
/// to the credential fingerprint for that pair instead of treating "both
/// unknown" as a match.
pub(super) fn identity_matches(new: &ResolvedIdentity, existing: &ResolvedIdentity) -> bool {
    if let (Some(a), Some(b)) = (new.uuid.as_deref(), existing.uuid.as_deref()) {
        let other_org = new.organization_uuid.is_some()
            && existing.organization_uuid.is_some()
            && new.organization_uuid != existing.organization_uuid;
        return a == b && !other_org;
    }
    if let (Some(a), Some(b)) = (
        new.organization_uuid.as_deref(),
        existing.organization_uuid.as_deref(),
    ) {
        if a != b {
            return false;
        }
        return match (new.email.as_deref(), existing.email.as_deref()) {
            (Some(e1), Some(e2)) => e1.trim().eq_ignore_ascii_case(e2.trim()),
            _ => false,
        };
    }
    false
}

/// Return the slot number of an already-registered account that denotes the
/// same Claude account as `new_identity`, or `None`. See the module section
/// above this function for why identity (not just fingerprint) is compared.
///
/// For each registered account, in priority order: compare `uuid` (when both
/// sides have one), else `organization_uuid` + email (when both sides have
/// one), else fall back to comparing `live_fingerprint` against that
/// account's own stored credential fingerprint — the only signal left once
/// neither side offers resolvable identity for that particular pair. Once
/// identity IS resolved on both sides of a pair, it is authoritative for
/// that pair — a non-match there is never second-guessed by also checking
/// the fingerprint.
pub(super) fn find_registered_slot_by_identity(
    store: &mut CredentialStore<GuiStoreHost>,
    accounts: &Map<String, Value>,
    new_identity: &ResolvedIdentity,
    live_fingerprint: Option<&str>,
) -> Option<String> {
    for (num, value) in accounts {
        let Some(record) = value.as_object() else {
            continue;
        };
        let existing_identity = identity_from_record(record);

        let has_uuid_pair = new_identity.uuid.is_some() && existing_identity.uuid.is_some();
        let has_org_pair = new_identity.organization_uuid.is_some()
            && existing_identity.organization_uuid.is_some();

        if has_uuid_pair || has_org_pair {
            if identity_matches(new_identity, &existing_identity) {
                return Some(num.clone());
            }
            continue;
        }

        if let Some(fp) = live_fingerprint {
            let email = record
                .get("email")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let existing_creds = store.read_account_credentials(num, email);
            if !existing_creds.is_empty()
                && oauth::credential_fingerprint(&existing_creds).as_deref() == Some(fp)
            {
                return Some(num.clone());
            }
        }
    }
    None
}

/// Production identity resolver for [`add_current_account`] / [`add_token`]:
/// bridges to [`oauth::fetch_oauth_profile`], which is `async` and strictly
/// advisory (`None` on any failure — network blip, timeout, non-2xx, ... —
/// per its own doc comment).
///
/// Both callers must stay synchronous: the Tauri command layer (`commands.rs`)
/// calls `switcher::add_current_account` / `switcher::add_token` without
/// `.await`, so changing either to `async fn` is not possible from this file
/// alone. This function instead hops onto whichever Tokio runtime is already
/// driving the caller — always a multi-thread runtime here (see
/// `Cargo.toml`'s `rt-multi-thread` feature, which is what makes
/// `block_in_place` legal) — via `block_in_place`, which lets sibling tasks
/// keep running on other worker threads while this one blocks on the HTTP
/// round trip. Outside any ambient runtime (this module's own tests never
/// reach this function — every test injects a fake resolver instead, to
/// satisfy the "no network calls in tests" rule) a disposable one-off
/// runtime is spun up instead, so this never panics regardless of caller.
pub(super) fn default_identity_resolver(access_token: &str) -> Option<oauth::TokenAccount> {
    let fut = oauth::fetch_oauth_profile(access_token);
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => tokio::task::block_in_place(|| handle.block_on(fut)),
        Err(_) => tokio::runtime::Runtime::new().ok()?.block_on(fut),
    }
}
