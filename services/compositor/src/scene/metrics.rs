//! Pure deterministic layout geometry and pointer/touch hit-testing for any framebuffer size,
//! decomposed into cohesive encapsulated value objects ([`StageGeometry`], [`PillGeometry`],
//! [`OverlayGeometry`], and [`DesktopLayoutMetrics`]).

use badger_workspace::{RailMode, Workspace, WorkspaceLayout};

use super::nav::PowerAction;
use crate::surface::Rect;

/// Encapsulated stage geometry (canvas, primary card, optional split card, optional task rail).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageGeometry {
    canvas: Rect,
    primary_card: Rect,
    split_right_card: Option<Rect>,
    rail: Option<Rect>,
}

impl StageGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        canvas: Rect,
        primary_card: Rect,
        split_right_card: Option<Rect>,
        rail: Option<Rect>,
    ) -> Self {
        Self {
            canvas,
            primary_card,
            split_right_card,
            rail,
        }
    }

    /// Left/center calm desktop canvas (excluding right status rail).
    #[must_use]
    pub const fn canvas(self) -> Rect {
        self.canvas
    }

    /// Primary workspace card (`Empty`, `SingleFocus`, `Fullscreen`, or left `Split` slot).
    #[must_use]
    pub const fn primary_card(self) -> Rect {
        self.primary_card
    }

    /// Secondary right-side split card (`Some` only in 2-Slot Split).
    #[must_use]
    pub const fn split_right_card(self) -> Option<Rect> {
        self.split_right_card
    }

    /// Right-side Live Task Status Rail (`None` when Hidden or Fullscreen).
    #[must_use]
    pub const fn rail(self) -> Option<Rect> {
        self.rail
    }
}

/// Encapsulated top-left floating status pill geometry (pill bounds + `⚙` Settings & `⏻` Power).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PillGeometry {
    bounds: Rect,
    settings_button: Option<Rect>,
    power_button: Option<Rect>,
}

impl PillGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        bounds: Rect,
        settings_button: Option<Rect>,
        power_button: Option<Rect>,
    ) -> Self {
        Self {
            bounds,
            settings_button,
            power_button,
        }
    }

    /// Outer frosted pill bounds.
    #[must_use]
    pub const fn bounds(self) -> Rect {
        self.bounds
    }

    /// Settings (`⚙`) button bounds inside the pill.
    #[must_use]
    pub const fn settings_button(self) -> Option<Rect> {
        self.settings_button
    }

    /// Power (`⏻`) button bounds inside the pill.
    #[must_use]
    pub const fn power_button(self) -> Option<Rect> {
        self.power_button
    }

    /// Hit-tests pointer `(x, y)` against the pill's triggers and body.
    #[must_use]
    pub const fn hit_region(self, x: u32, y: u32) -> Option<HitRegion> {
        if let Some(btn) = self.settings_button {
            if btn.contains(x, y) {
                return Some(HitRegion::SettingsButton);
            }
        }
        if let Some(btn) = self.power_button {
            if btn.contains(x, y) {
                return Some(HitRegion::PowerButton);
            }
        }
        if self.bounds.contains(x, y) {
            Some(HitRegion::StatusPill)
        } else {
            None
        }
    }
}

/// Encapsulated overlay geometry (in-place Intent Search panel, centered Power modal, bottom bar).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayGeometry {
    intent_panel: Rect,
    power_modal: Rect,
    command_bar: Option<Rect>,
}

impl OverlayGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(intent_panel: Rect, power_modal: Rect, command_bar: Option<Rect>) -> Self {
        Self {
            intent_panel,
            power_modal,
            command_bar,
        }
    }

    /// In-place Intent Search overlay panel bounds.
    #[must_use]
    pub const fn intent_panel(self) -> Rect {
        self.intent_panel
    }

    /// Centered Trusted-Path Power modal bounds.
    #[must_use]
    pub const fn power_modal(self) -> Rect {
        self.power_modal
    }

    /// Bottom context-aware `CapsLock` + `WASD` hint bar (`None` in Fullscreen).
    #[must_use]
    pub const fn command_bar(self) -> Option<Rect> {
        self.command_bar
    }

    /// Deterministic option button rectangle for index `0..PowerAction::ALL.len()` inside
    /// [`Self::power_modal`].
    #[must_use]
    pub const fn power_modal_option_rect(self, index: usize) -> Option<Rect> {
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
    pub const fn power_modal_action_at(self, x: u32, y: u32) -> Option<PowerAction> {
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
    /// Primary workspace card (`Empty`, `SingleFocus`, `Fullscreen`, or left `Split` slot).
    PrimaryCard,
    /// Secondary right-side `Split` card.
    SplitRightCard,
    /// Bottom context-aware `CapsLock` + `WASD` command bar.
    CommandBar,
    /// Open background canvas.
    Canvas,
}

/// Pure deterministic layout geometry derived from framebuffer dimensions and workspace state
/// (strictly 4 private attributes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopLayoutMetrics {
    screen: Rect,
    stage: StageGeometry,
    pill: Option<PillGeometry>,
    overlays: OverlayGeometry,
}

impl DesktopLayoutMetrics {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        screen: Rect,
        stage: StageGeometry,
        pill: Option<PillGeometry>,
        overlays: OverlayGeometry,
    ) -> Self {
        Self {
            screen,
            stage,
            pill,
            overlays,
        }
    }

    /// Full display bounds.
    #[must_use]
    pub const fn screen(&self) -> Rect {
        self.screen
    }

    /// Workspace stage geometry (canvas, cards, rail).
    #[must_use]
    pub const fn stage(&self) -> StageGeometry {
        self.stage
    }

    /// Floating top-left status pill geometry (`None` in Fullscreen).
    #[must_use]
    pub const fn pill(&self) -> Option<PillGeometry> {
        self.pill
    }

    /// Overlay geometry (Intent panel, Power modal, command bar).
    #[must_use]
    pub const fn overlays(&self) -> OverlayGeometry {
        self.overlays
    }

    /// Deterministic option button rectangle for index `0..PowerAction::ALL.len()` inside the
    /// centered Power modal.
    #[must_use]
    pub const fn power_modal_option_rect(&self, index: usize) -> Option<Rect> {
        self.overlays.power_modal_option_rect(index)
    }

    /// Maps a pointer coordinate `(x, y)` inside the open Power modal to its [`PowerAction`].
    #[must_use]
    pub const fn power_modal_action_at(&self, x: u32, y: u32) -> Option<PowerAction> {
        self.overlays.power_modal_action_at(x, y)
    }

    /// Maps a pointer/touch coordinate `(x, y)` to the top-most [`HitRegion`].
    #[must_use]
    pub const fn hit_region(&self, x: u32, y: u32, intent_open: bool) -> HitRegion {
        if intent_open && self.overlays.intent_panel().contains(x, y) {
            return HitRegion::IntentPanel;
        }
        if let Some(pill) = self.pill {
            if let Some(hit) = pill.hit_region(x, y) {
                return hit;
            }
        }
        if let Some(bar) = self.overlays.command_bar() {
            if bar.contains(x, y) {
                return HitRegion::CommandBar;
            }
        }
        if let Some(rail) = self.stage.rail() {
            if rail.contains(x, y) {
                return HitRegion::Rail;
            }
        }
        if let Some(right) = self.stage.split_right_card() {
            if right.contains(x, y) {
                return HitRegion::SplitRightCard;
            }
        }
        if self.stage.primary_card().contains(x, y) {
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
            return Self::new(
                screen,
                StageGeometry::new(screen, screen, None, None),
                None,
                OverlayGeometry::new(intent_panel, power_modal, None),
            );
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
        let pill = if pill_w >= 80 && height >= 80 {
            let bounds = Rect::new(16, 12, pill_w, 30);
            let (settings_btn, power_btn) = if bounds.width() >= 140 {
                let btn_y = bounds.y().saturating_add(3);
                let btn_h = bounds.height().saturating_sub(6);
                (
                    Some(Rect::new(bounds.right().saturating_sub(48), btn_y, 22, btn_h)),
                    Some(Rect::new(bounds.right().saturating_sub(24), btn_y, 22, btn_h)),
                )
            } else {
                (None, None)
            };
            Some(PillGeometry::new(bounds, settings_btn, power_btn))
        } else {
            None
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

        Self::new(
            screen,
            StageGeometry::new(canvas, primary_card, split_right_card, rail),
            pill,
            OverlayGeometry::new(intent_panel, power_modal, command_bar),
        )
    }
}
