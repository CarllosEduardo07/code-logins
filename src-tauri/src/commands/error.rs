//! The error every command returns, and how the backend's own errors map to it.

use serde::Serialize;

use crate::login::LoginError;
use crate::switcher::SwitchError;

/// Errors cross the IPC boundary as a tagged object rather than a bare string,
/// so the UI can distinguish "nothing is set up yet" (show onboarding) from
/// "the network is down" (show stale data) from "something is genuinely wrong".
///
/// Every variant here is a structural signal the frontend is meant to branch
/// on directly (`err.kind`, or the `is*` accessors in `src/lib/api.ts`) —
/// never by inspecting `detail`. `detail` stays free text for humans and
/// logs; wording it differently must never change how the UI behaves. That
/// is the whole point of this enum being a closed, tagged set rather than a
/// single `String`: a rewording in `login.rs`/`switcher.rs` cannot silently
/// change what the UI does, because nothing in the UI reads those words.
#[derive(Debug, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    content = "detail"
)]
pub enum IpcError {
    /// No accounts are managed yet — the first-run screen, not an error state.
    NotConfigured,
    /// Usage could not be read. Any accompanying data is last-known.
    Unreachable(String),
    /// The credential store could not be read or written.
    Credential(String),
    /// A lock is held by another process (very likely Claude Code itself).
    Busy(String),
    /// The interactive login's terminal window closed before any credential
    /// appeared. The ordinary "the user changed their mind" outcome, not a
    /// failure — the UI must render nothing for this, not a banner.
    Cancelled,
    /// The interactive login did not complete within its time budget.
    TimedOut(String),
    /// Something the requested operation depends on is missing from this
    /// machine — today, specifically the `claude` binary not being on PATH.
    PrerequisiteMissing(String),
    /// No terminal emulator could be launched to run the interactive login
    /// (Linux only). The UI should fall back to the paste-a-token flow.
    NoTerminalAvailable(String),
    /// The login/credential being added is already registered under a
    /// different slot.
    AlreadyRegistered(String),
    /// Refused to disable the currently-active account — auto-switch would
    /// have nowhere valid to land.
    CannotDisableActive(String),
    /// Refused to remove the currently-active account — Claude Code would be
    /// left running on a login nothing manages. Switch away first.
    CannotRemoveActive(String),
    /// The request itself is invalid (an alias that is too long, an order
    /// that is not a permutation of the accounts, an environment that is not
    /// WSL). `detail` is a sentence fit to show the user.
    InvalidInput(String),
    /// The server proved this account's refresh-token lineage is dead.
    ReloginRequired(String),
    /// An interrupted switch could not be recovered automatically.
    RecoveryRequired(String),
    /// A settings editor tried to overwrite a newer canonical revision.
    SettingsConflict {
        expected_revision: u64,
        actual_revision: u64,
    },
    /// Anything else.
    Internal(String),
}

impl From<crate::settings::SettingsUpdateError> for IpcError {
    fn from(error: crate::settings::SettingsUpdateError) -> Self {
        match error {
            crate::settings::SettingsUpdateError::Conflict {
                expected_revision,
                actual_revision,
            } => Self::SettingsConflict {
                expected_revision,
                actual_revision,
            },
            other => Self::Internal(other.to_string()),
        }
    }
}

impl From<SwitchError> for IpcError {
    fn from(e: SwitchError) -> Self {
        // Map by meaning, not by convenience: the UI branches on these.
        // Listed exhaustively (no catch-all `_`) so a variant added to
        // `SwitchError` later is a compile error here, not a silent
        // `Internal`.
        match &e {
            SwitchError::NoAccountsManaged => IpcError::NotConfigured,
            SwitchError::Locking(_) | SwitchError::LiveStateLock(_) => {
                IpcError::Busy(e.to_string())
            }
            SwitchError::Transaction(_)
                if crate::switch_transaction::recovery_requirement().is_some() =>
            {
                IpcError::RecoveryRequired(e.to_string())
            }
            SwitchError::Transaction(
                crate::switch_transaction::TransactionError::RecoveryRequired,
            )
            | SwitchError::Transaction(
                crate::switch_transaction::TransactionError::RollbackIncomplete { .. },
            ) => IpcError::RecoveryRequired(e.to_string()),
            SwitchError::TargetGenerationChanged(_) => IpcError::Busy(e.to_string()),
            SwitchError::Refresh(crate::oauth_refresh::RefreshCoordinatorError::Lease(_)) => {
                IpcError::Busy(e.to_string())
            }
            SwitchError::Refresh(
                crate::oauth_refresh::RefreshCoordinatorError::ReloginRequired,
            ) => IpcError::ReloginRequired(e.to_string()),
            SwitchError::Refresh(
                crate::oauth_refresh::RefreshCoordinatorError::RefreshFailed(_)
                | crate::oauth_refresh::RefreshCoordinatorError::Usage(_),
            ) => IpcError::Unreachable(e.to_string()),
            // Credential-store problems: the store itself is unreadable,
            // missing, empty, or otherwise not trustworthy — as distinct
            // from a business-rule refusal below, where the store is fine
            // and the requested mutation just isn't valid right now.
            // `RemovedWithLeftovers` belongs here too: the account is already
            // out of the registry, and what failed is deleting its files.
            SwitchError::Credential(_)
            | SwitchError::Transaction(
                crate::switch_transaction::TransactionError::Credential(_)
                | crate::switch_transaction::TransactionError::CredentialRead
                | crate::switch_transaction::TransactionError::EmptyActiveCredential,
            )
            | SwitchError::CredentialRead
            | SwitchError::NoStoredCredentials(_)
            | SwitchError::NoStoredConfig(_)
            | SwitchError::InvalidBackupConfig(_)
            | SwitchError::EmptyActiveCredential(_)
            | SwitchError::Stash(_)
            | SwitchError::NoLiveCredential
            | SwitchError::InvalidCredential(_)
            | SwitchError::RemovedWithLeftovers(..)
            | SwitchError::Refresh(
                crate::oauth_refresh::RefreshCoordinatorError::Missing
                | crate::oauth_refresh::RefreshCoordinatorError::PersistenceFailed(_)
                | crate::oauth_refresh::RefreshCoordinatorError::InvalidCredential,
            ) => IpcError::Credential(e.to_string()),
            // Business-rule refusals: the requested mutation is invalid
            // given the current state, not an I/O or credential-store
            // failure. Each gets its own structural kind so the UI can
            // branch without reading the message.
            SwitchError::AlreadyRegistered(_) => IpcError::AlreadyRegistered(e.to_string()),
            SwitchError::CannotDisableActive(_) => IpcError::CannotDisableActive(e.to_string()),
            SwitchError::CannotRemoveActive(_) => IpcError::CannotRemoveActive(e.to_string()),
            SwitchError::InvalidInput(_) => IpcError::InvalidInput(e.to_string()),
            // Malformed user input (an obviously-bad pasted token) and
            // everything else genuinely uncategorized fall to `Internal` —
            // the UI still gets the full, specific message via `e.to_string()`.
            SwitchError::UnknownAccount(_)
            | SwitchError::InvalidToken(_)
            | SwitchError::Transaction(_)
            | SwitchError::Io(_)
            | SwitchError::Json(_) => IpcError::Internal(e.to_string()),
        }
    }
}

/// Maps [`login::LoginError`] to [`IpcError`] by meaning, not convenience —
/// the UI (`describeInteractiveLoginError` in `src/App.tsx`) branches on the
/// tagged `kind` alone, never on `detail` text:
///
/// - [`LoginError::Cancelled`] → [`IpcError::Cancelled`] — the ordinary
///   "closed the terminal without logging in" outcome, not a failure. The UI
///   checks `err.isCancelled` and returns `null` (render nothing) for this
///   one specifically. Rewording `LoginError::Cancelled`'s `Display` text can
///   never affect this again, because the UI never reads it.
/// - [`LoginError::TimedOut`] → [`IpcError::TimedOut`].
/// - [`LoginError::ClaudeNotInstalled`] → [`IpcError::PrerequisiteMissing`] —
///   the `claude` binary isn't on PATH.
/// - [`LoginError::NoTerminalAvailable`] → [`IpcError::NoTerminalAvailable`]
///   — lets the UI point the user at the "Add token" fallback for this one
///   specifically.
/// - [`LoginError::BadCredential`] — a credential landed but did not
///   validate, which is a credential-store problem rather than a generic
///   internal failure, so this maps to `IpcError::Credential` (matching how
///   [`SwitchError::NoLiveCredential`] etc. are already categorized above).
///   The wrapped `&'static str` is fixed and content-free by construction
///   (see `LoginError::BadCredential`'s own doc comment), so this can never
///   leak the credential blob.
/// - [`LoginError::Io`] — a filesystem/process-spawn failure unrelated to the
///   login flow itself; `Internal`, same as every uncategorized `SwitchError`.
///
/// Listed exhaustively (no catch-all `_`) so a variant added to `LoginError`
/// later is a compile error here, not a silent `Internal`.
///
/// The credential blob itself is never part of any [`LoginError`] variant (see
/// `login.rs`'s "never logged" rule), so no arm here can ever surface it.
impl From<LoginError> for IpcError {
    fn from(e: LoginError) -> Self {
        match &e {
            LoginError::Cancelled => IpcError::Cancelled,
            LoginError::TimedOut => IpcError::TimedOut(e.to_string()),
            LoginError::ClaudeNotInstalled(_) => IpcError::PrerequisiteMissing(e.to_string()),
            LoginError::NoTerminalAvailable => IpcError::NoTerminalAvailable(e.to_string()),
            LoginError::BadCredential(_) => IpcError::Credential(e.to_string()),
            LoginError::Io(_) => IpcError::Internal(e.to_string()),
        }
    }
}

pub(super) type IpcResult<T> = Result<T, IpcError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_accounts_maps_to_not_configured_not_an_error() {
        // The first-run screen depends on this distinction: an unconfigured
        // machine is a normal state, not a failure to report.
        let mapped: IpcError = SwitchError::NoAccountsManaged.into();
        assert!(matches!(mapped, IpcError::NotConfigured));
    }

    #[test]
    fn ipc_errors_serialise_tagged_so_the_ui_can_branch() {
        let json = serde_json::to_string(&IpcError::NotConfigured).unwrap();
        assert!(json.contains("notConfigured"), "got {json}");

        let json = serde_json::to_string(&IpcError::Busy("locked".into())).unwrap();
        assert!(
            json.contains("busy") && json.contains("locked"),
            "got {json}"
        );
    }

    // -- LoginError -> IpcError mapping ---------------------------------------
    //
    // The UI (`describeInteractiveLoginError` in `src/App.tsx`) branches on
    // the tagged `kind` alone — these tests pin that structural contract,
    // not any message wording.

    #[test]
    fn login_cancelled_maps_to_cancelled_kind_specifically() {
        // This is the one regression that is silent and user-visible: if a
        // cancelled login stopped mapping to `Cancelled`, closing the
        // terminal would start rendering as an alarming failure instead of
        // quietly returning to rest.
        let mapped: IpcError = LoginError::Cancelled.into();
        assert!(matches!(mapped, IpcError::Cancelled), "got {mapped:?}");

        let json = serde_json::to_string(&mapped).unwrap();
        assert!(json.contains("cancelled"), "got {json}");
    }

    #[test]
    fn login_timed_out_maps_to_timed_out_kind_not_cancelled() {
        let mapped: IpcError = LoginError::TimedOut.into();
        assert!(matches!(mapped, IpcError::TimedOut(_)), "got {mapped:?}");
        assert!(!matches!(mapped, IpcError::Cancelled));

        let json = serde_json::to_string(&mapped).unwrap();
        assert!(json.contains("timedOut"), "got {json}");
    }

    #[test]
    fn login_claude_not_installed_maps_to_prerequisite_missing() {
        let mapped: IpcError = LoginError::ClaudeNotInstalled(Default::default()).into();
        assert!(
            matches!(mapped, IpcError::PrerequisiteMissing(_)),
            "got {mapped:?}"
        );

        let json = serde_json::to_string(&mapped).unwrap();
        assert!(json.contains("prerequisiteMissing"), "got {json}");
    }

    /// The whole point of giving `ClaudeNotInstalled` a payload: the actionable
    /// part of the message has to survive all the way to the frontend, which
    /// renders `detail` verbatim.
    #[test]
    fn login_claude_not_installed_detail_names_the_override_env_var() {
        let mapped: IpcError = LoginError::ClaudeNotInstalled(Default::default()).into();
        let json = serde_json::to_string(&mapped).unwrap();
        assert!(
            json.contains(crate::claude_cli::OVERRIDE_ENV),
            "detail should tell the user how to point the app at their install; got {json}"
        );
    }

    #[test]
    fn login_no_terminal_available_maps_to_its_own_kind_for_the_add_token_fallback() {
        let mapped: IpcError = LoginError::NoTerminalAvailable.into();
        assert!(
            matches!(mapped, IpcError::NoTerminalAvailable(_)),
            "got {mapped:?}"
        );

        let json = serde_json::to_string(&mapped).unwrap();
        assert!(json.contains("noTerminalAvailable"), "got {json}");
    }

    #[test]
    fn login_bad_credential_maps_to_credential_kind_and_stays_content_free() {
        let mapped: IpcError =
            LoginError::BadCredential("credential file did not contain a usable access token")
                .into();
        match mapped {
            IpcError::Credential(msg) => {
                assert!(msg.contains("could not be validated"), "got {msg}");
                assert!(
                    !msg.contains("accessToken\":\""),
                    "must never echo raw credential bytes"
                );
            }
            other => panic!("expected Credential, got {other:?}"),
        }
    }

    #[test]
    fn login_io_error_maps_to_internal() {
        let mapped: IpcError = LoginError::Io(std::io::Error::other("spawn failed")).into();
        assert!(matches!(mapped, IpcError::Internal(_)));
    }

    // -- SwitchError -> IpcError mapping (business-rule refusals) ------------

    #[test]
    fn switch_already_registered_maps_to_its_own_kind() {
        let mapped: IpcError = SwitchError::AlreadyRegistered("1".to_string()).into();
        assert!(
            matches!(mapped, IpcError::AlreadyRegistered(_)),
            "got {mapped:?}"
        );

        let json = serde_json::to_string(&mapped).unwrap();
        assert!(json.contains("alreadyRegistered"), "got {json}");
    }

    #[test]
    fn switch_cannot_disable_active_maps_to_its_own_kind() {
        let mapped: IpcError = SwitchError::CannotDisableActive("1".to_string()).into();
        assert!(
            matches!(mapped, IpcError::CannotDisableActive(_)),
            "got {mapped:?}"
        );

        let json = serde_json::to_string(&mapped).unwrap();
        assert!(json.contains("cannotDisableActive"), "got {json}");
    }

    #[test]
    fn switch_cannot_remove_active_maps_to_its_own_kind() {
        let mapped: IpcError = SwitchError::CannotRemoveActive("1".to_string()).into();
        assert!(
            matches!(mapped, IpcError::CannotRemoveActive(_)),
            "got {mapped:?}"
        );

        let json = serde_json::to_string(&mapped).unwrap();
        assert!(json.contains("cannotRemoveActive"), "got {json}");
    }

    #[test]
    fn switch_invalid_input_maps_to_its_own_kind_with_the_sentence_as_detail() {
        let mapped: IpcError = SwitchError::InvalidInput("too long".to_string()).into();
        assert_eq!(
            serde_json::to_value(mapped).unwrap(),
            serde_json::json!({ "kind": "invalidInput", "detail": "too long" })
        );
    }

    #[test]
    fn a_removal_that_left_files_behind_is_a_credential_error() {
        let mapped: IpcError =
            SwitchError::RemovedWithLeftovers("2".to_string(), "disk busy".to_string()).into();
        match mapped {
            IpcError::Credential(detail) => {
                assert!(detail.contains("was removed"), "got {detail}");
                assert!(detail.contains("disk busy"), "got {detail}");
            }
            other => panic!("expected Credential, got {other:?}"),
        }
    }

    #[test]
    fn switch_locking_maps_to_busy() {
        let underlying = crate::locking::LockingError::Timeout {
            path: std::path::PathBuf::from("/tmp/lock"),
        };
        let mapped: IpcError = SwitchError::Locking(underlying).into();
        assert!(matches!(mapped, IpcError::Busy(_)), "got {mapped:?}");
    }

    #[test]
    fn manual_relogin_required_is_a_structured_ipc_error() {
        let mapped: IpcError =
            SwitchError::Refresh(crate::oauth_refresh::RefreshCoordinatorError::ReloginRequired)
                .into();
        assert!(matches!(mapped, IpcError::ReloginRequired(_)));
        assert_eq!(
            serde_json::to_value(mapped).unwrap(),
            serde_json::json!({
                "kind": "reloginRequired",
                "detail": "account requires re-login"
            })
        );
    }

    #[test]
    fn pending_switch_recovery_is_a_structured_ipc_error() {
        let mapped: IpcError =
            SwitchError::Transaction(crate::switch_transaction::TransactionError::RecoveryRequired)
                .into();
        assert!(matches!(mapped, IpcError::RecoveryRequired(_)));
        assert_eq!(
            serde_json::to_value(mapped).unwrap(),
            serde_json::json!({
                "kind": "recoveryRequired",
                "detail": "another switch transaction requires recovery"
            })
        );
    }

    #[test]
    fn switch_credential_store_problems_map_to_credential_kind() {
        for e in [
            SwitchError::Credential(crate::credentials::CredentialError::Write(
                "disk full".to_string(),
            )),
            SwitchError::CredentialRead,
            SwitchError::NoStoredCredentials("1".to_string()),
            SwitchError::NoStoredConfig("1".to_string()),
            SwitchError::InvalidBackupConfig("1".to_string()),
            SwitchError::EmptyActiveCredential("1".to_string()),
            SwitchError::Stash("write failed".to_string()),
            SwitchError::NoLiveCredential,
            SwitchError::InvalidCredential("bad json".to_string()),
        ] {
            let mapped: IpcError = e.into();
            assert!(matches!(mapped, IpcError::Credential(_)), "got {mapped:?}");
        }
    }

    #[test]
    fn switch_uncategorized_variants_map_to_internal() {
        for e in [
            SwitchError::UnknownAccount("99".to_string()),
            SwitchError::InvalidToken("token is empty".to_string()),
        ] {
            let mapped: IpcError = e.into();
            assert!(matches!(mapped, IpcError::Internal(_)), "got {mapped:?}");
        }
    }
}
