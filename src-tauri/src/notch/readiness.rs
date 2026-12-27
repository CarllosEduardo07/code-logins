//! Readiness (C1): whether the notch's page is alive, and what it means when it
//! is not.

use std::time::Duration;

use super::types::NotchReason;

/// How long a shown notch may take to report ready (`notch_ready`) before it
/// counts as failed: the tray icon stays and the status says `showFailed`.
pub const READY_DEADLINE: Duration = Duration::from_secs(5);

/// How often the notch's page repeats `notch_ready` while it is mounted (the
/// heartbeat, C1b). The page is the only side that knows it is still alive.
pub const HB_INTERVAL: Duration = Duration::from_secs(10);
/// How long a shown notch may go without a beat before it counts as failed:
/// the tray icon comes back and the status says `showFailed`. Nine beats: a
/// browser engine may throttle the timers of a window it considers hidden
/// (WebKit aligns them to 1 s, Chromium to 1 min after five minutes), and a
/// healthy idle notch must never false-alarm (research-fix-r.md). The wait
/// starts again from each show, so a page that was suspended while hidden gets
/// one full timeout to resume.
pub const HB_TIMEOUT: Duration = Duration::from_secs(90);

/// Whether the notch's page has said it is ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    /// `notch_ready` arrived, the page has not started loading since, and (if
    /// it is on screen) its last beat is younger than [`HB_TIMEOUT`].
    Ready,
    /// Not ready, and nobody is waiting: the notch is hidden.
    NotWaiting,
    /// Not ready yet, with this much of the deadline left.
    Pending(Duration),
    /// Shown for [`READY_DEADLINE`] and still not ready, or ready once and
    /// silent for [`HB_TIMEOUT`] since.
    TimedOut,
}

/// Readiness from the flag and how long the notch has been waiting. Pure.
pub fn readiness_after(ready: bool, waited: Option<Duration>) -> Readiness {
    if ready {
        return Readiness::Ready;
    }
    match waited {
        None => Readiness::NotWaiting,
        Some(waited) if waited >= READY_DEADLINE => Readiness::TimedOut,
        Some(waited) => Readiness::Pending(READY_DEADLINE - waited),
    }
}

/// Readiness of a page that said it is ready, from the age of its last sign of
/// life (its last beat; a show is not one). `None` means the window is not on
/// screen, so there is nothing to wait for. Pure.
pub fn heartbeat_readiness(age: Option<Duration>) -> Readiness {
    match age {
        Some(age) if age >= HB_TIMEOUT => Readiness::TimedOut,
        _ => Readiness::Ready,
    }
}

/// Whether a re-check should count readiness as a failure. Only a timeout
/// does: a notch still within its deadline is starting up, not broken. Pure.
pub(super) fn readiness_check(readiness: Readiness) -> Result<(), NotchReason> {
    match readiness {
        Readiness::TimedOut => Err(NotchReason::ShowFailed),
        Readiness::Ready | Readiness::NotWaiting | Readiness::Pending(_) => Ok(()),
    }
}

/// Why an enabled notch is not the surface, if it is not. `None` for an active
/// notch and for one still starting up. Pure.
pub(super) fn status_reason(
    enabled: bool,
    supported: Result<(), NotchReason>,
    monitor: Result<(), NotchReason>,
    visible: bool,
    on_screen: bool,
    readiness: Readiness,
) -> Option<NotchReason> {
    if !enabled {
        return Some(NotchReason::Disabled);
    }
    if let Err(reason) = supported {
        return Some(reason);
    }
    if let Err(reason) = monitor {
        return Some(reason);
    }
    if !visible {
        return Some(NotchReason::ShowFailed);
    }
    if !on_screen {
        return Some(NotchReason::Offscreen);
    }
    match readiness {
        Readiness::Ready | Readiness::Pending(_) => None,
        Readiness::NotWaiting | Readiness::TimedOut => Some(NotchReason::ShowFailed),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_fixtures::SECOND;
    use super::*;

    // ── readiness (B1, C1) ──────────────────────────────────────────────────

    #[test]
    fn a_ready_page_is_ready_however_long_it_waited() {
        assert_eq!(readiness_after(true, None), Readiness::Ready);
        assert_eq!(readiness_after(true, Some(SECOND * 60)), Readiness::Ready);
    }

    #[test]
    fn a_page_that_is_not_shown_is_not_waiting() {
        assert_eq!(readiness_after(false, None), Readiness::NotWaiting);
    }

    #[test]
    fn a_waiting_page_times_out_at_exactly_five_seconds() {
        assert_eq!(
            readiness_after(false, Some(Duration::ZERO)),
            Readiness::Pending(READY_DEADLINE)
        );
        assert_eq!(
            readiness_after(false, Some(Duration::from_millis(4_999))),
            Readiness::Pending(Duration::from_millis(1))
        );
        assert_eq!(
            readiness_after(false, Some(READY_DEADLINE)),
            Readiness::TimedOut,
        );
        assert_eq!(
            readiness_after(false, Some(SECOND * 30)),
            Readiness::TimedOut,
        );
    }

    #[test]
    fn the_deadline_is_five_seconds() {
        assert_eq!(READY_DEADLINE, Duration::from_secs(5));
    }

    #[test]
    fn only_a_timeout_counts_as_a_failed_check() {
        assert_eq!(readiness_check(Readiness::Ready), Ok(()));
        assert_eq!(readiness_check(Readiness::NotWaiting), Ok(()));
        assert_eq!(readiness_check(Readiness::Pending(SECOND)), Ok(()));
        assert_eq!(
            readiness_check(Readiness::TimedOut),
            Err(NotchReason::ShowFailed),
        );
    }

    #[test]
    fn a_blank_notch_on_screen_is_not_confirmed_and_times_out_to_show_failed() {
        // The transparent window passes the visibility and rectangle checks (B1).
        let reason = |readiness| status_reason(true, Ok(()), Ok(()), true, true, readiness);

        assert_eq!(reason(Readiness::Ready), None);
        assert_eq!(reason(Readiness::Pending(SECOND)), None);
        assert_eq!(reason(Readiness::TimedOut), Some(NotchReason::ShowFailed));
        assert_eq!(reason(Readiness::NotWaiting), Some(NotchReason::ShowFailed));
    }

    #[test]
    fn the_status_reason_names_the_first_thing_that_is_wrong() {
        let ready = Readiness::Ready;

        assert_eq!(
            status_reason(false, Ok(()), Ok(()), true, true, ready),
            Some(NotchReason::Disabled)
        );
        assert_eq!(
            status_reason(true, Err(NotchReason::Wayland), Ok(()), true, true, ready),
            Some(NotchReason::Wayland)
        );
        assert_eq!(
            status_reason(true, Ok(()), Err(NotchReason::NoMonitor), true, true, ready),
            Some(NotchReason::NoMonitor)
        );
        assert_eq!(
            status_reason(true, Ok(()), Ok(()), false, false, ready),
            Some(NotchReason::ShowFailed)
        );
        assert_eq!(
            status_reason(true, Ok(()), Ok(()), true, false, ready),
            Some(NotchReason::Offscreen)
        );
        assert_eq!(status_reason(true, Ok(()), Ok(()), true, true, ready), None);
    }
}
