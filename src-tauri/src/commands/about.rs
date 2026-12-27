//! Commands behind the About section.

use serde::Serialize;

use super::state::AppState;
use crate::i18n::Lang;

/// Absolute paths to the files this app owns, for the About section. Resolved
/// here because only this side knows where they actually landed.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataLocations {
    /// This app's own account vault — never another tool's directory.
    pub account_vault: String,
    /// Settings file and history database.
    pub data_dir: String,
    pub log_file: String,
}

/// Where this app keeps its files. Pure path resolution with no I/O, so it
/// cannot fail and returns directly rather than an [`IpcResult`].
#[tauri::command]
pub fn data_locations(state: tauri::State<'_, AppState>) -> DataLocations {
    data_locations_in(&state.data_dir)
}

/// Body of [`data_locations`], taking the dir directly so it is testable
/// without a live `tauri::State`.
fn data_locations_in(data_dir: &std::path::Path) -> DataLocations {
    DataLocations {
        account_vault: crate::paths::backup_root().display().to_string(),
        data_dir: data_dir.display().to_string(),
        log_file: crate::log_path().display().to_string(),
    }
}

/// What resolving the `claude` binary turned up, for the About section and
/// the settings field itself — the same answer login itself would act on,
/// never a hypothetical.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeBinaryStatus {
    pub found: bool,
    /// Resolved path, present only when `found`.
    pub path: Option<String>,
    /// [`crate::claude_cli::Source::label`], present only when `found`.
    pub source: Option<String>,
    /// The [`crate::claude_cli::NotFound`] sentence, present only when not
    /// `found` — what `login`'s own error says, in the current language.
    pub message: Option<String>,
}

/// Report where this app would launch `claude` from right now, and how.
///
/// Reads the persisted setting internally on purpose, rather than taking it
/// as a parameter: About must show the same truth login acts on, never a
/// hypothetical value the caller happens to be holding. Direct return, no
/// [`IpcResult`] — "not found" is the answer this command gives, not an
/// error it fails with.
#[tauri::command]
pub fn claude_binary_status(state: tauri::State<'_, AppState>) -> ClaudeBinaryStatus {
    let setting = state
        .settings
        .snapshot()
        .settings
        .claude_binary_path
        .clone()
        .map(std::path::PathBuf::from);
    claude_binary_status_from(crate::claude_cli::resolve(setting), crate::i18n::current())
}

/// Body of [`claude_binary_status`], taking the resolution result directly
/// so it is testable without a live `tauri::State`.
fn claude_binary_status_from(
    result: Result<crate::claude_cli::Resolved, crate::claude_cli::NotFound>,
    lang: Lang,
) -> ClaudeBinaryStatus {
    match result {
        Ok(resolved) => ClaudeBinaryStatus {
            found: true,
            path: Some(resolved.path.display().to_string()),
            source: Some(resolved.source.label().to_string()),
            message: None,
        },
        Err(not_found) => ClaudeBinaryStatus {
            found: false,
            path: None,
            source: None,
            message: Some(not_found.message(lang)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- data locations (About section) --------------------------------------

    #[test]
    fn data_locations_reports_the_vault_and_data_dir_it_resolves() {
        // Takes the env lock and a vault override because `backup_root()`
        // refuses to resolve outside a temp dir under `cfg(test)`.
        let _lock = crate::test_support::env_lock();
        let vault = tempfile::tempdir().expect("temp dir");
        let _store = crate::test_support::StoreRootGuard::set(vault.path().to_path_buf());
        let data = tempfile::tempdir().expect("temp dir");

        let locations = data_locations_in(data.path());
        assert_eq!(locations.account_vault, vault.path().display().to_string());
        assert_eq!(locations.data_dir, data.path().display().to_string());
        assert!(
            locations.log_file.ends_with("app.log"),
            "got {}",
            locations.log_file
        );

        // The UI reads these by camelCase name.
        let json = serde_json::to_string(&locations).unwrap();
        assert!(json.contains("accountVault"), "got {json}");
        assert!(json.contains("logFile"), "got {json}");
    }

    // -- claude binary status (About / Settings) -----------------------------

    #[test]
    fn claude_binary_status_reports_the_path_and_source_label() {
        let resolved = crate::claude_cli::Resolved {
            path: std::path::PathBuf::from("/x/claude"),
            source: crate::claude_cli::Source::Setting,
        };

        let status = claude_binary_status_from(Ok(resolved), Lang::En);

        assert!(status.found);
        assert_eq!(status.path, Some("/x/claude".to_string()));
        assert_eq!(status.source, Some("setting".to_string()));
        assert_eq!(status.message, None);

        // The UI reads these by camelCase name.
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains("\"found\":true"), "got {json}");
        assert!(json.contains("\"source\":\"setting\""), "got {json}");
    }

    #[test]
    fn claude_binary_status_explains_in_the_language_asked_for() {
        let status =
            claude_binary_status_from(Err(crate::claude_cli::NotFound::default()), Lang::PtBr);
        let message = status.message.expect("carries the not-found sentence");
        assert!(
            message.starts_with("Não foi possível encontrar"),
            "got {message}"
        );
    }

    #[test]
    fn claude_binary_status_carries_the_not_found_sentence() {
        let status =
            claude_binary_status_from(Err(crate::claude_cli::NotFound::default()), Lang::En);

        assert!(!status.found);
        assert_eq!(status.path, None);
        assert_eq!(status.source, None);
        let message = status.message.expect("carries the not-found sentence");
        assert!(
            message.contains(crate::claude_cli::OVERRIDE_ENV),
            "got {message}"
        );
    }
}
