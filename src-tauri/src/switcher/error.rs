//! Everything that can go wrong on the switch path.

use crate::credentials::CredentialError;
use crate::oauth_refresh;

// ---------------------------------------------------------------------------
// Errors.
// ---------------------------------------------------------------------------

/// Errors from the switch path.
#[derive(Debug, thiserror::Error)]
pub enum SwitchError {
    #[error(transparent)]
    Locking(#[from] crate::locking::LockingError),

    #[error(transparent)]
    LiveStateLock(#[from] crate::switch_transaction::LiveStateLockError),

    #[error(transparent)]
    Transaction(#[from] crate::switch_transaction::TransactionError),

    #[error(transparent)]
    Credential(#[from] CredentialError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    Refresh(#[from] oauth_refresh::RefreshCoordinatorError),

    #[error("account {0}'s credential changed while activation was being validated")]
    TargetGenerationChanged(String),

    #[error("no accounts are managed yet")]
    NoAccountsManaged,

    #[error("account {0} does not exist")]
    UnknownAccount(String),

    #[error("could not read the active credential")]
    CredentialRead,

    #[error(
        "active credential for account {0} is empty (Keychain unreadable?); refusing to overwrite its backup"
    )]
    EmptyActiveCredential(String),

    #[error("account {0} has no stored credentials; re-add it")]
    NoStoredCredentials(String),

    #[error("account {0} has no stored config backup; re-add it")]
    NoStoredConfig(String),

    #[error("stored config backup for account {0} has no oauthAccount block")]
    InvalidBackupConfig(String),

    #[error("could not preserve the outgoing live credential: {0}")]
    Stash(String),

    #[error(
        "no active Claude Code login was found to add — log in with Claude Code first, then try again"
    )]
    NoLiveCredential,

    #[error(
        "this login is already registered as account {0}; refusing to create a duplicate slot"
    )]
    AlreadyRegistered(String),

    #[error("invalid token: {0}")]
    InvalidToken(String),

    #[error("invalid credential: {0}")]
    InvalidCredential(String),

    #[error(
        "account {0} is the active account; switch to a different account before disabling it"
    )]
    CannotDisableActive(String),

    #[error("account {0} is the active account; switch to another account before removing it")]
    CannotRemoveActive(String),

    /// The account is already gone from the registry, so nothing points at
    /// the files that were left behind; the startup sweep
    /// ([`sweep_orphaned_slot_files`]) retries them.
    #[error(
        "account {0} was removed, but some of its stored files could not be deleted ({1}); they will be cleaned up the next time {app} starts",
        app = crate::APP_NAME
    )]
    RemovedWithLeftovers(String, String),

    /// A request the backend refuses on its face (too long, not a
    /// permutation, not a WSL environment). The text is shown to the user.
    #[error("{0}")]
    InvalidInput(String),
}
