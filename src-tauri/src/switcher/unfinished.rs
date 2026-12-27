//! Logins a process staged and died before putting in place.
//!
//! Renewing a login uses the old one up, so a stage left behind can be the only
//! copy of the new one. None goes before its login is known to be kept.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::active_usage::{backup_is_newer, same_oauth_lineage};
use super::displaced::{registered, Registered};
use super::error::SwitchError;
use super::orphans::SlotFileKind;
use super::registry::{credentials_dir, read_sequence_data, GuiStoreHost};
use super::switch::tokens_wiped;
use crate::credentials::{looks_like_api_key, unwrap_credential, CredentialStore};
use crate::durable_fs::{abandoned_stages, AbandonedStage};
use crate::{links, oauth};

const LIVE_FILE: &str = ".credentials.json";

/// Keep the login in every stage left in the vault, in the linked accounts'
/// folders and in Claude Code's own, then delete the stage. One that can't be
/// read or kept stays where it is, and all do while the registry can't be read.
/// Returns how many stages are gone.
pub(super) fn sweep_login_stages(homes: &[PathBuf]) -> usize {
    let mut store = CredentialStore::new(GuiStoreHost);
    let Some(accounts) = read_sequence_data().and_then(|data| registered(&mut store, &data)) else {
        return 0;
    };
    let mut removed = 0;
    let mut settle = |stage: &AbandonedStage, kept: Result<(), SwitchError>| match kept {
        Ok(()) => removed += usize::from(stage.remove()),
        Err(error) => log::warn!("left an unfinished write of a login in place: {error}"),
    };
    for stage in abandoned_stages(&credentials_dir(), None) {
        let kept = keep_vault_login(&mut store, &accounts, &stage);
        settle(&stage, kept);
    }
    for home in homes {
        for stage in abandoned_stages(home, Some(&[LIVE_FILE])) {
            let kept = keep_home_login(&mut store, &accounts, home, &stage);
            settle(&stage, kept);
        }
    }
    removed
}

fn keep_vault_login(
    store: &mut CredentialStore<GuiStoreHost>,
    accounts: &[Registered],
    stage: &AbandonedStage,
) -> Result<(), SwitchError> {
    let target = stage.target.as_str();
    if !target.ends_with(".enc") && !target.ends_with(".enc.prev") {
        return Ok(()); // The list of what is set aside, which holds no login.
    }
    let raw = std::fs::read_to_string(&stage.path)?;
    if raw.trim().is_empty() {
        return Ok(());
    }
    let login = unwrap_credential(&raw).map_err(SwitchError::InvalidCredential)?;
    if login.trim().is_empty() || tokens_wiped(&login) {
        return Ok(());
    }
    let entry = stage.path.with_file_name(target);
    if target.starts_with(".unclaimed-") && !entry.try_exists()? {
        // Its name says all there is to know about it.
        crate::durable_fs::replace(&stage.path, &entry)?;
        return Ok(());
    }
    let slot = SlotFileKind::Credentials
        .parse(target)
        .filter(|_| target.ends_with(".enc"))
        .and_then(|(number, email)| {
            accounts.iter().find(|account| {
                account.number == number.to_string()
                    && account.account.email.trim().eq_ignore_ascii_case(&email)
                    && links::login_home(&account.number, &account.account.email).is_none()
            })
        });
    keep(store, accounts, slot, &login)
}

fn keep_home_login(
    store: &mut CredentialStore<GuiStoreHost>,
    accounts: &[Registered],
    home: &Path,
    stage: &AbandonedStage,
) -> Result<(), SwitchError> {
    let login = String::from_utf8_lossy(&std::fs::read(&stage.path)?).into_owned();
    let is_login = oauth::extract_oauth_data(&login).is_some() || looks_like_api_key(Some(&login));
    if !is_login || tokens_wiped(&login) {
        return Ok(());
    }
    let linked = accounts.iter().find(|account| {
        links::login_home(&account.number, &account.account.email).as_deref() == Some(home)
    });
    keep(store, accounts, linked, &login)
}

/// Make sure `login` is saved. `slot` is the account it was being saved for: it
/// gets the login if that is the newer one. Otherwise a copy is set aside,
/// unless some account has it already.
fn keep(
    store: &mut CredentialStore<GuiStoreHost>,
    accounts: &[Registered],
    slot: Option<&Registered>,
    login: &str,
) -> Result<(), SwitchError> {
    if let Some(slot) = slot.filter(|slot| slot.has_ids_of(login) != Some(false)) {
        let (number, email) = (&slot.number, &slot.account.email);
        let saved = store.read_account_credentials_checked(number, email)?;
        if same_oauth_lineage(&saved, login) {
            return Ok(());
        }
        if saved.is_empty() && links::login_home(number, email).is_none() {
            log::warn!("Account {number}: saved a login an earlier run could not finish saving");
            return Ok(store.write_account_credentials(number, email, login)?);
        }
        if backup_is_newer(login, &saved) || tokens_wiped(&saved) {
            match store.stashed_successor_of(number, &saved)? {
                Some((_, kept)) if same_oauth_lineage(&kept, login) => return Ok(()),
                Some(_) => {}
                None => {
                    log::warn!("Account {number}: kept a new login an earlier run left unsaved");
                    return Ok(store.stash_successor(number, &saved, login)?);
                }
            }
        }
    }
    let is_kept = accounts.iter().any(|account| account.has_saved(login))
        || store
            .displaced_logins()
            .iter()
            .any(|kept| same_oauth_lineage(&kept.login, login));
    if is_kept {
        return Ok(());
    }
    log::warn!("set aside a login an earlier run left unsaved");
    let mut context = Map::new();
    context.insert(
        "reason".to_string(),
        Value::String("unfinished-write".to_string()),
    );
    store.write_unclaimed_credential(login, context)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use crate::oauth_refresh::GenerationStore;
    use crate::paths;
    use crate::switcher::generation_store::GuiGenerationStore;
    use crate::switcher::registry::{accounts_file, credentials_dir};
    use crate::switcher::sweep_unfinished_writes;
    use crate::switcher::test_fixtures::{
        bravo_identity, expiring_oauth_creds_json, seed_two_accounts, setup_env,
    };

    const BRAVO: &str = ".creds-2-bravo@example.com.enc";

    fn login(refresh: &str, expires_at: f64) -> String {
        expiring_oauth_creds_json(refresh, &format!("access-{refresh}"), expires_at)
    }

    /// The name of a stage whose process is gone: Windows hands out process
    /// numbers in multiples of four, and this is over every limit elsewhere.
    fn stage_name(target: &str) -> String {
        format!(".{target}.4294967291.0.stage")
    }

    /// `login` as a process that died before the last step left it.
    fn vault_stage(target: &str, login: &str) -> PathBuf {
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .write_account_credentials("99", "stage@example.com", login)
            .unwrap();
        let stage = credentials_dir().join(stage_name(target));
        std::fs::rename(
            credentials_dir().join(".creds-99-stage@example.com.enc"),
            &stage,
        )
        .unwrap();
        stage
    }

    fn save_bravo(login: &str) {
        CredentialStore::new(GuiStoreHost)
            .write_account_credentials("2", "bravo@example.com", login)
            .unwrap();
    }

    fn bravo() -> String {
        CredentialStore::new(GuiStoreHost).read_account_credentials("2", "bravo@example.com")
    }

    fn set_aside() -> Vec<String> {
        let kept = CredentialStore::new(GuiStoreHost).displaced_logins();
        kept.into_iter().map(|kept| kept.login).collect()
    }

    #[test]
    fn a_renewed_login_that_never_reached_its_slot_gets_there_at_the_next_start() {
        let _env = setup_env();
        seed_two_accounts();
        save_bravo(&login("spent", 1.0));
        let renewed = login("renewed", 9e12);
        let stage = vault_stage(BRAVO, &renewed);

        sweep_unfinished_writes().unwrap();

        assert!(!stage.exists());
        GuiGenerationStore::new(Duration::from_secs(5))
            .adopt_stashed(&bravo_identity())
            .unwrap();
        assert_eq!(bravo(), renewed);
    }

    #[test]
    fn a_renewed_login_fills_a_slot_the_crash_left_empty() {
        let _env = setup_env();
        seed_two_accounts();
        std::fs::remove_file(credentials_dir().join(BRAVO)).unwrap();
        let renewed = login("renewed", 9e12);
        let stage = vault_stage(BRAVO, &renewed);

        sweep_unfinished_writes().unwrap();

        assert!(!stage.exists());
        assert_eq!(bravo(), renewed);
    }

    #[test]
    fn a_login_saved_elsewhere_is_not_kept_again() {
        let _env = setup_env();
        seed_two_accounts();
        let saved = login("saved", 9e12);
        save_bravo(&saved);
        let live = paths::claude_config_home().join(stage_name(".credentials.json"));
        std::fs::write(&live, &saved).unwrap();
        let stages = [
            vault_stage(BRAVO, &saved),
            vault_stage(&format!("{BRAVO}.prev"), &saved),
            live,
        ];

        assert_eq!(sweep_unfinished_writes().unwrap(), stages.len());

        assert!(stages.iter().all(|stage| !stage.exists()));
        assert_eq!(bravo(), saved);
        assert!(set_aside().is_empty());
        let store = CredentialStore::new(GuiStoreHost);
        assert!(store.stashed_successors("2").unwrap().is_empty());
    }

    #[test]
    fn a_login_no_slot_can_take_is_set_aside() {
        let _env = setup_env();
        seed_two_accounts();
        save_bravo(&login("newest", 9e12));
        let logins = ["older", "of-nobody", "live"].map(|refresh| login(refresh, 1e12));
        let live = paths::claude_config_home().join(stage_name(".credentials.json"));
        std::fs::write(&live, &logins[2]).unwrap();
        let stages = [
            vault_stage(BRAVO, &logins[0]),
            vault_stage(".creds-7-gone@example.com.enc", &logins[1]),
            live,
        ];

        sweep_unfinished_writes().unwrap();

        assert!(stages.iter().all(|stage| !stage.exists()));
        let mut kept = set_aside();
        let mut expected = logins.to_vec();
        kept.sort();
        expected.sort();
        assert_eq!(kept, expected);
    }

    #[test]
    fn a_renewed_login_of_a_linked_account_is_kept_for_its_folder() {
        use sha2::{Digest, Sha256};

        let _env = setup_env();
        seed_two_accounts();
        let hash = crate::hex::lower(&Sha256::digest(b"bravo@example.com"));
        let home = paths::backup_root()
            .join("homes")
            .join(format!("2-{}", &hash[..8]));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".code-logins-home"), "1").unwrap();
        assert_eq!(
            links::login_home("2", "bravo@example.com"),
            Some(home.clone())
        );
        let spent = login("spent", 1.0);
        save_bravo(&spent);
        let renewed = login("renewed", 9e12);
        let stage = home.join(stage_name(LIVE_FILE));
        std::fs::write(&stage, &renewed).unwrap();

        sweep_unfinished_writes().unwrap();

        assert!(!stage.exists());
        assert_eq!(bravo(), spent);
        let store = CredentialStore::new(GuiStoreHost);
        let kept = store.stashed_successor_of("2", &spent).unwrap().unwrap();
        assert_eq!(kept.1, renewed);
    }

    #[test]
    fn an_unfinished_stash_entry_gets_its_name() {
        let _env = setup_env();
        seed_two_accounts();
        save_bravo(&login("spent", 1.0));
        let renewed = login("renewed", 9e12);
        let mut store = CredentialStore::new(GuiStoreHost);
        store
            .stash_successor("2", &login("spent", 1.0), &renewed)
            .unwrap();
        let id = store.stashed_successors("2").unwrap().remove(0).entry_id;
        let entry = format!(".unclaimed-{id}.enc");
        let stage = credentials_dir().join(stage_name(&entry));
        std::fs::rename(credentials_dir().join(&entry), &stage).unwrap();

        sweep_unfinished_writes().unwrap();

        assert!(!stage.exists());
        let kept = store.stashed_successor_of("2", &login("spent", 1.0));
        assert_eq!(kept.unwrap().unwrap().1, renewed);
    }

    #[test]
    fn a_stage_that_cannot_be_read_or_kept_stays() {
        let _env = setup_env();
        seed_two_accounts();
        save_bravo(&login("spent", 1.0));
        let stage = vault_stage(BRAVO, &login("renewed", 9e12));
        let half = credentials_dir().join(stage_name(".creds-1-alpha@example.com.enc"));
        std::fs::write(&half, "{\"v\":1,\"sch").unwrap();

        // Neither the stash nor the slot takes a login.
        crate::credentials::with_failing_protection(|| sweep_unfinished_writes().unwrap());
        assert!(stage.exists() && half.exists());

        // The slot can't be read: it may hold this login or a newer one.
        let slot = credentials_dir().join(BRAVO);
        let saved = std::fs::read(&slot).unwrap();
        std::fs::write(&slot, "?").unwrap();
        sweep_unfinished_writes().unwrap();
        assert!(stage.exists() && half.exists());
        std::fs::write(&slot, saved).unwrap();

        // Without the registry nobody knows what is saved.
        let registry = std::fs::read(accounts_file()).unwrap();
        std::fs::write(accounts_file(), "{").unwrap();
        sweep_unfinished_writes().unwrap();
        assert!(stage.exists() && half.exists());
        std::fs::write(accounts_file(), registry).unwrap();

        sweep_unfinished_writes().unwrap();
        assert!(!stage.exists() && half.exists());
    }
}
