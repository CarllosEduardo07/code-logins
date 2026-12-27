//! Cross-process coordination for mutations of Claude Code's live state.
//!
//! The first three locks are Claude Code's own, in the order it takes them:
//! its primary and legacy credential directory locks, then its global-config
//! directory lock. This GUI owns a separate vault, so its private vault lock
//! is acquired last. Keeping the guards in one value makes both acquisition
//! order and lifetime structural.

use std::time::Duration;

use serde_json::{Map, Value};

use crate::credentials::{
    merge_shared_credential_fields, shared_credential_fields, ActiveCredentialState,
    CredentialStore, StoreHost,
};
use crate::switch_journal::{
    sha256, ArtifactRecord, JournalPhase, JournalStore, JournalTarget, OutgoingGeneration,
    SwitchJournal,
};

#[derive(Debug, thiserror::Error)]
pub enum LiveStateLockError {
    #[error(transparent)]
    Vault(#[from] crate::locking::LockingError),
    #[error(transparent)]
    Claude(#[from] crate::claude_locks::ClaudeLockError),
}

/// Every lock required while mutating the live credential, global config,
/// and this GUI's switch sequence. Fields intentionally remain private so a
/// caller cannot release only part of the lock set before a live write.
pub struct LiveStateLocks {
    _claude_credentials: crate::claude_locks::ClaudeCredentialLocks,
    _claude_config: crate::claude_locks::DirectoryLock,
    _vault: crate::locking::FileLock,
}

/// The narrower lock set used only while reconciling an active OAuth
/// generation. The bounded refresh POST is allowed while this guard exists;
/// callers must never acquire the omitted config lock before dropping it.
pub struct ActiveRefreshLocks {
    _claude_credentials: crate::claude_locks::ClaudeCredentialLocks,
    _vault: crate::locking::FileLock,
}

#[derive(Debug, Clone)]
pub(crate) enum OutgoingDestination {
    Managed {
        number: String,
        email: String,
        config_backup_path: std::path::PathBuf,
    },
    Unclaimed,
}

#[derive(Debug, Clone)]
pub(crate) struct SwitchPlan {
    pub target: JournalTarget,
    pub target_credentials: String,
    pub target_oauth: Value,
    pub sequence: Map<String, Value>,
    pub sequence_path: std::path::PathBuf,
    pub global_config_path: std::path::PathBuf,
    pub outgoing: OutgoingDestination,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultPoint {
    BeforeJournalWrite,
    AfterJournalSync,
    AfterStageConfig,
    AfterStageSequence,
    AfterOutgoingCapture,
    AfterActiveCredentialInstall,
    AfterCredentialPhaseSync,
    AfterGlobalConfigInstall,
    AfterConfigPhaseSync,
    AfterSequenceInstall,
    AfterSequencePhaseSync,
    AfterCommitSync,
    BeforeVerification,
    BeforeCleanup,
    AfterRecoverySnapshot,
    BeforeRollbackSequence,
    BeforeRollbackConfig,
    BeforeRollbackCredential,
    BeforeRollbackVerification,
    BeforeRecoveryCleanup,
    AfterRecoveryJournalRemoval,
}

pub trait FaultInjector: Send + Sync {
    fn hit(&self, point: FaultPoint) -> Result<(), InjectedFault>;
}

pub struct NoFaults;

impl FaultInjector for NoFaults {
    fn hit(&self, _point: FaultPoint) -> Result<(), InjectedFault> {
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("injected switch fault at {0:?}")]
pub struct InjectedFault(FaultPoint);

#[derive(Debug, thiserror::Error)]
pub enum TransactionError {
    #[error(transparent)]
    Credential(#[from] crate::credentials::CredentialError),
    #[error(transparent)]
    Journal(#[from] crate::switch_journal::JournalError),
    #[error(transparent)]
    RecoveryStore(#[from] crate::recovery_store::RecoveryStoreError),
    #[error(transparent)]
    Durable(#[from] crate::durable_fs::DurableFsError),
    #[error("switch transaction I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("switch transaction JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("could not read the active credential")]
    CredentialRead,
    #[error("active credential is empty; refusing to overwrite its backup")]
    EmptyActiveCredential,
    #[error("another switch transaction requires recovery")]
    RecoveryRequired,
    #[error(transparent)]
    Injected(#[from] InjectedFault),
    #[error("switch failed ({operation}); rollback was incomplete: {rollback}")]
    RollbackIncomplete { operation: String, rollback: String },
    #[error("post-switch verification failed: {0}")]
    Verification(String),
    #[error("target account number is not a positive integer: {0}")]
    InvalidTargetNumber(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryDisposition {
    NothingToRecover,
    RolledBack {
        transaction_id: String,
    },
    VerifiedCommitted {
        transaction_id: String,
    },
    /// The switch had finished, and Claude Code has changed its files since.
    CommittedThenChanged {
        transaction_id: String,
    },
    /// Claude Code has a login that is neither the one from before the switch
    /// nor the one it installed. It was kept.
    KeptLaterLogin {
        transaction_id: String,
    },
}

#[cfg(not(test))]
fn recovery_state() -> &'static std::sync::Mutex<Option<String>> {
    static STATE: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
        std::sync::OnceLock::new();
    STATE.get_or_init(|| std::sync::Mutex::new(None))
}

#[cfg(test)]
thread_local! {
    static TEST_RECOVERY_STATE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[cfg(not(test))]
pub(crate) fn set_recovery_requirement(detail: Option<String>) {
    *recovery_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = detail;
}

#[cfg(test)]
pub(crate) fn set_recovery_requirement(detail: Option<String>) {
    TEST_RECOVERY_STATE.with(|state| *state.borrow_mut() = detail);
}

#[cfg(not(test))]
pub fn recovery_requirement() -> Option<String> {
    recovery_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

#[cfg(test)]
pub fn recovery_requirement() -> Option<String> {
    TEST_RECOVERY_STATE.with(|state| state.borrow().clone())
}

fn transaction_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn file_artifact(
    recovery: &mut crate::recovery_store::RecoveryStore,
    transaction_id: &str,
    name: &str,
    state: &crate::durable_fs::FileState,
    after: &[u8],
) -> Result<ArtifactRecord, TransactionError> {
    let before = state
        .existed
        .then(|| recovery.put(transaction_id, name, &state.bytes))
        .transpose()?;
    Ok(ArtifactRecord {
        before,
        staged_relative_path: None,
        before_sha256: state.existed.then(|| sha256(&state.bytes)),
        after_sha256: Some(sha256(after)),
        existed_before: state.existed,
    })
}

fn active_artifact(
    recovery: &mut crate::recovery_store::RecoveryStore,
    transaction_id: &str,
    state: &ActiveCredentialState,
    after: &[u8],
) -> Result<ArtifactRecord, TransactionError> {
    let bytes = serde_json::to_vec(state)?;
    let before = recovery.put(transaction_id, "active-credential", &bytes)?;
    Ok(ArtifactRecord {
        before: Some(before),
        staged_relative_path: None,
        before_sha256: Some(sha256(&bytes)),
        after_sha256: Some(sha256(after)),
        existed_before: true,
    })
}

fn stage_name(stage: &crate::durable_fs::StagedFile) -> Option<std::path::PathBuf> {
    stage.path().file_name().map(std::path::PathBuf::from)
}

fn remove_stage(path: &std::path::Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log::warn!("could not remove switch stage {}: {error}", path.display()),
    }
}

/// Whether the settings' `oauthAccount` is some account other than `number`.
/// Another program can change that name under the login; a copy of it must not
/// become this account's saved settings.
fn config_names_another_account(
    config: &[u8],
    sequence: &Map<String, Value>,
    number: &str,
) -> bool {
    let text = |map: Option<&Value>, key: &str| {
        let value = map.and_then(|map| map.get(key)).and_then(Value::as_str);
        value.unwrap_or_default().to_string()
    };
    let config = serde_json::from_slice::<Value>(config).unwrap_or_default();
    let named = config.get("oauthAccount");
    let record = sequence.get("accounts").and_then(|all| all.get(number));
    let (named_email, email) = (text(named, "emailAddress"), text(record, "email"));
    if named_email.is_empty() || email.is_empty() {
        return false;
    }
    !named_email.eq_ignore_ascii_case(&email)
        || text(named, "organizationUuid") != text(record, "organizationUuid")
}

/// Execute a prepared, network-free switch while the caller holds
/// [`LiveStateLocks`]. Before-images are protected and journaled before any
/// live or vault mutation. Any pre-commit failure attempts a complete exact
/// rollback and retains the journal if that rollback cannot be verified.
pub(crate) fn execute_locked<H: StoreHost>(
    store: &mut CredentialStore<H>,
    mut plan: SwitchPlan,
    faults: &dyn FaultInjector,
) -> Result<(), TransactionError> {
    let root = crate::paths::backup_root();
    let journal_store = JournalStore::new(&root);
    if journal_store.load()?.is_some() {
        set_recovery_requirement(Some(
            "an interrupted account switch must be recovered before switching again".to_string(),
        ));
        return Err(TransactionError::RecoveryRequired);
    }

    let active_before = store.snapshot_active_state()?;
    let active_value = store
        .read_active_credentials()
        .value
        .ok_or(TransactionError::CredentialRead)?;
    if active_value.is_empty() {
        return Err(TransactionError::EmptyActiveCredential);
    }
    let config_before = crate::durable_fs::snapshot(&plan.global_config_path)?;
    if !config_before.existed {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Claude global config does not exist",
        )
        .into());
    }
    let sequence_before = crate::durable_fs::snapshot(&plan.sequence_path)?;

    let mut config: Map<String, Value> = if config_before.existed {
        match serde_json::from_slice::<Value>(&config_before.bytes)? {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    } else {
        Map::new()
    };
    config.insert("oauthAccount".to_string(), plan.target_oauth.clone());
    let key_place = store.carry_key_fields(&mut config, &plan.target_credentials);
    let config_after = serde_json::to_vec_pretty(&Value::Object(config))?;
    let target_number = plan
        .target
        .number
        .parse::<u64>()
        .map_err(|_| TransactionError::InvalidTargetNumber(plan.target.number.clone()))?;
    plan.sequence.insert(
        "activeAccountNumber".to_string(),
        Value::from(target_number),
    );
    plan.sequence.insert(
        "lastUpdated".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    let sequence_after = serde_json::to_vec_pretty(&Value::Object(plan.sequence.clone()))?;
    let shared = shared_credential_fields(Some(&active_value)).unwrap_or_default();
    let prepared_credentials = merge_shared_credential_fields(&plan.target_credentials, &shared);

    let transaction_id = transaction_id();
    let mut recovery = crate::recovery_store::RecoveryStore::new(&root);
    let journal_result = (|| -> Result<SwitchJournal, TransactionError> {
        Ok(SwitchJournal::prepared(
            transaction_id.clone(),
            plan.target.clone(),
            active_artifact(
                &mut recovery,
                &transaction_id,
                &active_before,
                prepared_credentials.as_bytes(),
            )?,
            file_artifact(
                &mut recovery,
                &transaction_id,
                "global-config",
                &config_before,
                &config_after,
            )?,
            file_artifact(
                &mut recovery,
                &transaction_id,
                "sequence",
                &sequence_before,
                &sequence_after,
            )?,
        ))
    })();
    let mut journal = match journal_result {
        Ok(journal) => journal,
        Err(error) => {
            let _ = recovery.remove_transaction(&transaction_id);
            return Err(error);
        }
    };
    if let Err(error) = faults.hit(FaultPoint::BeforeJournalWrite) {
        let _ = recovery.remove_transaction(&transaction_id);
        return Err(error.into());
    }
    if let Err(error) = journal_store.prepare(&journal) {
        let _ = recovery.remove_transaction(&transaction_id);
        return Err(error.into());
    }
    let operation = (|| -> Result<(), TransactionError> {
        faults.hit(FaultPoint::AfterJournalSync)?;
        let config_stage =
            crate::durable_fs::stage_sibling(&plan.global_config_path, &config_after, Some(0o600))?;
        journal.global_config.staged_relative_path = stage_name(&config_stage);
        journal_store.rewrite_current(&journal)?;
        faults.hit(FaultPoint::AfterStageConfig)?;
        let sequence_stage =
            crate::durable_fs::stage_sibling(&plan.sequence_path, &sequence_after, Some(0o600))?;
        journal.sequence.staged_relative_path = stage_name(&sequence_stage);
        journal_store.rewrite_current(&journal)?;
        faults.hit(FaultPoint::AfterStageSequence)?;

        let outgoing_credential = recovery.put(
            &transaction_id,
            "outgoing-credential",
            active_value.as_bytes(),
        )?;
        let outgoing_config = config_before
            .existed
            .then(|| recovery.put(&transaction_id, "outgoing-config", &config_before.bytes))
            .transpose()?;
        let (outgoing_number, outgoing_email) = match &plan.outgoing {
            OutgoingDestination::Managed { number, email, .. } => {
                (Some(number.clone()), Some(email.clone()))
            }
            OutgoingDestination::Unclaimed => (None, None),
        };
        journal.outgoing_generation = Some(OutgoingGeneration {
            account_number: outgoing_number,
            email: outgoing_email,
            credential: Some(outgoing_credential),
            config: outgoing_config,
            credential_sha256: Some(sha256(active_value.as_bytes())),
            config_sha256: config_before.existed.then(|| sha256(&config_before.bytes)),
        });
        journal_store.rewrite_current(&journal)?;
        faults.hit(FaultPoint::AfterOutgoingCapture)?;

        match &plan.outgoing {
            OutgoingDestination::Managed {
                number,
                email,
                config_backup_path,
            } => {
                store.write_account_credentials(number, email, &active_value)?;
                if config_names_another_account(&config_before.bytes, &plan.sequence, number) {
                    log::warn!("settings name another account; keeping account {number}'s copy");
                } else {
                    crate::switcher::save_config_copy(config_backup_path, &config_before.bytes)?;
                }
            }
            OutgoingDestination::Unclaimed => {
                let mut context = Map::new();
                context.insert(
                    "reason".to_string(),
                    Value::String("displaced-live-login".to_string()),
                );
                store.write_unclaimed_credential_named(
                    &format!("recovery-{transaction_id}"),
                    &active_value,
                    context,
                )?;
            }
        }

        store.write_credentials(&prepared_credentials)?;
        if key_place.is_some() && key_place != store.last_active_credentials_backend() {
            return Err(TransactionError::Verification(
                "the Keychain did not take the API key; try again".to_string(),
            ));
        }
        faults.hit(FaultPoint::AfterActiveCredentialInstall)?;
        journal_store.advance(&mut journal, JournalPhase::ActiveCredentialInstalled)?;
        faults.hit(FaultPoint::AfterCredentialPhaseSync)?;

        let config_stage_path = config_stage.path().to_path_buf();
        config_stage.commit()?;
        faults.hit(FaultPoint::AfterGlobalConfigInstall)?;
        journal_store.advance(&mut journal, JournalPhase::GlobalConfigInstalled)?;
        faults.hit(FaultPoint::AfterConfigPhaseSync)?;

        let sequence_stage_path = sequence_stage.path().to_path_buf();
        sequence_stage.commit()?;
        faults.hit(FaultPoint::AfterSequenceInstall)?;
        journal_store.advance(&mut journal, JournalPhase::SequenceInstalled)?;
        faults.hit(FaultPoint::AfterSequencePhaseSync)?;
        journal_store.advance(&mut journal, JournalPhase::Committed)?;
        faults.hit(FaultPoint::AfterCommitSync)?;
        faults.hit(FaultPoint::BeforeVerification)?;

        let active_after = store
            .read_active_credentials()
            .value
            .ok_or(TransactionError::CredentialRead)?;
        if active_after != prepared_credentials
            || sha256(&std::fs::read(&plan.global_config_path)?)
                != journal
                    .global_config
                    .after_sha256
                    .clone()
                    .unwrap_or_default()
            || sha256(&std::fs::read(&plan.sequence_path)?)
                != journal.sequence.after_sha256.clone().unwrap_or_default()
        {
            return Err(TransactionError::Verification(
                "credential, config, or sequence did not match the committed target".to_string(),
            ));
        }
        faults.hit(FaultPoint::BeforeCleanup)?;
        remove_stage(&config_stage_path);
        remove_stage(&sequence_stage_path);
        journal_store.remove(&transaction_id)?;
        if let Err(error) = recovery.remove_transaction(&transaction_id) {
            log::warn!(
                "switch {transaction_id} committed, but orphaned protected recovery artifacts could not be removed: {error}"
            );
        }
        Ok(())
    })();

    if journal.phase == JournalPhase::Committed {
        if let Err(error) = &operation {
            set_recovery_requirement(Some(error.to_string()));
        }
        return operation;
    }
    if operation.is_ok() {
        return operation;
    }

    let mut rollback_errors = Vec::new();
    if let Some(name) = &journal.global_config.staged_relative_path {
        remove_stage(
            &plan
                .global_config_path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .join(name),
        );
    }
    if let Some(name) = &journal.sequence.staged_relative_path {
        remove_stage(
            &plan
                .sequence_path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .join(name),
        );
    }
    if let Err(error) =
        crate::durable_fs::restore(&plan.sequence_path, &sequence_before, Some(0o600))
    {
        rollback_errors.push(format!("sequence: {error}"));
    }
    if let Err(error) =
        crate::durable_fs::restore(&plan.global_config_path, &config_before, Some(0o600))
    {
        rollback_errors.push(format!("global config: {error}"));
    }
    if let Err(error) = store.restore_active_state(&active_before) {
        rollback_errors.push(format!("active credential: {error}"));
    }
    if store.verify_active_state(&active_before).is_err()
        || crate::durable_fs::snapshot(&plan.global_config_path)
            .ok()
            .as_ref()
            != Some(&config_before)
        || crate::durable_fs::snapshot(&plan.sequence_path)
            .ok()
            .as_ref()
            != Some(&sequence_before)
    {
        rollback_errors.push("restored state verification failed".to_string());
    }

    let operation_error = operation.unwrap_err();
    if rollback_errors.is_empty() {
        // The journal is the recovery authority. Remove and sync it before
        // deleting dispensable before-images: a crash in the opposite order
        // leaves a live journal whose references can no longer be restored.
        if journal_store.remove(&transaction_id).is_ok() {
            let _ = recovery.remove_transaction(&transaction_id);
        }
        Err(operation_error)
    } else {
        let error = TransactionError::RollbackIncomplete {
            operation: operation_error.to_string(),
            rollback: rollback_errors.join("; "),
        };
        set_recovery_requirement(Some(error.to_string()));
        Err(error)
    }
}

fn recovered_file_state(
    record: &ArtifactRecord,
    recovery: &mut crate::recovery_store::RecoveryStore,
) -> Result<crate::durable_fs::FileState, TransactionError> {
    Ok(crate::durable_fs::FileState {
        existed: record.existed_before,
        bytes: record.load_verified_before(recovery)?.unwrap_or_default(),
    })
}

fn verify_hash(bytes: &[u8], expected: Option<&str>, label: &str) -> Result<(), TransactionError> {
    if expected.is_some_and(|expected| sha256(bytes) == expected) {
        Ok(())
    } else {
        Err(TransactionError::Verification(format!(
            "{label} recovery bytes failed their integrity check"
        )))
    }
}

/// Store the login that was live before the switch. When its account has been
/// renewed since, the newer login stays in the slot and is returned: the old
/// one is used up, so it must not go back to being the live login either. A
/// slot that can't be read may hold such a login, so that is an error.
fn preserve_outgoing_generation(
    store: &mut CredentialStore<crate::switcher::GuiStoreHost>,
    journal: &SwitchJournal,
    recovery: &mut crate::recovery_store::RecoveryStore,
    sequence: &Map<String, Value>,
) -> Result<Option<String>, TransactionError> {
    let outgoing = journal.outgoing_generation.as_ref().ok_or_else(|| {
        TransactionError::Verification("journal has no outgoing generation".to_string())
    })?;
    let credential_ref = outgoing.credential.as_ref().ok_or_else(|| {
        TransactionError::Verification("outgoing credential reference is missing".to_string())
    })?;
    let credential = recovery.get(credential_ref)?;
    verify_hash(
        &credential,
        outgoing.credential_sha256.as_deref(),
        "outgoing credential",
    )?;
    let credential_text = String::from_utf8(credential).map_err(|error| {
        TransactionError::Verification(format!("outgoing credential is not UTF-8: {error}"))
    })?;
    let stash = |store: &mut CredentialStore<crate::switcher::GuiStoreHost>| {
        let mut context = Map::new();
        context.insert(
            "reason".to_string(),
            Value::String("displaced-live-login".to_string()),
        );
        store.write_unclaimed_credential_named(
            &format!("recovery-{}", journal.transaction_id),
            &credential_text,
            context,
        )
    };

    match (&outgoing.account_number, &outgoing.email) {
        (Some(number), Some(email)) => {
            let config_ref = outgoing.config.as_ref().ok_or_else(|| {
                TransactionError::Verification("outgoing config reference is missing".to_string())
            })?;
            let config = recovery.get(config_ref)?;
            verify_hash(
                &config,
                outgoing.config_sha256.as_deref(),
                "outgoing config",
            )?;
            let saved = store.read_account_credentials_checked(number, email)?;
            let renewed = crate::switcher::backup_is_newer(&saved, &credential_text);
            if renewed {
                stash(store)?;
            } else {
                store.write_account_credentials(number, email, &credential_text)?;
            }
            if !config_names_another_account(&config, sequence, number) {
                let config_path = crate::paths::backup_root()
                    .join("configs")
                    .join(format!(".claude-config-{number}-{email}.json"));
                crate::switcher::save_config_copy(&config_path, &config)?;
            }
            Ok(renewed.then_some(saved))
        }
        (None, None) => {
            stash(store)?;
            Ok(None)
        }
        _ => Err(TransactionError::Verification(
            "outgoing slot identity is incomplete".to_string(),
        )),
    }
}

/// Before the before-images of a finished switch go: make sure that the login
/// it replaced is still stored. The switch saved it, so this is a last look.
fn keep_replaced_login(
    store: &mut CredentialStore<crate::switcher::GuiStoreHost>,
    journal: &SwitchJournal,
    recovery: &mut crate::recovery_store::RecoveryStore,
) -> Result<(), TransactionError> {
    let Some(outgoing) = &journal.outgoing_generation else {
        return Ok(());
    };
    if let (Some(number), Some(email)) = (&outgoing.account_number, &outgoing.email) {
        if !store
            .read_account_credentials_checked(number, email)?
            .is_empty()
        {
            return Ok(());
        }
    }
    let sequence = crate::durable_fs::snapshot(&crate::paths::backup_root().join("sequence.json"))?;
    let sequence = json_object(&sequence.bytes).unwrap_or_default();
    preserve_outgoing_generation(store, journal, recovery, &sequence).map(|_| ())
}

fn json_object(bytes: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

const KEY_FIELDS: [&str; 2] = ["primaryApiKey", "customApiKeyResponses"];

fn api_key_in(config: &Map<String, Value>) -> Option<&str> {
    let key = config.get("primaryApiKey")?.as_str()?;
    (!key.is_empty()).then_some(key)
}

/// Whether the live login is one this switch knows: the one from before it, the
/// one it installed, or none. Any other came later and exists nowhere else.
fn login_is_known(
    now: &ActiveCredentialState,
    now_config: &Map<String, Value>,
    before: &ActiveCredentialState,
    before_config: &Map<String, Value>,
    installed: Option<&str>,
) -> bool {
    use crate::credentials::EntryState;

    let is_installed = |bytes: &[u8]| installed.is_some_and(|hash| sha256(bytes) == hash);
    let file = match &now.credentials_file {
        EntryState::Absent => true,
        EntryState::Present(bytes) => {
            now.credentials_file == before.credentials_file || is_installed(bytes)
        }
    };
    let keychain = [
        (&now.oauth_keychain, &before.oauth_keychain),
        (&now.managed_keychain, &before.managed_keychain),
    ]
    .into_iter()
    .all(|(now, before)| match now {
        EntryState::Absent => true,
        EntryState::Present(text) => now == before || is_installed(text.as_bytes()),
    });
    let key = api_key_in(now_config)
        .is_none_or(|key| api_key_in(before_config) == Some(key) || is_installed(key.as_bytes()));
    file && keychain && key
}

/// Whether the live settings are as this switch left them at some step: before,
/// after, or before with only the fields of an API key changed.
fn config_is_known(
    now: &crate::durable_fs::FileState,
    before: &crate::durable_fs::FileState,
    installed: Option<&str>,
) -> bool {
    let without_key = |bytes: &[u8]| {
        let mut config = json_object(bytes)?;
        for field in KEY_FIELDS {
            config.shift_remove(field);
        }
        Some(config)
    };
    let now_parsed = without_key(&now.bytes);
    now == before
        || !now.existed
        || installed.is_some_and(|hash| sha256(&now.bytes) == hash)
        || (now_parsed.is_some() && now_parsed == without_key(&before.bytes))
}

/// Change a JSON file in place, leaving one that needs no change, or that is
/// not a JSON object, exactly as it is.
fn edit_json(
    path: &std::path::Path,
    edit: impl FnOnce(&mut Map<String, Value>),
) -> Result<(), TransactionError> {
    let Some(before) = json_object(&crate::durable_fs::snapshot(path)?.bytes) else {
        log::warn!("switch recovery: a settings file can't be read; left as it is");
        return Ok(());
    };
    let mut after = before.clone();
    edit(&mut after);
    if after != before {
        let body = serde_json::to_vec_pretty(&Value::Object(after))?;
        crate::durable_fs::stage_sibling(path, &body, Some(0o600))?.commit()?;
    }
    Ok(())
}

/// The registry as it is now. One that can't be read is set aside for the one
/// from before the switch: without it, no account is listed.
fn readable_sequence(
    path: &std::path::Path,
    before: &crate::durable_fs::FileState,
) -> Result<Map<String, Value>, TransactionError> {
    let now = crate::durable_fs::snapshot(path)?;
    if let Some(sequence) = json_object(&now.bytes) {
        return Ok(sequence);
    }
    if now.existed {
        std::fs::rename(path, path.with_file_name("sequence.json.unreadable"))?;
    }
    crate::durable_fs::restore(path, before, Some(0o600))?;
    Ok(json_object(&before.bytes).unwrap_or_default())
}

fn restore_exactly(
    path: &std::path::Path,
    state: &crate::durable_fs::FileState,
) -> Result<(), TransactionError> {
    crate::durable_fs::restore(path, state, Some(0o600))?;
    if crate::durable_fs::snapshot(path)? == *state {
        Ok(())
    } else {
        Err(TransactionError::Verification(
            "restored state verification failed".to_string(),
        ))
    }
}

/// What an unfinished switch started from.
struct BeforeImages {
    active: ActiveCredentialState,
    config: crate::durable_fs::FileState,
    sequence: crate::durable_fs::FileState,
}

/// Put everything back as it was before the switch. Claude Code may have
/// changed its settings since: then only the account in them is put back.
/// `renewed` is a later login of the same account, to use instead.
fn roll_back(
    store: &mut CredentialStore<crate::switcher::GuiStoreHost>,
    journal: &SwitchJournal,
    before: &BeforeImages,
    renewed: Option<String>,
    faults: &dyn FaultInjector,
) -> Result<(), TransactionError> {
    let sequence_path = crate::paths::backup_root().join("sequence.json");
    let config_path = crate::paths::global_config_path();
    let mut errors = Vec::new();

    faults.hit(FaultPoint::BeforeRollbackSequence)?;
    let restored_sequence = (|| -> Result<(), TransactionError> {
        let now = crate::durable_fs::snapshot(&sequence_path)?;
        let known = now == before.sequence
            || journal.sequence.after_sha256.as_deref() == Some(sha256(&now.bytes).as_str());
        if known {
            return restore_exactly(&sequence_path, &before.sequence);
        }
        readable_sequence(&sequence_path, &before.sequence)?;
        let active = json_object(&before.sequence.bytes)
            .and_then(|sequence| sequence.get("activeAccountNumber").cloned());
        edit_json(&sequence_path, |sequence| {
            set_field(sequence, "activeAccountNumber", active)
        })
    })();
    if let Err(error) = restored_sequence {
        errors.push(format!("sequence: {error}"));
    }

    faults.hit(FaultPoint::BeforeRollbackConfig)?;
    let restored_config = (|| -> Result<(), TransactionError> {
        let now = crate::durable_fs::snapshot(&config_path)?;
        let installed = journal.global_config.after_sha256.as_deref();
        if config_is_known(&now, &before.config, installed) {
            return restore_exactly(&config_path, &before.config);
        }
        log::warn!("switch recovery: settings changed since; putting back only the account");
        let mut was = json_object(&before.config.bytes).unwrap_or_default();
        edit_json(&config_path, |config| {
            for field in ["oauthAccount", "primaryApiKey"] {
                set_field(config, field, was.shift_remove(field));
            }
        })
    })();
    if let Err(error) = restored_config {
        errors.push(format!("global config: {error}"));
    }

    faults.hit(FaultPoint::BeforeRollbackCredential)?;
    if let Err(error) = store.restore_active_state(&before.active) {
        errors.push(format!("active credential: {error}"));
    }
    faults.hit(FaultPoint::BeforeRollbackVerification)?;
    if store.verify_active_state(&before.active).is_err() {
        errors.push("restored state verification failed".to_string());
    }
    if let (true, Some(renewed)) = (errors.is_empty(), renewed) {
        log::warn!("switch recovery: the account was renewed since; using its newer login");
        let live = store.read_active_credentials().value;
        let shared = shared_credential_fields(live.as_deref()).unwrap_or_default();
        let login = merge_shared_credential_fields(&renewed, &shared);
        if let Err(error) = store.write_refreshed_oauth_credentials(&login) {
            errors.push(format!("renewed credential: {error}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(TransactionError::RollbackIncomplete {
            operation: "restart recovery".to_string(),
            rollback: errors.join("; "),
        })
    }
}

fn set_field(map: &mut Map<String, Value>, field: &str, value: Option<Value>) {
    match value {
        Some(value) => {
            map.insert(field.to_string(), value);
        }
        None => {
            map.shift_remove(field);
        }
    }
}

/// Finish an unfinished switch around a login that came after it (Claude Code
/// renewed the one it had, or someone signed in). That login stays live: it
/// exists nowhere else, and the one it came from is used up. The settings and
/// the registry are made to name its account.
fn keep_later_login(
    store: &mut CredentialStore<crate::switcher::GuiStoreHost>,
    journal: &SwitchJournal,
    before: &BeforeImages,
    login: &str,
) -> Result<(), TransactionError> {
    let sequence_path = crate::paths::backup_root().join("sequence.json");
    let config_path = crate::paths::global_config_path();
    let sequence = readable_sequence(&sequence_path, &before.sequence)?;
    let config = json_object(&crate::durable_fs::snapshot(&config_path)?.bytes);
    let before_config = json_object(&before.config.bytes).unwrap_or_default();

    let slot_in = |config: Option<&Map<String, Value>>| {
        let config = Value::Object(config?.clone());
        crate::switcher::slot_named_by(&sequence, &config)
    };
    let (named, named_before) = (slot_in(config.as_ref()), slot_in(Some(&before_config)));
    // A renewal leaves the settings alone and a sign-in rewrites them, so they
    // name the account, except between the two writes of the switch itself.
    let unchanged = named == named_before;
    // The outgoing login is captured just before the new one is installed, and
    // the phase is recorded just after: a crash in between leaves it open which
    // of the two was live and has been renewed since.
    let open = journal.phase == JournalPhase::Prepared
        && journal.outgoing_generation.is_some()
        && unchanged;
    let guess = if open {
        None
    } else if journal.phase == JournalPhase::ActiveCredentialInstalled && unchanged {
        Some(journal.target.number.clone())
    } else {
        named.clone()
    };
    let owner = crate::switcher::owner_of(store, &sequence, login, guess.as_deref());

    let is_login = crate::switcher::complete_oauth(login);
    let slot = owner.as_ref().filter(|owner| {
        owner.proven && is_login && crate::links::login_home(&owner.number, &owner.email).is_none()
    });
    if let Some(owner) = slot {
        let saved = store.read_account_credentials_checked(&owner.number, &owner.email)?;
        if !crate::switcher::backup_is_newer(&saved, login) {
            store.write_account_credentials(&owner.number, &owner.email, login)?;
        }
    } else if is_login {
        let mut context = Map::new();
        context.insert(
            "reason".to_string(),
            Value::String("live-after-interrupted-switch".to_string()),
        );
        store.write_unclaimed_credential(login, context)?;
    }

    let Some(owner) = owner else {
        if open {
            log::warn!("switch recovery: kept a login newer than the switch; whose is not known");
            return edit_json(&sequence_path, |sequence| {
                set_field(sequence, "activeAccountNumber", Some(Value::Null));
            });
        }
        log::warn!("switch recovery: kept a login of an account that is not in the list");
        return Ok(());
    };
    log::warn!(
        "switch recovery: kept a login newer than the switch, as account {} (certain: {})",
        owner.number,
        owner.proven
    );
    if let Ok(number) = owner.number.parse::<u64>() {
        edit_json(&sequence_path, |sequence| {
            set_field(sequence, "activeAccountNumber", Some(number.into()));
        })?;
    }
    // An API key of either side would be used next to the login that stays.
    let stale_key = |key: &str| {
        login != key
            && (api_key_in(&before_config) == Some(key)
                || journal.active_credential.after_sha256.as_deref()
                    == Some(sha256(key.as_bytes()).as_str()))
    };
    let account = crate::switcher::read_account_config(&owner.number, &owner.email)
        .and_then(|copy| json_object(copy.as_bytes())?.shift_remove("oauthAccount"))
        .or_else(|| {
            let was = before_config.get("oauthAccount").cloned();
            was.filter(|_| named_before.as_ref() == Some(&owner.number))
        });
    if config.is_none() {
        log::warn!("switch recovery: Claude Code's settings can't be read; left as they are");
        return Ok(());
    }
    edit_json(&config_path, |config| {
        if named.as_ref() != Some(&owner.number) {
            if let Some(account) = account {
                config.insert("oauthAccount".to_string(), account);
            }
        }
        if api_key_in(config).is_some_and(stale_key) {
            config.shift_remove("primaryApiKey");
        }
    })
}

fn remove_journal_stages(journal: &SwitchJournal) {
    if let Some(name) = &journal.global_config.staged_relative_path {
        let target = crate::paths::global_config_path();
        remove_stage(
            &target
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .join(name),
        );
    }
    if let Some(name) = &journal.sequence.staged_relative_path {
        remove_stage(&crate::paths::backup_root().join(name));
    }
}

fn verify_committed(
    store: &mut CredentialStore<crate::switcher::GuiStoreHost>,
    journal: &SwitchJournal,
) -> Result<(), TransactionError> {
    let active = store
        .read_active_credentials()
        .value
        .ok_or(TransactionError::CredentialRead)?;
    verify_hash(
        active.as_bytes(),
        journal.active_credential.after_sha256.as_deref(),
        "committed active credential",
    )?;
    verify_hash(
        &std::fs::read(crate::paths::global_config_path())?,
        journal.global_config.after_sha256.as_deref(),
        "committed global config",
    )?;
    verify_hash(
        &std::fs::read(crate::paths::backup_root().join("sequence.json"))?,
        journal.sequence.after_sha256.as_deref(),
        "committed sequence",
    )
}

pub fn recover_pending_switch() -> Result<RecoveryDisposition, TransactionError> {
    recover_pending_switch_with(crate::claude_locks::DEFAULT_TIMEOUT)
}

pub(crate) fn recover_pending_switch_with(
    timeout: Duration,
) -> Result<RecoveryDisposition, TransactionError> {
    recover_pending_switch_with_faults(timeout, &NoFaults)
}

fn recover_pending_switch_with_faults(
    timeout: Duration,
    faults: &dyn FaultInjector,
) -> Result<RecoveryDisposition, TransactionError> {
    let result = recover_pending_switch_inner(timeout, faults);
    if let Err(error) = &result {
        set_recovery_requirement(Some(error.to_string()));
    }
    result
}

fn recover_pending_switch_inner(
    timeout: Duration,
    faults: &dyn FaultInjector,
) -> Result<RecoveryDisposition, TransactionError> {
    let root = crate::paths::backup_root();
    let journal_store = JournalStore::new(&root);
    if journal_store.load()?.is_none() {
        set_recovery_requirement(None);
        return Ok(RecoveryDisposition::NothingToRecover);
    }
    let _locks = acquire_live_state_locks(timeout).map_err(|error| {
        TransactionError::Verification(format!("could not acquire recovery locks: {error}"))
    })?;
    let Some(journal) = journal_store.load()? else {
        set_recovery_requirement(None);
        return Ok(RecoveryDisposition::NothingToRecover);
    };
    let transaction_id = journal.transaction_id.clone();
    let mut recovery = crate::recovery_store::RecoveryStore::new(&root);
    let mut store = CredentialStore::new(crate::switcher::GuiStoreHost);

    let result = if journal.phase == JournalPhase::Committed {
        // It is over: whatever changed since is Claude Code's own doing.
        keep_replaced_login(&mut store, &journal, &mut recovery)?;
        match verify_committed(&mut store, &journal) {
            Ok(()) => RecoveryDisposition::VerifiedCommitted {
                transaction_id: transaction_id.clone(),
            },
            Err(_) => RecoveryDisposition::CommittedThenChanged {
                transaction_id: transaction_id.clone(),
            },
        }
    } else {
        // Verify and deserialize every before-image before mutating anything.
        let active_bytes = journal
            .active_credential
            .load_verified_before(&mut recovery)?
            .ok_or_else(|| {
                TransactionError::Verification(
                    "active credential before-image is missing".to_string(),
                )
            })?;
        let before = BeforeImages {
            active: serde_json::from_slice(&active_bytes)?,
            config: recovered_file_state(&journal.global_config, &mut recovery)?,
            sequence: recovered_file_state(&journal.sequence, &mut recovery)?,
        };

        let now = store.snapshot_active_state()?;
        let now_config = crate::durable_fs::snapshot(&crate::paths::global_config_path())?;
        faults.hit(FaultPoint::AfterRecoverySnapshot)?;
        let now_config_json = json_object(&now_config.bytes).unwrap_or_default();
        let known = login_is_known(
            &now,
            &now_config_json,
            &before.active,
            &json_object(&before.config.bytes).unwrap_or_default(),
            journal.active_credential.after_sha256.as_deref(),
        );
        let later_login = if known {
            None
        } else {
            // Taken from what was just read: a second look at the file can fail
            // and must not make this login look like none.
            match now.login() {
                Ok(login) => login.or_else(|| api_key_in(&now_config_json).map(str::to_string)),
                Err(no_login) => {
                    // Keep the bytes, but it is nothing to stay signed in with.
                    store.write_unclaimed_credential(&no_login, Map::new())?;
                    None
                }
            }
        };

        let mut renewed = None;
        if journal.outgoing_generation.is_some() {
            let sequence = json_object(&before.sequence.bytes).unwrap_or_default();
            renewed = preserve_outgoing_generation(&mut store, &journal, &mut recovery, &sequence)
                .map_err(|error| TransactionError::RollbackIncomplete {
                    operation: "restart recovery".to_string(),
                    rollback: format!("outgoing generation: {error}"),
                })?;
        }
        match later_login {
            Some(login) => {
                keep_later_login(&mut store, &journal, &before, &login)?;
                RecoveryDisposition::KeptLaterLogin {
                    transaction_id: transaction_id.clone(),
                }
            }
            None => {
                roll_back(&mut store, &journal, &before, renewed, faults)?;
                RecoveryDisposition::RolledBack {
                    transaction_id: transaction_id.clone(),
                }
            }
        }
    };

    faults.hit(FaultPoint::BeforeRecoveryCleanup)?;
    remove_journal_stages(&journal);
    journal_store.remove(&transaction_id)?;
    faults.hit(FaultPoint::AfterRecoveryJournalRemoval)?;
    if let Err(error) = recovery.remove_transaction(&transaction_id) {
        log::warn!(
            "switch {transaction_id} was recovered, but orphaned protected recovery artifacts could not be removed: {error}"
        );
    }
    set_recovery_requirement(None);
    Ok(result)
}

/// Acquire the complete live-state lock set in the canonical order: Claude
/// Code's credential locks, then its config lock, then this app's vault.
///
/// All work performed while this guard exists must be local I/O; the caller
/// must complete network refreshes before entering this boundary.
pub fn acquire_live_state_locks(timeout: Duration) -> Result<LiveStateLocks, LiveStateLockError> {
    let claude_credentials = crate::claude_locks::acquire_credential_locks(timeout)?;
    let claude_config = crate::claude_locks::acquire_config_lock(timeout)?;
    let vault = crate::locking::acquire_or_err(crate::paths::backup_root().join(".lock"), timeout)?;

    Ok(LiveStateLocks {
        _claude_credentials: claude_credentials,
        _claude_config: claude_config,
        _vault: vault,
    })
}

/// Acquire active-refresh locks in the canonical order, omitting the config
/// lock because the refresh path writes only OAuth credential storage.
pub fn acquire_active_refresh_locks(
    timeout: Duration,
) -> Result<ActiveRefreshLocks, LiveStateLockError> {
    let claude_credentials = crate::claude_locks::acquire_credential_locks(timeout)?;
    let vault = crate::locking::acquire_or_err(crate::paths::backup_root().join(".lock"), timeout)?;

    Ok(ActiveRefreshLocks {
        _claude_credentials: claude_credentials,
        _vault: vault,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::{Platform, StoreHost};
    use crate::test_support::{env_lock, EnvGuard, StoreRootGuard};
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use tempfile::TempDir;

    struct TestEnv {
        _home: EnvGuard,
        _userprofile: EnvGuard,
        _config: EnvGuard,
        _xdg: EnvGuard,
        _wsl: EnvGuard,
        _store: StoreRootGuard,
        _home_dir: TempDir,
        _config_dir: TempDir,
        vault: TempDir,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    fn setup() -> TestEnv {
        let lock = env_lock();
        let home = TempDir::new().unwrap();
        let config = TempDir::new().unwrap();
        let vault = TempDir::new().unwrap();
        let home_text = home.path().to_string_lossy().into_owned();
        let config_text = config.path().to_string_lossy().into_owned();
        let home_guard = EnvGuard::set("HOME", &home_text);
        let userprofile = EnvGuard::set("USERPROFILE", &home_text);
        let config_guard = EnvGuard::set("CLAUDE_CONFIG_DIR", &config_text);
        let xdg = EnvGuard::unset("XDG_DATA_HOME");
        let wsl = EnvGuard::unset("WSL_DISTRO_NAME");
        let store = StoreRootGuard::set(vault.path().to_path_buf());
        TestEnv {
            _home: home_guard,
            _userprofile: userprofile,
            _config: config_guard,
            _xdg: xdg,
            _wsl: wsl,
            _store: store,
            _home_dir: home,
            _config_dir: config,
            vault,
            _lock: lock,
        }
    }

    #[derive(Clone)]
    struct TestHost {
        credentials: PathBuf,
    }

    impl StoreHost for TestHost {
        fn platform(&self) -> Platform {
            Platform::Linux
        }

        fn credentials_dir(&self) -> PathBuf {
            self.credentials.clone()
        }

        fn keychain_service(&self) -> &str {
            crate::credentials::GUI_SECURITY_SERVICE
        }
    }

    struct SingleFault(FaultPoint);

    impl FaultInjector for SingleFault {
        fn hit(&self, point: FaultPoint) -> Result<(), InjectedFault> {
            if self.0 == point {
                Err(InjectedFault(point))
            } else {
                Ok(())
            }
        }
    }

    struct PanicFault(FaultPoint);

    impl FaultInjector for PanicFault {
        fn hit(&self, point: FaultPoint) -> Result<(), InjectedFault> {
            if self.0 == point {
                panic!("simulated process termination at {point:?}");
            }
            Ok(())
        }
    }

    struct AbortFault(FaultPoint);

    impl FaultInjector for AbortFault {
        fn hit(&self, point: FaultPoint) -> Result<(), InjectedFault> {
            if self.0 == point {
                std::process::abort();
            }
            Ok(())
        }
    }

    fn fault_from_name(name: &str) -> FaultPoint {
        match name {
            "AfterJournalSync" => FaultPoint::AfterJournalSync,
            "AfterActiveCredentialInstall" => FaultPoint::AfterActiveCredentialInstall,
            "AfterGlobalConfigInstall" => FaultPoint::AfterGlobalConfigInstall,
            "AfterSequenceInstall" => FaultPoint::AfterSequenceInstall,
            "AfterCommitSync" => FaultPoint::AfterCommitSync,
            "BeforeRollbackConfig" => FaultPoint::BeforeRollbackConfig,
            "AfterRecoveryJournalRemoval" => FaultPoint::AfterRecoveryJournalRemoval,
            other => panic!("unknown crash fault point {other}"),
        }
    }

    fn age_crashed_claude_locks() {
        for path in [
            crate::paths::oauth_refresh_lock_dir(),
            crate::paths::credentials_lock_dir(),
            crate::paths::global_config_lock_dir(),
        ] {
            if path.exists() {
                crate::claude_locks::age_lock_for_test(&path, Duration::from_secs(61)).unwrap();
            }
        }
    }

    fn transaction_fixture_at(
        vault: &std::path::Path,
    ) -> (
        CredentialStore<TestHost>,
        SwitchPlan,
        Vec<u8>,
        Vec<u8>,
        Vec<u8>,
    ) {
        fs::create_dir_all(crate::paths::claude_config_home()).unwrap();
        let active =
            br#"{"claudeAiOauth":{"accessToken":"old","refreshToken":"old-refresh"}}"#.to_vec();
        fs::write(crate::paths::credentials_path(), &active).unwrap();
        let config = serde_json::to_vec_pretty(&json!({
            "oauthAccount": {"emailAddress": "old@example.com"},
            "unrelated": {"preserve": true}
        }))
        .unwrap();
        fs::write(crate::paths::global_config_path(), &config).unwrap();
        let sequence_value = json!({
            "activeAccountNumber": 1,
            "accounts": {
                "1": {"email": "old@example.com"},
                "2": {"email": "target@example.com"}
            }
        });
        let sequence = serde_json::to_vec_pretty(&sequence_value).unwrap();
        let sequence_path = vault.join("sequence.json");
        fs::write(&sequence_path, &sequence).unwrap();
        let Value::Object(sequence_map) = sequence_value else {
            unreachable!()
        };
        let store = CredentialStore::new(TestHost {
            credentials: vault.join("credentials"),
        });
        let plan = SwitchPlan {
            target: JournalTarget {
                number: "2".to_string(),
                email: "target@example.com".to_string(),
                stable_key: "email:target@example.com".to_string(),
                credential_generation: "sha256-full:target".to_string(),
            },
            target_credentials:
                r#"{"claudeAiOauth":{"accessToken":"target","refreshToken":"target-refresh"}}"#
                    .to_string(),
            target_oauth: json!({"emailAddress": "target@example.com"}),
            sequence: sequence_map,
            sequence_path,
            global_config_path: crate::paths::global_config_path(),
            outgoing: OutgoingDestination::Managed {
                number: "1".to_string(),
                email: "old@example.com".to_string(),
                config_backup_path: vault.join("configs/old.json"),
            },
        };
        (store, plan, active, config, sequence)
    }

    fn transaction_fixture(
        env: &TestEnv,
    ) -> (
        CredentialStore<TestHost>,
        SwitchPlan,
        Vec<u8>,
        Vec<u8>,
        Vec<u8>,
    ) {
        transaction_fixture_at(env.vault.path())
    }

    #[test]
    fn transaction_every_precommit_fault_restores_exact_live_state() {
        let points = [
            FaultPoint::AfterJournalSync,
            FaultPoint::AfterStageConfig,
            FaultPoint::AfterStageSequence,
            FaultPoint::AfterOutgoingCapture,
            FaultPoint::AfterActiveCredentialInstall,
            FaultPoint::AfterCredentialPhaseSync,
            FaultPoint::AfterGlobalConfigInstall,
            FaultPoint::AfterConfigPhaseSync,
            FaultPoint::AfterSequenceInstall,
            FaultPoint::AfterSequencePhaseSync,
        ];
        for point in points {
            let env = setup();
            let (mut store, plan, active, config, sequence) = transaction_fixture(&env);
            assert!(execute_locked(&mut store, plan.clone(), &SingleFault(point)).is_err());
            assert_eq!(
                fs::read(crate::paths::credentials_path()).unwrap(),
                active,
                "{point:?}"
            );
            assert_eq!(
                fs::read(crate::paths::global_config_path()).unwrap(),
                config,
                "{point:?}"
            );
            assert_eq!(
                fs::read(&plan.sequence_path).unwrap(),
                sequence,
                "{point:?}"
            );
            assert!(
                !JournalStore::new(env.vault.path()).path().exists(),
                "{point:?}"
            );
            assert!(fs::read_dir(crate::paths::claude_config_home())
                .unwrap()
                .all(|entry| !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".stage")));
            drop(env);
        }
    }

    #[test]
    fn transaction_postcommit_fault_retains_committed_journal_and_target_state() {
        for point in [
            FaultPoint::AfterCommitSync,
            FaultPoint::BeforeVerification,
            FaultPoint::BeforeCleanup,
        ] {
            let env = setup();
            let (mut store, plan, active, _, _) = transaction_fixture(&env);
            assert!(execute_locked(&mut store, plan.clone(), &SingleFault(point)).is_err());
            assert_ne!(
                fs::read(crate::paths::credentials_path()).unwrap(),
                active,
                "{point:?}"
            );
            let journal = JournalStore::new(env.vault.path()).load().unwrap().unwrap();
            assert_eq!(journal.phase, JournalPhase::Committed, "{point:?}");
            drop(env);
        }
    }

    #[test]
    fn transaction_success_verifies_and_removes_recovery_artifacts() {
        let env = setup();
        let (mut store, plan, active, _, _) = transaction_fixture(&env);
        execute_locked(&mut store, plan.clone(), &NoFaults).unwrap();
        assert_ne!(fs::read(crate::paths::credentials_path()).unwrap(), active);
        assert!(!JournalStore::new(env.vault.path()).path().exists());
        let recovery_root = env.vault.path().join("switch-recovery");
        assert!(!recovery_root.exists() || fs::read_dir(recovery_root).unwrap().next().is_none());
        let sequence: Value =
            serde_json::from_slice(&fs::read(plan.sequence_path).unwrap()).unwrap();
        assert_eq!(sequence["activeAccountNumber"], 2);
        let config: Value =
            serde_json::from_slice(&fs::read(crate::paths::global_config_path()).unwrap()).unwrap();
        assert_eq!(config["unrelated"]["preserve"], true);
        assert_eq!(config["oauthAccount"]["emailAddress"], "target@example.com");
        let mut outgoing_store = CredentialStore::new(TestHost {
            credentials: env.vault.path().join("credentials"),
        });
        assert_eq!(
            outgoing_store.read_account_credentials("1", "old@example.com"),
            String::from_utf8(active).unwrap()
        );
        assert_eq!(
            fs::read_to_string(env.vault.path().join("configs/old.json")).unwrap(),
            r#"{"oauthAccount":{"emailAddress":"old@example.com"}}"#
        );
    }

    #[test]
    fn transaction_keeps_claude_codes_key_order_in_the_global_config() {
        let env = setup();
        let (mut store, plan, _, _, _) = transaction_fixture(&env);
        fs::write(
            crate::paths::global_config_path(),
            r#"{"zeta":1,"knownAccounts":{"u-2":{"emailAddress":"b@example.com"},"u-1":{"emailAddress":"a@example.com"}},"oauthAccount":{"emailAddress":"old@example.com"},"alpha":{"y":1,"x":2}}"#,
        )
        .unwrap();

        execute_locked(&mut store, plan, &NoFaults).unwrap();

        let text = fs::read_to_string(crate::paths::global_config_path()).unwrap();
        let config: Map<String, Value> = serde_json::from_str(&text).unwrap();
        let keys =
            |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
        assert_eq!(
            config.keys().cloned().collect::<Vec<_>>(),
            ["zeta", "knownAccounts", "oauthAccount", "alpha"]
        );
        assert_eq!(keys(&config["knownAccounts"]), ["u-2", "u-1"]);
        assert_eq!(keys(&config["alpha"]), ["y", "x"]);
        assert!(text.find("\"knownAccounts\"").unwrap() < text.find("\"oauthAccount\"").unwrap());
        assert_eq!(config["oauthAccount"]["emailAddress"], "target@example.com");
    }

    #[test]
    fn transaction_fault_before_journal_leaves_no_recovery_artifacts() {
        let env = setup();
        let (mut store, plan, active, config, sequence) = transaction_fixture(&env);
        assert!(execute_locked(
            &mut store,
            plan.clone(),
            &SingleFault(FaultPoint::BeforeJournalWrite),
        )
        .is_err());
        assert_eq!(fs::read(crate::paths::credentials_path()).unwrap(), active);
        assert_eq!(
            fs::read(crate::paths::global_config_path()).unwrap(),
            config
        );
        assert_eq!(fs::read(plan.sequence_path).unwrap(), sequence);
        assert!(!JournalStore::new(env.vault.path()).path().exists());
        let recovery_root = env.vault.path().join("switch-recovery");
        assert!(!recovery_root.exists() || fs::read_dir(recovery_root).unwrap().next().is_none());
    }

    #[test]
    fn recovery_rolls_back_every_noncommitted_phase_and_is_idempotent() {
        for point in [
            FaultPoint::AfterJournalSync,
            FaultPoint::AfterStageSequence,
            FaultPoint::AfterActiveCredentialInstall,
            FaultPoint::AfterCredentialPhaseSync,
            FaultPoint::AfterGlobalConfigInstall,
            FaultPoint::AfterConfigPhaseSync,
            FaultPoint::AfterSequenceInstall,
            FaultPoint::AfterSequencePhaseSync,
        ] {
            let env = setup();
            let (mut store, plan, active, config, sequence) = transaction_fixture(&env);
            let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = execute_locked(&mut store, plan.clone(), &PanicFault(point));
            }));
            assert!(crashed.is_err(), "{point:?}");
            assert!(
                JournalStore::new(env.vault.path()).path().exists(),
                "{point:?}"
            );

            let recovered = recover_pending_switch_with(Duration::from_secs(1)).unwrap();
            assert!(matches!(recovered, RecoveryDisposition::RolledBack { .. }));
            assert_eq!(
                fs::read(crate::paths::credentials_path()).unwrap(),
                active,
                "{point:?}"
            );
            assert_eq!(
                fs::read(crate::paths::global_config_path()).unwrap(),
                config,
                "{point:?}"
            );
            assert_eq!(
                fs::read(&plan.sequence_path).unwrap(),
                sequence,
                "{point:?}"
            );
            assert_eq!(
                recover_pending_switch_with(Duration::from_secs(1)).unwrap(),
                RecoveryDisposition::NothingToRecover
            );
            assert!(recovery_requirement().is_none());
            drop(env);
        }
    }

    #[test]
    fn recovery_verifies_a_committed_switch_then_cleans_up() {
        let env = setup();
        let (mut store, plan, active, _, _) = transaction_fixture(&env);
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = execute_locked(&mut store, plan, &PanicFault(FaultPoint::AfterCommitSync));
        }));
        assert!(crashed.is_err());
        assert_ne!(fs::read(crate::paths::credentials_path()).unwrap(), active);
        assert!(matches!(
            recover_pending_switch_with(Duration::from_secs(1)).unwrap(),
            RecoveryDisposition::VerifiedCommitted { .. }
        ));
        assert!(!JournalStore::new(env.vault.path()).path().exists());
        assert!(recovery_requirement().is_none());
    }

    fn crash_at(env: &TestEnv, point: FaultPoint) -> SwitchPlan {
        let (mut store, plan, _, _, _) = transaction_fixture(env);
        crash_plan_at(&mut store, &plan, point);
        plan
    }

    fn crash_plan_at(store: &mut CredentialStore<TestHost>, plan: &SwitchPlan, point: FaultPoint) {
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = execute_locked(store, plan.clone(), &PanicFault(point));
        }));
        assert!(crashed.is_err(), "{point:?}");
    }

    fn oauth_login(refresh: &str, account: Option<&str>, expires_at: f64) -> String {
        let mut login = json!({"claudeAiOauth": {
            "accessToken": format!("access-{refresh}"),
            "refreshToken": refresh,
            "expiresAt": expires_at,
        }});
        if let Some(account) = account {
            login["claudeAiOauth"]["accountUuid"] = account.into();
        }
        login.to_string()
    }

    fn recover() -> RecoveryDisposition {
        let recovered = recover_pending_switch_with(Duration::from_secs(1)).unwrap();
        assert!(recovery_requirement().is_none());
        assert_eq!(
            recover_pending_switch_with(Duration::from_secs(1)).unwrap(),
            RecoveryDisposition::NothingToRecover
        );
        recovered
    }

    fn live_login() -> String {
        fs::read_to_string(crate::paths::credentials_path()).unwrap()
    }

    fn live_json(path: &std::path::Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn gui_store() -> CredentialStore<crate::switcher::GuiStoreHost> {
        CredentialStore::new(crate::switcher::GuiStoreHost)
    }

    fn set_aside() -> Vec<String> {
        let mut logins: Vec<String> = gui_store()
            .displaced_logins()
            .into_iter()
            .map(|kept| kept.login)
            .collect();
        logins.sort();
        logins
    }

    #[test]
    fn recovery_keeps_a_login_renewed_after_the_crash_at_every_step() {
        // From the capture of the outgoing login until the installed one is
        // recorded, the journal can't tell which of the two was live.
        for (point, account) in [
            (FaultPoint::AfterJournalSync, Some(1)),
            (FaultPoint::AfterStageSequence, Some(1)),
            (FaultPoint::AfterOutgoingCapture, None),
            (FaultPoint::AfterActiveCredentialInstall, None),
            (FaultPoint::AfterCredentialPhaseSync, Some(2)),
            (FaultPoint::AfterGlobalConfigInstall, Some(2)),
            (FaultPoint::AfterConfigPhaseSync, Some(2)),
            (FaultPoint::AfterSequenceInstall, Some(2)),
            (FaultPoint::AfterSequencePhaseSync, Some(2)),
        ] {
            let env = setup();
            let plan = crash_at(&env, point);
            let email = ["old@example.com", "target@example.com"][account.unwrap_or(1) - 1];
            fs::create_dir_all(env.vault.path().join("configs")).unwrap();
            fs::write(
                env.vault
                    .path()
                    .join("configs/.claude-config-2-target@example.com.json"),
                json!({"oauthAccount": {"emailAddress": "target@example.com"}}).to_string(),
            )
            .unwrap();
            let renewed = oauth_login("renewed", None, 9e12);
            fs::write(crate::paths::credentials_path(), &renewed).unwrap();

            let recovered = recover();

            assert!(
                matches!(recovered, RecoveryDisposition::KeptLaterLogin { .. }),
                "{point:?}"
            );
            assert_eq!(live_login(), renewed, "{point:?}");
            let sequence = live_json(&plan.sequence_path);
            assert_eq!(sequence["activeAccountNumber"], json!(account), "{point:?}");
            let config = live_json(&crate::paths::global_config_path());
            assert_eq!(config["oauthAccount"]["emailAddress"], email, "{point:?}");
            assert_eq!(config["unrelated"]["preserve"], true);
            if account.is_none() {
                let named = sequence.as_object().unwrap().get("activeAccountNumber");
                assert!(
                    named.is_some(),
                    "{point:?}: marked as unknown, not left out"
                );
            }
            // Whose it is was only inferred, so a copy is kept.
            assert!(set_aside().contains(&renewed), "{point:?}");
            if account != Some(1) {
                let outgoing = gui_store().read_account_credentials("1", "old@example.com");
                assert!(outgoing.contains("old-refresh"), "{point:?}");
            }
            assert!(
                !env.vault.path().join("switch-recovery").exists() || {
                    let left = fs::read_dir(env.vault.path().join("switch-recovery")).unwrap();
                    left.count() == 0
                }
            );
            drop(env);
        }
    }

    #[test]
    fn ids_name_the_owner_even_when_the_crash_leaves_it_open() {
        let env = setup();
        let (mut store, mut plan, _, _, _) = transaction_fixture(&env);
        for (number, uuid) in [("1", "u-1"), ("2", "u-2")] {
            plan.sequence["accounts"][number]["uuid"] = uuid.into();
        }
        let registry = Value::Object(plan.sequence.clone()).to_string();
        fs::write(&plan.sequence_path, registry).unwrap();
        crash_plan_at(&mut store, &plan, FaultPoint::AfterActiveCredentialInstall);
        let renewed = oauth_login("renewed", Some("u-2"), 9e12);
        fs::write(crate::paths::credentials_path(), &renewed).unwrap();

        recover();

        assert_eq!(live_login(), renewed);
        assert_eq!(live_json(&plan.sequence_path)["activeAccountNumber"], 2);
        let saved = gui_store().read_account_credentials("2", "target@example.com");
        assert_eq!(saved, renewed);
    }

    #[test]
    fn recovery_saves_a_later_login_to_the_account_its_ids_name() {
        let env = setup();
        let (mut store, mut plan, _, _, _) = transaction_fixture(&env);
        // The registry knows the ids; the crash comes before the settings name
        // the target.
        for (number, uuid) in [("1", "u-1"), ("2", "u-2")] {
            plan.sequence["accounts"][number]["uuid"] = uuid.into();
        }
        let registry = Value::Object(plan.sequence.clone()).to_string();
        fs::write(&plan.sequence_path, registry).unwrap();
        crash_plan_at(&mut store, &plan, FaultPoint::AfterCredentialPhaseSync);
        // Someone signed in to the first account again.
        let signed_in = oauth_login("signed-in", Some("u-1"), 9e12);
        fs::write(crate::paths::credentials_path(), &signed_in).unwrap();

        let recovered = recover();

        assert!(matches!(
            recovered,
            RecoveryDisposition::KeptLaterLogin { .. }
        ));
        assert_eq!(live_login(), signed_in);
        assert_eq!(
            gui_store().read_account_credentials("1", "old@example.com"),
            signed_in
        );
        assert!(set_aside().is_empty());
        assert_eq!(live_json(&plan.sequence_path)["activeAccountNumber"], 1);
        let config = live_json(&crate::paths::global_config_path());
        assert_eq!(config["oauthAccount"]["emailAddress"], "old@example.com");
    }

    #[test]
    fn recovery_leaves_a_sign_in_to_an_unknown_account_alone() {
        let env = setup();
        let plan = crash_at(&env, FaultPoint::AfterSequencePhaseSync);
        let stranger = oauth_login("stranger", None, 9e12);
        fs::write(crate::paths::credentials_path(), &stranger).unwrap();
        let config = json!({"oauthAccount": {"emailAddress": "new@example.com"}}).to_string();
        fs::write(crate::paths::global_config_path(), &config).unwrap();
        let sequence = fs::read(&plan.sequence_path).unwrap();

        assert!(matches!(
            recover(),
            RecoveryDisposition::KeptLaterLogin { .. }
        ));

        assert_eq!(live_login(), stranger);
        assert_eq!(
            fs::read_to_string(crate::paths::global_config_path()).unwrap(),
            config
        );
        assert_eq!(fs::read(&plan.sequence_path).unwrap(), sequence);
        assert_eq!(set_aside(), [stranger]);
        let outgoing = gui_store().read_account_credentials("1", "old@example.com");
        assert!(outgoing.contains("old-refresh"));
    }

    #[test]
    fn recovery_keeps_settings_changed_after_the_crash() {
        let env = setup();
        let (mut store, plan, active, _, sequence) = transaction_fixture(&env);
        crash_plan_at(&mut store, &plan, FaultPoint::AfterSequencePhaseSync);
        let path = crate::paths::global_config_path();
        let mut config = live_json(&path);
        config["numStartups"] = 7.into();
        fs::write(&path, config.to_string()).unwrap();

        assert!(matches!(recover(), RecoveryDisposition::RolledBack { .. }));

        let config = live_json(&path);
        assert_eq!(config["numStartups"], 7);
        assert_eq!(config["unrelated"]["preserve"], true);
        assert_eq!(config["oauthAccount"]["emailAddress"], "old@example.com");
        assert_eq!(live_login().as_bytes(), active);
        assert_eq!(fs::read(&plan.sequence_path).unwrap(), sequence);
    }

    #[test]
    fn recovery_never_puts_back_a_login_its_account_has_renewed() {
        let env = setup();
        let (mut store, plan, _, _, _) = transaction_fixture(&env);
        fs::write(
            crate::paths::credentials_path(),
            oauth_login("old-refresh", None, 1e12),
        )
        .unwrap();
        crash_plan_at(&mut store, &plan, FaultPoint::AfterSequencePhaseSync);
        // Recovery was put off, and meanwhile the idle account was renewed.
        let renewed = oauth_login("renewed", None, 9e12);
        gui_store()
            .write_account_credentials("1", "old@example.com", &renewed)
            .unwrap();

        assert!(matches!(recover(), RecoveryDisposition::RolledBack { .. }));

        assert_eq!(live_login(), renewed);
        assert_eq!(
            gui_store().read_account_credentials("1", "old@example.com"),
            renewed
        );
        assert_eq!(live_json(&plan.sequence_path)["activeAccountNumber"], 1);
    }

    /// Another program has the live login open from the moment recovery has seen
    /// it until recovery would put the old one back.
    #[cfg(windows)]
    #[derive(Default)]
    struct HoldsLiveLogin(std::sync::Mutex<Option<fs::File>>);

    #[cfg(windows)]
    impl FaultInjector for HoldsLiveLogin {
        fn hit(&self, point: FaultPoint) -> Result<(), InjectedFault> {
            use std::os::windows::fs::OpenOptionsExt;

            let mut held = self.0.lock().unwrap();
            if point == FaultPoint::AfterRecoverySnapshot {
                let mut exclusive = fs::OpenOptions::new();
                exclusive.read(true).share_mode(0);
                *held = Some(exclusive.open(crate::paths::credentials_path()).unwrap());
            } else {
                *held = None;
            }
            Ok(())
        }
    }

    #[cfg(windows)]
    #[test]
    fn recovery_keeps_a_later_login_it_can_no_longer_open() {
        let env = setup();
        let plan = crash_at(&env, FaultPoint::AfterSequencePhaseSync);
        let renewed = oauth_login("renewed", None, 9e12);
        fs::write(crate::paths::credentials_path(), &renewed).unwrap();

        let faults = HoldsLiveLogin::default();
        let recovered = recover_pending_switch_with_faults(Duration::from_secs(1), &faults);

        assert!(matches!(
            recovered.unwrap(),
            RecoveryDisposition::KeptLaterLogin { .. }
        ));
        assert_eq!(live_login(), renewed);
        assert_eq!(live_json(&plan.sequence_path)["activeAccountNumber"], 2);
    }

    #[test]
    fn recovery_waits_for_a_slot_it_cannot_read() {
        // A login in the slot is newer than the one from before the switch.
        for point in [
            FaultPoint::AfterSequencePhaseSync,
            FaultPoint::AfterCommitSync,
        ] {
            let env = setup();
            let (mut store, plan, _, _, _) = transaction_fixture(&env);
            let old = oauth_login("old-refresh", None, 1e12);
            fs::write(crate::paths::credentials_path(), old).unwrap();
            crash_plan_at(&mut store, &plan, point);
            let live = live_login();
            let newer = oauth_login("newer", None, 9e12);
            gui_store()
                .write_account_credentials("1", "old@example.com", &newer)
                .unwrap();
            let slot = env
                .vault
                .path()
                .join("credentials/.creds-1-old@example.com.enc");
            let saved = fs::read(&slot).unwrap();
            fs::write(&slot, "?").unwrap();

            assert!(recover_pending_switch_with(Duration::from_secs(1)).is_err());

            assert_eq!(fs::read(&slot).unwrap(), b"?", "{point:?}");
            assert_eq!(live_login(), live, "{point:?}");
            assert!(recovery_requirement().is_some());
            assert!(JournalStore::new(env.vault.path()).path().exists());

            fs::write(&slot, saved).unwrap();
            recover();
            let kept = gui_store().read_account_credentials("1", "old@example.com");
            assert_eq!(kept, newer, "{point:?}");
            drop(env);
        }
    }

    #[test]
    fn a_later_login_never_goes_over_a_slot_that_cannot_be_read() {
        let env = setup();
        let (mut store, mut plan, _, _, _) = transaction_fixture(&env);
        for (number, uuid) in [("1", "u-1"), ("2", "u-2")] {
            plan.sequence["accounts"][number]["uuid"] = uuid.into();
        }
        let registry = Value::Object(plan.sequence.clone()).to_string();
        fs::write(&plan.sequence_path, registry).unwrap();
        crash_plan_at(&mut store, &plan, FaultPoint::AfterSequencePhaseSync);
        let renewed = oauth_login("renewed", Some("u-2"), 9e12);
        fs::write(crate::paths::credentials_path(), &renewed).unwrap();
        let slot = env
            .vault
            .path()
            .join("credentials/.creds-2-target@example.com.enc");
        fs::write(&slot, "?").unwrap();

        assert!(recover_pending_switch_with(Duration::from_secs(1)).is_err());

        assert_eq!(fs::read(&slot).unwrap(), b"?");
        assert_eq!(live_login(), renewed);
        fs::remove_file(&slot).unwrap();
        recover();
        assert_eq!(live_login(), renewed);
        let saved = gui_store().read_account_credentials("2", "target@example.com");
        assert_eq!(saved, renewed);
    }

    #[test]
    fn recovery_sets_half_a_file_and_an_unreadable_registry_aside() {
        let env = setup();
        let (mut store, plan, active, config, sequence) = transaction_fixture(&env);
        crash_plan_at(&mut store, &plan, FaultPoint::AfterSequencePhaseSync);
        fs::write(crate::paths::credentials_path(), r#"{"claudeAiOauth":{"#).unwrap();
        fs::write(&plan.sequence_path, "{\"accounts\"").unwrap();

        assert!(matches!(recover(), RecoveryDisposition::RolledBack { .. }));

        assert_eq!(live_login().as_bytes(), active);
        assert_eq!(
            fs::read(crate::paths::global_config_path()).unwrap(),
            config
        );
        assert_eq!(fs::read(&plan.sequence_path).unwrap(), sequence);
        assert_eq!(set_aside(), [r#"{"claudeAiOauth":{"#]);
        assert!(env.vault.path().join("sequence.json.unreadable").exists());
    }

    #[test]
    fn a_finished_switch_never_blocks_after_claude_code_moves_on() {
        let env = setup();
        let (mut store, plan, _, _, _) = transaction_fixture(&env);
        crash_plan_at(&mut store, &plan, FaultPoint::AfterCommitSync);
        let path = crate::paths::global_config_path();
        let mut config = live_json(&path);
        config["numStartups"] = 7.into();
        let config = config.to_string();
        fs::write(&path, &config).unwrap();
        let renewed = oauth_login("renewed", None, 9e12);
        fs::write(crate::paths::credentials_path(), &renewed).unwrap();
        // The saved copy of the login that was replaced got lost.
        fs::remove_file(
            env.vault
                .path()
                .join("credentials/.creds-1-old@example.com.enc"),
        )
        .unwrap();

        assert!(matches!(
            recover(),
            RecoveryDisposition::CommittedThenChanged { .. }
        ));

        assert_eq!(live_login(), renewed);
        assert_eq!(fs::read_to_string(&path).unwrap(), config);
        assert_eq!(live_json(&plan.sequence_path)["activeAccountNumber"], 2);
        let outgoing = gui_store().read_account_credentials("1", "old@example.com");
        assert!(outgoing.contains("old-refresh"));
        execute_locked(&mut store, plan, &NoFaults).unwrap();
    }

    #[test]
    fn recovery_noop_does_not_create_or_touch_any_lock_path() {
        let env = setup();
        assert_eq!(
            recover_pending_switch_with(Duration::from_millis(50)).unwrap(),
            RecoveryDisposition::NothingToRecover
        );
        assert!(!crate::paths::oauth_refresh_lock_dir().exists());
        assert!(!crate::paths::credentials_lock_dir().exists());
        assert!(!crate::paths::global_config_lock_dir().exists());
        assert!(!env.vault.path().join(".lock").exists());
    }

    #[test]
    fn recovery_tamper_failure_retains_journal_and_blocks_the_next_switch() {
        let env = setup();
        let (mut store, plan, _, _, _) = transaction_fixture(&env);
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = execute_locked(
                &mut store,
                plan.clone(),
                &PanicFault(FaultPoint::AfterActiveCredentialInstall),
            );
        }));
        assert!(crashed.is_err());
        let journal_store = JournalStore::new(env.vault.path());
        let journal = journal_store.load().unwrap().unwrap();
        let crate::recovery_store::ProtectedArtifactRef::File { relative_path, .. } =
            journal.active_credential.before.as_ref().unwrap()
        else {
            panic!("test recovery backend must be file based");
        };
        fs::write(
            env.vault.path().join(relative_path),
            crate::credentials::protect_bytes(b"tampered").unwrap(),
        )
        .unwrap();

        assert!(recover_pending_switch_with(Duration::from_secs(1)).is_err());
        assert!(journal_store.path().exists());
        assert!(recovery_requirement().is_some());
        let before = fs::read(crate::paths::credentials_path()).unwrap();
        assert!(matches!(
            execute_locked(&mut store, plan, &NoFaults),
            Err(TransactionError::RecoveryRequired)
        ));
        assert_eq!(fs::read(crate::paths::credentials_path()).unwrap(), before);
        set_recovery_requirement(None);
    }

    #[test]
    fn process_death_child() {
        let Ok(vault) = std::env::var("CC_LOGINS_CRASH_TEST_VAULT") else {
            return;
        };
        let _store_root = StoreRootGuard::set(PathBuf::from(&vault));
        if let Ok(point) = std::env::var("CC_LOGINS_CRASH_TEST_RECOVERY_POINT") {
            let _ = recover_pending_switch_with_faults(
                Duration::from_secs(2),
                &AbortFault(fault_from_name(&point)),
            );
            panic!("recovery crash fault was not reached");
        }
        let point = fault_from_name(
            &std::env::var("CC_LOGINS_CRASH_TEST_POINT")
                .expect("crash child requires a fault point"),
        );
        let (mut store, plan, _, _, _) = transaction_fixture_at(std::path::Path::new(&vault));
        let _locks = acquire_live_state_locks(Duration::from_secs(2)).unwrap();
        let _ = execute_locked(&mut store, plan, &AbortFault(point));
        panic!("crash fault was not reached");
    }

    #[test]
    fn crash_restart_matrix_recovers_after_real_process_termination() {
        for (point, committed) in [
            ("AfterJournalSync", false),
            ("AfterActiveCredentialInstall", false),
            ("AfterGlobalConfigInstall", false),
            ("AfterSequenceInstall", false),
            ("AfterCommitSync", true),
        ] {
            let env = setup();
            let (_, plan, active, config, sequence) = transaction_fixture(&env);
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg("switch_transaction::tests::process_death_child")
                .arg("--nocapture")
                .env("CC_LOGINS_CRASH_TEST_VAULT", env.vault.path())
                .env("CC_LOGINS_CRASH_TEST_POINT", point)
                .env("HOME", env._home_dir.path())
                .env("USERPROFILE", env._home_dir.path())
                .env("CLAUDE_CONFIG_DIR", env._config_dir.path())
                .env_remove("XDG_DATA_HOME")
                .env_remove("WSL_DISTRO_NAME")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(!status.success(), "child did not terminate at {point}");
            assert!(JournalStore::new(env.vault.path()).path().exists());
            age_crashed_claude_locks();

            let disposition = recover_pending_switch_with(Duration::from_secs(2)).unwrap();
            if committed {
                assert!(matches!(
                    disposition,
                    RecoveryDisposition::VerifiedCommitted { .. }
                ));
                assert_ne!(fs::read(crate::paths::credentials_path()).unwrap(), active);
            } else {
                assert!(matches!(
                    disposition,
                    RecoveryDisposition::RolledBack { .. }
                ));
                assert_eq!(fs::read(crate::paths::credentials_path()).unwrap(), active);
                assert_eq!(
                    fs::read(crate::paths::global_config_path()).unwrap(),
                    config
                );
                assert_eq!(fs::read(&plan.sequence_path).unwrap(), sequence);
            }
            assert!(!JournalStore::new(env.vault.path()).path().exists());
            drop(env);
        }
    }

    #[test]
    fn a_login_renewed_after_a_real_process_death_survives_the_restart() {
        for (point, active) in [("AfterJournalSync", 1), ("AfterSequenceInstall", 2)] {
            let env = setup();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg("switch_transaction::tests::process_death_child")
                .arg("--nocapture")
                .env("CC_LOGINS_CRASH_TEST_VAULT", env.vault.path())
                .env("CC_LOGINS_CRASH_TEST_POINT", point)
                .env("HOME", env._home_dir.path())
                .env("USERPROFILE", env._home_dir.path())
                .env("CLAUDE_CONFIG_DIR", env._config_dir.path())
                .env_remove("XDG_DATA_HOME")
                .env_remove("WSL_DISTRO_NAME")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(!status.success(), "child did not terminate at {point}");
            age_crashed_claude_locks();
            let renewed = oauth_login("renewed", None, 9e12);
            fs::write(crate::paths::credentials_path(), &renewed).unwrap();

            assert!(matches!(
                recover(),
                RecoveryDisposition::KeptLaterLogin { .. }
            ));
            assert_eq!(live_login(), renewed, "{point}");
            let sequence = live_json(&env.vault.path().join("sequence.json"));
            assert_eq!(sequence["activeAccountNumber"], active, "{point}");
            drop(env);
        }
    }

    #[test]
    fn second_process_death_during_recovery_remains_recoverable() {
        let env = setup();
        let (_, plan, active, config, sequence) = transaction_fixture(&env);
        let executable = std::env::current_exe().unwrap();
        let child_args = [
            "--exact",
            "switch_transaction::tests::process_death_child",
            "--nocapture",
        ];
        let first = std::process::Command::new(&executable)
            .args(child_args)
            .env("CC_LOGINS_CRASH_TEST_VAULT", env.vault.path())
            .env("CC_LOGINS_CRASH_TEST_POINT", "AfterActiveCredentialInstall")
            .env("HOME", env._home_dir.path())
            .env("USERPROFILE", env._home_dir.path())
            .env("CLAUDE_CONFIG_DIR", env._config_dir.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("WSL_DISTRO_NAME")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!first.success());
        age_crashed_claude_locks();

        let second = std::process::Command::new(&executable)
            .args(child_args)
            .env("CC_LOGINS_CRASH_TEST_VAULT", env.vault.path())
            .env(
                "CC_LOGINS_CRASH_TEST_RECOVERY_POINT",
                "BeforeRollbackConfig",
            )
            .env("HOME", env._home_dir.path())
            .env("USERPROFILE", env._home_dir.path())
            .env("CLAUDE_CONFIG_DIR", env._config_dir.path())
            .env_remove("CC_LOGINS_CRASH_TEST_POINT")
            .env_remove("XDG_DATA_HOME")
            .env_remove("WSL_DISTRO_NAME")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!second.success());
        assert!(JournalStore::new(env.vault.path()).path().exists());
        age_crashed_claude_locks();

        assert!(matches!(
            recover_pending_switch_with(Duration::from_secs(2)).unwrap(),
            RecoveryDisposition::RolledBack { .. }
        ));
        assert_eq!(fs::read(crate::paths::credentials_path()).unwrap(), active);
        assert_eq!(
            fs::read(crate::paths::global_config_path()).unwrap(),
            config
        );
        assert_eq!(fs::read(plan.sequence_path).unwrap(), sequence);
        assert!(!JournalStore::new(env.vault.path()).path().exists());
    }

    #[test]
    fn process_death_after_recovery_journal_removal_never_blocks_restart() {
        let env = setup();
        let executable = std::env::current_exe().unwrap();
        let child_args = [
            "--exact",
            "switch_transaction::tests::process_death_child",
            "--nocapture",
        ];
        let first = std::process::Command::new(&executable)
            .args(child_args)
            .env("CC_LOGINS_CRASH_TEST_VAULT", env.vault.path())
            .env("CC_LOGINS_CRASH_TEST_POINT", "AfterActiveCredentialInstall")
            .env("HOME", env._home_dir.path())
            .env("USERPROFILE", env._home_dir.path())
            .env("CLAUDE_CONFIG_DIR", env._config_dir.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("WSL_DISTRO_NAME")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!first.success());
        age_crashed_claude_locks();

        let second = std::process::Command::new(&executable)
            .args(child_args)
            .env("CC_LOGINS_CRASH_TEST_VAULT", env.vault.path())
            .env(
                "CC_LOGINS_CRASH_TEST_RECOVERY_POINT",
                "AfterRecoveryJournalRemoval",
            )
            .env("HOME", env._home_dir.path())
            .env("USERPROFILE", env._home_dir.path())
            .env("CLAUDE_CONFIG_DIR", env._config_dir.path())
            .env_remove("CC_LOGINS_CRASH_TEST_POINT")
            .env_remove("XDG_DATA_HOME")
            .env_remove("WSL_DISTRO_NAME")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!second.success());

        assert!(
            !JournalStore::new(env.vault.path()).path().exists(),
            "the durable journal must disappear before dispensable recovery blobs"
        );
        assert_eq!(
            recover_pending_switch_with(Duration::from_millis(50)).unwrap(),
            RecoveryDisposition::NothingToRecover
        );
        assert!(recovery_requirement().is_none());
    }

    #[test]
    fn locks_hold_every_claude_directory_and_the_vault() {
        let env = setup();
        let locks = acquire_live_state_locks(Duration::from_millis(100)).unwrap();
        assert!(crate::paths::oauth_refresh_lock_dir().is_dir());
        assert!(crate::paths::credentials_lock_dir().is_dir());
        assert!(crate::paths::global_config_lock_dir().is_dir());
        assert!(env.vault.path().join(".lock").exists());
        drop(locks);
    }

    #[test]
    fn active_refresh_locks_omit_config_but_hold_credentials_and_vault() {
        let env = setup();
        fs::create_dir(crate::paths::global_config_lock_dir()).unwrap();

        let locks = acquire_active_refresh_locks(Duration::from_millis(100)).unwrap();

        assert!(crate::paths::oauth_refresh_lock_dir().is_dir());
        assert!(crate::paths::credentials_lock_dir().is_dir());
        assert!(env.vault.path().join(".lock").exists());
        drop(locks);
    }

    #[test]
    fn locks_primary_contention_touches_no_later_lock() {
        let env = setup();
        fs::create_dir(crate::paths::oauth_refresh_lock_dir()).unwrap();
        assert!(acquire_live_state_locks(Duration::from_millis(30)).is_err());
        assert!(!crate::paths::credentials_lock_dir().exists());
        assert!(!crate::paths::global_config_lock_dir().exists());
        assert!(!env.vault.path().join(".lock").exists());
    }

    #[test]
    fn locks_legacy_contention_releases_primary() {
        let env = setup();
        fs::create_dir(crate::paths::credentials_lock_dir()).unwrap();
        assert!(acquire_live_state_locks(Duration::from_millis(30)).is_err());
        assert!(!crate::paths::oauth_refresh_lock_dir().exists());
        assert!(!crate::paths::global_config_lock_dir().exists());
        assert!(!env.vault.path().join(".lock").exists());
    }

    #[test]
    fn locks_config_contention_releases_credentials() {
        let env = setup();
        fs::create_dir(crate::paths::global_config_lock_dir()).unwrap();
        assert!(acquire_live_state_locks(Duration::from_millis(30)).is_err());
        assert!(!crate::paths::oauth_refresh_lock_dir().exists());
        assert!(!crate::paths::credentials_lock_dir().exists());
        assert!(!env.vault.path().join(".lock").exists());
    }

    #[test]
    fn locks_vault_contention_releases_every_claude_lock() {
        let env = setup();
        let _held =
            crate::locking::acquire_or_err(env.vault.path().join(".lock"), Duration::from_secs(1))
                .unwrap();
        assert!(acquire_live_state_locks(Duration::from_millis(30)).is_err());
        assert!(!crate::paths::oauth_refresh_lock_dir().exists());
        assert!(!crate::paths::credentials_lock_dir().exists());
        assert!(!crate::paths::global_config_lock_dir().exists());
    }
}
