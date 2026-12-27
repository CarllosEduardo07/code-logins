//! Logins kept aside because they have no slot to go to.

use std::io;
use std::path::PathBuf;

use serde_json::{Map, Value};

use super::CredentialStore;
use crate::credentials::envelope::unwrap_credential;
use crate::credentials::file_io::{atomic_write, random_hex_suffix};
use crate::credentials::types::{
    fingerprint_hash, CredentialError, DisplacedLogin, StashedSuccessor, StoreHost,
};

impl<H: StoreHost> CredentialStore<H> {
    // -- internal safety copies (unclaimed credentials) ----------------------
    //
    // Write-only preservation for live credential bytes a switch positively
    // attributed to someone other than the outgoing slot. Deliberately 0600
    // files on every platform, unlike the slot backups and `.prev`, which
    // route to the macOS Keychain when it is in use: a failed safety-copy
    // write aborts the switch by design, and that abort path must not
    // inherit the Keychain's failure modes.

    fn stash_manifest_path(&self) -> PathBuf {
        self.host.credentials_dir().join(".unclaimed-manifest.json")
    }

    fn stash_entry_path(&self, entry_id: &str) -> PathBuf {
        self.host
            .credentials_dir()
            .join(format!(".unclaimed-{entry_id}.enc"))
    }

    fn read_stash_manifest(&self) -> Map<String, Value> {
        let path = self.stash_manifest_path();
        if !path.exists() {
            return Map::new();
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                log::warn!("Failed to read unclaimed manifest: {e}");
                return Map::new();
            }
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(mut data)) => match data.remove("entries") {
                Some(Value::Object(entries)) => entries,
                _ => Map::new(),
            },
            Ok(_) => Map::new(),
            Err(e) => {
                log::warn!("Failed to read unclaimed manifest: {e}");
                Map::new()
            }
        }
    }

    fn write_stash_manifest(&self, entries: Map<String, Value>) -> Result<(), CredentialError> {
        std::fs::create_dir_all(self.host.credentials_dir())?;
        let path = self.stash_manifest_path();

        // A corrupt manifest read as {} must not be silently clobbered — the
        // rows are classification evidence. Set it aside.
        if path.exists() {
            let parses = std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .is_some();
            if !parses {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let aside_name = format!(
                    "{}.corrupt-{ts}",
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("manifest")
                );
                let aside = path.with_file_name(aside_name);
                match std::fs::rename(&path, &aside) {
                    Ok(()) => log::warn!(
                        "Unreadable unclaimed manifest preserved as {}",
                        aside
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or_default()
                    ),
                    Err(e) => log::warn!("Could not preserve corrupt unclaimed manifest: {e}"),
                }
            }
        }

        let mut payload = Map::new();
        payload.insert("schemaVersion".to_string(), Value::from(1));
        payload.insert("entries".to_string(), Value::Object(entries));
        let body = serde_json::to_string_pretty(&Value::Object(payload))?;
        atomic_write(&path, body.as_bytes())?;
        Ok(())
    }

    /// Stash a credential of unknown provenance. Returns the entry id.
    ///
    /// Propagates any failure — callers use a successful stash as the
    /// license to overwrite the live store, so a failed one must be loud.
    /// The entry file is written before the manifest: an entry without
    /// manifest metadata is recoverable; a manifest row without bytes is
    /// not.
    pub fn write_unclaimed_credential(
        &mut self,
        credentials: &str,
        context: Map<String, Value>,
    ) -> Result<String, CredentialError> {
        use sha2::{Digest, Sha256};

        let now = chrono::Utc::now();
        let ts = now.format("%Y%m%dT%H%M%S").to_string();
        let mut hasher = Sha256::new();
        hasher.update(credentials.as_bytes());
        let digest = crate::hex::lower(&hasher.finalize());
        let digest_short = &digest[..12];
        // Nonce keeps ids unique even for identical bytes preserved in the
        // same second — append-only means no write may ever land on an
        // existing id.
        let nonce = random_hex_suffix(3);
        let entry_id = format!("{ts}-{digest_short}-{nonce}");

        self.write_unclaimed_credential_named(&entry_id, credentials, context)?;
        Ok(entry_id)
    }

    /// Idempotent transaction-recovery form of the unclaimed stash writer.
    /// Reusing the same safe identifier with the same bytes repairs/updates
    /// its manifest row; different bytes fail closed.
    pub(crate) fn write_unclaimed_credential_named(
        &mut self,
        entry_id: &str,
        credentials: &str,
        context: Map<String, Value>,
    ) -> Result<(), CredentialError> {
        if entry_id.is_empty()
            || !entry_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(CredentialError::Write(
                "invalid unclaimed credential identifier".to_string(),
            ));
        }

        let entry_path = self.stash_entry_path(entry_id);
        if entry_path.exists() {
            let existing = std::fs::read_to_string(&entry_path)
                .map_err(|error| CredentialError::Write(error.to_string()))?;
            let decoded = unwrap_credential(&existing).map_err(CredentialError::Write)?;
            if decoded != credentials {
                return Err(CredentialError::Write(
                    "unclaimed credential identifier already contains different bytes".to_string(),
                ));
            }
        } else {
            self.atomic_envelope_write(&entry_path, credentials)?;
        }

        let mut entries = self.read_stash_manifest();
        let mut entry = context;
        entry.entry("createdAt".to_string()).or_insert_with(|| {
            Value::String(chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string())
        });
        entries.insert(entry_id.to_string(), Value::Object(entry));
        self.write_stash_manifest(entries)?;
        Ok(())
    }

    /// Manifest entries by id, including orphaned entry files (no metadata).
    pub fn list_unclaimed_credentials(&self) -> Map<String, Value> {
        let mut entries = self.read_stash_manifest();
        if let Ok(read_dir) = std::fs::read_dir(self.host.credentials_dir()) {
            for entry in read_dir.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if let Some(id) = name
                    .strip_prefix(".unclaimed-")
                    .and_then(|s| s.strip_suffix(".enc"))
                {
                    entries.entry(id.to_string()).or_insert_with(|| {
                        let mut m = Map::new();
                        m.insert("createdAt".to_string(), Value::Null);
                        Value::Object(m)
                    });
                }
            }
        }
        entries
    }

    /// The logins switches set aside, without the replacements kept for a slot
    /// (see below). One that can't be read or dated is left out.
    pub(crate) fn displaced_logins(&self) -> Vec<DisplacedLogin> {
        let mut found = Vec::new();
        for (entry_id, row) in self.list_unclaimed_credentials() {
            if entry_id.starts_with("successor-") {
                continue;
            }
            let path = self.stash_entry_path(&entry_id);
            let login = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|raw| unwrap_credential(&raw));
            let noted = row
                .get("createdAt")
                .and_then(Value::as_str)
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .map(|at| at.to_utc());
            let since = noted.or_else(|| Some(path.metadata().ok()?.modified().ok()?.into()));
            if let (Ok(login), Some(since)) = (login, since) {
                found.push(DisplacedLogin {
                    entry_id,
                    login,
                    since,
                });
            }
        }
        found
    }

    /// Delete logins set aside, then their rows in the manifest. A file that
    /// can't be deleted keeps its row and is reported after the others are done.
    pub(crate) fn remove_displaced_logins(&self, logins: &[DisplacedLogin]) -> io::Result<()> {
        let mut entries = self.read_stash_manifest();
        let rows = entries.len();
        let mut failed = None;
        for kept in logins {
            match std::fs::remove_file(self.stash_entry_path(&kept.entry_id)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => failed = Some(e),
                _ => {
                    entries.shift_remove(&kept.entry_id);
                }
            }
        }
        if entries.len() < rows {
            self.write_stash_manifest(entries)
                .map_err(io::Error::other)?;
        }
        failed.map_or(Ok(()), Err)
    }

    // -- replacement logins that could not be saved --------------------------
    //
    // Renewing a login uses the old one up, so a replacement that can't go to
    // its slot is kept here until it can. The file name carries the slot and
    // the login it replaces, so no separate record can get out of step.

    fn successor_prefix(account_num: &str) -> String {
        format!("successor-{account_num}-")
    }

    /// Keep `successor`, the replacement for `spent` in slot `account_num`.
    pub fn stash_successor(
        &mut self,
        account_num: &str,
        spent: &str,
        successor: &str,
    ) -> Result<(), CredentialError> {
        let entry_id = format!(
            "{}{}-{}",
            Self::successor_prefix(account_num),
            fingerprint_hash(spent),
            random_hex_suffix(3)
        );
        self.atomic_envelope_write(&self.stash_entry_path(&entry_id), successor)?;
        Ok(())
    }

    /// The replacements kept for slot `account_num`. An error means the list
    /// can't be read, so nobody knows whether the slot's login is used up.
    pub fn stashed_successors(
        &self,
        account_num: &str,
    ) -> Result<Vec<StashedSuccessor>, CredentialError> {
        let not_found = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
        if let Err(e) = std::fs::read(self.stash_manifest_path()) {
            if !not_found(&e) {
                return Err(e.into());
            }
        }
        let files = match std::fs::read_dir(self.host.credentials_dir()) {
            Ok(files) => files,
            Err(e) if not_found(&e) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let prefix = Self::successor_prefix(account_num);
        let mut found = Vec::new();
        for file in files {
            let name = file?.file_name();
            let Some(entry_id) = name
                .to_str()
                .and_then(|name| name.strip_prefix(".unclaimed-"))
                .and_then(|name| name.strip_suffix(".enc"))
            else {
                continue;
            };
            let Some((replaces, _)) = entry_id
                .strip_prefix(&prefix)
                .and_then(|rest| rest.split_once('-'))
            else {
                continue;
            };
            found.push(StashedSuccessor {
                entry_id: entry_id.to_string(),
                replaces: replaces.to_string(),
            });
        }
        Ok(found)
    }

    /// The kept login that replaces `spent` in slot `account_num`, if any.
    pub fn stashed_successor_of(
        &self,
        account_num: &str,
        spent: &str,
    ) -> Result<Option<(StashedSuccessor, String)>, CredentialError> {
        let entries = self.stashed_successors(account_num)?;
        let Some(entry) = entries.into_iter().find(|entry| entry.is_for(spent)) else {
            return Ok(None);
        };
        let raw = std::fs::read_to_string(self.stash_entry_path(&entry.entry_id))?;
        let login = unwrap_credential(&raw).map_err(CredentialError::Snapshot)?;
        Ok(Some((entry, login)))
    }

    /// Drop a kept login that has been used or is out of date.
    pub fn remove_stashed_successor(&self, entry: &StashedSuccessor) -> io::Result<()> {
        match std::fs::remove_file(self.stash_entry_path(&entry.entry_id)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use base64::Engine as _;

    use crate::credentials::test_fixtures::file_backed_store;

    #[test]
    fn unclaimed_credential_round_trips_through_manifest_and_listing() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());

        let mut context = Map::new();
        context.insert(
            "reason".to_string(),
            Value::String("provenance-mismatch".to_string()),
        );

        let entry_id = store
            .write_unclaimed_credential("mystery-token", context)
            .unwrap();

        let entries = store.list_unclaimed_credentials();
        assert!(entries.contains_key(&entry_id));
        assert_eq!(
            entries[&entry_id]["reason"],
            Value::String("provenance-mismatch".to_string())
        );
    }

    #[test]
    fn named_unclaimed_credential_is_idempotent_and_rejects_different_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = file_backed_store(dir.path());
        let mut context = Map::new();
        context.insert("reason".to_string(), Value::String("recovery".to_string()));
        store
            .write_unclaimed_credential_named("recovery-tx-1", "same-secret", context.clone())
            .unwrap();
        store
            .write_unclaimed_credential_named("recovery-tx-1", "same-secret", context)
            .unwrap();
        assert_eq!(store.list_unclaimed_credentials().len(), 1);
        assert!(store
            .write_unclaimed_credential_named("recovery-tx-1", "different-secret", Map::new(),)
            .is_err());
    }

    #[test]
    fn orphaned_unclaimed_entry_file_is_listed_without_manifest_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_backed_store(dir.path());

        let orphan_path = dir.path().join(".unclaimed-orphan-id.enc");
        std::fs::write(&orphan_path, BASE64_STANDARD.encode(b"orphan-bytes")).unwrap();

        let entries = store.list_unclaimed_credentials();
        assert!(entries.contains_key("orphan-id"));
        assert_eq!(entries["orphan-id"]["createdAt"], Value::Null);
    }
}
