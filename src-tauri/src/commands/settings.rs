//! Settings commands, including pausing and resuming auto-switch.

use serde::Deserialize;
use tauri::Emitter;

use super::account_dialog::{emit_account_dialog_status, reconcile_account_dialog};
use super::error::{IpcError, IpcResult};
use super::state::AppState;
use crate::settings::SETTINGS_UPDATED_EVENT;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateSettingsInput {
    pub expected_revision: u64,
    pub patch: crate::settings::SettingsPatch,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnoozeAutoSwitchInput {
    pub duration_seconds: u64,
}

#[tauri::command]
pub fn get_settings(state: tauri::State<'_, AppState>) -> crate::settings::SettingsSnapshot {
    get_settings_from(&state)
}

#[tauri::command]
pub fn get_daemon_status(state: tauri::State<'_, AppState>) -> crate::runtime::DaemonStatus {
    state.daemon_status.snapshot()
}

#[tauri::command]
pub fn update_settings(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    input: UpdateSettingsInput,
) -> IpcResult<crate::settings::SettingsSnapshot> {
    let skip_account_dialog_changed = input.patch.skip_account_dialog.is_some();
    let language_changed = input.patch.language.is_some();
    let icon_changed =
        input.patch.count_fable.is_some() || input.patch.display_mode.is_some() || language_changed;
    let updated = update_settings_at(&state, input, chrono::Utc::now(), |snapshot| {
        app.emit(SETTINGS_UPDATED_EVENT, snapshot)
    })?;
    if skip_account_dialog_changed {
        // Off the UI thread: it waits on locks and syncs files. The Settings
        // screen shows "working" now and is told with an event when it is done.
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            reconcile_account_dialog(&handle);
        });
    }
    if skip_account_dialog_changed || language_changed {
        // Also for a new language: its error sentence is worded as it is sent.
        emit_account_dialog_status(&app);
    }
    // The notch switch decides which entry point the app shows, and the
    // notch's own state may have changed with it.
    crate::entry_points::apply(&app);
    // The tray menu's percentages follow the used/left display setting; the
    // last snapshot, of any age, is enough to relabel them.
    if let Some(snapshot) = state.cached_snapshot(std::time::Duration::MAX) {
        if icon_changed {
            // Same readings, but which is the limit, how it is shown, or in
            // which language, has changed.
            crate::poller::publish_snapshot(&app, &snapshot);
        } else {
            crate::tray_menu::schedule_update(&app, &snapshot);
        }
    } else if language_changed {
        // No accounts yet, or none read so far: the tray has words all the same.
        crate::poller::repaint_in_current_language(&app);
        crate::tray_menu::schedule_language(&app);
    }
    Ok(updated)
}

#[tauri::command]
pub fn snooze_auto_switch(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    input: SnoozeAutoSwitchInput,
) -> IpcResult<crate::settings::SettingsSnapshot> {
    snooze_auto_switch_at(&state, input, chrono::Utc::now(), |snapshot| {
        app.emit(SETTINGS_UPDATED_EVENT, snapshot)
    })
}

#[tauri::command]
pub fn resume_auto_switch(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> IpcResult<crate::settings::SettingsSnapshot> {
    resume_auto_switch_at(&state, chrono::Utc::now(), |snapshot| {
        app.emit(SETTINGS_UPDATED_EVENT, snapshot)
    })
}

fn get_settings_from(state: &AppState) -> crate::settings::SettingsSnapshot {
    state.settings.snapshot()
}

fn update_settings_at<E, F>(
    state: &AppState,
    input: UpdateSettingsInput,
    now: chrono::DateTime<chrono::Utc>,
    emit: F,
) -> IpcResult<crate::settings::SettingsSnapshot>
where
    E: std::fmt::Display,
    F: FnOnce(&crate::settings::SettingsSnapshot) -> Result<(), E>,
{
    let snapshot = state
        .settings
        .update(input.expected_revision, input.patch, now)?;
    emit(&snapshot).map_err(|error| IpcError::Internal(error.to_string()))?;
    Ok(snapshot)
}

fn snooze_auto_switch_at<E, F>(
    state: &AppState,
    input: SnoozeAutoSwitchInput,
    now: chrono::DateTime<chrono::Utc>,
    emit: F,
) -> IpcResult<crate::settings::SettingsSnapshot>
where
    E: std::fmt::Display,
    F: FnOnce(&crate::settings::SettingsSnapshot) -> Result<(), E>,
{
    if input.duration_seconds == 0 {
        return Err(IpcError::Internal(
            "snooze duration must be greater than zero".to_string(),
        ));
    }
    let snapshot = state
        .settings
        .snooze(std::time::Duration::from_secs(input.duration_seconds), now)?;
    emit(&snapshot).map_err(|error| IpcError::Internal(error.to_string()))?;
    Ok(snapshot)
}

fn resume_auto_switch_at<E, F>(
    state: &AppState,
    now: chrono::DateTime<chrono::Utc>,
    emit: F,
) -> IpcResult<crate::settings::SettingsSnapshot>
where
    E: std::fmt::Display,
    F: FnOnce(&crate::settings::SettingsSnapshot) -> Result<(), E>,
{
    let snapshot = state.settings.resume(now)?;
    emit(&snapshot).map_err(|error| IpcError::Internal(error.to_string()))?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use chrono::{DateTime, Duration as ChronoDuration, Utc};

    use super::super::test_fixtures::temp_state;
    use super::*;

    fn fixed_now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-07-28T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn update_settings_hydrates_a_revisioned_snapshot() {
        let (_dir, state) = temp_state();

        let snapshot = get_settings_from(&state);

        assert_eq!(snapshot.revision, 0);
        assert_eq!(snapshot.settings, crate::settings::Settings::default());
    }

    #[test]
    fn update_settings_rejects_stale_overwrites_with_a_structural_conflict() {
        let (_dir, state) = temp_state();
        update_settings_at(
            &state,
            UpdateSettingsInput {
                expected_revision: 0,
                patch: crate::settings::SettingsPatch {
                    threshold: Some(77),
                    ..Default::default()
                },
            },
            fixed_now(),
            |_| Ok::<(), String>(()),
        )
        .unwrap();

        let error = update_settings_at(
            &state,
            UpdateSettingsInput {
                expected_revision: 0,
                patch: crate::settings::SettingsPatch {
                    grace_seconds: Some(5),
                    ..Default::default()
                },
            },
            fixed_now(),
            |_| Ok::<(), String>(()),
        )
        .unwrap_err();

        assert!(matches!(
            &error,
            IpcError::SettingsConflict {
                expected_revision: 0,
                actual_revision: 1
            }
        ));
        assert_eq!(state.settings.snapshot().settings.threshold, 77);
        assert_eq!(state.settings.snapshot().settings.grace_seconds, 60);
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            serde_json::json!({
                "kind": "settingsConflict",
                "detail": { "expectedRevision": 0, "actualRevision": 1 }
            })
        );
    }

    #[test]
    fn update_settings_emits_only_after_the_successful_state_is_canonical() {
        let (dir, state) = temp_state();
        let emitted = Cell::new(false);

        let result = update_settings_at(
            &state,
            UpdateSettingsInput {
                expected_revision: 0,
                patch: crate::settings::SettingsPatch {
                    threshold: Some(79),
                    ..Default::default()
                },
            },
            fixed_now(),
            |snapshot| {
                assert_eq!(state.settings.snapshot(), *snapshot);
                assert_eq!(crate::settings::load(dir.path()), snapshot.settings);
                emitted.set(true);
                Ok::<(), String>(())
            },
        )
        .unwrap();

        assert!(emitted.get());
        assert_eq!(result.revision, 1);
    }

    #[test]
    fn update_settings_does_not_emit_after_a_failed_mutation() {
        let temp = tempfile::tempdir().unwrap();
        let blocked = temp.path().join("settings-parent-is-a-file");
        std::fs::write(&blocked, b"not a directory").unwrap();
        let state = AppState {
            snapshot_cache: std::sync::Mutex::new(None),
            reading: tokio::sync::Mutex::new(()),
            data_dir: blocked.clone(),
            history: None,
            settings: crate::settings::SettingsStore::new(blocked, fixed_now()),
            daemon_status: crate::runtime::DaemonStatusStore::new(
                &crate::runtime::RuntimePolicy::from_settings(
                    0,
                    &crate::settings::Settings::default(),
                    fixed_now(),
                ),
                fixed_now(),
            ),
            last_manual_refresh: std::sync::Mutex::new(None),
            poll_budget: std::sync::Mutex::new(crate::poll_budget::PollBudget::ephemeral()),
        };
        let emitted = Cell::new(false);

        let result = update_settings_at(
            &state,
            UpdateSettingsInput {
                expected_revision: 0,
                patch: crate::settings::SettingsPatch {
                    threshold: Some(79),
                    ..Default::default()
                },
            },
            fixed_now(),
            |_| {
                emitted.set(true);
                Ok::<(), String>(())
            },
        );

        assert!(result.is_err());
        assert!(!emitted.get());
    }

    #[test]
    fn snooze_auto_switch_uses_the_exact_requested_deadline() {
        let (_dir, state) = temp_state();

        let result = snooze_auto_switch_at(
            &state,
            SnoozeAutoSwitchInput {
                duration_seconds: 3600,
            },
            fixed_now(),
            |_| Ok::<(), String>(()),
        )
        .unwrap();

        assert_eq!(
            result.settings.auto_switch_paused_until,
            Some(fixed_now() + ChronoDuration::hours(1))
        );
        assert_eq!(result.revision, 1);
    }

    #[test]
    fn snooze_auto_switch_rejects_zero_without_emitting() {
        let (_dir, state) = temp_state();
        let emitted = Cell::new(false);

        let result = snooze_auto_switch_at(
            &state,
            SnoozeAutoSwitchInput {
                duration_seconds: 0,
            },
            fixed_now(),
            |_| {
                emitted.set(true);
                Ok::<(), String>(())
            },
        );

        assert!(result.is_err());
        assert!(!emitted.get());
        assert_eq!(state.settings.snapshot().revision, 0);
    }

    #[test]
    fn snooze_resume_clears_the_persisted_pause_and_emits_the_new_snapshot() {
        let (_dir, state) = temp_state();
        snooze_auto_switch_at(
            &state,
            SnoozeAutoSwitchInput {
                duration_seconds: 60,
            },
            fixed_now(),
            |_| Ok::<(), String>(()),
        )
        .unwrap();
        let emitted = Cell::new(false);

        let result = resume_auto_switch_at(&state, fixed_now(), |snapshot| {
            assert_eq!(snapshot.settings.auto_switch_paused_until, None);
            emitted.set(true);
            Ok::<(), String>(())
        })
        .unwrap();

        assert!(emitted.get());
        assert_eq!(result.settings.auto_switch_paused_until, None);
        assert_eq!(result.revision, 2);
    }

    #[test]
    fn the_settings_event_has_one_name_for_every_emitter() {
        assert_eq!(SETTINGS_UPDATED_EVENT, "settings://updated");
    }
}
