//! What a credential blob is, and which of its fields belong to the machine.

use serde_json::{Map, Value};

use super::types::{ACCOUNT_CREDENTIAL_KEYS, SHARED_CREDENTIAL_KEYS};

// ---------------------------------------------------------------------------
// Pure helpers — no I/O, unit-testable in isolation.
// ---------------------------------------------------------------------------

/// Whether a stored active credential is a raw managed API key vs OAuth JSON.
///
/// Strict on purpose: a managed key is a bare `sk-ant-api…` string, while
/// every OAuth/setup-token credential is a JSON object
/// (`{"claudeAiOauth": …}`). Requiring the `sk-ant-api` prefix (and that it
/// isn't JSON) keeps a raw/garbled `sk-ant-oat…` setup token from ever being
/// misclassified as an API key.
pub fn looks_like_api_key(credentials: Option<&str>) -> bool {
    let Some(raw) = credentials else {
        return false;
    };
    if raw.is_empty() {
        return false;
    }
    let text = raw.trim();
    text.starts_with("sk-ant-api") && !text.starts_with('{')
}

/// Whether a pasted token is a Console key (`sk-ant-usr…`).
///
/// Claude Code accepts one as an OAuth bearer, so it is stored and activated
/// exactly like a setup token; this only marks the account as billed from
/// API credits, for the dollar view. It never changes how the key is used.
pub fn is_console_key(token: &str) -> bool {
    token.trim().starts_with("sk-ant-usr")
}

/// True if `raw` is structurally plausible as an active credential: a bare
/// API key, or valid JSON. Anything else is more likely a truncated or
/// corrupted read than a genuine new format.
pub(super) fn looks_like_active_credential(raw: &str) -> bool {
    looks_like_api_key(Some(raw)) || serde_json::from_str::<Value>(raw).is_ok()
}

/// Parse a JSON credential object, excluding managed API keys. `None` for
/// missing/empty input, a managed key, malformed JSON, or JSON that isn't an
/// object.
fn credential_object(credentials: Option<&str>) -> Option<Map<String, Value>> {
    let raw = credentials?;
    if raw.is_empty() || looks_like_api_key(Some(raw)) {
        return None;
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// Return the machine-shared fields of a Claude OAuth credential object.
///
/// Only the [`SHARED_CREDENTIAL_KEYS`] allowlist is machine-shared; other
/// siblings of `claudeAiOauth` are account-scoped or unknown and stay
/// slot-owned. `None` means the input is not a JSON credential object
/// (missing, malformed, or a managed API key). A map — including an empty
/// one — is authoritative for every allowlisted key: a key absent here is
/// absent from the machine's current shared state.
pub fn shared_credential_fields(credentials: Option<&str>) -> Option<Map<String, Value>> {
    let data = credential_object(credentials)?;
    if data.contains_key("claudeAiOauth") {
        let mut unrecognized: Vec<&str> = data
            .keys()
            .map(String::as_str)
            .filter(|k| !SHARED_CREDENTIAL_KEYS.contains(k) && !ACCOUNT_CREDENTIAL_KEYS.contains(k))
            .collect();
        if !unrecognized.is_empty() {
            unrecognized.sort_unstable();
            log::debug!(
                "Live credential has sibling keys this build does not recognize \
                 (a newer Claude Code?), treating them as slot-owned: {unrecognized:?}"
            );
        }
    }
    let mut result = Map::new();
    for key in SHARED_CREDENTIAL_KEYS {
        if let Some(v) = data.get(*key) {
            result.insert((*key).to_string(), v.clone());
        }
    }
    Some(result)
}

/// Compose a target Claude login with the machine's shared fields.
///
/// The allowlisted keys are wholly live-owned, presence and absence alike:
/// the target's copies are discarded and `shared_fields` supplies the
/// current generation, so a shared key the machine no longer holds is not
/// resurrected from the slot's snapshot. All other target fields pass
/// through untouched. Returns `target_credentials` unchanged when it is not
/// a JSON credential object carrying a Claude login (managed API keys and
/// opaque legacy shapes stay activatable verbatim).
pub fn merge_shared_credential_fields(
    target_credentials: &str,
    shared_fields: &Map<String, Value>,
) -> String {
    let target = match credential_object(Some(target_credentials)) {
        Some(t) if t.contains_key("claudeAiOauth") => t,
        _ => return target_credentials.to_string(),
    };

    let mut composed: Map<String, Value> = target
        .into_iter()
        .filter(|(k, _)| !SHARED_CREDENTIAL_KEYS.contains(&k.as_str()))
        .collect();
    for (k, v) in shared_fields {
        composed.insert(k.clone(), v.clone());
    }
    // Re-serializing a Map<String, Value> built entirely from previously
    // parsed JSON cannot fail; the fallback is defensive only.
    serde_json::to_string(&Value::Object(composed))
        .unwrap_or_else(|_| target_credentials.to_string())
}

/// Record `api_key` in Claude Code's settings: always as approved, and as
/// `primaryApiKey` unless the Keychain holds it.
pub(super) fn set_managed_key(cfg: &mut Map<String, Value>, api_key: &str, in_keychain: bool) {
    let approved = approved_form(api_key);
    if !matches!(cfg.get("customApiKeyResponses"), Some(Value::Object(_))) {
        cfg.insert(
            "customApiKeyResponses".to_string(),
            Value::Object(Map::new()),
        );
    }
    let responses = cfg
        .get_mut("customApiKeyResponses")
        .and_then(Value::as_object_mut)
        .expect("just inserted or already an object");

    if !matches!(responses.get("approved"), Some(Value::Array(_))) {
        responses.insert("approved".to_string(), Value::Array(Vec::new()));
    }
    let approved_list = responses
        .get_mut("approved")
        .and_then(Value::as_array_mut)
        .expect("just inserted or already an array");
    if !approved_list
        .iter()
        .any(|v| v.as_str() == Some(approved.as_str()))
    {
        approved_list.push(Value::String(approved));
    }
    responses
        .entry("rejected".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));

    if in_keychain {
        cfg.shift_remove("primaryApiKey");
    } else {
        cfg.insert(
            "primaryApiKey".to_string(),
            Value::String(api_key.to_string()),
        );
    }
}

/// The value Claude Code stores in `customApiKeyResponses.approved`.
///
/// Mirrors Claude Code's `normalizeApiKeyForConfig`
/// (`apiKey.slice(-20)`): the last 20 *characters* (not bytes — matches
/// Python's codepoint-indexed `str[-20:]`). Storing anything else makes
/// Claude Code's "is this key approved?" check miss and re-prompt the user
/// to approve the key.
pub fn approved_form(api_key: &str) -> String {
    let chars: Vec<char> = api_key.trim().chars().collect();
    let start = chars.len().saturating_sub(20);
    chars[start..].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- pure helpers ---------------------------------------------------------

    #[test]
    fn looks_like_api_key_accepts_bare_managed_keys() {
        assert!(looks_like_api_key(Some("sk-ant-api03-abc123")));
        assert!(looks_like_api_key(Some("  sk-ant-api03-abc123  ")));
    }

    #[test]
    fn console_keys_stay_on_the_setup_token_path() {
        // Claude Code authenticates an `sk-ant-usr` key as an OAuth bearer;
        // routing it to `primaryApiKey` breaks it.
        assert!(!looks_like_api_key(Some("sk-ant-usr01-abc123")));
        assert!(is_console_key("  sk-ant-usr01-abc123"));
        assert!(!is_console_key("sk-ant-api03-abc123"));
        assert!(!is_console_key("sk-ant-oat01-abc123"));
    }

    #[test]
    fn looks_like_api_key_rejects_oauth_json_and_setup_tokens() {
        assert!(!looks_like_api_key(None));
        assert!(!looks_like_api_key(Some("")));
        assert!(!looks_like_api_key(Some(
            r#"{"claudeAiOauth": {"accessToken": "sk-ant-api03-abc"}}"#
        )));
        // A garbled setup token must never be misclassified as a managed key.
        assert!(!looks_like_api_key(Some("sk-ant-oat01-abc123")));
    }

    #[test]
    fn looks_like_active_credential_accepts_json_and_bare_api_keys() {
        assert!(looks_like_active_credential(
            r#"{"claudeAiOauth": {"accessToken": "tok"}}"#
        ));
        assert!(looks_like_active_credential("sk-ant-api03-abc123"));
    }

    #[test]
    fn looks_like_active_credential_rejects_truncated_or_corrupted_reads() {
        // Valid UTF-8, but not valid JSON and not an API key: exactly the
        // shape a truncated Keychain read (see credentials.rs module docs)
        // would produce.
        assert!(!looks_like_active_credential(
            r#"{"claudeAiOauth": {"accessToken": "sk-ant-oat01-ab"#
        ));
        assert!(!looks_like_active_credential("not json at all"));
    }

    #[test]
    fn shared_credential_fields_extracts_only_the_allowlist() {
        let creds = serde_json::json!({
            "claudeAiOauth": {"accessToken": "tok"},
            "trustedDeviceToken": "dev-tok",
            "mcpOAuth": {"foo": "bar"},
            "pluginSecrets": {"a": 1},
            "someFutureSharedKey": "nope-not-yet-allowlisted"
        })
        .to_string();

        let shared = shared_credential_fields(Some(&creds)).unwrap();
        assert_eq!(shared.len(), 2);
        assert!(shared.contains_key("mcpOAuth"));
        assert!(shared.contains_key("pluginSecrets"));
        assert!(!shared.contains_key("trustedDeviceToken"));
        assert!(!shared.contains_key("someFutureSharedKey"));
    }

    #[test]
    fn shared_credential_fields_none_for_managed_key_or_garbage() {
        assert_eq!(shared_credential_fields(Some("sk-ant-api03-abc")), None);
        assert_eq!(shared_credential_fields(Some("not json")), None);
        assert_eq!(shared_credential_fields(None), None);
        // An empty object is a valid credential object without an OAuth
        // login: no `claudeAiOauth`, so nothing to extract, but the caller
        // still gets a defined (empty) map rather than a JSON-parse failure.
        assert_eq!(shared_credential_fields(Some("{}")), Some(Map::new()));
    }

    #[test]
    fn merge_shared_credential_fields_replaces_only_the_allowlist() {
        let target = serde_json::json!({
            "claudeAiOauth": {"accessToken": "target-tok"},
            "trustedDeviceToken": "target-device",
            "mcpOAuth": {"stale": true}
        })
        .to_string();

        let mut shared = Map::new();
        shared.insert("mcpOAuth".to_string(), serde_json::json!({"fresh": true}));

        let merged = merge_shared_credential_fields(&target, &shared);
        let merged_value: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(merged_value["mcpOAuth"], serde_json::json!({"fresh": true}));
        assert_eq!(merged_value["trustedDeviceToken"], "target-device");
        assert_eq!(merged_value["claudeAiOauth"]["accessToken"], "target-tok");
    }

    #[test]
    fn merge_shared_credential_fields_drops_absent_shared_keys() {
        let target = serde_json::json!({
            "claudeAiOauth": {"accessToken": "tok"},
            "mcpOAuth": {"stale": true}
        })
        .to_string();
        // The machine currently holds no shared mcpOAuth generation.
        let shared = Map::new();

        let merged = merge_shared_credential_fields(&target, &shared);
        let merged_value: Value = serde_json::from_str(&merged).unwrap();
        assert!(merged_value.get("mcpOAuth").is_none());
    }

    #[test]
    fn merge_shared_credential_fields_passes_through_managed_keys_verbatim() {
        let target = "sk-ant-api03-abc123";
        let shared = Map::new();
        assert_eq!(merge_shared_credential_fields(target, &shared), target);
    }

    #[test]
    fn approved_form_takes_last_20_chars() {
        let key = "sk-ant-api03-0123456789abcdefghijklmnop";
        let expected: String = key
            .chars()
            .rev()
            .take(20)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        assert_eq!(approved_form(key), expected);
        assert_eq!(approved_form(key).chars().count(), 20);
        // Shorter-than-20 keys pass through whole, just trimmed.
        assert_eq!(approved_form("  short-key  "), "short-key");
    }
}
