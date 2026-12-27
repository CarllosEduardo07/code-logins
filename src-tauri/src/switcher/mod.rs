//! The account-switch core: backup-then-install account activation, and the
//! account-listing/read path used to build a [`Snapshot`].
//!
//! Ported from claude-swap (MIT) — <https://github.com/realiti4/claude-swap>,
//! `claude_swap/switcher.py` (`ClaudeAccountSwitcher`). This is a narrow slice
//! of a much larger module. The GUI ports the switch invariants it depends on:
//! coordinated Claude Code locks, generation validation, outgoing credential
//! provenance, durable journaling/rollback/recovery, and usage attribution.
//! CLI-only surfaces such as aliases, sessions, and interactive import/export
//! remain outside this module.
//!
//! # Account management additions
//!
//! [`add_current_account`], [`add_token`], and [`set_account_enabled`] port
//! the relevant slices of `add_account` / `add_account_from_token` /
//! `set_account_disabled` from the same upstream module — registering the
//! live login or a raw token as a new slot, and toggling the `disabled` flag.
//! Unlike upstream's `_get_next_account_number` (`max(existing) + 1`), slot
//! allocation here reuses the lowest free slot number, so a freed slot (e.g.
//! after upstream removal via the CLI) is recycled rather than left as a
//! permanent gap.
//!
//! [`add_oauth_credential`] is not a port of anything upstream either — it is
//! this app's own bridge from [`crate::login::interactive_login`]'s captured
//! credential blob to a registered slot, since [`add_token`] explicitly
//! rejects anything that looks like a JSON blob rather than a raw token. It
//! follows [`add_current_account`]'s structure closely (same identity-based
//! duplicate detection, same injectable-resolver pattern, same lock
//! discipline) but never touches the live credential/config and never sets
//! `activeAccountNumber` — see its own doc comment for why.
//!
//! # Reused, not reimplemented
//!
//! - [`crate::model`] — [`Account`], [`Usage`], [`UsageWindow`], [`Environment`],
//!   [`Snapshot`] are used as-is; this module defines no shapes of its own.
//! - [`crate::credentials`] — [`CredentialStore`] does every read/write of the
//!   active credential and the per-account backup stores (Keychain-vs-file
//!   routing, atomic writes, `.prev` retention). [`shared_credential_fields`] /
//!   [`merge_shared_credential_fields`] compose the target's stored login with
//!   the machine's live shared OAuth fields before activation, mirroring
//!   Python's `_prepare_credentials_for_activation`.
//! - [`crate::locking`] — [`crate::locking::acquire_or_err`] guards every
//!   mutation. Two *different* locks are in play here, not one shared between
//!   this app and the external store — see the "Locking" section further down
//!   this file (in `crate::switch_transaction`) for the full split.
//! - [`crate::paths`] — every on-disk location comes from here, never
//!   hand-rolled: [`crate::paths::backup_root`] for OUR vault, and
//!   `global_config_path`/`credentials_path`/`claude_config_home`
//!   for Claude Code's official files.
//! - [`crate::oauth`] — usage fetch, token refresh, and (new) profile lookup.
//!   Inactive refreshes use the generation coordinator; active refreshes use
//!   the narrower Claude-compatible lock path below so Claude Code and this
//!   app cannot consume the same grant concurrently. [`add_current_account`]
//!   and [`add_token`] call `oauth::fetch_oauth_profile` — advisory, `None`
//!   on any failure — to resolve account identity for duplicate detection;
//!   see the "Duplicate detection by account identity" section above
//!   [`find_registered_slot_by_identity`] for why byte-level fingerprinting
//!   alone (the pre-fix behavior) is not enough.
//!
//! # Correctness rules carried over from upstream
//!
//! 1. **Lock the whole mutate.** Every mutating function in this module
//!    acquires a [`crate::locking::FileLock`] before touching any file and
//!    holds it for the entire operation. [`switch_to`] holds the complete
//!    live-state lock set — see the "Locking" section below.
//! 2. **Keep network work outside mutation locks, except active refresh.**
//!    Profile/usage calls and switch target freshening run without the full
//!    live-state lock set. Upstream's bounded exception is reproduced:
//!    an active refresh grant holds Claude's credential locks and the GUI
//!    vault lock so the refresh generation cannot be consumed twice; it never
//!    holds the config lock.
//!    [`add_current_account`],
//!    [`add_token`], and [`add_oauth_credential`] are the exception to "no
//!    mutating function makes a network call": each resolves account
//!    identity via `oauth::fetch_oauth_profile` for duplicate detection, but
//!    does so strictly BEFORE acquiring the vault lock, and treats a failed
//!    lookup as advisory (degrade, don't block) — see
//!    [`find_registered_slot_by_identity`].
//! 3. **Back up the outgoing credential before installing the new one.** See
//!    [`switch_to`]'s doc comment and the `backup_happens_before_target_validation…`
//!    test below.
//! 4. **Atomic writes.** All local writes in this module go through
//!    [`atomic_write`] (write-temp-then-rename), matching `credentials.rs`.
//! 5. **Serialize every refresh of one account.** Active and inactive paths
//!    share the per-account refresh lease. Active refresh then takes the
//!    Claude credential and GUI vault locks in that order and re-reads
//!    identity and credentials before consuming a grant.
//! 6. **`.claude.json` lives at the home dir, not inside `.claude/`.** Always
//!    resolved via [`crate::paths::global_config_path`], never hand-rolled.

mod accounts;
mod active_usage;
mod config_copy;
mod console_keys;
mod displaced;
mod error;
mod generation_store;
mod identity;
mod names;
mod orphans;
mod profile_import;
mod registry;
mod snapshot;
mod target;
#[cfg(test)]
mod test_fixtures;
mod unfinished;

pub(crate) use accounts::slot_named_by;
pub use accounts::{current_login, read_accounts, CurrentLogin};
pub(crate) use active_usage::{backup_is_newer, complete_oauth};
pub use add_current::add_current_account;
pub use add_oauth::{add_oauth_credential, replace_oauth_credential};
pub use add_token::add_token;
pub(crate) use config_copy::save_config_copy;
pub use config_copy::slim_config_copies;
pub use console_keys::tag_console_keys;
pub(crate) use displaced::owner_of;
pub use displaced::sweep_displaced_logins;
pub use error::SwitchError;
pub use manage::{
    remove_account, reorder_accounts, set_account_alias, set_account_colour, set_account_enabled,
    set_billing_limits, MAX_ALIAS_CHARS,
};
pub use names::check_alias;
pub use orphans::{sweep_orphaned_slot_files, sweep_unfinished_writes};
pub use profile_import::import_profile_logins;
#[cfg(all(target_os = "macos", not(test)))]
pub(crate) use profile_import::profile_keychain_service;
pub(crate) use registry::{
    atomic_write, read_account_config, refuse_pending_recovery, vault_lock_path, GuiStoreHost,
};
pub use snapshot::{read_snapshot, SnapshotFetch};
pub use switch::switch_to;
pub use target::{pick_target, Strategy};

// ---------------------------------------------------------------------------
// Locking: our vault vs. Claude Code's official files.
// ---------------------------------------------------------------------------
//
// Two different resources ever need protecting in this module, and they are
// not the same resource wearing two names:
//
// - OUR VAULT (`<our backup_root>/.lock`, [`vault_lock_path`]) guards
//   `sequence.json` and the per-account credential/config backups — files
//   only this app ever writes. Nothing else on the machine has a reason to
//   touch this file, so locking it only ever contends with another instance
//   of this app.
// - CLAUDE CODE'S OFFICIAL FILES (`.credentials.json`, `.claude.json`) are
//   read and written by Claude Code itself. Mutual exclusion against it
//   therefore cannot use a lock file of our choosing — it requires locking the
//   directories Claude Code itself honours (see `crate::claude_locks`).
//
// So any function that writes the official files — today, only [`switch_to`]
// — holds the complete lock set from `crate::switch_transaction`: Claude's
// primary + legacy credential locks, Claude's config lock, then our vault
// lock. A function that only ever touches our own vault
// (`add_current_account`, `add_token`, `set_account_enabled`) has no reason to
// take Claude's locks at all — there is nothing there for another process to
// race it on — so those take [`vault_lock_path`] alone.

mod switch;

// ---------------------------------------------------------------------------
// Account management: add / add-token / enable-disable.
//
// Ported from `claude_swap.switcher.ClaudeAccountSwitcher.add_account`,
// `.add_account_from_token`, and `.set_account_disabled`. Each mutating
// function here follows the same two rules as `switch_to`: hold the lock for
// the whole mutation, and never make a network call while holding it.
// ---------------------------------------------------------------------------

mod add_current;
mod add_oauth;
mod add_token;
mod manage;
