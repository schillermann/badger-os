//! Pure deterministic layout geometry and pointer/touch hit-testing for any framebuffer size.

use badger_workspace::{RailMode, Workspace, WorkspaceLayout};

use super::nav::PowerAction;
use crate::surface::Rect;

/// Pure deterministic layout geometry derived from framebuffer dimensions and workspace state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopLayoutMetrics {
    /// Full display bounds.
    pub screen: Rect,
    /// Left/center calm desktop canvas (excluding right status rail).
    pub canvas: Rect,
    /// Floating top-left status pill (`None` in Fullscreen).
    pub status_pill: Option<Rect>,
    /// Settings (`⚙`) button inside the floating top-left status pill (`None` when pill omitted).
    pub settings_button: Option<Rect>,
    /// Power (`⏻`) button inside the floating top-left status pill (`None` when pill omitted).
    pub power_button: Option<Rect>,
    /// Centered Trusted-Path Power modal bounds.
    pub power_modal: Rect,
    /// Right-side Live Task Status Rail (`None` when Hidden or Fullscreen).
    pub rail: Option<Rect>,
    /// Primary workspace card (SingleFocus, Home, or Fullscreen edge-to-edge).
    pub primary_card: Rect,
    /// Secondary split companion card (`Some` only in 2-Slot Split).
    pub split_right_card: Option<Rect>,
    /// In-place Intent Search overlay panel.
    pub intent_panel: Rect,
    /// Bottom context-aware `CapsLock` + `WASD` hint bar (`None` in Fullscreen).
    pub command_bar: Option<Rect>,
}

/// Logical desktop region identified by pointer/touch hit-testing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HitRegion {
    /// Settings (`⚙`) button inside the floating top-left status pill.
    SettingsButton,
    /// Power (`⏻`) button inside the floating top-left status pill.
    PowerButton,
    /// Floating top-left status pill.
    StatusPill,
    /// In-place Intent Search overlay panel.
    IntentPanel,
    /// Right-side Live Task Status Rail.
    Rail,
    /// Primary workspace card (`SingleFocus`, `Home`, `Fullscreen`, or left `Split` slot).
    PrimaryCard,
    /// Secondary right-side `Split` card.
    SplitRightCard,
    /// Bottom context-aware `CapsLock` + `WASD` command bar.
    CommandBar,
    /// Open background canvas.
    Canvas,
}

impl DesktopLayoutMetrics {
    /// Deterministic option button rectangle for index `0..PowerAction::ALL.len()` inside
    /// [`Self::power_modal`].
    #[must_use]
    pub const fn power_modal_option_rect(&self, index: usize) -> Option<Rect> {
        if index >= PowerAction::ALL.len() {
            return None;
        }
        let pad_x = 14u32;
        let header_h = 46u32;
        let row_h = 26u32;
        let gap = 6u32;
        let w = self.power_modal.width().saturating_sub(pad_x * 2);
        if w < 40 {
            return None;
        }
        let y = self
            .power_modal
            .y()
            .saturating_add(header_h)
            .saturating_add((index as u32).saturating_mul(row_h + gap));
        let rect = Rect::new(self.power_modal.x().saturating_add(pad_x), y, w, row_h);
        if rect.bottom() <= self.power_modal.bottom().saturating_sub(18) {
            Some(rect)
        } else {
            None
        }
    }

    /// Maps a pointer coordinate `(x, y)` inside the open Power modal to its [`PowerAction`].
    #[must_use]
    pub const fn power_modal_action_at(&self, x: u32, y: u32) -> Option<PowerAction> {
        let mut idx = 0usize;
        while idx < PowerAction::ALL.len() {
            if let Some(rect) = self.power_modal_option_rect(idx) {
                if rect.contains(x, y) {
                    return PowerAction::from_index(idx);
                }
            }
            idx += 1;
        }
        None
    }

    /// Maps a pointer/touch coordinate `(x, y)` to the top-most [`HitRegion`].
    #[must_use]
    pub const fn hit_region(&self, x: u32, y: u32, intent_open: bool) -> HitRegion {
        if intent_open && self.intent_panel.contains(x, y) {
            return HitRegion::IntentPanel;
        }
        if let Some(btn) = self.settings_button {
            if btn.contains(x, y) {
                return HitRegion::SettingsButton;
            }
        }
        if let Some(btn) = self.power_button {
            if btn.contains(x, y) {
                return HitRegion::PowerButton;
            }
        }
        if let Some(pill) = self.status_pill {
            if pill.contains(x, y) {
                return HitRegion::StatusPill;
            }
        }
        if let Some(bar) = self.command_bar {
            if bar.contains(x, y) {
                return HitRegion::CommandBar;
            }
        }
        if let Some(rail) = self.rail {
            if rail.contains(x, y) {
                return HitRegion::Rail;
            }
        }
        if let Some(right) = self.split_right_card {
            if right.contains(x, y) {
                return HitRegion::SplitRightCard;
            }
        }
        if self.primary_card.contains(x, y) {
            return HitRegion::PrimaryCard;
        }
        HitRegion::Canvas
    }

    /// Computes responsive layout metrics for `(width, height)` and `workspace`.
    #[must_use]
    pub fn compute(width: u32, height: u32, workspace: &Workspace) -> Self {
        let screen = Rect::new(0, 0, width, height);
        let modal_w = 248u32.min(width.saturating_sub(24)).max(120.min(width));
        let modal_h = 196u32.min(height.saturating_sub(24)).max(120.min(height));
        let power_modal = Rect::new(
            width.saturating_sub(modal_w) / 2,
            height.saturating_sub(modal_h) / 2,
            modal_w,
            modal_h,
        );

        if workspace.is_fullscreen() {
            let intent_w = width.saturating_mul(56) / 100;
            let intent_x = width.saturating_sub(intent_w) / 2;
            let intent_panel =
                Rect::new(intent_x, 24, intent_w.max(160).min(width), 144.min(height));
            return Self {
                screen,
                canvas: screen,
                status_pill: None,
                settings_button: None,
                power_button: None,
                power_modal,
                rail: None,
                primary_card: screen,
                split_right_card: None,
                intent_panel,
                command_bar: None,
            };
        }

        let rail_width = match workspace.rail_mode() {
            RailMode::Expanded => (width / 4).clamp(120, 260).min(width / 2),
            RailMode::Compact => (width / 10).clamp(48, 84).min(width / 3),
            RailMode::Hidden => 0,
        };
        let canvas_w = width.saturating_sub(rail_width);
        let canvas = Rect::new(0, 0, canvas_w, height);
        let rail = if rail_width > 0 {
            Some(Rect::new(canvas_w, 0, rail_width, height))
        } else {
            None
        };

        let pill_w = 248u32.min(canvas_w.saturating_sub(24));
        let status_pill = if pill_w >= 80 && height >= 80 {
            Some(Rect::new(16, 12, pill_w, 30))
        } else {
            None
        };
        let (settings_button, power_button) = match status_pill {
            Some(pill) if pill.width() >= 140 => {
                let btn_y = pill.y().saturating_add(3);
                let btn_h = pill.height().saturating_sub(6);
                let settings = Rect::new(pill.right().saturating_sub(48), btn_y, 22, btn_h);
                let power = Rect::new(pill.right().saturating_sub(24), btn_y, 22, btn_h);
                (Some(settings), Some(power))
            }
            _ => (None, None),
        };

        let cmd_h = if height >= 160 { 24 } else { 0 };
        let command_bar = if cmd_h > 0 {
            Some(Rect::new(0, height.saturating_sub(cmd_h), canvas_w, cmd_h))
        } else {
            None
        };

        let top_pad = 54u32.min(height / 4);
        let bottom_pad = cmd_h.saturating_add(14);
        let side_pad = (canvas_w / 18).clamp(12, 32);
        let content_w = canvas_w.saturating_sub(side_pad.saturating_mul(2));
        let content_h = height.saturating_sub(top_pad.saturating_add(bottom_pad));

        let (primary_card, split_right_card) = match workspace.layout() {
            WorkspaceLayout::Split { .. } => {
                let gap = 12u32;
                let half_w = content_w.saturating_sub(gap) / 2;
                let left = Rect::new(side_pad, top_pad, half_w, content_h);
                let right = Rect::new(
                    side_pad.saturating_add(half_w).saturating_add(gap),
                    top_pad,
                    content_w.saturating_sub(half_w).saturating_sub(gap),
                    content_h,
                );
                (left, Some(right))
            }
            _ => (Rect::new(side_pad, top_pad, content_w, content_h), None),
        };

        let intent_w = content_w.min(460);
        let intent_x = side_pad.saturating_add(content_w.saturating_sub(intent_w) / 2);
        let intent_h = 148u32.min(content_h);
        let intent_panel = Rect::new(intent_x, top_pad, intent_w, intent_h);

        Self {
            screen,
            canvas,
            status_pill,
            settings_button,
            power_button,
            power_modal,
            rail,
            primary_card,
            split_right_card,
            intent_panel,
            command_bar,
        }
    }
}
