//! The main window and the notch's native menu.

use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

use super::error::{IpcError, IpcResult};

/// Sent to the main window when another window asks it to show a screen.
pub const NAVIGATE_EVENT: &str = "app://navigate";

/// A screen of the main window that other windows can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MainView {
    Home,
    Settings,
}

#[derive(Debug, Clone, Serialize)]
struct NavigatePayload {
    view: MainView,
}

/// Show the main window and, if a screen is asked for, tell it to go there.
/// Only the main window hears the navigation event.
pub fn open_main_window(app: &tauri::AppHandle, view: Option<MainView>) {
    crate::reveal(app);
    if let Some(view) = view {
        if let Err(error) = app.emit_to("main", NAVIGATE_EVENT, NavigatePayload { view }) {
            log::warn!("could not ask the main window to show {view:?}: {error}");
        }
    }
}

/// Show the main window, optionally on one of its screens.
#[tauri::command]
pub fn open_main(app: tauri::AppHandle, view: Option<MainView>) {
    open_main_window(&app, view);
}

/// Quit the app. The explicit exit the tray menu's Quit also uses, so no
/// `process:allow-exit` permission is needed.
#[tauri::command]
pub fn quit_app(app: tauri::AppHandle) {
    app.exit(0);
}

/// Where in the notch window to open the menu, in logical px. `None` when a
/// point was not given or is not a real position: the menu then opens at the
/// cursor, which is on the ⋯ button that was just pressed.
fn menu_point(x: Option<f64>, y: Option<f64>) -> Option<(f64, f64)> {
    x.zip(y).filter(|(x, y)| x.is_finite() && y.is_finite())
}

/// Run `attempt`, then `announce`, on every way out of it: a result, an error
/// and an early `?` alike. The UI waits for the announcement to end the hold it
/// took when it asked for a menu, so a path that skipped it would leave the
/// notch holding for a menu that is not there (M6).
fn announce_after<T>(
    attempt: impl FnOnce() -> IpcResult<T>,
    announce: impl FnOnce(),
) -> IpcResult<T> {
    let result = attempt();
    announce();
    result
}

/// Open the notch's native menu: at a point in the notch window, or at the
/// cursor. The menu is a separate OS window, so it may extend past the 58 px
/// notch; the notch itself keeps its size while it is open.
///
/// When the popup returns (macOS and Windows block until the menu is gone) the
/// `notch://menu-closed` event follows, whether the menu opened or not: a
/// missing window, a menu that could not be built and a popup that failed all
/// announce too, so the UI never waits for a menu that is not there. On Linux
/// muda spins GTK's main loop until the menu's `cancel` or `selection-done`
/// signal, so it blocks too (research-fix-r.md).
///
/// The call may carry the id of the request in the `x-notch-menu-request`
/// header; the event then carries it back, so that the UI can tell the end of
/// its current menu from a late one's. A call without it (any earlier UI)
/// gets the event with a `null` payload, as before.
#[tauri::command]
pub fn notch_show_menu(
    app: tauri::AppHandle,
    request: tauri::ipc::Request<'_>,
    x: Option<f64>,
    y: Option<f64>,
) -> IpcResult<()> {
    let tag = request
        .headers()
        .get(crate::notch::MENU_REQUEST_HEADER)
        .and_then(|value| value.to_str().ok());
    let id = crate::notch::menu_request_id(tag);
    announce_after(
        || {
            let window = app
                .get_webview_window(crate::notch::NOTCH_LABEL)
                .ok_or_else(|| IpcError::Internal("the notch window does not exist".to_string()))?;
            let menu = crate::entry_points::build_notch_menu(&app)
                .map_err(|error| IpcError::Internal(error.to_string()))?;
            let shown = match menu_point(x, y) {
                Some((x, y)) => window.popup_menu_at(&menu, tauri::LogicalPosition::new(x, y)),
                None => window.popup_menu(&menu),
            };
            shown.map_err(|error| IpcError::Internal(error.to_string()))
        },
        || crate::notch::emit_menu_closed(&app, id),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_views_use_the_names_the_frontend_sends_and_expects() {
        let from_js: MainView = serde_json::from_value(serde_json::json!("settings")).unwrap();
        assert_eq!(from_js, MainView::Settings);
        let home: MainView = serde_json::from_value(serde_json::json!("home")).unwrap();
        assert_eq!(home, MainView::Home);
        assert!(serde_json::from_value::<MainView>(serde_json::json!("dashboard")).is_err());

        assert_eq!(
            serde_json::to_value(NavigatePayload {
                view: MainView::Settings
            })
            .unwrap(),
            serde_json::json!({ "view": "settings" })
        );
        assert_eq!(NAVIGATE_EVENT, "app://navigate");
    }

    #[test]
    fn the_notch_menu_opens_at_a_given_point_or_at_the_cursor() {
        assert_eq!(menu_point(Some(12.0), Some(34.5)), Some((12.0, 34.5)));
        assert_eq!(menu_point(None, None), None);
        assert_eq!(menu_point(Some(1.0), None), None);
        assert_eq!(menu_point(None, Some(1.0)), None);
        assert_eq!(menu_point(Some(f64::NAN), Some(1.0)), None);
        assert_eq!(menu_point(Some(1.0), Some(f64::INFINITY)), None);
    }

    #[test]
    fn the_menu_announces_its_end_after_a_popup_that_worked() {
        // Both callbacks borrow the log, so it is a RefCell: each takes its own
        // short borrow when it runs, never two at once.
        let order = std::cell::RefCell::new(Vec::new());

        let result = announce_after(
            || {
                order.borrow_mut().push("popup");
                Ok(())
            },
            || order.borrow_mut().push("announce"),
        );

        assert!(result.is_ok());
        assert_eq!(*order.borrow(), ["popup", "announce"]);
    }

    #[test]
    fn the_menu_announces_its_end_after_every_early_error_too() {
        // No window, no menu, a popup that failed: each returns early with `?`.
        for message in ["no window", "no menu", "popup failed"] {
            let announced = std::cell::Cell::new(false);

            let result: IpcResult<()> = announce_after(
                || Err(IpcError::Internal(message.to_string())),
                || announced.set(true),
            );

            assert!(matches!(result, Err(IpcError::Internal(ref got)) if got == message));
            assert!(announced.get(), "no announcement after: {message}");
        }
    }

    #[test]
    fn the_menu_announces_once_and_hands_back_the_popup_result_unchanged() {
        let announcements = std::cell::Cell::new(0);

        let result = announce_after(|| Ok(7), || announcements.set(announcements.get() + 1));

        assert_eq!(result.unwrap(), 7);
        assert_eq!(announcements.get(), 1);
    }
}
