//! The commands the notch's own page calls.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use tauri::{AppHandle, Emitter, PhysicalPosition};

use super::control::{emit, internal, notch_window, set_mode, status};
use super::geometry::{nudge_offset, offset_for_y, y_for_offset};
use super::placement::primary_work_area;
use super::state::{lock_state, sync_offset};
use super::types::{NotchMode, NotchStatus, NudgeStep};
use crate::{
    commands::{AppState, IpcError},
    entry_points,
    settings::SETTINGS_UPDATED_EVENT,
};

/// A resize is being applied. `notch_set_mode` calls that arrive meanwhile are
/// dropped: the UI re-measures and asks again if the content changed (P-2).
static RESIZING: AtomicBool = AtomicBool::new(false);

/// Save an offset changed by a drag or nudge, once, and tell every window.
fn commit_offset(app: &AppHandle, app_state: &AppState) -> Result<(), IpcError> {
    let offset = {
        let state = lock_state();
        if !state.dirty {
            return Ok(());
        }
        state.offset
    };
    let snapshot = app_state
        .settings
        .set_notch(None, Some(offset), chrono::Utc::now())?;
    lock_state().dirty = false;
    app.emit(SETTINGS_UPDATED_EVENT, snapshot)
        .map_err(internal)?;
    Ok(())
}

#[tauri::command]
pub fn notch_status(app: AppHandle) -> NotchStatus {
    status(&app)
}

/// Switch size. `content_height` is what the UI measured, in logical px.
#[tauri::command]
pub fn notch_set_mode(
    app: AppHandle,
    mode: NotchMode,
    content_height: f64,
) -> Result<NotchStatus, IpcError> {
    // Mid-drag the window must not change size under the cursor: keep the
    // request and apply it when the drag ends (M2).
    if lock_state().park_mode_request(mode, content_height) {
        return Ok(status(&app));
    }
    if RESIZING.swap(true, Ordering::SeqCst) {
        return Ok(status(&app));
    }
    let applied = set_mode(&app, mode, content_height);
    RESIZING.store(false, Ordering::SeqCst);
    applied?;
    let current = status(&app);
    emit(&app, &current);
    Ok(current)
}

/// The notch's UI has mounted and can be used (C1), and it says so again every
/// [`HB_INTERVAL`] while it is (C1b). Until the first call the tray icon
/// stays; once it arrives the entry points are re-evaluated, which is also how
/// a notch that was given up on comes back. A repeated call from a healthy
/// notch only refreshes the beat time.
#[tauri::command]
pub fn notch_ready(app: AppHandle) -> Result<(), IpcError> {
    let changed = lock_state().beat(Instant::now());
    if changed {
        entry_points::apply_soon(&app);
    }
    Ok(())
}

/// Start a drag: remember where in the window the cursor grabbed it. The size
/// is frozen until the drag ends.
#[tauri::command]
pub fn notch_drag_start(app: AppHandle) -> Result<(), IpcError> {
    let window = notch_window(&app)?;
    let cursor = app.cursor_position().map_err(internal)?;
    let position = window.outer_position().map_err(internal)?;
    let mut state = lock_state();
    sync_offset(&app, &mut state);
    state.grab = Some(cursor.y - f64::from(position.y));
    Ok(())
}

/// Follow the cursor, vertically only, clamped to the travel range. Returns
/// the offset reached. Saves nothing.
#[tauri::command]
pub fn notch_drag_move(app: AppHandle) -> Result<f64, IpcError> {
    let grab = lock_state()
        .grab
        .ok_or_else(|| IpcError::InvalidInput("no drag is in progress".to_string()))?;
    let window = notch_window(&app)?;
    let cursor = app.cursor_position().map_err(internal)?;
    let position = window.outer_position().map_err(internal)?;
    let size = window.outer_size().map_err(internal)?;
    let (work, scale) = primary_work_area(&app)
        .map_err(|reason| internal(format!("no monitor to drag on ({reason:?})")))?;

    let offset = offset_for_y(work, scale, size.height, cursor.y - grab);
    let y = y_for_offset(work, scale, size.height, Some(offset));
    window
        .set_position(PhysicalPosition::new(position.x, y))
        .map_err(internal)?;
    let mut state = lock_state();
    state.offset = Some(offset);
    state.dirty = true;
    Ok(offset)
}

/// End a drag and save the position, once.
#[tauri::command]
pub fn notch_drag_end(
    app: AppHandle,
    app_state: tauri::State<'_, AppState>,
) -> Result<NotchStatus, IpcError> {
    lock_state().grab = None;
    let saved = commit_offset(&app, &app_state);
    flush_parked_mode(&app);
    saved?;
    let current = status(&app);
    emit(&app, &current);
    Ok(current)
}

/// Apply the mode request that arrived during the drag, if any (M2).
fn flush_parked_mode(app: &AppHandle) {
    let parked = lock_state().take_parked();
    if let Some((mode, content_height)) = parked {
        if let Err(error) = set_mode(app, mode, content_height) {
            log::warn!("notch: could not apply the resize kept during a drag: {error:?}");
        }
    }
}

/// Move one keyboard step. Returns the offset reached. Saves nothing: the UI
/// calls [`notch_commit_offset`] after the last key.
#[tauri::command]
pub fn notch_nudge(app: AppHandle, step: NudgeStep) -> Result<f64, IpcError> {
    let window = notch_window(&app)?;
    let position = window.outer_position().map_err(internal)?;
    let size = window.outer_size().map_err(internal)?;
    let (work, scale) = primary_work_area(&app)
        .map_err(|reason| internal(format!("no monitor to move on ({reason:?})")))?;

    let offset = {
        let mut state = lock_state();
        sync_offset(&app, &mut state);
        let offset = nudge_offset(state.offset, step);
        state.offset = Some(offset);
        state.dirty = true;
        offset
    };
    let y = y_for_offset(work, scale, size.height, Some(offset));
    window
        .set_position(PhysicalPosition::new(position.x, y))
        .map_err(internal)?;
    Ok(offset)
}

/// Save the position if a nudge left it unsaved.
#[tauri::command]
pub fn notch_commit_offset(
    app: AppHandle,
    app_state: tauri::State<'_, AppState>,
) -> Result<NotchStatus, IpcError> {
    commit_offset(&app, &app_state)?;
    let current = status(&app);
    emit(&app, &current);
    Ok(current)
}
