//! The tray icon's context menu.
//!
//! One checkable row per native account (`"{name} — {pct}%"`, checked on the
//! active one), then the fixed actions. `tray.rs` stays the icon rasteriser;
//! this module owns only the menu.
//!
//! The menu is rebuilt with `set_menu` only when its *structure* changes — the
//! account set, their order, which one is active, which ones can be clicked, or
//! the language, which changes the fixed actions too. Replacing the native menu
//! closes it under the user's pointer, and the percentages move on every poll,
//! so those are edited in place on the stored item handles instead.
//!
//! What the menu should show is decided by pure functions ([`account_rows`],
//! [`account_label`], [`menu_change`], [`click_accepted`]) with unit tests;
//! the Tauri calls that apply it are kept thin.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::{AppHandle, Manager, Wry};

use crate::i18n::{self, Lang};
use crate::model::{Account, EnvKind, Snapshot, UsageStatus};
use crate::settings::DisplayMode;

/// The tray icon's id, as built in `lib.rs`.
pub const TRAY_ID: &str = "main";

/// Menu item ids. Account rows are [`ids::ACCOUNT_PREFIX`] + slot number.
pub mod ids {
    pub const QUOTA: &str = "quota";
    pub const OPEN: &str = "open";
    pub const QUIT: &str = "quit";
    pub const ACCOUNT_PREFIX: &str = "account:";
}

/// Updates arriving within this window collapse into one. A switch publishes
/// twice in quick succession (in-flight, then landed), and each application
/// round-trips through the main thread.
const COALESCE_WINDOW: Duration = Duration::from_millis(50);

/// A second click on an account row this soon after the last is dropped, so
/// a double click cannot queue two switches.
const CLICK_DEBOUNCE: Duration = Duration::from_millis(500);

/// No keyboard accelerators on tray rows.
const NO_ACCEL: Option<&str> = None;

pub fn account_item_id(number: u32) -> String {
    format!("{}{number}", ids::ACCOUNT_PREFIX)
}

/// The slot number behind an account row's id; `None` for any other item.
pub fn parse_account_item_id(id: &str) -> Option<u32> {
    id.strip_prefix(ids::ACCOUNT_PREFIX)?.parse().ok()
}

/// One account row as it should currently appear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRow {
    pub number: u32,
    pub label: String,
    /// The active account.
    pub checked: bool,
    /// Clickable: [`Account::is_switchable`].
    pub enabled: bool,
}

/// Everything the menu shows: the language its text is in, and the account
/// rows, already worded in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuContent {
    pub lang: Lang,
    pub rows: Vec<AccountRow>,
}

/// `"{name} — {pct}%"`, or `"{name} — {pct}% left"` in [`DisplayMode::Left`].
///
/// The percentage is the binding window's, the same number the tray icon
/// draws. An account with no reading says so rather than showing 0%, and one
/// that needs a fresh sign-in says that instead of a stale number.
pub fn account_label(account: &Account, mode: DisplayMode, lang: Lang) -> String {
    let texts = lang.texts();
    // `&` marks a mnemonic in native menu text; `&&` is a literal ampersand.
    let name = account.display_name().replace('&', "&&");
    if account.usage_status == UsageStatus::ReloginRequired {
        return format!("{name}, {}", texts.sign_in_again);
    }
    if account.is_pay_as_you_go() {
        return match &account.billing {
            Some(billing) => {
                let spent = lang.spent_this_month(billing.month_to_date_usd, "USD");
                format!("{name}, {spent}")
            }
            None => format!("{name}, {}", texts.paid_per_use),
        };
    }
    match account.binding_utilisation() {
        Some(used) => {
            let used = used.clamp(0.0, 100.0);
            let shown = match mode {
                DisplayMode::Used => lang.percent(used, false),
                DisplayMode::Left => lang.percent(100.0 - used, true),
            };
            format!("{name}, {shown}")
        }
        None => match account.usage.as_ref().and_then(|u| u.open_spend.as_ref()) {
            Some(open) => {
                let spent = lang.spent_this_month(open.used, &open.currency);
                format!("{name}, {spent}")
            }
            None => format!("{name}, {}", texts.no_usage_yet),
        },
    }
}

/// The rows for `snapshot`, in its (rotation) order. Only the native realm
/// carries switchable accounts; WSL realms never appear here.
pub fn account_rows(snapshot: &Snapshot, mode: DisplayMode, lang: Lang) -> Vec<AccountRow> {
    snapshot
        .environments
        .iter()
        .filter(|env| env.kind == EnvKind::Native)
        .flat_map(|env| env.accounts.iter())
        .map(|account| AccountRow {
            number: account.number,
            label: account_label(account, mode, lang),
            checked: account.active,
            enabled: account.is_switchable(),
        })
        .collect()
}

/// Everything about the rows except their labels. A difference here needs a
/// new native menu; a difference only in labels does not.
fn structure(rows: &[AccountRow]) -> Vec<(u32, bool, bool)> {
    rows.iter()
        .map(|row| (row.number, row.checked, row.enabled))
        .collect()
}

/// How to bring the native menu from `previous` to `next`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuChange {
    /// No menu yet, or the structure or the language changed: build a new one
    /// and `set_menu`.
    Rebuild,
    /// Same structure: relabel these rows (by index) in place. Check marks
    /// are re-asserted on every in-place update too, because native menus
    /// flip a check item's mark on click before any switch has happened.
    InPlace(Vec<(usize, String)>),
}

pub fn menu_change(previous: Option<&MenuContent>, next: &MenuContent) -> MenuChange {
    let Some(previous) = previous else {
        return MenuChange::Rebuild;
    };
    // Only account rows can be relabelled in place, not the fixed actions.
    if previous.lang != next.lang || structure(&previous.rows) != structure(&next.rows) {
        return MenuChange::Rebuild;
    }
    let relabel = previous
        .rows
        .iter()
        .zip(&next.rows)
        .enumerate()
        .filter(|(_, (old, new))| old.label != new.label)
        .map(|(index, (_, new))| (index, new.label.clone()))
        .collect();
    MenuChange::InPlace(relabel)
}

/// Whether a click at `now` is far enough from the last accepted one.
pub fn click_accepted(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|at| now.saturating_duration_since(at) >= CLICK_DEBOUNCE)
}

/// An update on its way to the menu.
struct Pending {
    lang: Lang,
    /// `None` keeps the rows the menu has: only the language is new.
    rows: Option<Vec<AccountRow>>,
}

impl Pending {
    /// What the menu should show, given what it has `shown` so far.
    fn content(self, shown: Option<&MenuContent>) -> MenuContent {
        MenuContent {
            lang: self.lang,
            rows: self
                .rows
                .or_else(|| shown.map(|content| content.rows.clone()))
                .unwrap_or_default(),
        }
    }
}

/// The newest update not yet applied. Apart from [`TrayMenuState`] so tests can
/// use it: anything holding native menu items does not load in a test binary
/// on Windows.
#[derive(Default)]
struct PendingSlot(Mutex<Option<Pending>>);

impl PendingSlot {
    /// Store an update as the newest. One without rows leaves those of an
    /// update still waiting in place.
    fn put(&self, lang: Lang, rows: Option<Vec<AccountRow>>) {
        let mut slot = lock(&self.0);
        let rows = rows.or_else(|| slot.take().and_then(|waiting| waiting.rows));
        *slot = Some(Pending { lang, rows });
    }

    fn take(&self) -> Option<Pending> {
        lock(&self.0).take()
    }
}

/// What the native menu currently shows, and the handles to edit its rows.
#[derive(Default)]
struct MenuModel {
    /// `None` until the first update replaces the menu `lib.rs` starts with.
    shown: Option<MenuContent>,
    items: Vec<CheckMenuItem<Wry>>,
}

/// Managed state behind the tray menu. Every lock here recovers from poison:
/// a panic elsewhere must not take the tray menu down with it.
#[derive(Default)]
pub struct TrayMenuState {
    model: Mutex<MenuModel>,
    pending: PendingSlot,
    /// An application is already scheduled and will take `pending`.
    scheduled: AtomicBool,
    last_click: Mutex<Option<Instant>>,
}

impl TrayMenuState {
    fn accept_click(&self, now: Instant) -> bool {
        let mut last = lock(&self.last_click);
        let accepted = click_accepted(*last, now);
        if accepted {
            *last = Some(now);
        }
        accepted
    }

    fn is_active_row(&self, number: u32) -> bool {
        lock(&self.model)
            .shown
            .iter()
            .flat_map(|content| &content.rows)
            .any(|row| row.number == number && row.checked)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Build the whole menu: account rows (if any) and a separator, then the
/// fixed actions. Returns the account items so later updates can edit them.
pub fn build_menu(
    app: &AppHandle,
    lang: Lang,
    rows: &[AccountRow],
) -> tauri::Result<(Menu<Wry>, Vec<CheckMenuItem<Wry>>)> {
    let mut accounts = Vec::with_capacity(rows.len());
    for row in rows {
        let id = account_item_id(row.number);
        let text = row.label.as_str();
        let item = CheckMenuItem::with_id(app, id, text, row.enabled, row.checked, NO_ACCEL)?;
        accounts.push(item);
    }

    let texts = lang.texts();
    let quota = MenuItem::with_id(app, ids::QUOTA, texts.show_quota, true, NO_ACCEL)?;
    let open = MenuItem::with_id(app, ids::OPEN, texts.open_app, true, NO_ACCEL)?;
    let quit = MenuItem::with_id(app, ids::QUIT, texts.quit, true, NO_ACCEL)?;
    let accounts_end = PredefinedMenuItem::separator(app)?;
    let quit_sep = PredefinedMenuItem::separator(app)?;

    let mut items: Vec<&dyn IsMenuItem<Wry>> = accounts
        .iter()
        .map(|item| item as &dyn IsMenuItem<Wry>)
        .collect();
    if !accounts.is_empty() {
        items.push(&accounts_end);
    }
    items.push(&quota);
    items.push(&open);
    items.push(&quit_sep);
    items.push(&quit);
    let menu = Menu::with_items(app, &items)?;
    Ok((menu, accounts))
}

/// Queue a refresh of the account rows from `snapshot`.
///
/// Called from [`crate::poller::publish_snapshot`] on poller and command
/// threads. Bursts collapse into one application [`COALESCE_WINDOW`] later,
/// always with the newest rows. Never blocks and never fails the caller.
pub fn schedule_update(app: &AppHandle, snapshot: &Snapshot) {
    let mode = app
        .try_state::<crate::commands::AppState>()
        .map(|app_state| app_state.settings.snapshot().settings.display_mode)
        .unwrap_or_default();
    let lang = i18n::current();
    queue(app, lang, Some(account_rows(snapshot, mode, lang)));
}

/// Queue a rebuild in the current language, for when there is no snapshot to
/// take rows from: the fixed actions still have to change.
pub fn schedule_language(app: &AppHandle) {
    queue(app, i18n::current(), None);
}

fn queue(app: &AppHandle, lang: Lang, rows: Option<Vec<AccountRow>>) {
    let Some(state) = app.try_state::<TrayMenuState>() else {
        return;
    };
    state.pending.put(lang, rows);
    if state.scheduled.swap(true, Ordering::AcqRel) {
        // Already on its way; it will pick up the update just stored.
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(COALESCE_WINDOW).await;
        let state = app.state::<TrayMenuState>();
        // Cleared before taking, so an update stored after this point schedules a
        // fresh application rather than being stranded.
        state.scheduled.store(false, Ordering::Release);
        let pending = state.pending.take();
        if let Some(pending) = pending {
            apply(&app, &state, pending);
        }
    });
}

/// Bring the native menu in line with `pending`.
///
/// Never called on the main thread: each menu call below is dispatched to the
/// main thread and waits for it, with `model` held. So nothing that runs on
/// the main thread may take `model` — the click handler takes only
/// `last_click`.
fn apply(app: &AppHandle, state: &TrayMenuState, pending: Pending) {
    let mut model = lock(&state.model);
    let next = pending.content(model.shown.as_ref());
    match menu_change(model.shown.as_ref(), &next) {
        MenuChange::Rebuild => {
            let (menu, items) = match build_menu(app, next.lang, &next.rows) {
                Ok(built) => built,
                Err(e) => {
                    log::warn!("tray menu: rebuild failed: {e}");
                    return;
                }
            };
            let Some(tray) = app.tray_by_id(TRAY_ID) else {
                return;
            };
            if let Err(e) = tray.set_menu(Some(menu)) {
                log::warn!("tray menu: set_menu failed: {e}");
                return;
            }
            model.items = items;
        }
        MenuChange::InPlace(relabel) => {
            for (index, label) in relabel {
                if let Some(item) = model.items.get(index) {
                    if let Err(e) = item.set_text(label) {
                        log::debug!("tray menu: relabel failed: {e}");
                    }
                }
            }
            reassert_checks(&model.items, &next.rows);
        }
    }
    model.shown = Some(next);
}

fn reassert_checks(items: &[CheckMenuItem<Wry>], rows: &[AccountRow]) {
    for (item, row) in items.iter().zip(rows) {
        if let Err(e) = item.set_checked(row.checked) {
            log::debug!("tray menu: set_checked failed: {e}");
        }
    }
}

/// Put every row's check mark back to what the model says.
fn resync_checks(app: &AppHandle) {
    if let Some(state) = app.try_state::<TrayMenuState>() {
        let model = lock(&state.model);
        if let Some(content) = &model.shown {
            reassert_checks(&model.items, &content.rows);
        }
    }
}

/// Handle a click on a menu item that is not one of the fixed actions.
///
/// Runs on the main thread, so it only spawns: waiting there on a switch, or
/// on any menu call, would freeze the UI. A click within [`CLICK_DEBOUNCE`] of
/// the last accepted one is dropped. A successful switch republishes through
/// [`crate::poller::publish_snapshot`], which rebuilds the menu; after a
/// dropped or failed one the check marks are put back, since the native menu
/// has already flipped the clicked row's mark by itself.
pub fn on_account_click(app: &AppHandle, id: &str) {
    let Some(number) = parse_account_item_id(id) else {
        return;
    };
    let Some(state) = app.try_state::<TrayMenuState>() else {
        return;
    };
    let accepted = state.accept_click(Instant::now());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Checked here, not on the main thread: `apply` holds `model` while
        // it waits on the main thread.
        let state = app.state::<TrayMenuState>();
        if accepted && !state.is_active_row(number) {
            match crate::commands::switch_account_for(&app, number).await {
                Ok(_) => return,
                Err(e) => log::warn!("tray menu: switch to account {number} failed: {e:?}"),
            }
        }
        resync_checks(&app);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EnvStatus, Environment, Usage, UsageWindow};

    fn account(number: u32, pct: Option<f64>) -> Account {
        Account {
            number,
            email: format!("user{number}@example.com"),
            usage_status: UsageStatus::Ok,
            usage: pct.map(|pct| Usage {
                five_hour: Some(UsageWindow {
                    pct,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn environment(kind: EnvKind, accounts: Vec<Account>) -> Environment {
        Environment {
            id: format!("{kind:?}"),
            label: format!("{kind:?}"),
            path: String::new(),
            kind,
            status: EnvStatus::Live,
            accounts,
            last_seen_seconds: None,
            has_credentials: None,
        }
    }

    fn row(number: u32, label: &str, checked: bool) -> AccountRow {
        AccountRow {
            number,
            label: label.to_string(),
            checked,
            enabled: !checked,
        }
    }

    fn english(rows: impl Into<Vec<AccountRow>>) -> MenuContent {
        MenuContent {
            lang: Lang::En,
            rows: rows.into(),
        }
    }

    #[test]
    fn labels_show_used_or_left_for_the_binding_window() {
        let mut work = account(1, Some(72.0));
        work.alias = Some("Work".to_string());

        assert_eq!(
            account_label(&work, DisplayMode::Used, Lang::En),
            "Work, 72% used"
        );
        assert_eq!(
            account_label(&work, DisplayMode::Left, Lang::En),
            "Work, 28% left"
        );
    }

    #[test]
    fn every_label_is_worded_in_both_languages() {
        use crate::model::{AccountKind, OpenSpend};

        let named = |mut account: Account| {
            account.alias = Some("Work".to_string());
            account
        };
        let read = named(account(1, Some(72.0)));
        let unread = named(account(1, None));
        let mut signed_out = named(account(1, Some(72.0)));
        signed_out.usage_status = UsageStatus::ReloginRequired;
        let mut paid = named(account(1, None));
        paid.kind = AccountKind::ApiKey;
        let spent = |currency: &str| {
            let mut account = named(account(1, None));
            account.usage = Some(Usage {
                open_spend: Some(OpenSpend {
                    used: 1234.56,
                    currency: currency.to_string(),
                    resets_at: None,
                }),
                ..Default::default()
            });
            account
        };

        use DisplayMode::{Left, Used};
        for (account, mode, english, portuguese) in [
            (&read, Used, "Work, 72% used", "Work, 72% usado"),
            (&read, Left, "Work, 28% left", "Work, 28% restante"),
            (
                &unread,
                Used,
                "Work, no usage data yet",
                "Work, ainda sem dados de uso",
            ),
            (
                &signed_out,
                Used,
                "Work, sign in again",
                "Work, entre novamente",
            ),
            (&paid, Used, "Work, paid per use", "Work, pago por uso"),
            (
                &spent("USD"),
                Used,
                "Work, $1234.56 this month",
                "Work, US$ 1.234,56 este mês",
            ),
            (
                &spent("EUR"),
                Used,
                "Work, 1234.56 EUR this month",
                "Work, 1.234,56 EUR este mês",
            ),
        ] {
            assert_eq!(account_label(account, mode, Lang::En), english);
            assert_eq!(account_label(account, mode, Lang::PtBr), portuguese);
        }
    }

    #[test]
    fn labels_never_show_a_missing_reading_as_zero() {
        let unread = account(2, None);
        assert_eq!(
            account_label(&unread, DisplayMode::Used, Lang::En),
            "u•••@example.com, no usage data yet"
        );

        let mut expired = account(3, Some(10.0));
        expired.usage_status = UsageStatus::ReloginRequired;
        assert!(account_label(&expired, DisplayMode::Used, Lang::En).ends_with("sign in again"));
    }

    #[test]
    fn labels_escape_ampersands_and_clamp_the_percentage() {
        let mut team = account(4, Some(130.0));
        team.alias = Some("R&D".to_string());

        assert_eq!(
            account_label(&team, DisplayMode::Used, Lang::En),
            "R&&D, 100% used"
        );
        assert_eq!(
            account_label(&team, DisplayMode::Left, Lang::En),
            "R&&D, 0% left"
        );
    }

    #[test]
    fn account_ids_round_trip_and_reject_everything_else() {
        assert_eq!(account_item_id(7), "account:7");
        assert_eq!(parse_account_item_id(&account_item_id(7)), Some(7));
        assert_eq!(parse_account_item_id(ids::QUOTA), None);
        assert_eq!(parse_account_item_id("account:x"), None);
    }

    #[test]
    fn rows_list_native_accounts_in_order_with_the_active_one_checked() {
        let mut active = account(2, Some(50.0));
        active.active = true;
        let mut held = account(1, Some(10.0));
        held.usage_status = UsageStatus::Disabled;
        let native = environment(EnvKind::Native, vec![active, held, account(3, None)]);
        let wsl = environment(EnvKind::Wsl, vec![account(9, Some(1.0))]);

        let rows = account_rows(
            &Snapshot::new(vec![native, wsl]),
            DisplayMode::Used,
            Lang::En,
        );

        assert_eq!(rows.len(), 3, "the WSL realm's accounts never appear");
        assert_eq!(
            structure(&rows),
            vec![(2, true, false), (1, false, false), (3, false, true)]
        );
        assert_eq!(rows[0].label, "u•••@example.com, 50% used");
    }

    #[test]
    fn a_first_menu_or_a_structural_change_rebuilds() {
        let prev = english([row(1, "a 10%", true), row(2, "b 20%", false)]);
        assert_eq!(menu_change(None, &prev), MenuChange::Rebuild);

        let flip = english([row(1, "a 10%", false), row(2, "b 20%", true)]);
        assert_eq!(menu_change(Some(&prev), &flip), MenuChange::Rebuild);

        let moved = english([row(2, "b 20%", false), row(1, "a 10%", true)]);
        assert_eq!(menu_change(Some(&prev), &moved), MenuChange::Rebuild);

        let grown = english([
            row(1, "a 10%", true),
            row(2, "b 20%", false),
            row(3, "c 30%", false),
        ]);
        assert_eq!(menu_change(Some(&prev), &grown), MenuChange::Rebuild);
    }

    #[test]
    fn a_percentage_change_relabels_in_place_without_rebuilding() {
        let prev = english([row(1, "a 10%", true), row(2, "b 20%", false)]);
        let next = english([row(1, "a 11%", true), row(2, "b 20%", false)]);

        assert_eq!(
            menu_change(Some(&prev), &next),
            MenuChange::InPlace(vec![(0, "a 11%".to_string())])
        );
        assert_eq!(
            menu_change(Some(&prev), &prev),
            MenuChange::InPlace(Vec::new())
        );
    }

    #[test]
    fn a_language_change_rebuilds_because_the_fixed_actions_change_too() {
        let prev = english([row(1, "a", true)]);
        let next = MenuContent {
            lang: Lang::PtBr,
            ..prev.clone()
        };
        assert_eq!(menu_change(Some(&prev), &next), MenuChange::Rebuild);
        assert_eq!(
            menu_change(Some(&next), &next),
            MenuChange::InPlace(Vec::new())
        );
    }

    #[test]
    fn with_no_accounts_the_menu_still_changes_language() {
        let pending = PendingSlot::default();
        let update = |shown: Option<&MenuContent>| {
            pending.put(Lang::PtBr, None);
            pending.take().unwrap().content(shown)
        };
        let portuguese = MenuContent {
            lang: Lang::PtBr,
            rows: Vec::new(),
        };

        // Before any snapshot, and after one that had no accounts.
        assert_eq!(update(None), portuguese);
        assert_eq!(menu_change(None, &portuguese), MenuChange::Rebuild);
        let empty = english([]);
        assert_eq!(update(Some(&empty)), portuguese);
        assert_eq!(menu_change(Some(&empty), &portuguese), MenuChange::Rebuild);
    }

    #[test]
    fn a_language_change_without_rows_keeps_the_ones_there_are() {
        let shown = english([row(1, "a", true)]);
        let pending = PendingSlot::default();

        pending.put(Lang::PtBr, None);
        let kept = pending.take().unwrap().content(Some(&shown));
        assert_eq!((kept.lang, kept.rows), (Lang::PtBr, shown.rows.clone()));

        // Rows still on their way are newer than the ones on screen.
        let waiting = vec![row(2, "b", true)];
        pending.put(Lang::En, Some(waiting.clone()));
        pending.put(Lang::PtBr, None);
        let next = pending.take().unwrap().content(Some(&shown));
        assert_eq!((next.lang, next.rows), (Lang::PtBr, waiting));
    }

    #[test]
    fn clicks_inside_the_debounce_window_are_dropped() {
        let now = Instant::now();
        assert!(click_accepted(None, now));
        let soon = now + Duration::from_millis(100);
        assert!(!click_accepted(Some(now), soon));
        assert!(click_accepted(Some(now), now + CLICK_DEBOUNCE));
    }
}
