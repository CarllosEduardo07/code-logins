//! The notch's state, behind one lock.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use super::geometry::DEFAULT_CONTENT_HEIGHT;
use super::readiness::{heartbeat_readiness, readiness_after, Readiness, HB_TIMEOUT};
use super::types::NotchMode;
use crate::commands::AppState;

pub(super) struct NotchState {
    pub(super) mode: NotchMode,
    /// Last content height the UI reported, in logical px.
    pub(super) content_h: f64,
    /// The position in use: the saved one, or one not yet saved.
    pub(super) offset: Option<f64>,
    /// `offset` was changed by a drag or nudge and is not saved yet.
    pub(super) dirty: bool,
    /// Physical px between the window's top and the cursor, while dragging.
    pub(super) grab: Option<f64>,
    /// A mode request that arrived mid-drag. The last one wins and is applied
    /// when the drag ends (M2).
    parked: Option<(NotchMode, f64)>,
    /// The notch's page called `notch_ready` and has not started loading again.
    ready: bool,
    /// Since when a shown, not-ready notch has been waiting for `ready`.
    waiting_since: Option<Instant>,
    /// When the notch was last shown, while it is on screen (C1b). A page that
    /// was hidden gets one full [`HB_TIMEOUT`] from here to beat again.
    shown_at: Option<Instant>,
    /// When the page last called `notch_ready` (C1b).
    last_beat: Option<Instant>,
}

impl NotchState {
    pub(super) const fn new() -> Self {
        Self {
            mode: NotchMode::Collapsed,
            content_h: DEFAULT_CONTENT_HEIGHT,
            offset: None,
            dirty: false,
            grab: None,
            parked: None,
            ready: false,
            waiting_since: None,
            shown_at: None,
            last_beat: None,
        }
    }

    /// Take a mode and, if it is a real one, a content height.
    pub(super) fn apply_mode(&mut self, mode: NotchMode, content_height: f64) {
        self.mode = mode;
        if content_height.is_finite() && content_height >= 1.0 {
            self.content_h = content_height;
        }
    }

    /// During a drag a resize would move the window under the cursor: keep the
    /// request instead. Returns whether it was kept (a drag is in progress).
    pub(super) fn park_mode_request(&mut self, mode: NotchMode, content_height: f64) -> bool {
        if self.grab.is_none() {
            return false;
        }
        self.parked = Some((mode, content_height));
        true
    }

    /// The request kept during a drag, once the drag is over.
    pub(super) fn take_parked(&mut self) -> Option<(NotchMode, f64)> {
        if self.grab.is_some() {
            return None;
        }
        self.parked.take()
    }

    /// The page started (re)loading: it is not ready until it says so. A
    /// window that is on screen starts waiting now.
    ///
    /// A reload also ends a drag the old page was holding: its `notchDragEnd`
    /// went with it, and a grab left behind would park every resize and make
    /// the watchdog skip its checks until some other drag ended (M2).
    pub(super) fn page_started(&mut self, visible: bool, now: Instant) {
        self.ready = false;
        self.waiting_since = visible.then_some(now);
        self.last_beat = None;
        self.grab = None;
        self.parked = None;
    }

    fn page_ready(&mut self) {
        self.ready = true;
        self.waiting_since = None;
    }

    /// The page called `notch_ready`: ready, and alive at `now`. Returns
    /// whether the entry points need re-evaluating, which is when the page was
    /// not counted ready until now (a first call, a reload, a lapsed beat). A
    /// beat that only repeats a healthy one changes nothing and needs none.
    pub(super) fn beat(&mut self, now: Instant) -> bool {
        let was_ready = self.readiness(now) == Readiness::Ready;
        self.page_ready();
        self.last_beat = Some(now);
        !was_ready
    }

    /// The window was asked to show: a page that is not ready starts waiting.
    pub(super) fn shown(&mut self, now: Instant) {
        if !self.ready && self.waiting_since.is_none() {
            self.waiting_since = Some(now);
        }
        if self.shown_at.is_none() {
            self.shown_at = Some(now);
        }
    }

    pub(super) fn hidden(&mut self) {
        self.grab = None;
        self.waiting_since = None;
        self.shown_at = None;
    }

    /// The beat deadline passed: stop counting the page as ready, so that its
    /// next `notch_ready` is a first one again and brings the notch back.
    pub(super) fn lapsed(&mut self) {
        self.ready = false;
        self.waiting_since = None;
        self.last_beat = None;
    }

    /// How long since the page last showed a sign of life, while the window is
    /// on screen. A show is **not** a sign of life: it only says when the
    /// window came up. (A page that is ready but has no beat on record, which
    /// only a test can arrange, is dated from the show.)
    fn beat_age(&self, now: Instant) -> Option<Duration> {
        let shown = self.shown_at?;
        let alive = self.last_beat.unwrap_or(shown);
        Some(now.saturating_duration_since(alive))
    }

    /// Whether the page is ready and the window is on screen, and the evidence
    /// of life that counts ran out *before* the window was shown (the page was
    /// hidden, or silent, for [`HB_TIMEOUT`] or more). It is asked again then,
    /// and gets [`READY_DEADLINE`] from the show to answer.
    fn ran_out_before_show(&self) -> bool {
        match (self.shown_at, self.last_beat.or(self.shown_at)) {
            (Some(shown), Some(alive)) => alive
                .checked_add(HB_TIMEOUT)
                .is_some_and(|end| shown >= end),
            _ => false,
        }
    }

    pub(super) fn readiness(&self, now: Instant) -> Readiness {
        if !self.ready {
            return readiness_after(
                false,
                self.waiting_since
                    .map(|since| now.saturating_duration_since(since)),
            );
        }
        let Some(age) = self.beat_age(now) else {
            // Not on screen: nothing to confirm.
            return Readiness::Ready;
        };
        if heartbeat_readiness(Some(age)) == Readiness::Ready {
            return Readiness::Ready;
        }
        if self.ran_out_before_show() {
            // Shown again after a long silence: only a new beat can confirm it,
            // and it has the five seconds of a first show to send one.
            let waited = self
                .shown_at
                .map(|shown| now.saturating_duration_since(shown));
            return readiness_after(false, waited);
        }
        // The beats stopped while the window was up.
        Readiness::TimedOut
    }

    /// For a ready, shown page: how long until its beat is overdue.
    pub(super) fn beat_left(&self, now: Instant) -> Option<Duration> {
        if !self.ready {
            return None;
        }
        self.beat_age(now).map(|age| HB_TIMEOUT.saturating_sub(age))
    }
}

static STATE: Mutex<NotchState> = Mutex::new(NotchState::new());

pub(super) fn lock_state() -> MutexGuard<'static, NotchState> {
    STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Take the saved position unless a drag or nudge has a newer unsaved one.
pub(super) fn sync_offset(app: &AppHandle, state: &mut NotchState) {
    if state.dirty || state.grab.is_some() {
        return;
    }
    if let Some(app_state) = app.try_state::<AppState>() {
        state.offset = app_state.settings.snapshot().settings.notch_offset;
    }
}

#[cfg(test)]
mod tests {
    use super::super::control::is_confirmed;
    use super::super::readiness::{readiness_check, status_reason, HB_INTERVAL, READY_DEADLINE};
    use super::super::test_fixtures::SECOND;
    use super::super::types::NotchReason;
    use super::*;

    #[test]
    fn a_page_is_ready_after_it_says_so_and_not_ready_again_after_a_reload() {
        let now = Instant::now();
        let mut state = NotchState::new();

        assert_eq!(state.readiness(now), Readiness::NotWaiting);
        state.shown(now);
        assert_eq!(state.readiness(now), Readiness::Pending(READY_DEADLINE));
        state.page_ready();
        assert_eq!(state.readiness(now), Readiness::Ready);
        state.page_started(false, now);
        assert_eq!(state.readiness(now), Readiness::NotWaiting);
        state.shown(now);
        assert_eq!(state.readiness(now + READY_DEADLINE), Readiness::TimedOut);
    }

    #[test]
    fn a_reload_of_a_visible_notch_starts_the_wait_at_once() {
        let now = Instant::now();
        let mut state = NotchState::new();
        state.page_ready();

        state.page_started(true, now);

        assert_eq!(state.readiness(now), Readiness::Pending(READY_DEADLINE));
        assert_eq!(state.readiness(now + READY_DEADLINE), Readiness::TimedOut);
    }

    #[test]
    fn showing_again_does_not_restart_the_wait() {
        let start = Instant::now();
        let mut state = NotchState::new();

        state.shown(start);
        state.shown(start + SECOND * 4);

        assert_eq!(
            state.readiness(start + SECOND * 4),
            Readiness::Pending(SECOND)
        );
    }

    #[test]
    fn showing_a_ready_page_never_starts_a_wait() {
        let now = Instant::now();
        let mut state = NotchState::new();
        state.page_ready();

        state.shown(now);

        assert_eq!(state.waiting_since, None);
        assert_eq!(state.readiness(now + SECOND * 60), Readiness::Ready);
    }

    #[test]
    fn hiding_stops_the_wait_but_keeps_a_ready_page_ready() {
        let now = Instant::now();
        let mut waiting = NotchState::new();
        waiting.shown(now);
        let mut ready = NotchState::new();
        ready.page_ready();

        waiting.hidden();
        ready.hidden();

        assert_eq!(waiting.readiness(now + SECOND * 60), Readiness::NotWaiting);
        assert_eq!(ready.readiness(now), Readiness::Ready);
    }

    // ── the heartbeat (C1b) ─────────────────────────────────────────────────

    #[test]
    fn the_beat_timing_leaves_room_for_throttled_timers() {
        // Nine beats fit in the timeout, and the first-show deadline is untouched.
        assert!(HB_TIMEOUT >= HB_INTERVAL * 3);
        assert_eq!(HB_TIMEOUT, Duration::from_secs(90));
        assert_eq!(READY_DEADLINE, Duration::from_secs(5));
    }

    #[test]
    fn a_page_that_keeps_beating_stays_ready_for_ever() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);

        for n in 1..=100u32 {
            let now = start + HB_INTERVAL * n;
            assert_eq!(state.readiness(now), Readiness::Ready, "before beat {n}");
            state.beat(now);
        }
    }

    #[test]
    fn a_stale_beat_times_out_so_the_tray_comes_back_and_the_status_is_show_failed() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);

        let late = start + HB_TIMEOUT;
        assert_eq!(state.readiness(late - SECOND), Readiness::Ready);
        let readiness = state.readiness(late);
        assert_eq!(readiness, Readiness::TimedOut);

        // Not confirmed: the tray stays visible. And the status says why.
        assert!(!is_confirmed(true, readiness));
        assert_eq!(
            status_reason(true, Ok(()), Ok(()), true, true, readiness),
            Some(NotchReason::ShowFailed)
        );
        assert_eq!(readiness_check(readiness), Err(NotchReason::ShowFailed));
    }

    #[test]
    fn a_late_beat_recovers_a_lapsed_notch() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);
        let late = start + HB_TIMEOUT + SECOND;
        // The deadline task gave up on it and hid it.
        state.lapsed();
        state.hidden();

        // The page's next beat counts as a first one and asks for an update.
        assert!(state.beat(late));
        // The update shows the notch again, and it is ready.
        state.shown(late);
        assert_eq!(state.readiness(late), Readiness::Ready);
    }

    #[test]
    fn a_late_beat_also_recovers_a_notch_that_was_stale_but_not_yet_given_up_on() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);
        let late = start + HB_TIMEOUT + SECOND;
        assert_eq!(state.readiness(late), Readiness::TimedOut);

        assert!(state.beat(late));
        assert_eq!(state.readiness(late), Readiness::Ready);
    }

    #[test]
    fn a_beat_of_a_healthy_notch_asks_for_no_update() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);

        assert!(state.beat(start), "the first call is a change");
        assert!(!state.beat(start + HB_INTERVAL), "a repeat is not");
        assert!(!state.beat(start + HB_INTERVAL * 2));
    }

    #[test]
    fn a_hidden_notch_never_goes_stale_and_its_beats_ask_for_no_update() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);
        state.hidden();

        assert_eq!(state.readiness(start + HB_TIMEOUT * 10), Readiness::Ready);
        assert_eq!(state.beat_left(start + HB_TIMEOUT * 10), None);
        assert!(!state.beat(start + HB_TIMEOUT * 10));
    }

    #[test]
    fn showing_again_after_a_long_hide_needs_a_new_beat_before_the_tray_may_go() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);
        state.hidden();

        // Hidden for ten minutes, its timers throttled or suspended or dead.
        let back = start + SECOND * 600;
        state.shown(back);

        // A show is not a sign of life: not Ready, so the tray stays visible.
        let readiness = state.readiness(back);
        assert_eq!(readiness, Readiness::Pending(READY_DEADLINE));
        assert!(!is_confirmed(true, readiness));
        assert_eq!(
            state.readiness(back + SECOND * 4),
            Readiness::Pending(SECOND),
            "the five seconds of a first show, counted from this show"
        );
    }

    #[test]
    fn a_fresh_beat_after_a_long_hide_confirms_the_notch() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);
        state.hidden();
        let back = start + SECOND * 600;
        state.shown(back);

        // The page answers the show: that is a change, and it confirms.
        assert!(state.beat(back + SECOND * 2));

        assert_eq!(state.readiness(back + SECOND * 2), Readiness::Ready);
        assert!(is_confirmed(true, state.readiness(back + SECOND * 3)));
    }

    #[test]
    fn a_long_hidden_page_that_stays_silent_times_out_five_seconds_after_the_show() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);
        state.hidden();
        let back = start + SECOND * 600;
        state.shown(back);

        let readiness = state.readiness(back + READY_DEADLINE);

        assert_eq!(readiness, Readiness::TimedOut);
        assert_eq!(readiness_check(readiness), Err(NotchReason::ShowFailed));
        assert!(!is_confirmed(true, readiness));
    }

    #[test]
    fn a_recent_beat_before_a_hide_still_counts_after_the_show() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);
        state.hidden();

        // Hidden for 30 s: the last beat is 30 s old, which is real evidence.
        let back = start + SECOND * 30;
        state.shown(back);

        assert_eq!(state.readiness(back), Readiness::Ready);
        // And it ages like any beat: 90 s after it, it is gone. The window was
        // up when it ran out, so the five seconds do not start over.
        assert_eq!(state.readiness(start + HB_TIMEOUT), Readiness::TimedOut);
    }

    #[test]
    fn a_reload_while_the_notch_is_shown_gives_it_five_seconds_whatever_it_had_left() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);
        // A deadline task is asleep for another 80 s when the page reloads.
        let reload = start + SECOND * 10;
        assert_eq!(state.beat_left(reload), Some(HB_TIMEOUT - SECOND * 10));

        state.page_started(true, reload);

        assert_eq!(state.readiness(reload), Readiness::Pending(READY_DEADLINE));
        assert_eq!(
            state.readiness(reload + READY_DEADLINE),
            Readiness::TimedOut,
        );
        assert_eq!(
            state.beat_left(reload),
            None,
            "nothing is waiting for a beat any more",
        );
    }

    #[test]
    fn a_reload_of_a_hidden_notch_starts_no_wait() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);
        state.hidden();

        state.page_started(false, start + SECOND);

        assert_eq!(state.readiness(start + SECOND * 100), Readiness::NotWaiting);
        // Shown later, it has five seconds from the show.
        state.shown(start + SECOND * 100);
        assert_eq!(
            state.readiness(start + SECOND * 100),
            Readiness::Pending(READY_DEADLINE),
        );
    }

    #[test]
    fn showing_a_visible_notch_again_does_not_refresh_the_beat() {
        // The watchdog calls show every 30 s; that must not hide a dead page.
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);

        for n in 1..=3u32 {
            state.shown(start + SECOND * 30 * n);
        }

        assert_eq!(state.readiness(start + HB_TIMEOUT), Readiness::TimedOut);
    }

    #[test]
    fn the_beat_deadline_moves_with_each_beat() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);

        assert_eq!(state.beat_left(start), Some(HB_TIMEOUT));
        assert_eq!(
            state.beat_left(start + SECOND * 30),
            Some(HB_TIMEOUT - SECOND * 30),
        );
        state.beat(start + SECOND * 30);
        assert_eq!(state.beat_left(start + SECOND * 30), Some(HB_TIMEOUT));
        assert_eq!(
            state.beat_left(start + HB_TIMEOUT * 5),
            Some(Duration::ZERO),
        );
    }

    #[test]
    fn a_page_that_never_says_ready_still_times_out_after_five_seconds() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);

        assert_eq!(
            state.readiness(start + READY_DEADLINE - SECOND),
            Readiness::Pending(SECOND),
        );
        assert_eq!(state.readiness(start + READY_DEADLINE), Readiness::TimedOut);
        assert_eq!(state.beat_left(start), None);
    }

    #[test]
    fn a_reload_while_the_grip_is_held_ends_the_native_drag() {
        let now = Instant::now();
        let mut state = NotchState::new();
        state.grab = Some(10.0);
        assert!(state.park_mode_request(NotchMode::Expanded, 300.0));

        state.page_started(true, now);

        assert_eq!(state.grab, None, "no grab survives the old page");
        assert_eq!(state.parked, None, "and nothing stays parked for it");
        assert!(
            !state.park_mode_request(NotchMode::Collapsed, 200.0),
            "the new page's first resize is applied, not parked"
        );
    }

    #[test]
    fn a_reload_of_a_hidden_notch_ends_a_held_drag_too() {
        let mut state = NotchState::new();
        state.grab = Some(10.0);

        state.page_started(false, Instant::now());

        assert_eq!(state.grab, None);
    }

    #[test]
    fn a_reload_clears_the_beat_at_once() {
        let start = Instant::now();
        let mut state = NotchState::new();
        state.shown(start);
        state.beat(start);

        state.page_started(true, start + SECOND);

        assert_eq!(
            state.readiness(start + SECOND),
            Readiness::Pending(READY_DEADLINE),
        );
        assert_eq!(state.beat_left(start + SECOND), None);
    }

    // ── a resize during a drag (M2) ─────────────────────────────────────────

    #[test]
    fn a_resize_outside_a_drag_is_not_kept() {
        let mut state = NotchState::new();

        assert!(!state.park_mode_request(NotchMode::Expanded, 300.0));
        assert_eq!(state.parked, None);
    }

    #[test]
    fn a_resize_during_a_drag_is_kept_and_the_last_one_wins() {
        let mut state = NotchState::new();
        state.grab = Some(10.0);

        assert!(state.park_mode_request(NotchMode::Peek, 250.0));
        assert!(state.park_mode_request(NotchMode::Expanded, 300.0));

        assert_eq!(state.take_parked(), None, "not while the drag goes on");
        assert_eq!(
            state.mode,
            NotchMode::Collapsed,
            "the window did not change",
        );
        state.grab = None;
        assert_eq!(state.take_parked(), Some((NotchMode::Expanded, 300.0)));
        assert_eq!(state.take_parked(), None, "taken once");
    }

    #[test]
    fn a_kept_resize_is_applied_with_its_height() {
        let mut state = NotchState::new();

        state.apply_mode(NotchMode::Expanded, 300.0);
        assert_eq!((state.mode, state.content_h), (NotchMode::Expanded, 300.0));

        // A height that is not a real one keeps the last good one.
        state.apply_mode(NotchMode::Collapsed, 0.0);
        assert_eq!((state.mode, state.content_h), (NotchMode::Collapsed, 300.0));
        state.apply_mode(NotchMode::Collapsed, f64::NAN);
        assert_eq!(state.content_h, 300.0);
    }

    #[test]
    fn hiding_ends_a_drag_but_keeps_the_resize_asked_for() {
        let mut state = NotchState::new();
        state.grab = Some(10.0);
        state.park_mode_request(NotchMode::Peek, 250.0);

        state.hidden();

        assert_eq!(state.grab, None);
        assert_eq!(state.take_parked(), Some((NotchMode::Peek, 250.0)));
    }
}
