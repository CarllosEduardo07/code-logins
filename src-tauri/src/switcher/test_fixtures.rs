//! Setup shared by the tests of this module's files.

use std::path::Path;

use serde_json::Value;
use tempfile::TempDir;

use super::accounts::read_accounts;
use super::registry::{account_config_path, accounts_file, GuiStoreHost};
use crate::credentials::CredentialStore;
use crate::model::{Account, Usage, UsageStatus, UsageWindow};
use crate::oauth;
use crate::oauth_refresh::AccountIdentity;
use crate::paths;
use crate::test_support::{env_lock, EnvGuard, StoreRootGuard};

pub(super) fn switchable_account(number: u32, pct: Option<f64>) -> Account {
    let usage = pct.map(|p| Usage {
        spend: None,
        open_spend: None,
        unread: None,
        five_hour: None,
        seven_day: Some(UsageWindow {
            pct: p,
            ..Default::default()
        }),
        scoped: None,
    });
    Account {
        number,
        email: format!("acct{number}@example.com"),
        active: false,
        usage_status: if pct.is_some() {
            UsageStatus::Ok
        } else {
            UsageStatus::Unknown
        },
        usage,
        ..Default::default()
    }
}

pub(super) fn active_account(number: u32) -> Account {
    Account {
        number,
        email: format!("acct{number}@example.com"),
        active: true,
        usage_status: UsageStatus::Ok,
        ..Default::default()
    }
}

// `_lock` is declared LAST: struct fields drop in declaration order, and
// this must be the last thing released — after every env var this guard
// protects has been restored — or another thread could start mutating
// HOME/CLAUDE_CONFIG_DIR while this scope's `EnvGuard`s are still being
// torn down.
pub(super) struct TestEnv {
    _home: EnvGuard,
    _userprofile: EnvGuard,
    _config: EnvGuard,
    _xdg: EnvGuard,
    _wsl_distro: EnvGuard,
    _store_root: StoreRootGuard,
    _home_dir: TempDir,
    _config_dir: TempDir,
    _store_root_dir: TempDir,
    _lock: std::sync::MutexGuard<'static, ()>,
}

/// Redirect every path this module touches (OUR vault via
/// `paths::backup_root`, `global_config_path`, `credentials_path`,
/// `claude_config_home`) into fresh temp directories, isolated from the
/// real machine.
///
/// `XDG_DATA_HOME` and `WSL_DISTRO_NAME` are pinned too: both can steer
/// path resolution away from the temp `HOME` on Linux, and CI runners set
/// them.
///
/// Serialized on `crate::test_support::ENV_LOCK`, the single crate-wide
/// lock shared with `paths.rs` and `credentials.rs`, so this module's
/// env-touching tests cannot race a different module's under the default
/// parallel `cargo test` runner.
pub(super) fn setup_env() -> TestEnv {
    let lock = env_lock();
    let home_dir = TempDir::new().unwrap();
    let config_dir = TempDir::new().unwrap();
    let store_root_dir = TempDir::new().unwrap();
    // HOME (unix) and USERPROFILE (windows) both drive `paths::home_dir`;
    // setting both is harmless on every platform.
    let home_guard = EnvGuard::set("HOME", home_dir.path().to_str().unwrap());
    let userprofile_guard = EnvGuard::set("USERPROFILE", home_dir.path().to_str().unwrap());
    let config_guard = EnvGuard::set("CLAUDE_CONFIG_DIR", config_dir.path().to_str().unwrap());
    let xdg_guard = EnvGuard::unset("XDG_DATA_HOME");
    let wsl_guard = EnvGuard::unset("WSL_DISTRO_NAME");
    // `paths::backup_root()` (OUR vault) is redirected via the test-only
    // override rather than an env var — see `StoreRootGuard`'s doc for
    // why it can't reuse the production `set_store_root` OnceLock.
    let store_root_guard = StoreRootGuard::set(store_root_dir.path().to_path_buf());
    TestEnv {
        _home: home_guard,
        _userprofile: userprofile_guard,
        _config: config_guard,
        _xdg: xdg_guard,
        _wsl_distro: wsl_guard,
        _store_root: store_root_guard,
        _home_dir: home_dir,
        _config_dir: config_dir,
        _store_root_dir: store_root_dir,
        _lock: lock,
    }
}

pub(super) fn write_json_file(path: &Path, value: &Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

/// Seed a two-account registry: Account-1 (alpha) is live and active,
/// Account-2 (bravo) has a valid stored backup and is the switch target.
pub(super) fn seed_two_accounts() {
    let seq = serde_json::json!({
        "activeAccountNumber": 1,
        "lastUpdated": "2026-01-01T00:00:00Z",
        "sequence": [1, 2],
        "accounts": {
            "1": {"email": "alpha@example.com", "organizationUuid": "org-1", "organizationName": "Alpha"},
            "2": {"email": "bravo@example.com", "organizationUuid": "org-2", "organizationName": "Bravo"}
        }
    });
    write_json_file(&accounts_file(), &seq);

    let mut store = CredentialStore::new(GuiStoreHost);
    store
        .write_account_credentials("2", "bravo@example.com", "target-creds-2")
        .unwrap();
    write_json_file(
        &account_config_path("2", "bravo@example.com"),
        &serde_json::json!({"oauthAccount": {"emailAddress": "bravo@example.com", "organizationUuid": "org-2"}}),
    );

    write_json_file(
        &paths::global_config_path(),
        &serde_json::json!({
            "oauthAccount": {"emailAddress": "alpha@example.com", "organizationUuid": "org-1"},
            "someLocalSetting": true
        }),
    );
    std::fs::create_dir_all(paths::claude_config_home()).unwrap();
    std::fs::write(
        paths::credentials_path(),
        "original-active-creds-for-account-1",
    )
    .unwrap();
}

pub(super) fn bravo_target() -> Account {
    Account {
        number: 2,
        email: "bravo@example.com".to_string(),
        ..Default::default()
    }
}

pub(super) fn bravo_identity() -> AccountIdentity {
    let account = read_accounts()
        .unwrap()
        .into_iter()
        .find(|account| account.number == 2)
        .unwrap();
    AccountIdentity {
        number: "2".to_string(),
        email: account.email.clone(),
        stable_key: account.stable_key(),
    }
}

pub(super) fn oauth_creds_json(refresh_token: &str, access_token: &str) -> String {
    serde_json::json!({
        "claudeAiOauth": {
            "accessToken": access_token,
            "refreshToken": refresh_token,
            "scopes": ["user:inference"],
        }
    })
    .to_string()
}

pub(super) fn expiring_oauth_creds_json(
    refresh_token: &str,
    access_token: &str,
    expires_at: f64,
) -> String {
    serde_json::json!({
        "claudeAiOauth": {
            "accessToken": access_token,
            "refreshToken": refresh_token,
            "expiresAt": expires_at,
            "scopes": ["user:inference"],
        }
    })
    .to_string()
}

pub(super) fn no_identity(_access_token: &str) -> Option<oauth::TokenAccount> {
    None
}
