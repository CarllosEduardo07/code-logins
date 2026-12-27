//! The notch window's label, its events, and the id a menu request carries.

use tauri::{AppHandle, Emitter};

/// Label of the notch window in `tauri.conf.json`.
pub const NOTCH_LABEL: &str = "notch";
/// Emitted to every window, with a [`NotchStatus`], whenever the status changes.
pub const STATUS_EVENT: &str = "notch://status";
/// Emitted to the notch window on macOS only, with `{ inside, overGrip }`
/// (both booleans): the pointer entered or left it, or moved on or off its
/// bottom 18 logical px, the grip. A window of an inactive app gets no hover
/// events there, so Rust watches the cursor instead (R14).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const POINTER_EVENT: &str = "notch://pointer";

/// Emitted to every window, with no payload, once the notch's native menu has
/// gone away (an item was chosen or it was dismissed). The notch UI uses it to
/// leave the state it held while the menu was open.
pub const MENU_CLOSED_EVENT: &str = "notch://menu-closed";

/// The header the UI tags a `notch_show_menu` call with: the id of that menu
/// request, a counter in the page. Sent as an invoke header, so the command's
/// arguments, and every caller that sends none, stay as they were.
pub const MENU_REQUEST_HEADER: &str = "x-notch-menu-request";

/// The id a request's [`MENU_REQUEST_HEADER`] carries, if it carries a whole
/// number. A request without one, or with anything else, has no id. Pure.
pub fn menu_request_id(header: Option<&str>) -> Option<u64> {
    header?.trim().parse().ok()
}

/// Tell the UI the native menu is gone. The payload is the id of the request
/// that opened it, or `null` for one that sent none, which is what the event
/// always carried: a UI that ignores the payload works as before. A UI that
/// reads it can tell the end of its current menu from a late one's (R5).
pub fn emit_menu_closed(app: &AppHandle, request: Option<u64>) {
    if let Err(error) = app.emit(MENU_CLOSED_EVENT, request) {
        log::warn!("notch: could not emit the menu-closed event: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_event_names_match_what_the_ui_listens_for() {
        assert_eq!(STATUS_EVENT, "notch://status");
        assert_eq!(POINTER_EVENT, "notch://pointer");
        assert_eq!(MENU_CLOSED_EVENT, "notch://menu-closed");
    }

    // ── the menu's request id (R5) ──────────────────────────────────────────

    #[test]
    fn a_menu_request_carries_its_id_in_one_header() {
        assert_eq!(MENU_REQUEST_HEADER, "x-notch-menu-request");
        assert_eq!(menu_request_id(Some("7")), Some(7));
        assert_eq!(menu_request_id(Some(" 12 ")), Some(12));
        assert_eq!(menu_request_id(Some("0")), Some(0));
    }

    #[test]
    fn a_request_with_no_usable_id_has_none() {
        assert_eq!(menu_request_id(None), None);
        for header in ["", "x", "-1", "1.5", "99999999999999999999999"] {
            assert_eq!(menu_request_id(Some(header)), None, "header {header:?}");
        }
    }

    #[test]
    fn the_menu_closed_payload_of_an_untagged_request_is_what_it_always_was() {
        // `()` was the payload before ids: JSON null. An untagged request must
        // still send exactly that, and a tagged one a plain number.
        let before = serde_json::to_value(()).unwrap();
        let untagged = serde_json::to_value(menu_request_id(None)).unwrap();
        let tagged = serde_json::to_value(menu_request_id(Some("3"))).unwrap();

        assert_eq!(untagged, before);
        assert_eq!(tagged, serde_json::json!(3));
    }
}
