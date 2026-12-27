//! Pure geometry.

use super::types::{NotchMode, NudgeStep};

/// Logical widths of the three sizes. The height is whatever the content needs.
pub(super) const WIDTH_COLLAPSED: f64 = 58.0;
pub(super) const WIDTH_PEEK: f64 = 248.0;
pub(super) const WIDTH_EXPANDED: f64 = 364.0;
/// Logical px kept clear above and below the notch, so it never touches a
/// screen corner or sits under the taskbar's rounded edge.
const EDGE_MARGIN: f64 = 8.0;
/// Height of the drag grip row, in logical px. Mirrors `.ngrip { height }` in
/// `src/styles/notch.css`; `src/lib/notchGeometry.test.ts` fails if they differ.
pub(super) const GRIP_HEIGHT: f64 = 18.0;
/// Height of the curved shell's top and bottom shoulders. Mirrors `--sh` in
/// `notch.css`, which is the same in every size.
pub(super) const CURVED_SHOULDER: f64 = 16.0;
/// How far the bottom shoulder tucks under the shell (`margin-top: -0.5px`).
pub(super) const CURVED_SHOULDER_OVERLAP: f64 = 0.5;
/// The square shell's border, which the grip sits above. Mirrors
/// `.notch-shell { border: 1px }` for `data-shape="square"`.
pub(super) const SQUARE_BORDER: f64 = 1.0;
/// The collapsed notch with a few accounts (rings, number, small meters, grip
/// and shoulders): its height before the UI reports its own.
pub(super) const DEFAULT_CONTENT_HEIGHT: f64 = 181.0;

/// A rectangle in physical pixels. Tauri's `Monitor::work_area()` is converted
/// into this at the edge so none of the maths needs a Tauri type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl PhysicalRect {
    pub(super) fn right(&self) -> i64 {
        i64::from(self.x) + i64::from(self.w)
    }

    pub(super) fn bottom(&self) -> i64 {
        i64::from(self.y) + i64::from(self.h)
    }

    /// Whether the two share at least one pixel.
    pub(super) fn intersects(&self, other: &Self) -> bool {
        i64::from(self.x) < other.right()
            && i64::from(other.x) < self.right()
            && i64::from(self.y) < other.bottom()
            && i64::from(other.y) < self.bottom()
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn contains(&self, x: f64, y: f64) -> bool {
        (f64::from(self.x)..self.right() as f64).contains(&x)
            && (f64::from(self.y)..self.bottom() as f64).contains(&y)
    }
}

/// A scale factor that is safe to multiply by. Anything not finite and
/// positive is treated as 1.
pub(super) fn sane_scale(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn clamp_to_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// The lowest and highest `y` the window's top edge may take: 8 logical px
/// inside the work area at both ends. `bottom <= top` when the window leaves
/// no room to move.
fn travel(work: PhysicalRect, scale: f64, height: u32) -> (i64, i64) {
    let margin = (EDGE_MARGIN * scale).round() as i64;
    let top = i64::from(work.y) + margin;
    let bottom = work.bottom() - margin - i64::from(height);
    (top, bottom)
}

/// `y` of the window's top edge for a saved offset. `None` centres. Offsets
/// outside `0..=1` are clamped; when there is no room to move the notch is
/// centred whatever the offset says.
pub(super) fn y_for_offset(
    work: PhysicalRect,
    scale: f64,
    height: u32,
    offset: Option<f64>,
) -> i32 {
    let (top, bottom) = travel(work, scale, height);
    let y = if bottom <= top {
        i64::from(work.y) + (i64::from(work.h) - i64::from(height)) / 2
    } else {
        let fraction = offset
            .filter(|offset| offset.is_finite())
            .map_or(0.5, |offset| offset.clamp(0.0, 1.0));
        top + ((bottom - top) as f64 * fraction).round() as i64
    };
    clamp_to_i32(y)
}

/// The inverse of [`y_for_offset`]: the offset a window top at `y` stands for,
/// clamped to `0.0..=1.0`. A window with no room to move reads as centred.
pub(super) fn offset_for_y(work: PhysicalRect, scale: f64, height: u32, y: f64) -> f64 {
    let (top, bottom) = travel(work, scale, height);
    if bottom <= top || !y.is_finite() {
        return 0.5;
    }
    ((y - top as f64) / (bottom - top) as f64).clamp(0.0, 1.0)
}

/// Where the notch goes, in physical pixels.
///
/// `work` is the primary monitor's work area (so a taskbar on the right edge
/// is respected), `content_h` the height the UI asked for in logical px. The
/// window is as wide as `mode` says, flush with the right edge of `work`, and
/// at most 16 logical px shorter than the work area. Its `y` follows `offset`
/// over the travel range, `None` meaning centred.
pub fn notch_rect(
    work: PhysicalRect,
    scale: f64,
    mode: NotchMode,
    content_h: f64,
    offset: Option<f64>,
) -> PhysicalRect {
    let scale = sane_scale(scale);
    let content_h = if content_h.is_finite() {
        content_h
    } else {
        DEFAULT_CONTENT_HEIGHT
    };

    let w = ((mode.logical_width() * scale).round() as u32).clamp(1, work.w.max(1));
    let max_h = (f64::from(work.h) - 2.0 * (EDGE_MARGIN * scale).round()).max(1.0);
    let h = (content_h * scale).round().clamp(1.0, max_h) as u32;

    PhysicalRect {
        x: clamp_to_i32(work.right() - i64::from(w)),
        y: y_for_offset(work, scale, h, offset),
        w,
        h,
    }
}

/// The offset after one keyboard step on the grip. Up/Down move 2 %,
/// PageUp/PageDown 10 %, Home and End jump to the ends. A centred notch
/// (`None`) steps from the middle. Always within `0.0..=1.0`.
pub fn nudge_offset(offset: Option<f64>, step: NudgeStep) -> f64 {
    let current = offset
        .filter(|offset| offset.is_finite())
        .map_or(0.5, |offset| offset.clamp(0.0, 1.0));
    let next = match step {
        NudgeStep::Up => current - 0.02,
        NudgeStep::Down => current + 0.02,
        NudgeStep::PageUp => current - 0.10,
        NudgeStep::PageDown => current + 0.10,
        NudgeStep::Home => 0.0,
        NudgeStep::End => 1.0,
    };
    next.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::super::test_fixtures::{close, rect, FHD};
    use super::*;

    // ── notch_rect ──────────────────────────────────────────────────────────

    #[test]
    fn the_three_modes_are_flush_right_and_as_wide_as_their_mode() {
        let collapsed = notch_rect(FHD, 1.0, NotchMode::Collapsed, 204.0, None);
        let peek = notch_rect(FHD, 1.0, NotchMode::Peek, 204.0, None);
        let expanded = notch_rect(FHD, 1.0, NotchMode::Expanded, 204.0, None);

        assert_eq!(collapsed, rect(1862, 418, 58, 204));
        assert_eq!(peek, rect(1672, 418, 248, 204));
        assert_eq!(expanded, rect(1556, 418, 364, 204));
        for r in [collapsed, peek, expanded] {
            assert_eq!(r.right(), i64::from(FHD.w), "right edge must stay put");
        }
    }

    #[test]
    fn the_offset_moves_the_window_over_the_travel_range() {
        // Travel is 8 px inside the work area at both ends: 8 ..= 828.
        let at = |offset| notch_rect(FHD, 1.0, NotchMode::Collapsed, 204.0, offset).y;

        assert_eq!(at(Some(0.0)), 8);
        assert_eq!(at(Some(0.5)), 418);
        assert_eq!(at(Some(1.0)), 828);
        assert_eq!(at(Some(0.25)), 213);
        assert_eq!(at(None), 418);
    }

    #[test]
    fn an_offset_outside_the_range_is_clamped_and_a_non_finite_one_centres() {
        let at = |offset| notch_rect(FHD, 1.0, NotchMode::Collapsed, 204.0, offset).y;

        assert_eq!(at(Some(-4.0)), 8);
        assert_eq!(at(Some(9.0)), 828);
        assert_eq!(at(Some(f64::NAN)), 418);
        assert_eq!(at(Some(f64::INFINITY)), 418);
    }

    #[test]
    fn dimensions_scale_with_the_display_scale_factor() {
        let s15 = notch_rect(
            rect(0, 0, 2880, 1560),
            1.5,
            NotchMode::Collapsed,
            204.0,
            None,
        );
        let s20 = notch_rect(
            rect(0, 0, 3840, 2100),
            2.0,
            NotchMode::Collapsed,
            204.0,
            None,
        );
        let s20_top = notch_rect(
            rect(0, 0, 3840, 2100),
            2.0,
            NotchMode::Collapsed,
            204.0,
            Some(0.0),
        );

        // 58 x 204 logical, 12 px margin at 1.5, 16 px at 2.0.
        assert_eq!(s15, rect(2793, 627, 87, 306));
        assert_eq!(s20, rect(3724, 846, 116, 408));
        assert_eq!(s20_top.y, 16);
    }

    #[test]
    fn a_monitor_left_of_the_origin_keeps_its_negative_coordinates() {
        let work = rect(-1920, 0, 1920, 1040);
        let r = notch_rect(work, 1.0, NotchMode::Collapsed, 204.0, Some(0.0));

        assert_eq!(r, rect(-58, 8, 58, 204));
        assert!(r.intersects(&work));
    }

    #[test]
    fn a_work_area_above_the_origin_is_offset_by_its_own_top() {
        // A menu bar or top taskbar shifts the work area down.
        let work = rect(0, 25, 1440, 875);
        let top = notch_rect(work, 1.0, NotchMode::Collapsed, 204.0, Some(0.0));
        let bottom = notch_rect(work, 1.0, NotchMode::Collapsed, 204.0, Some(1.0));

        assert_eq!(top.y, 33);
        assert_eq!(i64::from(bottom.y) + i64::from(bottom.h), 25 + 875 - 8);
    }

    #[test]
    fn a_right_hand_taskbar_keeps_the_notch_inside_the_work_area() {
        // Monitor 1920 wide, a 60 px taskbar on the right.
        let work = rect(0, 0, 1860, 1040);
        let r = notch_rect(work, 1.0, NotchMode::Collapsed, 204.0, None);

        assert_eq!(r.x, 1802);
        assert_eq!(r.right(), 1860);
    }

    #[test]
    fn content_taller_than_the_work_area_is_capped_and_centred() {
        let r = notch_rect(FHD, 1.0, NotchMode::Expanded, 5000.0, Some(0.9));

        // 16 logical px shorter than the work area, so no room to move.
        assert_eq!(r.h, 1024);
        assert_eq!(r.y, 8);
    }

    #[test]
    fn a_tiny_work_area_is_clamped_in_both_directions_and_centred() {
        let small = rect(0, 0, 300, 100);
        let r = notch_rect(small, 1.0, NotchMode::Expanded, 204.0, Some(1.0));

        assert_eq!(r, rect(0, 8, 300, 84), "width clamped to the work area");

        let sliver = rect(0, 0, 40, 10);
        let r = notch_rect(sliver, 1.0, NotchMode::Collapsed, 204.0, Some(0.0));
        assert_eq!(r, rect(0, 4, 40, 1));
    }

    #[test]
    fn a_bad_content_height_or_scale_falls_back_instead_of_panicking() {
        let nan_h = notch_rect(FHD, 1.0, NotchMode::Collapsed, f64::NAN, None);
        let zero_h = notch_rect(FHD, 1.0, NotchMode::Collapsed, 0.0, None);
        let bad_scale = notch_rect(FHD, f64::NAN, NotchMode::Collapsed, 204.0, None);

        assert_eq!(nan_h.h, 181);
        assert_eq!(zero_h.h, 1);
        assert_eq!(bad_scale, rect(1862, 418, 58, 204));
    }

    // ── offset_for_y ────────────────────────────────────────────────────────

    #[test]
    fn offset_for_y_is_the_inverse_of_the_travel_range() {
        assert!(close(offset_for_y(FHD, 1.0, 204, 8.0), 0.0));
        assert!(close(offset_for_y(FHD, 1.0, 204, 418.0), 0.5));
        assert!(close(offset_for_y(FHD, 1.0, 204, 828.0), 1.0));
    }

    #[test]
    fn offset_for_y_clamps_a_cursor_dragged_past_either_end() {
        assert!(close(offset_for_y(FHD, 1.0, 204, -500.0), 0.0));
        assert!(close(offset_for_y(FHD, 1.0, 204, 9000.0), 1.0));
    }

    #[test]
    fn offset_for_y_reads_centred_when_there_is_no_room_or_no_cursor() {
        assert!(close(offset_for_y(FHD, 1.0, 1024, 3.0), 0.5));
        assert!(close(offset_for_y(FHD, 1.0, 204, f64::NAN), 0.5));
    }

    #[test]
    fn dragging_to_an_offset_and_placing_it_agree() {
        for y in [8.0, 100.0, 417.0, 700.0, 828.0] {
            let offset = offset_for_y(FHD, 1.0, 204, y);
            let placed = y_for_offset(FHD, 1.0, 204, Some(offset));
            assert!((f64::from(placed) - y).abs() <= 1.0, "y {y} -> {placed}");
        }
    }

    // ── nudge_offset ────────────────────────────────────────────────────────

    #[test]
    fn nudging_steps_two_and_ten_percent_from_the_middle() {
        assert!(close(nudge_offset(None, NudgeStep::Up), 0.48));
        assert!(close(nudge_offset(None, NudgeStep::Down), 0.52));
        assert!(close(nudge_offset(None, NudgeStep::PageUp), 0.40));
        assert!(close(nudge_offset(None, NudgeStep::PageDown), 0.60));
        assert!(close(nudge_offset(Some(0.3), NudgeStep::Down), 0.32));
    }

    #[test]
    fn home_and_end_jump_to_the_ends_from_anywhere() {
        assert!(close(nudge_offset(Some(0.7), NudgeStep::Home), 0.0));
        assert!(close(nudge_offset(None, NudgeStep::End), 1.0));
    }

    #[test]
    fn nudging_never_leaves_the_range() {
        assert!(close(nudge_offset(Some(0.01), NudgeStep::Up), 0.0));
        assert!(close(nudge_offset(Some(0.05), NudgeStep::PageUp), 0.0));
        assert!(close(nudge_offset(Some(0.99), NudgeStep::Down), 1.0));
        assert!(close(nudge_offset(Some(0.95), NudgeStep::PageDown), 1.0));
        assert!(close(nudge_offset(Some(f64::NAN), NudgeStep::Down), 0.52));
        assert!(close(nudge_offset(Some(7.0), NudgeStep::Up), 0.98));
    }

    #[test]
    fn nudge_steps_use_the_wire_names_the_grip_sends() {
        for (wire, step) in [
            ("up", NudgeStep::Up),
            ("down", NudgeStep::Down),
            ("pageUp", NudgeStep::PageUp),
            ("pageDown", NudgeStep::PageDown),
            ("home", NudgeStep::Home),
            ("end", NudgeStep::End),
        ] {
            let parsed: NudgeStep = serde_json::from_value(serde_json::json!(wire)).unwrap();
            assert_eq!(parsed, step, "wire name {wire:?}");
        }
    }

    // ── rectangles ──────────────────────────────────────────────────────────

    #[test]
    fn rectangles_intersect_only_when_they_share_a_pixel() {
        let a = rect(0, 0, 100, 100);

        assert!(a.intersects(&rect(50, 50, 100, 100)));
        assert!(a.intersects(&rect(-50, -50, 100, 100)));
        assert!(a.intersects(&rect(10, 10, 5, 5)));
        assert!(
            !a.intersects(&rect(100, 0, 10, 10)),
            "touching is not overlap",
        );
        assert!(!a.intersects(&rect(0, 100, 10, 10)));
        assert!(!a.intersects(&rect(-10, 0, 10, 10)));
        assert!(!a.intersects(&rect(3000, 3000, 10, 10)));
    }

    #[test]
    fn a_notch_left_on_an_unplugged_monitor_does_not_intersect_the_work_area() {
        let gone = rect(2500, 300, 44, 204);
        assert!(!gone.intersects(&FHD));
    }

    #[test]
    fn contains_is_half_open_like_the_window_it_describes() {
        let r = rect(10, 10, 20, 20);

        assert!(r.contains(10.0, 10.0));
        assert!(r.contains(29.9, 29.9));
        assert!(!r.contains(30.0, 20.0));
        assert!(!r.contains(20.0, 9.9));
    }

    // ── the cap on a short work area (M3) ───────────────────────────────────

    #[test]
    fn the_window_never_grows_past_the_work_area_less_both_margins() {
        // 600 px work area: at most 600 - 16 = 584, however tall the content.
        let short = rect(0, 0, 1920, 600);

        let r = notch_rect(short, 1.0, NotchMode::Collapsed, 900.0, None);

        assert_eq!(r.h, 584);
        assert_eq!(r.y, 8);
    }
}
