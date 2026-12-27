//! What the pointer is over. Pure; only the macOS pointer watch uses it.

use super::geometry::{
    sane_scale, PhysicalRect, CURVED_SHOULDER, CURVED_SHOULDER_OVERLAP, DEFAULT_CONTENT_HEIGHT,
    GRIP_HEIGHT, SQUARE_BORDER,
};
use super::types::{NotchMode, NotchShape};

/// Logical px from the right edge within which the macOS pointer watch polls
/// at its fast rate.
const POINTER_NEAR_EDGE: f64 = 78.0;

/// Whether a cursor at physical `x` is within [`POINTER_NEAR_EDGE`] logical px
/// of the right edge of `work`: the only place the macOS pointer watch needs
/// to poll quickly.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn near_right_edge(work: PhysicalRect, scale: f64, x: f64) -> bool {
    x >= work.right() as f64 - POINTER_NEAR_EDGE * sane_scale(scale)
}

/// The macOS pointer watch reports in these modes. Not while expanded: a
/// focused window gets its hover events itself.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn pointer_watch_applies(mode: NotchMode) -> bool {
    matches!(mode, NotchMode::Collapsed | NotchMode::Peek)
}

/// Poll quickly near the edge, and while the pointer is inside so that
/// leaving is noticed at once.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn pointer_poll_fast(near_edge: bool, inside: bool) -> bool {
    near_edge || inside
}

/// Whether a cursor at physical `(x, y)` is in the last [`GRIP_HEIGHT`] logical
/// px of `rect`. For the grip of a shell that ends at the bottom of its window
/// (see [`over_drawn_grip`] for the real shells). The grip is the one part of
/// the window that must not open the peek (M4).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn over_grip(rect: PhysicalRect, scale: f64, x: f64, y: f64) -> bool {
    rect.contains(x, y) && y >= rect.bottom() as f64 - GRIP_HEIGHT * sane_scale(scale)
}

/// Logical px between the bottom of the window and the bottom of the grip, in
/// this shell. The grip is the last row of the shell, and the shell does not
/// reach the window's bottom: the curved one ends above its bottom shoulder,
/// the square one above its border (M4).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn grip_inset(shape: NotchShape) -> f64 {
    match shape {
        NotchShape::Curved => CURVED_SHOULDER - CURVED_SHOULDER_OVERLAP,
        NotchShape::Square => SQUARE_BORDER,
    }
}

/// Whether a cursor at physical `(x, y)` is on the grip *as drawn* in `shape`:
/// [`over_grip`] on the window less the part below the shell. The cursor over
/// the shoulder, which is part of the window but not of the grip, is not on it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn over_drawn_grip(shape: NotchShape, rect: PhysicalRect, scale: f64, x: f64, y: f64) -> bool {
    let inset = (grip_inset(shape) * sane_scale(scale)).round() as u32;
    let shell = PhysicalRect {
        h: rect.h.saturating_sub(inset),
        ..rect
    };
    over_grip(shell, scale, x, y)
}

/// What one look at the cursor found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) struct PointerReading {
    pub(super) inside: bool,
    pub(super) over_grip: bool,
    pub(super) near_edge: bool,
}

/// Read the cursor against the notch's window and the work area. Pure.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn read_pointer(
    rect: PhysicalRect,
    work: PhysicalRect,
    scale: f64,
    x: f64,
    y: f64,
) -> PointerReading {
    PointerReading {
        inside: rect.contains(x, y),
        over_grip: over_grip(rect, scale, x, y),
        near_edge: near_right_edge(work, scale, x),
    }
}

/// [`read_pointer`] with `over_grip` taken from where the grip is drawn in
/// `shape`, not from the window's last 18 px.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn read_pointer_in_shell(
    shape: NotchShape,
    rect: PhysicalRect,
    work: PhysicalRect,
    scale: f64,
    x: f64,
    y: f64,
) -> PointerReading {
    PointerReading {
        over_grip: over_drawn_grip(shape, rect, scale, x, y),
        ..read_pointer(rect, work, scale, x, y)
    }
}

/// The part of the window the notch's content fills: the window cut to the
/// height the UI last asked for, `content_h` logical px. The shell, and so the
/// grip, is drawn at the bottom of the content, not of the window, and the
/// window is taller than the content whenever it has not caught up with a
/// shorter one (a short notch, a resize waiting out a drag) (R4). It never grows
/// the window, and a bad height means the default one.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn content_rect(rect: PhysicalRect, content_h: f64, scale: f64) -> PhysicalRect {
    let content_h = if content_h.is_finite() && content_h >= 1.0 {
        content_h
    } else {
        DEFAULT_CONTENT_HEIGHT
    };
    let h = (content_h * sane_scale(scale)).round().max(1.0) as u32;
    PhysicalRect {
        h: rect.h.min(h),
        ..rect
    }
}

/// [`read_pointer_in_shell`] on the part of the window the content fills, so
/// that the grip zone is the drawn grip of a short notch (one ring, the first
/// run's "+") and the transparent rest of a taller window is not the notch.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn read_pointer_over_content(
    shape: NotchShape,
    window: PhysicalRect,
    content_h: f64,
    work: PhysicalRect,
    scale: f64,
    x: f64,
    y: f64,
) -> PointerReading {
    let content = content_rect(window, content_h, scale);
    read_pointer_in_shell(shape, content, work, scale, x, y)
}

#[cfg(test)]
mod tests {
    use super::super::test_fixtures::{rect, FHD};
    use super::*;

    #[test]
    fn the_pointer_watch_polls_fast_only_near_the_right_edge() {
        assert!(near_right_edge(FHD, 1.0, 1842.0));
        assert!(near_right_edge(FHD, 1.0, 1919.0));
        assert!(!near_right_edge(FHD, 1.0, 1841.0));
        assert!(near_right_edge(FHD, 2.0, 1920.0 - 156.0));
        assert!(!near_right_edge(FHD, 2.0, 1920.0 - 157.0));
    }

    #[test]
    fn the_pointer_watch_runs_while_collapsed_or_peeking_but_not_expanded() {
        assert!(pointer_watch_applies(NotchMode::Collapsed));
        assert!(pointer_watch_applies(NotchMode::Peek));
        assert!(!pointer_watch_applies(NotchMode::Expanded));
    }

    #[test]
    fn the_pointer_watch_polls_fast_near_the_edge_or_while_inside() {
        assert!(pointer_poll_fast(true, false));
        assert!(pointer_poll_fast(false, true));
        assert!(pointer_poll_fast(true, true));
        assert!(!pointer_poll_fast(false, false));
    }

    // ── the grip (M4) ───────────────────────────────────────────────────────

    #[test]
    fn the_grip_is_the_bottom_18_logical_px_of_the_window() {
        // A 44 x 204 window at (1876, 418): the grip is y in 604 .. 622.
        let window = rect(1876, 418, 44, 204);

        assert!(over_grip(window, 1.0, 1890.0, 621.0));
        assert!(over_grip(window, 1.0, 1890.0, 604.0));
        assert!(!over_grip(window, 1.0, 1890.0, 603.0));
        assert!(!over_grip(window, 1.0, 1890.0, 500.0));
    }

    #[test]
    fn the_grip_height_follows_the_display_scale() {
        // At 2x the grip is 36 physical px: y in 586 .. 622 of a 204 px window.
        let window = rect(0, 418, 88, 204);

        assert!(over_grip(window, 2.0, 10.0, 586.0));
        assert!(!over_grip(window, 2.0, 10.0, 585.0));
        // A bad scale reads as 1.
        assert!(over_grip(window, f64::NAN, 10.0, 604.0));
        assert!(!over_grip(window, f64::NAN, 10.0, 603.0));
    }

    #[test]
    fn a_pointer_outside_the_window_is_never_over_the_grip() {
        let window = rect(1876, 418, 44, 204);

        // Below the window, left of it, and exactly on its (excluded) bottom edge.
        assert!(!over_grip(window, 1.0, 1890.0, 700.0));
        assert!(!over_grip(window, 1.0, 1800.0, 615.0));
        assert!(!over_grip(window, 1.0, 1890.0, 622.0));
    }

    // The curved window has a 15.5 px shoulder under its shell (rounded to 16
    // physical px here), and the grip is the shell's last 18 px: for a
    // 44 x 204 window at (1876, 418), bottom 622, the grip is y in 588 .. 606
    // (curved) and 603 .. 621 (square).

    #[test]
    fn the_curved_grip_sits_above_the_bottom_shoulder() {
        let window = rect(1876, 418, 44, 204);
        let on = |y| over_drawn_grip(NotchShape::Curved, window, 1.0, 1890.0, y);

        // 22 px above the window bottom is on the grip, and used to read as off it.
        assert!(on(600.0));
        assert!(on(588.0));
        assert!(on(605.0));
        // The shoulder below the grip is not the grip (it used to be).
        assert!(!on(606.0));
        assert!(!on(615.0));
        assert!(!on(621.0));
        // Directly above the grip is the rings.
        assert!(!on(587.0));
        assert!(!on(500.0));
    }

    #[test]
    fn the_square_grip_is_the_row_above_the_one_pixel_border() {
        let window = rect(1876, 418, 44, 204);
        let on = |y| over_drawn_grip(NotchShape::Square, window, 1.0, 1890.0, y);

        assert!(on(603.0));
        assert!(on(620.0));
        assert!(!on(621.0));
        assert!(!on(602.0));
    }

    #[test]
    fn the_drawn_grip_follows_the_display_scale() {
        // At 2x the curved grip is 36 px tall and ends 31 px above the window
        // bottom (826): y in 759 .. 795.
        let window = rect(0, 418, 88, 408);
        let on = |y| over_drawn_grip(NotchShape::Curved, window, 2.0, 10.0, y);

        assert!(on(759.0));
        assert!(on(794.0));
        assert!(!on(795.0));
        assert!(!on(758.0));
        // A bad scale reads as 1.
        let small = rect(0, 418, 44, 204);
        assert!(over_drawn_grip(
            NotchShape::Curved,
            small,
            f64::NAN,
            10.0,
            600.0
        ));
    }

    #[test]
    fn a_pointer_outside_the_window_is_never_over_the_drawn_grip() {
        let window = rect(1876, 418, 44, 204);

        assert!(!over_drawn_grip(
            NotchShape::Curved,
            window,
            1.0,
            1800.0,
            600.0
        ));
        assert!(!over_drawn_grip(
            NotchShape::Curved,
            window,
            1.0,
            1890.0,
            700.0
        ));
    }

    #[test]
    fn the_shell_reading_marks_the_drawn_grip_and_leaves_the_rest_alone() {
        let window = rect(1876, 418, 44, 204);
        let read = |y| read_pointer_in_shell(NotchShape::Curved, window, FHD, 1.0, 1890.0, y);

        let reading = |over_grip| PointerReading {
            inside: true,
            over_grip,
            near_edge: true,
        };

        assert_eq!(read(600.0), reading(true));
        assert_eq!(read(615.0), reading(false));
        assert_eq!(read(450.0), reading(false));
    }

    #[test]
    fn the_fast_poll_distance_is_used_by_the_edge_check() {
        // 78 logical px: the edge of a 1920 px work area is 1842.
        assert!(near_right_edge(FHD, 1.0, 1842.0));
        assert!(!near_right_edge(FHD, 1.0, 1841.0));
        assert!(near_right_edge(FHD, 2.0, 1764.0));
        assert!(!near_right_edge(FHD, 2.0, 1763.0));
    }

    #[test]
    fn a_pointer_reading_says_inside_grip_and_near_edge_together() {
        let window = rect(1876, 418, 44, 204);

        let on_grip = read_pointer(window, FHD, 1.0, 1890.0, 615.0);
        let on_body = read_pointer(window, FHD, 1.0, 1890.0, 450.0);
        let near = read_pointer(window, FHD, 1.0, 1860.0, 10.0);
        let far = read_pointer(window, FHD, 1.0, 400.0, 10.0);

        let reading = |inside, over_grip, near_edge| PointerReading {
            inside,
            over_grip,
            near_edge,
        };
        assert_eq!(on_grip, reading(true, true, true));
        assert_eq!(on_body, reading(true, false, true));
        assert_eq!(near, reading(false, false, true));
        assert_eq!(far, PointerReading::default());
    }

    // ── the grip of a short notch (R4) ──────────────────────────────────────

    /// The grip plus one 38 px row: a short notch, as with the first
    /// run's "+" alone. The window is as tall as the content's 120 px floor
    /// used to make it, or has not shrunk to a shorter notch yet.
    const ONE_ROW: f64 = 56.0;

    #[test]
    fn the_content_rect_is_the_window_cut_to_the_content() {
        let window = rect(1856, 100, 64, 120);

        assert_eq!(content_rect(window, ONE_ROW, 1.0), rect(1856, 100, 64, 56));
        assert_eq!(content_rect(window, ONE_ROW, 2.0), rect(1856, 100, 64, 112));
        assert_eq!(content_rect(window, 120.0, 1.0), window, "an exact fit");
    }

    #[test]
    fn the_content_rect_never_grows_the_window_and_survives_a_bad_height() {
        let window = rect(1856, 100, 64, 120);

        assert_eq!(content_rect(window, 600.0, 1.0), window);
        assert_eq!(content_rect(window, f64::NAN, 1.0).h, 120);
        assert_eq!(content_rect(window, -5.0, 1.0).h, 120);
        assert_eq!(content_rect(window, ONE_ROW, f64::NAN).h, 56);
        assert_eq!(content_rect(rect(0, 0, 64, 300), f64::NAN, 1.0).h, 181);
    }

    /// What the pointer at `y` reads, over a window `window_h` physical px
    /// tall whose content is `content_h` logical px tall, at `scale`.
    fn grip_reading(
        shape: NotchShape,
        window_h: u32,
        content_h: f64,
        scale: f64,
        y: f64,
    ) -> PointerReading {
        let window = rect(1856, 100, 64, window_h);
        read_pointer_over_content(shape, window, content_h, FHD, scale, 1890.0, y)
    }

    #[test]
    fn the_grip_of_a_one_ring_notch_is_where_it_is_drawn_not_at_the_window_bottom() {
        // 1x, curved: the shell ends 16 px above the content's bottom (156), so
        // the grip is y 122 to 140. The 120 px window's bottom is 220.
        let at = |y| grip_reading(NotchShape::Curved, 120, ONE_ROW, 1.0, y);
        assert!(at(130.0).over_grip, "on the drawn grip");
        assert!(!at(121.0).over_grip, "above it");
        assert!(!at(150.0).over_grip, "on the shoulder, below the grip");
        assert!(!at(195.0).over_grip, "where the window's own bottom put it");
        assert!(!at(195.0).inside, "and that is no part of the notch");

        // 2x: everything doubles.
        let at = |y| grip_reading(NotchShape::Curved, 240, ONE_ROW, 2.0, y);
        assert!(at(160.0).over_grip);
        assert!(!at(144.0).over_grip);
        assert!(!at(185.0).over_grip);
        assert!(!at(410.0).over_grip);
    }

    #[test]
    fn the_grip_of_the_first_run_plus_notch_is_where_it_is_drawn_at_1x_and_2x() {
        // The same height, in the square shell: the border is 1 px, the grip
        // is y 137 to 155 at 1x (content bottom 156), 174 to 210 at 2x (212).
        let at = |y| grip_reading(NotchShape::Square, 120, ONE_ROW, 1.0, y);
        assert!(at(145.0).over_grip);
        assert!(!at(136.0).over_grip);
        assert!(!at(155.0).over_grip);
        assert!(!at(210.0).over_grip);

        let at = |y| grip_reading(NotchShape::Square, 240, ONE_ROW, 2.0, y);
        assert!(at(190.0).over_grip);
        assert!(!at(172.0).over_grip);
        assert!(!at(210.0).over_grip);
        assert!(!at(300.0).over_grip);
    }

    #[test]
    fn a_notch_as_tall_as_its_window_reads_the_pointer_as_before() {
        let window = rect(1856, 100, 64, 204);
        for y in [100.0, 150.0, 250.0, 279.0, 288.0, 300.0] {
            let old = read_pointer_in_shell(NotchShape::Curved, window, FHD, 1.0, 1890.0, y);
            let new =
                read_pointer_over_content(NotchShape::Curved, window, 204.0, FHD, 1.0, 1890.0, y);
            assert_eq!(new, old, "at y {y}");
        }
    }
}
