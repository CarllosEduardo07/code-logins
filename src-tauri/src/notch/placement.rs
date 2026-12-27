//! The real window: finding it, moving it, and showing it without stealing
//! focus (B3).

use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

use super::events::NOTCH_LABEL;
use super::geometry::{sane_scale, PhysicalRect};
use super::types::{NotchMode, NotchReason, NotchShape};
use crate::commands::AppState;

/// How to bring the window up. Pure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ShowPlan {
    /// Call `show()`. Not on a window that is already visible: on macOS that
    /// is `makeKeyAndOrderFront`, which steals focus from whatever has it.
    pub(super) show: bool,
    /// Focusable while `show()` runs. Never: the recovery show must not take
    /// focus even if the notch is expanded.
    pub(super) focusable_during_show: bool,
    /// Focusable afterwards: only the expanded notch (R13).
    pub(super) focusable_after: bool,
}

pub(super) fn show_plan(visible: bool, mode: NotchMode) -> ShowPlan {
    ShowPlan {
        show: !visible,
        focusable_during_show: false,
        focusable_after: mode == NotchMode::Expanded,
    }
}

/// Linux draws an opaque rectangle (D5); everywhere else the shoulders curve.
pub(super) fn shell_shape() -> NotchShape {
    if cfg!(target_os = "linux") {
        NotchShape::Square
    } else {
        NotchShape::Curved
    }
}

/// The "Show the notch" setting. `true` when settings are not available yet.
pub fn notch_enabled(app: &AppHandle) -> bool {
    app.try_state::<AppState>()
        .is_none_or(|state| state.settings.snapshot().settings.notch_enabled)
}

pub(super) fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(NOTCH_LABEL)
}

/// The primary monitor's work area and scale factor.
pub(super) fn primary_work_area(app: &AppHandle) -> Result<(PhysicalRect, f64), NotchReason> {
    let monitor = app
        .primary_monitor()
        .ok()
        .flatten()
        .ok_or(NotchReason::NoMonitor)?;
    let area = monitor.work_area();
    let work = PhysicalRect {
        x: area.position.x,
        y: area.position.y,
        w: area.size.width,
        h: area.size.height,
    };
    Ok((work, sane_scale(monitor.scale_factor())))
}

pub(super) fn window_rect(window: &WebviewWindow) -> Option<PhysicalRect> {
    let position = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    Some(PhysicalRect {
        x: position.x,
        y: position.y,
        w: size.width,
        h: size.height,
    })
}

/// Move and resize to `target`. Growing positions first and sizes second,
/// shrinking the other way round, so the window never spans more than the
/// larger of the two rectangles mid-way (W4). Does nothing if already there.
pub(super) fn place(window: &WebviewWindow, target: PhysicalRect) -> Result<(), NotchReason> {
    let current = window_rect(window);
    if current == Some(target) {
        return Ok(());
    }
    let grow = current.is_none_or(|c| target.w > c.w || target.h > c.h);
    let position = PhysicalPosition::new(target.x, target.y);
    let size = PhysicalSize::new(target.w, target.h);
    let failed = |what: &str, error: tauri::Error| {
        log::warn!("notch: could not {what}: {error}");
        NotchReason::ShowFailed
    };
    if grow {
        window
            .set_position(position)
            .map_err(|e| failed("move the window", e))?;
        window
            .set_size(size)
            .map_err(|e| failed("resize the window", e))?;
    } else {
        window
            .set_size(size)
            .map_err(|e| failed("resize the window", e))?;
        window
            .set_position(position)
            .map_err(|e| failed("move the window", e))?;
    }
    Ok(())
}

/// Only the expanded notch takes keyboard focus; collapsed and peek must not
/// steal it from the terminal the user is typing in (R13).
///
/// macOS caveat: a non-focusable window of an inactive app still needs
/// `acceptFirstMouse` (set in `tauri.conf.json`) to take the first click, and
/// whether the expanded window then becomes key without activating the whole
/// app is only known from a real Mac.
pub(super) fn apply_focusable(window: &WebviewWindow, mode: NotchMode) {
    if let Err(error) = window.set_focusable(mode == NotchMode::Expanded) {
        log::warn!("notch: could not set focusable: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_linux_gets_the_square_shell() {
        let expected = if cfg!(target_os = "linux") {
            NotchShape::Square
        } else {
            NotchShape::Curved
        };
        assert_eq!(shell_shape(), expected);
    }

    // ── showing without taking focus (B3) ───────────────────────────────────

    #[test]
    fn a_visible_notch_is_not_shown_again() {
        for mode in [NotchMode::Collapsed, NotchMode::Peek, NotchMode::Expanded] {
            assert!(!show_plan(true, mode).show, "{mode:?}");
        }
    }

    #[test]
    fn a_hidden_notch_is_shown_and_never_focusable_while_it_is() {
        for mode in [NotchMode::Collapsed, NotchMode::Peek, NotchMode::Expanded] {
            let plan = show_plan(false, mode);

            assert!(plan.show, "{mode:?}");
            assert!(!plan.focusable_during_show, "{mode:?}");
        }
    }

    #[test]
    fn only_an_expanded_notch_is_focusable_afterwards() {
        for visible in [false, true] {
            assert!(show_plan(visible, NotchMode::Expanded).focusable_after);
            assert!(!show_plan(visible, NotchMode::Peek).focusable_after);
            assert!(!show_plan(visible, NotchMode::Collapsed).focusable_after);
        }
    }
}
