//! Public API for entry points: show, hide, re-check, and report the status.

use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use super::events::STATUS_EVENT;
use super::geometry::notch_rect;
use super::placement::{
    apply_focusable, notch_enabled, place, primary_work_area, shell_shape, show_plan, window,
    window_rect,
};
#[cfg(target_os = "macos")]
use super::pointer_watch::start_pointer_watch;
use super::readiness::{readiness_check, status_reason, Readiness};
use super::state::{lock_state, sync_offset};
use super::types::{NotchMode, NotchReason, NotchStatus};
use crate::{
    commands::{AppState, IpcError},
    entry_points,
    settings::SETTINGS_UPDATED_EVENT,
};

/// `Ok` when this session can show a notch at all.
pub fn supported() -> Result<(), NotchReason> {
    if crate::linux::is_wayland_session() {
        Err(NotchReason::Wayland)
    } else {
        Ok(())
    }
}

/// A drag is in progress. The watchdog must not re-place the notch meanwhile:
/// it would fight the cursor.
pub fn is_dragging() -> bool {
    lock_state().grab.is_some()
}

/// Back to the collapsed size, for a close request on the notch window (W5):
/// closing it must never make the app invisible, so it shrinks instead.
pub fn collapse(app: &AppHandle) {
    if lock_state().park_mode_request(NotchMode::Collapsed, 0.0) {
        return;
    }
    if let Err(error) = set_mode(app, NotchMode::Collapsed, 0.0) {
        log::warn!("notch: could not collapse on a close request: {error:?}");
    }
    emit_status(app);
}

/// Place the notch at the saved position in the current mode and show it,
/// without focusing it. The caller decides what that means for the tray.
pub fn show_and_place(app: &AppHandle) -> Result<(), NotchReason> {
    supported()?;
    let window = window(app).ok_or(NotchReason::ShowFailed)?;
    let (work, scale) = primary_work_area(app)?;
    let (mode, rect) = {
        let mut state = lock_state();
        sync_offset(app, &mut state);
        if let Some((mode, content_height)) = state.take_parked() {
            state.apply_mode(mode, content_height);
        }
        state.shown(Instant::now());
        let rect = notch_rect(work, scale, state.mode, state.content_h, state.offset);
        (state.mode, rect)
    };
    place(&window, rect)?;
    let plan = show_plan(window.is_visible().unwrap_or(false), mode);
    if plan.show {
        if let Err(error) = window.set_focusable(plan.focusable_during_show) {
            log::warn!("notch: could not set focusable: {error}");
        }
        window.show().map_err(|error| {
            log::warn!("notch: could not show the window: {error}");
            NotchReason::ShowFailed
        })?;
    }
    if let Err(error) = window.set_focusable(plan.focusable_after) {
        log::warn!("notch: could not set focusable: {error}");
    }
    #[cfg(target_os = "macos")]
    start_pointer_watch(app);
    Ok(())
}

/// Hide the notch. The window and its page stay alive.
pub fn hide(app: &AppHandle) {
    lock_state().hidden();
    if let Some(window) = window(app) {
        if let Err(error) = window.hide() {
            log::warn!("notch: could not hide the window: {error}");
        }
    }
}

/// The notch's page has said it is ready, and has not started loading since.
pub fn readiness() -> Readiness {
    lock_state().readiness(Instant::now())
}

/// For a ready notch on screen: how long until its next beat is overdue. The
/// deadline task sleeps exactly this long. `None` when nothing is on screen.
pub fn beat_left() -> Option<Duration> {
    lock_state().beat_left(Instant::now())
}

/// Both of the above under one lock, so that the deadline task never mixes a
/// readiness from before a reload with a beat deadline from after it.
pub fn liveness() -> (Readiness, Option<Duration>) {
    let state = lock_state();
    let now = Instant::now();
    (state.readiness(now), state.beat_left(now))
}

/// Whether a deadline is running: the notch is on screen and either waiting
/// for its first `notch_ready` or waiting for its next beat.
pub fn needs_watching() -> bool {
    let state = lock_state();
    let now = Instant::now();
    match state.readiness(now) {
        Readiness::Pending(_) | Readiness::TimedOut => true,
        Readiness::Ready => state.beat_left(now).is_some(),
        Readiness::NotWaiting => false,
    }
}

/// The beat deadline passed or the notch was given up on: its page no longer
/// counts as ready. Its next `notch_ready` is then a recovery.
pub fn lapse() {
    lock_state().lapsed();
}

/// The notch is visible **and** ready (C1) **and** overlaps the primary
/// monitor's work area. The tray icon may only go away once this is true: a
/// transparent window passes every geometry check even when its page never
/// drew anything (B1).
pub fn confirmed_visible(app: &AppHandle) -> bool {
    is_confirmed(on_screen(app), readiness())
}

/// Confirmed: on screen **and** ready. The only way the tray icon may go. Pure.
pub(super) fn is_confirmed(on_screen: bool, readiness: Readiness) -> bool {
    on_screen && readiness == Readiness::Ready
}

/// The window is visible and overlaps the primary monitor's work area.
fn on_screen(app: &AppHandle) -> bool {
    let Some(window) = window(app) else {
        return false;
    };
    if !window.is_visible().unwrap_or(false) {
        return false;
    }
    let (Some(rect), Ok((work, _))) = (window_rect(&window), primary_work_area(app)) else {
        return false;
    };
    rect.intersects(&work)
}

/// One watchdog step (R3): put the notch back where it should be and report
/// whether it is on screen. A saved position that cannot be placed on screen
/// is cleared, so the next try centres.
pub fn revalidate(app: &AppHandle) -> Result<(), NotchReason> {
    if !notch_enabled(app) {
        return Err(NotchReason::Disabled);
    }
    show_and_place(app)?;
    if !on_screen(app) {
        clear_saved_offset(app);
        show_and_place(app)?;
        if !on_screen(app) {
            return Err(NotchReason::Offscreen);
        }
    }
    readiness_check(readiness())
}

pub fn status(app: &AppHandle) -> NotchStatus {
    let enabled = notch_enabled(app);
    let supported = supported();
    let (mode, offset) = {
        let mut state = lock_state();
        sync_offset(app, &mut state);
        (state.mode, state.offset)
    };
    let visible = window(app).is_some_and(|window| window.is_visible().unwrap_or(false));
    let on_screen = on_screen(app);
    let readiness = readiness();
    let active = enabled && supported.is_ok() && is_confirmed(on_screen, readiness);
    let reason = status_reason(
        enabled,
        supported,
        primary_work_area(app).map(|_| ()),
        visible,
        on_screen,
        readiness,
    );
    NotchStatus {
        supported: supported.is_ok(),
        enabled,
        active,
        reason,
        shape: shell_shape(),
        offset,
        mode,
    }
}

pub fn emit_status(app: &AppHandle) {
    emit(app, &status(app));
}

pub(super) fn emit(app: &AppHandle, status: &NotchStatus) {
    if let Err(error) = app.emit(STATUS_EVENT, status) {
        log::warn!("notch: could not emit its status: {error}");
    }
}

/// Forget a saved position that could not be placed (add-on A7: back to the
/// centre, and the saved value is cleared too).
fn clear_saved_offset(app: &AppHandle) {
    {
        let mut state = lock_state();
        state.offset = None;
        state.dirty = false;
    }
    let Some(app_state) = app.try_state::<AppState>() else {
        return;
    };
    if app_state
        .settings
        .snapshot()
        .settings
        .notch_offset
        .is_none()
    {
        return;
    }
    match app_state
        .settings
        .set_notch(None, Some(None), chrono::Utc::now())
    {
        Ok(snapshot) => {
            if let Err(error) = app.emit(SETTINGS_UPDATED_EVENT, snapshot) {
                log::warn!("notch: could not announce the cleared position: {error}");
            }
        }
        Err(error) => log::warn!("notch: could not clear the saved position: {error}"),
    }
}

pub(super) fn internal(error: impl std::fmt::Display) -> IpcError {
    IpcError::Internal(error.to_string())
}

pub(super) fn notch_window(app: &AppHandle) -> Result<WebviewWindow, IpcError> {
    window(app).ok_or_else(|| internal("the notch window does not exist"))
}

pub(super) fn set_mode(
    app: &AppHandle,
    mode: NotchMode,
    content_height: f64,
) -> Result<(), IpcError> {
    let window = notch_window(app)?;
    let (work, scale) = primary_work_area(app)
        .map_err(|reason| internal(format!("no monitor to place the notch on ({reason:?})")))?;
    let rect = {
        let mut state = lock_state();
        sync_offset(app, &mut state);
        state.apply_mode(mode, content_height);
        notch_rect(work, scale, state.mode, state.content_h, state.offset)
    };
    place(&window, rect).map_err(|reason| internal(format!("could not resize ({reason:?})")))?;
    apply_focusable(&window, mode);
    Ok(())
}

/// The notch's page started (re)loading: it is not ready until it says so.
/// `visible` is whether its window is on screen; a visible notch that reloads
/// puts the tray back at once.
///
/// The readiness reset is immediate, inside the callback. The re-check is
/// posted just after it: `run_on_main_thread` runs its closure inline when the
/// caller already is the main thread, which is where this callback runs, so
/// the check is handed to a task first and the callback has returned by the
/// time it runs. It reads the state again then, so it cannot race the reset.
pub fn page_load_started(app: &AppHandle, visible: bool) {
    lock_state().page_started(visible, Instant::now());
    if visible {
        // A task asleep on the old (up to 90 s) beat deadline must look again:
        // the new page has five seconds.
        entry_points::wake_deadline();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            entry_points::apply_soon(&app);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::state::NotchState;
    use super::super::test_fixtures::SECOND;
    use super::*;

    #[test]
    fn the_notch_is_confirmed_only_when_on_screen_and_ready() {
        let readiness = [
            Readiness::Ready,
            Readiness::NotWaiting,
            Readiness::Pending(SECOND),
            Readiness::TimedOut,
        ];
        for on_screen in [false, true] {
            for r in readiness {
                assert_eq!(
                    is_confirmed(on_screen, r),
                    on_screen && r == Readiness::Ready,
                    "{on_screen} {r:?}"
                );
            }
        }
    }

    // ── the page-load re-check (P) ──────────────────────────────────────────

    #[test]
    fn the_reset_is_in_place_before_a_posted_recheck_can_read_it() {
        // The re-check is posted after the callback; it reads the state then.
        // So all it can see is the reset: not ready, not confirmed.
        let now = Instant::now();
        let mut state = NotchState::new();
        state.shown(now);
        state.beat(now);
        assert!(is_confirmed(true, state.readiness(now)));

        state.page_started(true, now);

        assert!(!is_confirmed(true, state.readiness(now)));
        assert_eq!(
            status_reason(true, Ok(()), Ok(()), true, true, state.readiness(now)),
            None,
            "starting up is not a failure"
        );
    }
}
