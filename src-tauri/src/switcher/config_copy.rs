//! The saved copy of `~/.claude.json` each account has in the vault.
//!
//! A switch and a link read only `oauthAccount` back from it. The rest of
//! Claude Code's file (project history, MCP secrets, an API key) is never
//! copied: the vault would keep it in the clear.

use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value};

use super::error::SwitchError;
use super::registry::{atomic_write, refuse_pending_recovery, vault_lock_path};
use crate::paths;

const KEPT: &str = "oauthAccount";

/// What a copy of `config` keeps. `None` when it is not a JSON object.
fn slimmed(config: &[u8]) -> Option<Map<String, Value>> {
    let Ok(Value::Object(mut config)) = serde_json::from_slice(config) else {
        return None;
    };
    let kept = config.shift_remove(KEPT);
    Some(
        kept.map(|account| (KEPT.to_string(), account))
            .into_iter()
            .collect(),
    )
}

/// Save the account named in Claude Code's own file as the copy at `path`.
/// A file that names no account leaves the copy as it was.
pub(crate) fn save_config_copy(path: &Path, live_config: &[u8]) -> std::io::Result<()> {
    match slimmed(live_config) {
        Some(copy) if !copy.is_empty() => {
            atomic_write(path, Value::Object(copy).to_string().as_bytes())
        }
        _ => {
            log::warn!("Claude Code's settings name no account; keeping the saved copy");
            Ok(())
        }
    }
}

/// Cut every saved copy an earlier version wrote in full down to what is read
/// back. Best-effort, run once at startup; returns how many were cut. A copy
/// that is not a JSON object stays as it is.
pub fn slim_config_copies() -> Result<usize, SwitchError> {
    slim_config_copies_with_timeout(crate::locking::DEFAULT_TIMEOUT)
}

fn slim_config_copies_with_timeout(timeout: Duration) -> Result<usize, SwitchError> {
    let _lock = crate::locking::acquire_or_err(vault_lock_path(), timeout)?;
    refuse_pending_recovery()?;

    let Ok(files) = std::fs::read_dir(paths::backup_root().join("configs")) else {
        return Ok(0);
    };
    let mut cut = 0;
    for file in files.flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        if !(name.starts_with(".claude-config-") && name.ends_with(".json")) {
            continue;
        }
        let Ok(copy) = std::fs::read(file.path()) else {
            continue;
        };
        let Some(slim) = slimmed(&copy) else {
            log::warn!("an account's saved settings can't be read; left as they are");
            continue;
        };
        let already_slim = serde_json::from_slice::<Map<String, Value>>(&copy)
            .is_ok_and(|copy| copy.len() == slim.len());
        if already_slim {
            continue;
        }
        match atomic_write(&file.path(), Value::Object(slim).to_string().as_bytes()) {
            Ok(()) => cut += 1,
            Err(error) => log::warn!("could not cut an account's saved settings: {error}"),
        }
    }
    Ok(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::switcher::registry::{account_config_path, read_account_config};
    use crate::switcher::test_fixtures::{seed_two_accounts, setup_env, write_json_file};

    #[test]
    fn existing_full_copies_are_cut_once_and_the_account_stays() {
        let _env = setup_env();
        seed_two_accounts();
        let account = serde_json::json!({
            "zeta": 1, "emailAddress": "alpha@example.com", "organizationUuid": "org-1"
        });
        let path = account_config_path("1", "alpha@example.com");
        write_json_file(
            &path,
            &serde_json::json!({
                "projects": {"C:/work": {"history": ["private"]}},
                "mcpServers": {"x": {"env": {"TOKEN": "mcp-secret"}}},
                "oauthAccount": account,
                "primaryApiKey": "sk-ant-api03-secret"
            }),
        );
        let bravo = account_config_path("2", "bravo@example.com");
        let bravo_before = std::fs::read(&bravo).unwrap();
        let live_before = std::fs::read(paths::global_config_path()).unwrap();

        assert_eq!(slim_config_copies().unwrap(), 1);

        let copy = read_account_config("1", "alpha@example.com").unwrap();
        assert_eq!(
            copy,
            serde_json::json!({"oauthAccount": account}).to_string()
        );
        assert_eq!(std::fs::read(&bravo).unwrap(), bravo_before);
        assert_eq!(
            std::fs::read(paths::global_config_path()).unwrap(),
            live_before
        );
        assert_eq!(slim_config_copies().unwrap(), 0);
    }

    #[test]
    fn a_copy_that_does_not_parse_and_other_files_stay() {
        let _env = setup_env();
        let configs = paths::backup_root().join("configs");
        std::fs::create_dir_all(&configs).unwrap();
        for (name, text) in [
            (".claude-config-1-a@example.com.json", r#"{"projects": {"#),
            (".claude-config-2-b@example.com.json", "[1]"),
            ("notes.json", r#"{"projects": {}}"#),
        ] {
            std::fs::write(configs.join(name), text).unwrap();
        }

        assert_eq!(slim_config_copies().unwrap(), 0);

        let kept = std::fs::read_to_string(configs.join(".claude-config-1-a@example.com.json"));
        assert_eq!(kept.unwrap(), r#"{"projects": {"#);
        let other = std::fs::read_to_string(configs.join("notes.json")).unwrap();
        assert_eq!(other, r#"{"projects": {}}"#);
    }

    #[test]
    fn a_config_that_names_no_account_keeps_the_copy() {
        let _env = setup_env();
        seed_two_accounts();
        let path = account_config_path("2", "bravo@example.com");
        let before = std::fs::read(&path).unwrap();

        save_config_copy(&path, br#"{"projects": {}}"#).unwrap();
        save_config_copy(&path, b"not json").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}
