//! Tagging Console keys added before `consoleKey` existed.

use std::time::Duration;

use serde_json::{Map, Value};

use super::accounts::is_pay_as_you_go_record;
use super::error::SwitchError;
use super::registry::{
    read_sequence_data, refuse_pending_recovery, vault_lock_path, write_sequence_data, GuiStoreHost,
};
use crate::credentials::{self, CredentialStore};
use crate::oauth;

/// Tag Console keys added before `consoleKey` existed, so they show spend in
/// dollars. Only `sequence.json` is written; the stored credential and how
/// Claude Code uses it are left alone. Returns how many were tagged.
pub fn tag_console_keys() -> Result<usize, SwitchError> {
    tag_console_keys_with_timeout(crate::locking::DEFAULT_TIMEOUT)
}

/// A setup-token-shaped credential carrying a Console key: an `sk-ant-usr`
/// access token and no refresh token.
pub(super) fn wraps_console_key(credentials: &str) -> bool {
    let Some(oauth) = oauth::extract_oauth_data(credentials.trim()) else {
        return false;
    };
    let has_refresh = oauth
        .get("refreshToken")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.is_empty());
    !has_refresh
        && oauth
            .get("accessToken")
            .and_then(Value::as_str)
            .is_some_and(credentials::is_console_key)
}

fn untagged_console_key_slots(
    data: &Map<String, Value>,
    store: &mut CredentialStore<GuiStoreHost>,
) -> Vec<String> {
    let Some(accounts) = data.get("accounts").and_then(Value::as_object) else {
        return Vec::new();
    };
    accounts
        .iter()
        .filter_map(|(num, record)| {
            let record = record.as_object()?;
            if is_pay_as_you_go_record(record) {
                return None;
            }
            let email = record
                .get("email")
                .and_then(Value::as_str)
                .filter(|email| !email.is_empty())?;
            wraps_console_key(&store.read_account_credentials(num, email)).then(|| num.clone())
        })
        .collect()
}

fn tag_console_keys_with_timeout(timeout: Duration) -> Result<usize, SwitchError> {
    let Some(data) = read_sequence_data() else {
        return Ok(0);
    };
    let mut store = CredentialStore::new(GuiStoreHost);
    if untagged_console_key_slots(&data, &mut store).is_empty() {
        return Ok(0);
    }

    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;
    let mut data = read_sequence_data().unwrap_or_default();
    let slots = untagged_console_key_slots(&data, &mut store);
    for num in &slots {
        if let Some(record) = data
            .get_mut("accounts")
            .and_then(Value::as_object_mut)
            .and_then(|accounts| accounts.get_mut(num))
            .and_then(Value::as_object_mut)
        {
            record.insert("consoleKey".to_string(), Value::Bool(true));
        }
        log::info!("account {num}: tagged as a Console key");
    }
    if !slots.is_empty() {
        data.insert(
            "lastUpdated".to_string(),
            Value::String(chrono::Utc::now().to_rfc3339()),
        );
        write_sequence_data(&data)?;
    }
    Ok(slots.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::switcher::registry::accounts_file;
    use crate::switcher::test_fixtures::{expiring_oauth_creds_json, setup_env, write_json_file};

    #[test]
    fn console_keys_added_earlier_are_tagged_without_touching_credentials() {
        let _env = setup_env();
        let key = "sk-ant-usr01-abcdefghijklmnopqrstuvwxyz";
        write_json_file(
            &accounts_file(),
            &serde_json::json!({
                "sequence": [1, 2],
                "accounts": {
                    "1": {"email": "alpha@example.com", "organizationUuid": "org-1"},
                    "2": {"email": "setup-token-2@token.local", "organizationUuid": "", "alias": "credits"}
                }
            }),
        );
        let mut store = CredentialStore::new(GuiStoreHost);
        let real_oauth = expiring_oauth_creds_json("refresh", "access", 9_999_999_999_999_f64);
        store
            .write_account_credentials("1", "alpha@example.com", &real_oauth)
            .unwrap();
        let wrapped = serde_json::json!({
            "claudeAiOauth": {"accessToken": key, "scopes": ["user:inference"]}
        })
        .to_string();
        store
            .write_account_credentials("2", "setup-token-2@token.local", &wrapped)
            .unwrap();

        assert_eq!(
            tag_console_keys_with_timeout(crate::locking::DEFAULT_TIMEOUT).unwrap(),
            1
        );
        let seq: Value =
            serde_json::from_str(&std::fs::read_to_string(accounts_file()).unwrap()).unwrap();
        assert_eq!(seq["accounts"]["2"]["consoleKey"], true);
        assert_eq!(seq["accounts"]["2"]["alias"], "credits");
        assert!(seq["accounts"]["2"].get("kind").is_none());
        assert!(seq["accounts"]["1"].get("consoleKey").is_none());
        // Credentials are left exactly as they were.
        assert_eq!(
            store.read_account_credentials("2", "setup-token-2@token.local"),
            wrapped
        );
        assert_eq!(
            store.read_account_credentials("1", "alpha@example.com"),
            real_oauth
        );

        // Idempotent.
        assert_eq!(
            tag_console_keys_with_timeout(crate::locking::DEFAULT_TIMEOUT).unwrap(),
            0
        );
    }
}
