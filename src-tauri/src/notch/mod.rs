//! The notch: a small always-on-top window docked to the right edge of the
//! primary monitor.
//!
//! This module owns the window's geometry, its size modes, dragging it along
//! the edge, and the status the UI and the main window read. It does **not**
//! decide whether the tray icon is shown (that is `entry_points`) and it
//! registers nothing: `lib.rs` lists the commands below and declares the
//! module.
//!
//! Rules that hold everywhere in here:
//!
//! - The notch is never focused. No `set_focus`, and never
//!   `linux::nudge_window`, which focuses and resizes (R9, R13).
//! - Geometry is the pure [`notch_rect`] plus a handful of small pure helpers,
//!   all unit-tested without a window. Everything that touches a real window
//!   is a thin layer around them.
//! - A shown notch is not trusted until its page says `notch_ready` (C1): a
//!   transparent window passes every geometry check even when nothing was
//!   drawn, so the tray icon stays until that call arrives, and comes back if
//!   it does not arrive within [`READY_DEADLINE`]. The page repeats the call
//!   every [`HB_INTERVAL`] (C1b), and the tray comes back too if the beats stop
//!   for [`HB_TIMEOUT`]: a page that died after drawing leaves a frozen notch.
//! - The position is saved as a fraction of the travel range, once per drag or
//!   nudge burst, through the notch-only settings path so it never cancels an
//!   armed auto-switch (S1).
//! - Functions that change the window do not emit [`STATUS_EVENT`] themselves
//!   unless they are commands; the caller (`entry_points::apply`) emits once
//!   after it has decided what the tray does.

mod commands;
mod control;
mod events;
mod geometry;
mod placement;
mod pointer;
#[cfg(target_os = "macos")]
mod pointer_watch;
mod readiness;
mod state;
#[cfg(test)]
mod test_fixtures;
mod types;

// A glob, not a list: `#[tauri::command]` puts a hidden `__cmd__*` macro next
// to each command, and `generate_handler!` looks for it at `notch::`.
pub use commands::*;
pub use control::{
    beat_left, collapse, confirmed_visible, emit_status, hide, is_dragging, lapse, liveness,
    needs_watching, page_load_started, readiness, revalidate, show_and_place, status, supported,
};
pub use events::{
    emit_menu_closed, menu_request_id, MENU_CLOSED_EVENT, MENU_REQUEST_HEADER, NOTCH_LABEL,
    POINTER_EVENT, STATUS_EVENT,
};
pub use geometry::{notch_rect, nudge_offset, PhysicalRect};
pub use placement::notch_enabled;
pub use readiness::{
    heartbeat_readiness, readiness_after, Readiness, HB_INTERVAL, HB_TIMEOUT, READY_DEADLINE,
};
pub use types::{NotchMode, NotchReason, NotchShape, NotchStatus, NudgeStep};
