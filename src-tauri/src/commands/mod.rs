//! The Tauri IPC surface.
//!
//! Everything the frontend can ask the backend to do lives here, and nothing
//! else is exposed. Serde emits camelCase throughout (see [`crate::model`]), so
//! the payloads match `src/types.ts` without a translation layer.
//!
//! # Read and write are deliberately separated
//!
//! Commands that only observe state ([`snapshot`], [`accounts`],
//! [`environments`]) are safe to call on any timer, from any screen, at any
//! time. Commands that mutate credentials ([`switch_account`]) are not, and are
//! kept in a file of their own (`mutating.rs`) so the boundary is impossible to
//! miss when reading this module. No polling path may ever call a mutating
//! command.

mod about;
mod account_dialog;
mod error;
mod folders;
mod history;
mod mutating;
mod read_only;
mod settings;
mod state;
mod support;
#[cfg(test)]
mod test_fixtures;
mod window;

// Globs, not lists: `#[tauri::command]` puts a hidden `__cmd__*` macro next to
// each command, and `generate_handler!` looks for it at `commands::`.
pub use about::*;
pub use account_dialog::*;
pub use error::IpcError;
pub use folders::*;
pub use history::*;
pub use mutating::*;
pub use read_only::*;
pub use settings::*;
pub use state::AppState;
pub use window::*;
