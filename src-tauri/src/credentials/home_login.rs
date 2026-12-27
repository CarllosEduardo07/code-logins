//! The login of a linked account, kept in that account's own folder.

use std::io;
use std::path::Path;

#[cfg(not(all(target_os = "macos", not(test))))]
use super::file_io::atomic_write;
#[cfg(all(target_os = "macos", not(test)))]
use super::keychain::{macos_keychain, read_claude_keychain_item};
use super::types::CredentialError;

#[cfg(all(target_os = "macos", not(test)))]
fn home_keychain_service(home: &Path) -> String {
    crate::switcher::profile_keychain_service(&home.to_string_lossy())
}

/// The login Claude Code uses with `CLAUDE_CONFIG_DIR` set to `home`. An error
/// means it could not be read, `None` that there is none.
pub(crate) fn read_home_login(home: &Path) -> Result<Option<String>, CredentialError> {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let found = read_claude_keychain_item(&home_keychain_service(home))
            .map_err(CredentialError::Snapshot)?;
        if let Some(login) = found.filter(|login| !login.trim().is_empty()) {
            return Ok(Some(login));
        }
    }
    match std::fs::read_to_string(home.join(".credentials.json")) {
        Ok(login) => Ok(Some(login).filter(|login| !login.trim().is_empty())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn write_home_login(home: &Path, login: &str) -> Result<(), CredentialError> {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let account = macos_keychain::keychain_account_name();
        macos_keychain::set_password(&home_keychain_service(home), &account, login)
            .map_err(|error| CredentialError::Write(error.to_string()))
    }
    #[cfg(not(all(target_os = "macos", not(test))))]
    {
        atomic_write(&home.join(".credentials.json"), login.as_bytes())?;
        Ok(())
    }
}

pub(crate) fn delete_home_login(home: &Path) {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let account = macos_keychain::keychain_account_name();
        if let Err(error) = macos_keychain::delete_password(&home_keychain_service(home), &account)
        {
            log::warn!("could not remove a linked account's Keychain entry: {error}");
        }
    }
    let _ = std::fs::remove_file(home.join(".credentials.json"));
}
