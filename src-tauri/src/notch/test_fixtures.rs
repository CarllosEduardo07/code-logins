//! Fixtures shared by the notch tests.

use std::time::Duration;

use super::geometry::PhysicalRect;

pub(super) const FHD: PhysicalRect = PhysicalRect {
    x: 0,
    y: 0,
    w: 1920,
    h: 1040,
};

pub(super) fn rect(x: i32, y: i32, w: u32, h: u32) -> PhysicalRect {
    PhysicalRect { x, y, w, h }
}

pub(super) fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

pub(super) const SECOND: Duration = Duration::from_secs(1);
