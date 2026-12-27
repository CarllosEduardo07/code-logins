//! Mutating commands. These change which login Claude Code will use. Never call
//! from a poller.

use tauri::Manager;

use super::error::{IpcError, IpcResult};
use super::read_only::snapshot_uncached;
use super::state::AppState;
use super::support::{off_runtime, refuse_if_recovery_required};
use crate::login;
use crate::model::{Environment, Snapshot};
use crate::switcher::{self, SwitchError};

/// Switch the live login to `account_number`.
///
/// Explicitly user-initiated. Takes the credential lock for the whole mutation
/// and backs up the outgoing login before writing anything about the target, so
/// a crash mid-switch cannot lose an account.
///
/// Paints the tray's [`crate::tray::State::Switching`] icon before touching
/// any credential, then [`crate::poller::publish_snapshot`]s the fresh result
/// once the swap has landed — otherwise the tray and the popover would both
/// keep showing the pre-switch state until the poller's next tick, which on
/// the adaptive cadence can be minutes away.
#[tauri::command]
pub async fn switch_account(app: tauri::AppHandle, account_number: u32) -> IpcResult<Snapshot> {
    switch_account_for(&app, account_number).await
}

/// Body of [`switch_account`], shared with the tray menu's account rows so
/// both paths take exactly the same guards and publish the same way.
pub async fn switch_account_for(
    app: &tauri::AppHandle,
    account_number: u32,
) -> IpcResult<Snapshot> {
    let state = app.state::<AppState>();
    refuse_if_recovery_required()?;
    let accounts = switcher::read_accounts()?;
    let target = accounts
        .iter()
        .find(|a| a.number == account_number)
        .ok_or_else(|| IpcError::Internal(format!("no account in slot {account_number}")))?;

    // Show the switch in flight before mutating anything, so a slow swap
    // doesn't leave the tray sitting on the outgoing account's stale number.
    crate::poller::publish_switching(app);

    switcher::switch_to(target).await?;

    // Bypass the cache: it holds the pre-switch state by definition, and
    // showing the user the state from before their own action is a lie.
    let snap = snapshot_uncached(&state).await?;

    // The credential change already succeeded above; publish_snapshot never
    // fails the caller, so a tray/emit hiccup here can't misreport this
    // switch as failed.
    crate::poller::publish_snapshot(app, &snap);
    Ok(snap)
}

/// Register the currently active Claude Code login as a new managed slot.
///
/// The user is expected to have logged in with Claude Code normally first —
/// this call takes no credentials of its own, it only captures whatever is
/// live right now. An account that is already here gets its saved login
/// refreshed. Refuses if nothing is live, or if the login isn't the account
/// Claude Code's settings name ([`IpcError::Credential`]).
#[tauri::command]
pub async fn add_current_account(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    alias: Option<String>,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    switcher::add_current_account(alias.as_deref())?;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Open an isolated, visible terminal running `claude auth login`, wait for
/// the user to complete the browser OAuth round trip, and register the
/// captured credential as a new managed slot.
///
/// Unlike [`add_current_account`], this takes no dependency on anything
/// already live on this machine — [`login::interactive_login`] runs the whole
/// flow against a throwaway `CLAUDE_CONFIG_DIR`, so the user's existing
/// active login (if any) is never read, never touched, and never at risk.
/// [`switcher::add_oauth_credential`] then registers the captured blob
/// exactly like [`add_current_account`] registers a live login — same
/// identity-based duplicate detection — except it never activates the new
/// slot (the user is adding an account, not switching to it) and never
/// writes anything to the live credential/config.
///
/// Failure modes the UI is expected to branch on (see the
/// `From<login::LoginError> for IpcError` impl above for the full mapping):
/// a closed terminal (calm, not an error), a 10-minute timeout, `claude` not
/// on PATH, no terminal emulator available (Linux only — the UI falls back
/// to [`add_token`] here), a credential that landed but didn't validate, or
/// the resulting account already being registered.
///
/// Always returns a freshly-read [`Snapshot`] via [`snapshot_uncached`] — the
/// cache predates this call's own effect by definition, so serving it would
/// show the user the state from before their own sign-in.
#[tauri::command]
pub async fn interactive_login(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    alias: Option<String>,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    // Before the browser round trip: a refusal after it would throw the new
    // login away.
    switcher::check_alias(alias.as_deref())?;
    let setting = state
        .settings
        .snapshot()
        .settings
        .claude_binary_path
        .clone()
        .map(std::path::PathBuf::from);
    let outcome = login::interactive_login(setting).await?;
    refuse_if_recovery_required()?;
    switcher::add_oauth_credential(
        &outcome.credentials,
        outcome.email.as_deref(),
        alias.as_deref(),
    )?;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Re-authenticate one existing slot without creating a duplicate account.
/// The login runs in the same isolated temporary config used by
/// [`interactive_login`]; the captured identity must match `account_number`
/// before the backend writes any credential bytes.
#[tauri::command]
pub async fn relogin_account(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    account_number: u32,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    let setting = state
        .settings
        .snapshot()
        .settings
        .claude_binary_path
        .clone()
        .map(std::path::PathBuf::from);
    let outcome = login::interactive_login(setting).await?;
    refuse_if_recovery_required()?;
    switcher::replace_oauth_credential(
        account_number,
        &outcome.credentials,
        outcome.uuid.as_deref(),
        outcome.email.as_deref(),
        outcome.organization_uuid.as_deref(),
    )?;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Register a setup-token or managed API key as a new slot.
///
/// Useful without any prior Claude Code login on this machine. The token kind
/// (managed API key vs OAuth setup-token) is auto-detected; an omitted
/// `email` gets a synthesized `setup-token-{slot}@token.local` /
/// `api-key-{slot}@token.local` address, matching the CLI's own convention.
/// An obviously malformed token is rejected before the credential lock is
/// even taken.
#[tauri::command]
pub async fn add_token(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    token: String,
    email: Option<String>,
    alias: Option<String>,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    switcher::add_token(&token, email.as_deref(), alias.as_deref())?;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Hold an account out of, or return it to, automatic switch rotation.
///
/// The account stays managed and remains a valid explicit switch target
/// either way — this only affects auto-switch and the usage-aware
/// strategies. Refuses to disable the currently active account: that would
/// leave auto-switch with no valid home to land on next.
#[tauri::command]
pub async fn set_account_enabled(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    account_number: u32,
    enabled: bool,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    switcher::set_account_enabled(account_number, enabled)?;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Set (or, with `None`/blank, clear) an account's display alias.
///
/// Trimmed; longer than [`switcher::MAX_ALIAS_CHARS`] characters is
/// [`IpcError::InvalidInput`].
#[tauri::command]
pub async fn set_account_alias(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    account_number: u32,
    alias: Option<String>,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    let task = move || switcher::set_account_alias(account_number, alias.as_deref());
    off_runtime(task).await??;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Before an update is installed: the Windows installer ends the app without
/// warning, so no login may be mid-renewal. `false` undoes it after a failure.
#[tauri::command]
pub async fn hold_renewals(hold: bool) -> IpcResult<()> {
    if !hold {
        crate::oauth_refresh::allow_renewals();
    } else if crate::oauth_refresh::stop_new_renewals() {
        let wait = crate::oauth_refresh::RENEWAL_WAIT;
        off_runtime(move || crate::oauth_refresh::wait_for_renewals(wait)).await?;
    }
    Ok(())
}

/// Set (1 to 5) or, with `None`, clear an account's colour.
#[tauri::command]
pub async fn set_account_colour(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    account_number: u32,
    colour: Option<u8>,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    let task = move || switcher::set_account_colour(account_number, colour);
    off_runtime(task).await??;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Set or clear an API account's monthly limit and prepaid balance.
#[tauri::command]
pub async fn set_billing_limits(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    account_number: u32,
    monthly_limit_usd: Option<f64>,
    prepaid_balance_usd: Option<f64>,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    let task = move || {
        switcher::set_billing_limits(account_number, monthly_limit_usd, prepaid_balance_usd)
    };
    off_runtime(task).await??;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Save (or, with `None`, forget) the Admin key an API account's spend is read
/// with. A key is checked with one cost-report read before it is kept.
#[tauri::command]
pub async fn set_billing_key(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    account_number: u32,
    key: Option<String>,
) -> IpcResult<Snapshot> {
    let accounts = off_runtime(switcher::read_accounts).await??;
    let account = accounts
        .into_iter()
        .find(|a| a.number == account_number)
        .ok_or_else(|| IpcError::InvalidInput(format!("no account {account_number}")))?;
    if !account.is_pay_as_you_go() {
        return Err(IpcError::InvalidInput(
            "only API-key accounts read spend with an Admin key".to_string(),
        ));
    }
    let key = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    if let Some(key) = &key {
        if !key.starts_with("sk-ant-") {
            return Err(IpcError::InvalidInput(
                "expected an Admin key starting with \"sk-ant-admin\"".to_string(),
            ));
        }
        crate::billing::verify_admin_key(key)
            .await
            .map_err(|error| {
                IpcError::InvalidInput(format!("that key can't read spend: {error}"))
            })?;
    }
    crate::billing::write_admin_key(&account.stable_key(), key.as_deref())
        .map_err(IpcError::Credential)?;
    crate::billing::refresh(std::slice::from_ref(&account)).await;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Re-read spend for every API account now.
#[tauri::command]
pub async fn refresh_billing(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> IpcResult<Snapshot> {
    let accounts = off_runtime(switcher::read_accounts).await??;
    crate::billing::refresh(&accounts).await;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Stop managing an account and delete its stored credential and config.
///
/// Refuses the active account ([`IpcError::CannotRemoveActive`]). The
/// registry is rewritten before any file is deleted; if a file then cannot be
/// deleted the account is still gone, the fresh state is published anyway,
/// and the error ([`IpcError::Credential`]) says the files remain.
#[tauri::command]
pub async fn remove_account(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    account_number: u32,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    let task = move || switcher::remove_account(account_number);
    if let Err(error) = off_runtime(task).await? {
        if matches!(error, SwitchError::RemovedWithLeftovers(..)) {
            // The registry did change: show that before reporting the rest.
            if let Ok(snap) = snapshot_uncached(&state).await {
                crate::poller::publish_snapshot(&app, &snap);
            }
        }
        return Err(error.into());
    }
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Replace the rotation order. `order` must list every account number
/// exactly once ([`IpcError::InvalidInput`] otherwise). Both the account list
/// and the "next available" strategy follow it.
#[tauri::command]
pub async fn reorder_accounts(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    order: Vec<u32>,
) -> IpcResult<Snapshot> {
    refuse_if_recovery_required()?;
    let task = move || switcher::reorder_accounts(&order);
    off_runtime(task).await??;
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

/// Start a sleeping WSL distro and re-read whether it holds Claude Code
/// credentials, then return a fresh snapshot.
///
/// **User-initiated only** — this boots a Linux VM, which no polling path is
/// ever allowed to do (see [`crate::wsl::wake_and_read`]). `env_id` is the
/// `wsl:{name}` id from the snapshot; anything else, a distro that is not
/// detected, or any platform other than Windows is [`IpcError::InvalidInput`].
#[tauri::command]
pub async fn wake_environment(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
    env_id: String,
) -> IpcResult<Snapshot> {
    if !cfg!(target_os = "windows") {
        return Err(IpcError::InvalidInput(
            "WSL is only available on Windows".to_string(),
        ));
    }
    let Some(name) = env_id.strip_prefix("wsl:").map(str::to_string) else {
        return Err(IpcError::InvalidInput(format!(
            "{env_id} is not a WSL environment"
        )));
    };
    let found = off_runtime(move || wake_distro(&name)).await??;
    log::info!("woke {env_id}; Claude Code credentials found: {found}");
    let snap = snapshot_uncached(&state).await?;
    crate::poller::publish_snapshot(&app, &snap);
    Ok(snap)
}

fn is_wsl_named(env: &Environment, name: &str) -> bool {
    env.kind == crate::model::EnvKind::Wsl && env.id.strip_prefix("wsl:") == Some(name)
}

/// Blocking body of [`wake_environment`]: confirm `name` is a detected
/// distro, then wake it.
fn wake_distro(name: &str) -> IpcResult<bool> {
    let environments = crate::wsl::detect_environments();
    if !environments.iter().any(|env| is_wsl_named(env, name)) {
        return Err(IpcError::InvalidInput(format!(
            "no WSL distro named {name} was found"
        )));
    }
    crate::wsl::wake_and_read(name).map_err(|error| match &error {
        crate::wsl::WslError::Unsupported => IpcError::InvalidInput(error.to_string()),
        crate::wsl::WslError::Spawn { .. } => IpcError::Internal(error.to_string()),
    })
}
