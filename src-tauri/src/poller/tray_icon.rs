//! Publishing outward: the tray icon, its redraw cache, and the events the
//! frontend listens for.

use std::panic::AssertUnwindSafe;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use tauri::image::Image;
use tauri::{AppHandle, Emitter, Manager};

use crate::i18n;
use crate::model::Snapshot;
use crate::tray::{self, AmbientTheme, IconSpec, State as TrayState};

#[cfg(target_os = "macos")]
const TRAY_PX: u32 = 44;
#[cfg(not(target_os = "macos"))]
const TRAY_PX: u32 = 32;

/// Last icon painted — the single redraw cache for the tray,
/// shared by every caller that can paint it: this module's own poll loop,
/// and every mutating command in `commands.rs` via [`publish_snapshot`] /
/// [`publish_switching`].
///
/// This used to be two independent caches: a `last_icon_key` local inside
/// [`run`]'s loop, and a separate `TrayCache` (identical in shape) managed
/// only for `lib.rs`'s one-off startup paint. Two caches for one on-screen
/// icon is a drift hazard by construction — consolidated onto *this* one,
/// `tauri`-managed rather than a plain local, because it is the only
/// representation reachable from both a long-lived spawned loop and a
/// short-lived command invocation; a local variable captured inside `run`'s
/// loop can never be reached from `commands.rs`.
#[derive(Default)]
pub(crate) struct TrayCache(Mutex<Option<IconSpec>>);

/// Reflect `snapshot` outward: repaint the tray icon (honouring
/// [`TrayCache`]) and emit `snapshot://updated` for the frontend — the main
/// window and the tray popover both subscribe to this event instead of
/// polling the `snapshot` command themselves (see `src/lib/useSnapshot.ts`).
/// This loop remains the only thing that fetches usage on a schedule; that
/// contract is unaffected, since callers here are only ever republishing
/// data *this* loop or a mutating command already has in hand.
///
/// This is the ONLY function that knows how to publish a snapshot — [`run`]
/// below and every mutating command in `commands.rs` call this rather than
/// each reimplementing "paint tray + emit", which is exactly the kind of
/// drift [`TrayCache`]'s doc comment describes.
///
/// Never fails the caller: by the time a mutating command reaches this call,
/// its credential change has already succeeded — failing the command
/// afterwards over a tray/emit hiccup would misreport a successful switch as
/// a failed one. Both steps are logged-and-continued instead, and tray
/// rendering is wrapped in `catch_unwind` (matching the protection [`run`]
/// already relied on) since a panic here must not kill the poller task or
/// unwind through a `#[tauri::command]` either.
pub fn publish_snapshot(app: &AppHandle, snapshot: &Snapshot) {
    let spec = tray_spec_for(snapshot, ambient_theme_cached());
    paint_icon(app, spec);
    // Coalesced and applied off this thread; see `tray_menu::schedule_update`.
    crate::tray_menu::schedule_update(app, snapshot);

    if let Err(e) = app.emit("snapshot://updated", snapshot) {
        log::debug!("publish_snapshot: emit snapshot failed: {e}");
    }
}

/// Paint the in-flight [`TrayState::Switching`] icon.
///
/// Call this before starting a mutation that changes the active account, so
/// the tray shows something is happening instead of sitting on the
/// pre-switch number for however long the swap takes — then call
/// [`publish_snapshot`] with the fresh snapshot once it completes. Same
/// never-fails-the-caller contract as [`publish_snapshot`].
pub fn publish_switching(app: &AppHandle) {
    let spec = IconSpec::blank(TrayState::Switching, ambient_theme_cached());
    paint_icon(app, spec);
}

/// Store and publish a daemon phase if either it or the policy revision
/// changed. Hydration always reads the stored value, so an event can never be
/// emitted ahead of the authoritative snapshot it represents.
pub fn publish_daemon_status(
    app: &AppHandle,
    policy_revision: u64,
    phase: crate::runtime::DaemonPhase,
    now: DateTime<Utc>,
) {
    let state = app.state::<crate::commands::AppState>();
    let phase = crate::switch_transaction::recovery_requirement()
        .map(|detail| crate::runtime::DaemonPhase::RecoveryRequired { detail })
        .unwrap_or(phase);
    let Some(status) = state.daemon_status.transition(policy_revision, phase, now) else {
        return;
    };
    if let Err(error) = app.emit("daemon://status", status) {
        log::debug!("publish_daemon_status: emit failed: {error}");
    }
}

/// Panic-safe wrapper around [`update_tray_icon`], shared by
/// [`publish_snapshot`], [`publish_switching`], and `lib.rs`'s one-time
/// startup placeholder paint (before the poller's first tick has produced a
/// real snapshot to publish).
pub(crate) fn paint_icon(app: &AppHandle, spec: IconSpec) {
    if std::panic::catch_unwind(AssertUnwindSafe(|| update_tray_icon(app, spec))).is_err() {
        log::warn!("paint_icon: tray render panicked; skipping this frame");
    }
}

/// Put the icon already on screen back with its hover text in the current
/// language. For a language change with no snapshot to publish, as on a first
/// run without accounts.
pub(crate) fn repaint_in_current_language(app: &AppHandle) {
    let last = *app
        .state::<TrayCache>()
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(spec) = last {
        paint_icon(app, in_language(spec, i18n::current()));
    }
}

fn in_language(spec: IconSpec, lang: i18n::Lang) -> IconSpec {
    IconSpec { lang, ..spec }
}

/// The tray icon to draw for this snapshot, against the given taskbar theme.
///
/// `theme` is passed in rather than probed here: detection shells out to the
/// registry on Windows, and this runs on every poll tick. The caller probes it
/// on a slow cadence and hands the result down.
fn tray_spec_for(snapshot: &Snapshot, theme: AmbientTheme) -> IconSpec {
    match snapshot.active_account() {
        None => IconSpec::unconfigured(theme),
        // No quota to draw: show how much of the money limit is used, or an
        // empty gauge when none is set. Never "stale" — nothing is missing.
        Some(a) if a.is_pay_as_you_go() => {
            IconSpec::resting(a.credit_utilisation().unwrap_or(0.0) as f32, theme)
        }
        Some(a) => match a.binding_utilisation() {
            Some(u) => {
                let used = |w: &Option<crate::model::UsageWindow>| w.as_ref().map(|w| w.pct as f32);
                let usage = a.usage.as_ref();
                let five_hour = usage.and_then(|u| used(&u.five_hour));
                let week = usage.and_then(|u| used(&u.seven_day));
                let mut spec = IconSpec::resting(u as f32, theme);
                if five_hour.or(week).is_some() {
                    spec.rings = [five_hour.or(week), five_hour.and(week)];
                }
                spec
            }
            None => IconSpec::blank(TrayState::Stale, theme),
        },
    }
}

/// The taskbar theme, re-probed at most once a minute.
///
/// Detection spawns a `reg query` subprocess on Windows. Doing that every poll
/// tick would be wasteful for a value that changes when a user flips their OS
/// theme — rare, and a minute of staleness on the tray icon is imperceptible.
fn ambient_theme_cached() -> AmbientTheme {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    static CACHE: Mutex<Option<(Instant, AmbientTheme)>> = Mutex::new(None);
    const TTL: Duration = Duration::from_secs(60);

    let mut guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((at, theme)) = *guard {
        if at.elapsed() < TTL {
            return theme;
        }
    }
    let theme = AmbientTheme::detect();
    *guard = Some((Instant::now(), theme));
    theme
}

fn tray_tooltip(spec: IconSpec) -> String {
    match (spec.state, spec.utilisation) {
        (TrayState::Unconfigured, _) => spec.lang.texts().no_accounts.into(),
        (TrayState::Switching, _) => spec.lang.texts().switching.into(),
        (_, Some(p)) => spec.lang.percent(spec.shown(p).into(), spec.left),
        (_, None) => crate::APP_NAME.into(),
    }
}

/// Whether `spec` differs from the last drawn key — the pure half of the
/// redraw cache, deliberately kept separate from [`update_tray_icon`] so it
/// is directly testable without a `tauri::AppHandle`/managed [`TrayCache`].
/// Returns the new cache key when a redraw is warranted (a real
/// change), or `None` for a no-op repeat that must not trigger a redraw.
fn should_redraw(spec: &IconSpec, last_key: Option<u64>) -> Option<u64> {
    let key = spec.cache_key();
    if last_key == Some(key) {
        None
    } else {
        Some(key)
    }
}

/// Repaint the tray icon for `spec`, using [`TrayCache`] (managed `tauri`
/// state — see its doc comment for why a plain local no longer suffices) and
/// [`should_redraw`] to skip a no-op repaint.
fn update_tray_icon(app: &AppHandle, spec: IconSpec) {
    let cache = app.state::<TrayCache>();
    {
        let mut last = cache.0.lock().unwrap_or_else(|p| p.into_inner());
        if should_redraw(&spec, last.map(|painted| painted.cache_key())).is_none() {
            return;
        }
        *last = Some(spec);
    }

    let rgba = tray::render(spec, TRAY_PX);
    let image = Image::new_owned(rgba, TRAY_PX, TRAY_PX);
    if let Some(icon) = app.tray_by_id("main") {
        let _ = icon.set_icon(Some(image));
        let _ = icon.set_tooltip(Some(tray_tooltip(spec)));
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_fixtures::{account, snapshot};
    use super::*;

    // -- publish path: tray-spec selection (pure) --------------------------------------
    //
    // `tray_spec_for` and `should_redraw` are exactly the parts of
    // `publish_snapshot`/`update_tray_icon` that don't need a
    // `tauri::AppHandle` — no Tauri app is spawned by any test in this file.

    mod tray_spec_tests {
        use super::*;

        #[test]
        fn no_active_account_is_unconfigured() {
            let snap = snapshot(vec![account(1, false, Some(10.0), None)]);
            let spec = tray_spec_for(&snap, AmbientTheme::Dark);
            assert_eq!(spec.state, TrayState::Unconfigured);
            assert_eq!(spec.utilisation, None);
        }

        #[test]
        fn active_account_with_known_usage_is_resting_at_that_utilisation() {
            let snap = snapshot(vec![account(1, true, Some(30.0), None)]);
            let spec = tray_spec_for(&snap, AmbientTheme::Dark);
            // headroom = 100 - 30 = 70 -> binding utilisation 30.
            assert_eq!(spec.utilisation, Some(30.0));
            assert_eq!(spec.state, TrayState::Ok);
        }

        #[test]
        fn active_account_with_unknown_usage_is_stale_not_unconfigured() {
            let snap = snapshot(vec![account(1, true, None, None)]);
            let spec = tray_spec_for(&snap, AmbientTheme::Dark);
            assert_eq!(spec.state, TrayState::Stale);
            assert_eq!(spec.utilisation, None);
        }

        #[test]
        fn high_utilisation_classifies_as_critical() {
            let snap = snapshot(vec![account(1, true, Some(95.0), None)]);
            let spec = tray_spec_for(&snap, AmbientTheme::Dark);
            assert_eq!(spec.utilisation, Some(95.0));
            assert_eq!(spec.state, TrayState::Critical);
        }

        #[test]
        fn theme_passes_through_unchanged() {
            let snap = snapshot(vec![account(1, true, Some(10.0), None)]);
            assert_eq!(
                tray_spec_for(&snap, AmbientTheme::Light).theme,
                AmbientTheme::Light
            );
            assert_eq!(
                tray_spec_for(&snap, AmbientTheme::Dark).theme,
                AmbientTheme::Dark
            );
        }
    }

    // -- publish path: hover text (pure) ----------------------------------------------

    mod tooltip_tests {
        use super::*;
        use crate::i18n::Lang;

        fn both(spec: IconSpec) -> [String; 2] {
            [Lang::En, Lang::PtBr].map(|lang| tray_tooltip(in_language(spec, lang)))
        }

        #[test]
        fn every_hover_text_is_in_the_icons_language() {
            let theme = AmbientTheme::Dark;
            let used = IconSpec {
                left: false,
                ..IconSpec::resting(72.0, theme)
            };
            let left = IconSpec { left: true, ..used };

            assert_eq!(both(used), ["72% used", "72% usado"]);
            assert_eq!(both(left), ["28% left", "28% restante"]);
            assert_eq!(
                both(IconSpec::unconfigured(theme)),
                [
                    "No accounts yet, click to add one",
                    "Nenhuma conta ainda, clique para adicionar"
                ]
            );
            assert_eq!(
                both(IconSpec::blank(TrayState::Switching, theme)),
                ["Switching account…", "Trocando de conta…"]
            );
            let [english, portuguese] = both(IconSpec::blank(TrayState::Stale, theme));
            assert_eq!(english, portuguese, "the app's own name");
        }

        #[test]
        fn a_language_change_alone_repaints_the_icon_already_shown() {
            let shown = IconSpec::unconfigured(AmbientTheme::Dark);
            let next = in_language(shown, Lang::PtBr);
            assert!(should_redraw(&next, Some(shown.cache_key())).is_some());
            assert!(should_redraw(&next, Some(next.cache_key())).is_none());
        }
    }

    // -- publish path: redraw cache (pure) --------------------------------------------

    mod redraw_cache_tests {
        use super::*;

        #[test]
        fn first_paint_with_no_prior_key_always_redraws() {
            let spec = IconSpec::resting(50.0, AmbientTheme::Dark);
            assert_eq!(should_redraw(&spec, None), Some(spec.cache_key()));
        }

        #[test]
        fn identical_spec_suppresses_a_repeat_redraw() {
            let spec = IconSpec::resting(50.0, AmbientTheme::Dark);
            let key = spec.cache_key();
            assert_eq!(
                should_redraw(&spec, Some(key)),
                None,
                "a no-op repeat must not redraw"
            );
        }

        #[test]
        fn a_real_change_still_redraws_even_with_a_prior_key_set() {
            let before = IconSpec::resting(50.0, AmbientTheme::Dark);
            let after = IconSpec::resting(51.0, AmbientTheme::Dark);
            let result = should_redraw(&after, Some(before.cache_key()));
            assert_eq!(
                result,
                Some(after.cache_key()),
                "a real change must still trigger a redraw"
            );
        }

        #[test]
        fn switching_state_is_a_real_change_from_resting() {
            // The whole point of exposing `State::Switching`: it must not be
            // coalesced away by the cache just because the numeric
            // utilisation happens to match the account being switched away
            // from.
            let resting = IconSpec::resting(50.0, AmbientTheme::Dark);
            let switching = IconSpec::blank(TrayState::Switching, AmbientTheme::Dark);
            assert_ne!(resting.cache_key(), switching.cache_key());
            assert_eq!(
                should_redraw(&switching, Some(resting.cache_key())),
                Some(switching.cache_key())
            );
        }
    }
}
