//! Application state shared by the commands.

use crate::model::Snapshot;

/// Long-lived state, created once at startup and injected into commands.
pub struct AppState {
    /// Most recent snapshot, with the instant it was fetched.
    ///
    /// The usage endpoint budgets requests **per access token**, and callers
    /// are plural: the poller, the dashboard window, and the tray popover —
    /// each of which React StrictMode double-invokes in dev. A live run
    /// produced five HTTP 429s inside 1.5 seconds from exactly that pile-up.
    ///
    /// Removing the frontend's polling timers was necessary but not
    /// sufficient, because every window still fetches once on mount. So the
    /// coalescing lives here, at the process that actually owns the budget:
    /// concurrent readers share one recent result instead of each spending a
    /// request.
    pub snapshot_cache: std::sync::Mutex<Option<(std::time::Instant, Snapshot)>>,
    /// Held while usage is being read, so windows that open together share one
    /// reading. The cache alone can't do that: until the first of them is
    /// answered there is nothing in it.
    pub reading: tokio::sync::Mutex<()>,
    /// Where settings and the history database live.
    pub data_dir: std::path::PathBuf,
    /// Local usage history. `None` if the database could not be opened — the
    /// app must still run without history rather than refusing to start.
    pub history: Option<crate::history::HistoryStore>,
    pub settings: crate::settings::SettingsStore,
    /// Canonical daemon phase used by hydration and global status events.
    pub daemon_status: crate::runtime::DaemonStatusStore,
    /// When the user last forced a fetch with the Refresh control.
    ///
    /// The Refresh button spends a real request against the same per-token
    /// budget the poller is carefully rationing, and it is the one path a user
    /// can trigger as fast as they can click. Held here rather than in the
    /// frontend because both windows can press it: two per-window cooldowns
    /// would let the popover and the dashboard alternate and defeat each other.
    pub last_manual_refresh: std::sync::Mutex<Option<std::time::Instant>>,
    /// Every usage request this app makes, whoever asked for it. Reach it
    /// through [`Self::with_budget`].
    pub poll_budget: std::sync::Mutex<crate::poll_budget::PollBudget>,
}

impl AppState {
    pub fn new(data_dir: std::path::PathBuf) -> Self {
        let now = chrono::Utc::now();
        let settings = crate::settings::SettingsStore::new(data_dir.clone(), now);
        let policy = {
            let receiver = settings.subscribe_policy();
            let current = receiver.borrow().clone();
            current
        };
        let daemon_status = crate::runtime::DaemonStatusStore::new(&policy, now);
        if let Some(detail) = crate::switch_transaction::recovery_requirement() {
            let _ = daemon_status.transition(
                policy.revision,
                crate::runtime::DaemonPhase::RecoveryRequired { detail },
                now,
            );
        }
        let history = match crate::history::HistoryStore::open(&data_dir) {
            Ok(h) => Some(h),
            Err(e) => {
                log::warn!("history unavailable ({e}); charts will be empty this session");
                None
            }
        };
        let poll_budget = crate::poll_budget::PollBudget::load(&data_dir);
        Self {
            poll_budget: std::sync::Mutex::new(poll_budget),
            data_dir,
            history,
            settings,
            daemon_status,
            snapshot_cache: std::sync::Mutex::new(None),
            reading: tokio::sync::Mutex::new(()),
            last_manual_refresh: std::sync::Mutex::new(None),
        }
    }

    /// Use the shared request ledger. Never hold it across a request: `run` is
    /// not async, so it cannot.
    pub fn with_budget<R>(&self, run: impl FnOnce(&mut crate::poll_budget::PollBudget) -> R) -> R {
        // The ledger is a list of instants, valid whatever a panic interrupted.
        let mut budget = self
            .poll_budget
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        run(&mut budget)
    }

    /// `Some(remaining)` while a manual refresh is still on cooldown.
    ///
    /// A poisoned lock reports "cooling down" rather than "go ahead": the
    /// conservative answer protects the request budget, and the alternative
    /// would turn a panic elsewhere into an unthrottled refresh path.
    pub fn manual_refresh_cooldown(
        &self,
        window: std::time::Duration,
    ) -> Option<std::time::Duration> {
        let guard = match self.last_manual_refresh.lock() {
            Ok(g) => g,
            Err(_) => return Some(window),
        };
        let last = (*guard)?;
        window.checked_sub(last.elapsed())
    }

    /// Start the manual-refresh cooldown from now.
    pub fn mark_manual_refresh(&self) {
        if let Ok(mut guard) = self.last_manual_refresh.lock() {
            *guard = Some(std::time::Instant::now());
        }
    }

    /// A cached snapshot, if it is fresh enough to serve.
    pub fn cached_snapshot(&self, max_age: std::time::Duration) -> Option<Snapshot> {
        let guard = self.snapshot_cache.lock().ok()?;
        let (at, snap) = guard.as_ref()?;
        (at.elapsed() <= max_age).then(|| snap.clone())
    }

    /// Record what the poller read, so a later repaint shows it and not what a
    /// command read hours ago. The poller reads only this computer's own
    /// accounts; the other places found by [`Self::store_snapshot`]'s callers
    /// stay as they were. Before their first reading there is nothing to renew.
    pub fn store_polled_snapshot(&self, polled: &Snapshot) {
        let Ok(mut guard) = self.snapshot_cache.lock() else {
            return;
        };
        let Some((at, held)) = guard.as_mut() else {
            return;
        };
        for read in &polled.environments {
            match held.environments.iter_mut().find(|e| e.kind == read.kind) {
                Some(environment) => environment.accounts = read.accounts.clone(),
                None => held.environments.push(read.clone()),
            }
        }
        held.active_account_number = polled.active_account_number;
        *at = std::time::Instant::now();
    }

    /// Record a freshly-fetched snapshot for other callers to reuse.
    pub fn store_snapshot(&self, snap: &Snapshot) {
        if let Ok(mut guard) = self.snapshot_cache.lock() {
            *guard = Some((std::time::Instant::now(), snap.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::read_only::MANUAL_REFRESH_COOLDOWN;
    use super::super::test_fixtures::temp_state;

    #[test]
    fn a_repaint_after_a_poll_shows_what_the_poll_read() {
        use crate::model::{Account, EnvKind, Environment, Snapshot};

        let (_dir, state) = temp_state();
        let place = |kind, accounts| Environment {
            id: format!("{kind:?}"),
            label: String::new(),
            path: String::new(),
            kind,
            status: crate::model::EnvStatus::Live,
            accounts,
            last_seen_seconds: None,
            has_credentials: None,
        };
        let using = |number| {
            vec![Account {
                number,
                active: true,
                ..Default::default()
            }]
        };
        let polled = Snapshot::new(vec![place(EnvKind::Native, using(2))]);
        state.store_polled_snapshot(&polled);
        assert!(
            state.cached_snapshot(std::time::Duration::MAX).is_none(),
            "it would hide the other places from the first full reading"
        );

        state.store_snapshot(&Snapshot::new(vec![
            place(EnvKind::Native, using(1)),
            place(EnvKind::Wsl, Vec::new()),
        ]));
        state.store_polled_snapshot(&polled);

        let held = state.cached_snapshot(std::time::Duration::MAX).unwrap();
        assert_eq!(held.active_account().unwrap().number, 2);
        assert_eq!(held.active_account_number, polled.active_account_number);
        assert_eq!(held.environments.len(), 2);
    }

    #[test]
    fn a_fresh_state_allows_a_manual_refresh_immediately() {
        let (_dir, state) = temp_state();
        assert_eq!(
            state.manual_refresh_cooldown(MANUAL_REFRESH_COOLDOWN),
            None,
            "the first press must not be refused; nothing has been spent yet"
        );
    }

    #[test]
    fn a_manual_refresh_starts_a_cooldown_that_refuses_the_next_one() {
        let (_dir, state) = temp_state();
        state.mark_manual_refresh();

        let remaining = state
            .manual_refresh_cooldown(MANUAL_REFRESH_COOLDOWN)
            .expect("a refresh immediately after another must be refused");

        // Bounded on both sides: a zero remainder would let the UI report
        // "retry in 0s" while still refusing, and anything above the window
        // would mean the clock ran backwards.
        assert!(
            remaining > std::time::Duration::ZERO && remaining <= MANUAL_REFRESH_COOLDOWN,
            "remaining {remaining:?} outside (0, {MANUAL_REFRESH_COOLDOWN:?}]"
        );
    }

    #[test]
    fn the_cooldown_expires_rather_than_latching() {
        let (_dir, state) = temp_state();
        state.mark_manual_refresh();

        // A zero-length window is the same code path an elapsed one takes:
        // `checked_sub` returns None once elapsed >= window.
        assert_eq!(
            state.manual_refresh_cooldown(std::time::Duration::ZERO),
            None,
            "an elapsed cooldown must release, or Refresh would never work again"
        );
    }
}
