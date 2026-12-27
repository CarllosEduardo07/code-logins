//! Types shared with the UI.

use serde::{Deserialize, Serialize};

use super::geometry::{WIDTH_COLLAPSED, WIDTH_EXPANDED, WIDTH_PEEK};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotchMode {
    /// 58 px: the account in use as rings, the others as small meters, the grip.
    Collapsed,
    /// 248 px: hover or auto-peek, read-only but for a planned switch.
    Peek,
    /// 364 px: the tray panel's content.
    Expanded,
}

impl NotchMode {
    pub(super) fn logical_width(self) -> f64 {
        match self {
            Self::Collapsed => WIDTH_COLLAPSED,
            Self::Peek => WIDTH_PEEK,
            Self::Expanded => WIDTH_EXPANDED,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NotchShape {
    /// Transparent, with curved shoulders. macOS and Windows.
    Curved,
    /// Opaque rectangle. Linux, where a transparent window is not reliable.
    Square,
}

/// Why the notch is not the surface right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NotchReason {
    /// The user turned it off.
    Disabled,
    /// A Wayland session cannot pin a window to a screen edge.
    Wayland,
    /// No primary monitor to dock to.
    NoMonitor,
    /// The window could not be shown or placed.
    ShowFailed,
    /// Shown, but not inside the primary monitor's work area.
    Offscreen,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotchStatus {
    /// This session can show a notch at all.
    pub supported: bool,
    /// The setting is on.
    pub enabled: bool,
    /// Shown **and** confirmed inside the work area. Only then may the tray
    /// icon go away.
    pub active: bool,
    pub reason: Option<NotchReason>,
    pub shape: NotchShape,
    /// Fraction of the travel range, `None` = centred.
    pub offset: Option<f64>,
    pub mode: NotchMode,
}

/// A keyboard step on the grip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NudgeStep {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── wire format ─────────────────────────────────────────────────────────

    #[test]
    fn the_status_has_the_shape_the_ui_expects() {
        let status = NotchStatus {
            supported: true,
            enabled: true,
            active: false,
            reason: Some(NotchReason::NoMonitor),
            shape: NotchShape::Curved,
            offset: None,
            mode: NotchMode::Collapsed,
        };

        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({
                "supported": true,
                "enabled": true,
                "active": false,
                "reason": "noMonitor",
                "shape": "curved",
                "offset": null,
                "mode": "collapsed",
            })
        );
    }

    #[test]
    fn every_reason_and_mode_uses_its_camel_case_wire_name() {
        let reasons = [
            (NotchReason::Disabled, "disabled"),
            (NotchReason::Wayland, "wayland"),
            (NotchReason::NoMonitor, "noMonitor"),
            (NotchReason::ShowFailed, "showFailed"),
            (NotchReason::Offscreen, "offscreen"),
        ];
        for (reason, wire) in reasons {
            assert_eq!(serde_json::to_value(reason).unwrap(), wire);
        }
        for (mode, wire) in [
            (NotchMode::Collapsed, "collapsed"),
            (NotchMode::Peek, "peek"),
            (NotchMode::Expanded, "expanded"),
        ] {
            assert_eq!(serde_json::to_value(mode).unwrap(), wire);
            let parsed: NotchMode = serde_json::from_value(serde_json::json!(wire)).unwrap();
            assert_eq!(parsed, mode);
        }
    }
}
