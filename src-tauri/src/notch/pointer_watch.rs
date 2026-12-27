//! macOS pointer watch (R14).

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use super::events::{NOTCH_LABEL, POINTER_EVENT};
use super::placement::{primary_work_area, shell_shape, window, window_rect};
use super::pointer::{
    pointer_poll_fast, pointer_watch_applies, read_pointer_over_content, PointerReading,
};
use super::state::lock_state;

#[cfg(target_os = "macos")]
const POINTER_POLL_NEAR: std::time::Duration = std::time::Duration::from_millis(100);
#[cfg(target_os = "macos")]
const POINTER_POLL_IDLE: std::time::Duration = std::time::Duration::from_millis(500);

/// The `notch://pointer` payload: `{ inside, overGrip }`.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PointerPayload {
    inside: bool,
    /// Inside, and within the bottom 18 logical px: the grip.
    over_grip: bool,
}

#[cfg(target_os = "macos")]
static POINTER_WATCH_RUNNING: AtomicBool = AtomicBool::new(false);

/// Start the task that reports the pointer entering and leaving the notch.
/// One task at most; it ends by itself once the notch is hidden.
///
/// Polls only while the notch is collapsed or peeking (a peek opened by this
/// fallback must also see the pointer leave) and not at all while expanded. It
/// polls at 10 Hz when the cursor is within 64 logical px of the right edge or
/// inside the notch, and at 2 Hz otherwise, so an idle notch costs next to
/// nothing (P-4).
///
/// The task itself runs on the async runtime, but everything that reads
/// AppKit (the monitor list, the window, the cursor) is read in
/// [`sample_pointer`] on the main thread (B2).
#[cfg(target_os = "macos")]
pub(super) fn start_pointer_watch(app: &AppHandle) {
    if POINTER_WATCH_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut last = PointerReading::default();
        loop {
            let delay = match sample_on_main_thread(&app).await {
                None | Some(PointerSample::Gone) => break,
                Some(PointerSample::Idle) => {
                    last = PointerReading::default();
                    POINTER_POLL_IDLE
                }
                Some(PointerSample::Reading(reading)) => {
                    if reading.inside != last.inside || reading.over_grip != last.over_grip {
                        emit_pointer(&app, reading);
                    }
                    last = reading;
                    if pointer_poll_fast(reading.near_edge, reading.inside) {
                        POINTER_POLL_NEAR
                    } else {
                        POINTER_POLL_IDLE
                    }
                }
            };
            tokio::time::sleep(delay).await;
        }
        POINTER_WATCH_RUNNING.store(false, Ordering::SeqCst);
    });
}

/// What one poll found.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq)]
enum PointerSample {
    /// The notch is hidden or gone: stop watching.
    Gone,
    /// Nothing to report in this mode; look again later.
    Idle,
    Reading(PointerReading),
}

/// Run [`sample_pointer`] on the main thread and wait for its plain result.
/// `None` when the app is shutting down.
#[cfg(target_os = "macos")]
async fn sample_on_main_thread(app: &AppHandle) -> Option<PointerSample> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = sender.send(sample_pointer(&handle));
    })
    .ok()?;
    receiver.await.ok()
}

/// One look at the cursor. **Main thread only**: `primary_monitor` and
/// `cursor_position` both reach `NSScreen` (tao `ns_screen`, `scale_factor`).
#[cfg(target_os = "macos")]
fn sample_pointer(app: &AppHandle) -> PointerSample {
    let Some(window) = window(app) else {
        return PointerSample::Gone;
    };
    if !window.is_visible().unwrap_or(false) {
        return PointerSample::Gone;
    }
    let (mode, content_h) = {
        let state = lock_state();
        (state.mode, state.content_h)
    };
    if !pointer_watch_applies(mode) {
        return PointerSample::Idle;
    }
    let (Ok(cursor), Some(rect), Ok((work, scale))) = (
        app.cursor_position(),
        window_rect(&window),
        primary_work_area(app),
    ) else {
        return PointerSample::Idle;
    };
    PointerSample::Reading(read_pointer_over_content(
        shell_shape(),
        rect,
        content_h,
        work,
        scale,
        cursor.x,
        cursor.y,
    ))
}

#[cfg(target_os = "macos")]
fn emit_pointer(app: &AppHandle, reading: PointerReading) {
    let payload = PointerPayload {
        inside: reading.inside,
        over_grip: reading.over_grip,
    };
    if let Err(error) = app.emit_to(NOTCH_LABEL, POINTER_EVENT, payload) {
        log::warn!("notch: could not emit the pointer event: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn the_pointer_payload_uses_the_wire_names_the_ui_reads() {
        let payload = PointerPayload {
            inside: true,
            over_grip: false,
        };

        assert_eq!(
            serde_json::to_value(payload).unwrap(),
            serde_json::json!({ "inside": true, "overGrip": false })
        );
    }
}
