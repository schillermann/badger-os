//! Composable Elegant Objects [`RenderLayer`] decorator pipeline for the Badger OS Classic PC
//! desktop split into cohesive submodules (`bar`, `cards`, `rail`, `pill`, `overlay`).

pub mod bar;
pub mod cards;
pub mod gate;
pub mod installer;
pub mod overlay;
pub mod pill;
pub mod rail;
pub mod setup;

pub use bar::CommandBarLayer;
pub use cards::{CardBody, UiTreeLayer, WorkspaceCardsLayer};
pub use gate::{
    GateCanvasLayer, GateCardLayer, GateLayer, GatePowerLayer, GateRenderReport,
    RealmGateCompositor,
};
pub use installer::{
    InstallerCanvasLayer, InstallerCardLayer, InstallerCompositor, InstallerLayer,
    InstallerPowerModalLayer, InstallerStatusPillLayer,
};
pub use overlay::{
    ErrorModalLayer, IntentOverlayLayer, PowerModalLayer, SearchBarLayer, ShortcutPopupLayer,
};
pub use pill::StatusPillLayer;
pub use rail::{RailPeekLayer, StatusRailLayer};
pub use setup::FirstBootCompositor;

use crate::font::DiagonalGradient;
use crate::scene::{DesktopLayoutMetrics, DesktopScene};
use crate::surface::{DirtyTrackedFramebuffer, Drawable, Framebuffer, Rect};

/// Polymorphic rendering layer contract composed via Elegant Objects decorators.
pub trait RenderLayer {
    /// Paints this layer (after delegating to its wrapped origin layer, if any) onto `fb`.
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    );
}

/// Base [`RenderLayer`] painting the calm diagonal gradient canvas.
#[derive(Clone, Copy, Debug, Default)]
pub struct GradientCanvasLayer;

impl GradientCanvasLayer {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl RenderLayer for GradientCanvasLayer {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        let theme = scene.theme();
        DiagonalGradient::new(
            metrics.screen(),
            theme.canvas_start,
            theme.canvas_mid,
            theme.canvas_end,
        )
        .draw(fb);
    }
}

/// Immutable telemetry summary returned after rendering one frame via [`DesktopCompositor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderReport {
    metrics: DesktopLayoutMetrics,
    dirty: Option<Rect>,
    pixels_written: u64,
}

impl RenderReport {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        metrics: DesktopLayoutMetrics,
        dirty: Option<Rect>,
        pixels_written: u64,
    ) -> Self {
        Self {
            metrics,
            dirty,
            pixels_written,
        }
    }

    /// Rendered layout geometry for this frame.
    #[must_use]
    pub const fn metrics(&self) -> &DesktopLayoutMetrics {
        &self.metrics
    }

    /// Minimal dirty bounding rectangle written during this frame.
    #[must_use]
    pub const fn dirty(&self) -> Option<Rect> {
        self.dirty
    }

    /// Total pixel writes performed during this frame.
    #[must_use]
    pub const fn pixels_written(&self) -> u64 {
        self.pixels_written
    }
}

/// Terminal no-op [`RenderLayer`] allowing individual layer decorators to run as standalone
/// passes inside a flat [`RenderPass`] slice without deep generic nesting (`R15`).
#[derive(Clone, Copy, Debug, Default)]
struct BlankLayer;

impl RenderLayer for BlankLayer {
    fn paint<F: Framebuffer>(
        &self,
        _scene: &DesktopScene<'_>,
        _metrics: &DesktopLayoutMetrics,
        _fb: &mut F,
    ) {
    }
}

/// Dyn-compatible render pass contract keeping [`DesktopCompositor`] free of deep generic
/// decorator towers while preserving 100% `#![no_std]`, zero-heap execution.
trait RenderPass: Sync {
    fn paint(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut dyn Framebuffer,
    );
}

impl<L: RenderLayer + Sync> RenderPass for L {
    fn paint(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut dyn Framebuffer,
    ) {
        RenderLayer::paint(self, scene, metrics, &mut &mut *fb);
    }
}

static GRADIENT_PASS: GradientCanvasLayer = GradientCanvasLayer::new();
static CARDS_PASS: WorkspaceCardsLayer<BlankLayer> = WorkspaceCardsLayer::new(BlankLayer);
static UI_TREE_PASS: UiTreeLayer<BlankLayer> = UiTreeLayer::new(BlankLayer);
static STATUS_RAIL_PASS: StatusRailLayer<BlankLayer> = StatusRailLayer::new(BlankLayer);
static RAIL_PEEK_PASS: RailPeekLayer<BlankLayer> = RailPeekLayer::new(BlankLayer);
static STATUS_PILL_PASS: StatusPillLayer<BlankLayer> = StatusPillLayer::new(BlankLayer);
static SEARCH_BAR_PASS: SearchBarLayer<BlankLayer> = SearchBarLayer::new(BlankLayer);
static INTENT_OVERLAY_PASS: IntentOverlayLayer<BlankLayer> = IntentOverlayLayer::new(BlankLayer);
static COMMAND_BAR_PASS: CommandBarLayer<BlankLayer> = CommandBarLayer::new(BlankLayer);
static SHORTCUT_POPUP_PASS: ShortcutPopupLayer<BlankLayer> = ShortcutPopupLayer::new(BlankLayer);
static ERROR_MODAL_PASS: ErrorModalLayer<BlankLayer> = ErrorModalLayer::new(BlankLayer);
static POWER_MODAL_PASS: PowerModalLayer<BlankLayer> = PowerModalLayer::new(BlankLayer);

static FULL_DESKTOP_PASSES: [&'static dyn RenderPass; 12] = [
    &GRADIENT_PASS,
    &CARDS_PASS,
    &UI_TREE_PASS,
    &STATUS_RAIL_PASS,
    &RAIL_PEEK_PASS,
    &STATUS_PILL_PASS,
    &SEARCH_BAR_PASS,
    &INTENT_OVERLAY_PASS,
    &COMMAND_BAR_PASS,
    &SHORTCUT_POPUP_PASS,
    &ERROR_MODAL_PASS,
    &POWER_MODAL_PASS,
];

/// Facade envelope composing the full Badger OS Classic PC [`RenderLayer`] pipeline over a flat
/// `#![no_std]` slice of [`RenderPass`] trait objects (depth 1, zero heap).
#[derive(Clone, Copy)]
pub struct DesktopCompositor {
    passes: &'static [&'static dyn RenderPass],
}

impl core::fmt::Debug for DesktopCompositor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DesktopCompositor")
            .field("passes", &self.passes.len())
            .finish()
    }
}

impl DesktopCompositor {
    /// Primary code-free constructor binding the ordered desktop pass pipeline.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            passes: &FULL_DESKTOP_PASSES,
        }
    }

    /// Renders `scene` onto any [`Framebuffer`], returning a [`RenderReport`] with dirty-rect
    /// bounds for minimal hardware flushes (`virtio-gpu` / HDMI).
    pub fn render<F: Framebuffer>(&self, scene: &DesktopScene<'_>, fb: &mut F) -> RenderReport {
        let metrics = DesktopLayoutMetrics::compute_with_ui_scale(
            fb.width(),
            fb.height(),
            scene.workspace(),
            scene.theme().ui_scale(),
        );
        let mut tracked = DirtyTrackedFramebuffer::new(fb);
        for pass in self.passes {
            pass.paint(scene, &metrics, &mut tracked);
        }
        RenderReport::new(metrics, tracked.dirty_rect(), tracked.pixels_written())
    }

    /// Fast-path partial render blitting strictly `task_id`'s granted [`crate::UiNode::MediaSurface`]
    /// elements clipped to its card body inside an already-rendered framebuffer.
    pub fn render_media_only<F: Framebuffer>(
        &self,
        workspace: &badger_workspace::Workspace,
        ui_scale: crate::theme::UiScale,
        task_id: badger_workspace::TaskId,
        tree: &crate::ui::UiTree,
        media: &dyn crate::ui::MediaSurfaceSource,
        fb: &mut F,
    ) -> Option<Rect> {
        let metrics = DesktopLayoutMetrics::compute_with_ui_scale(
            fb.width(),
            fb.height(),
            workspace,
            ui_scale,
        );
        let body = CardBody::for_task_with_ui_scale(workspace, &metrics, ui_scale, task_id)?;
        cards::paint_media_only(tree, body, ui_scale, media, fb)
    }
}

impl Default for DesktopCompositor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use badger_abi::TaskStatus;
    use badger_intent::{IntentLookup, Intents};
    use badger_workspace::{RailMode, TaskKind, Workspace};

    use super::*;
    use crate::scene::{
        Chrome, IntentOverlay, NavFocus, PowerModalState, RailView, SearchVisibility,
        StatusTelemetry,
    };
    use crate::surface::{PixelChecksum, SliceFramebuffer};
    use crate::theme::{DesktopTheme, ThemeMode};

    #[test]
    fn compositor_renders_light_dark_fullscreen_and_peeking_rail() {
        let mut ws = Workspace::new();
        ws.open_task(
            TaskKind::Spreadsheet,
            "Budget Q4",
            "Monthly expenses",
            TaskStatus::Idle,
            true,
        )
        .unwrap();
        ws.open_task(
            TaskKind::BackgroundJob,
            "Sync Server",
            "Connection refused",
            TaskStatus::Error,
            false,
        )
        .unwrap();

        let telemetry = StatusTelemetry::new("14:32", "TUE 08 DEC", true, 92);
        let proposals = Intents::new().resolve("");
        let compositor = DesktopCompositor::new();
        let mut buf = [0u32; 640 * 360];

        let light = DesktopScene::new(
            &ws,
            IntentOverlay::new(proposals, "budget", SearchVisibility::Open, 0),
            Chrome::basic(NavFocus::Typing, telemetry),
            DesktopTheme::for_mode(ThemeMode::Light),
            None,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let report = compositor.render(&light, &mut fb);
            assert!(report.metrics().pill().is_some());
            assert!(report.dirty().is_some());
        }
        let hash_light = PixelChecksum::new(&buf).value();

        let dark = DesktopScene::new(
            &ws,
            IntentOverlay::new(proposals, "budget", SearchVisibility::Open, 0),
            Chrome::basic(NavFocus::Typing, telemetry),
            DesktopTheme::for_mode(ThemeMode::Dark),
            None,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let _ = compositor.render(&dark, &mut fb);
        }
        let hash_dark = PixelChecksum::new(&buf).value();
        assert_ne!(hash_light, hash_dark);

        let c64 = DesktopScene::new(
            &ws,
            IntentOverlay::new(proposals, "budget", SearchVisibility::Open, 0),
            Chrome::basic(NavFocus::Typing, telemetry),
            DesktopTheme::for_mode(ThemeMode::Commodore64),
            None,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let _ = compositor.render(&c64, &mut fb);
        }
        let hash_c64 = PixelChecksum::new(&buf).value();
        assert_ne!(hash_c64, hash_light);
        assert_ne!(hash_c64, hash_dark);

        ws.set_rail_mode(RailMode::Hidden);
        let hidden = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::new(
                NavFocus::Typing,
                telemetry,
                RailView::new(None, false),
                PowerModalState::Closed,
            ),
            DesktopTheme::for_mode(ThemeMode::Light),
            None,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let report = compositor.render(&hidden, &mut fb);
            assert!(report.metrics().stage().rail().is_none());
        }
        let hash_hidden = PixelChecksum::new(&buf).value();
        let hidden_mid_right = buf[180 * 640 + 490];
        let hidden_edge_right = buf[180 * 640 + 639];

        let peeking = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::new(
                NavFocus::Typing,
                telemetry,
                RailView::new(None, true),
                PowerModalState::Closed,
            ),
            DesktopTheme::for_mode(ThemeMode::Light),
            None,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let _ = compositor.render(&peeking, &mut fb);
        }
        let hash_peeking = PixelChecksum::new(&buf).value();
        assert_ne!(hash_hidden, hash_peeking);
        // Subtle peek only enters slightly from the right edge; full-rail interior stays untouched.
        assert_eq!(buf[180 * 640 + 490], hidden_mid_right);
        assert_ne!(buf[180 * 640 + 639], hidden_edge_right);

        let half_peek = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::new(
                NavFocus::Typing,
                telemetry,
                RailView::with_peek_percent(None, 50),
                PowerModalState::Closed,
            ),
            DesktopTheme::for_mode(ThemeMode::Light),
            None,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let _ = compositor.render(&half_peek, &mut fb);
        }
        assert_ne!(PixelChecksum::new(&buf).value(), hash_peeking);
    }

    #[test]
    fn status_pill_paints_settings_and_power_icons_and_power_modal_renders_centered() {
        let mut ws = Workspace::new();
        ws.open_task(
            TaskKind::Spreadsheet,
            "Budget Q4",
            "Monthly expenses",
            TaskStatus::Idle,
            true,
        )
        .unwrap();

        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let telemetry = StatusTelemetry::new("10:00", "WED 09 DEC", true, 100);
        let proposals = Intents::new().resolve("");
        let compositor = DesktopCompositor::new();
        let mut buf = [0u32; 640 * 360];

        let closed_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );
        let (settings_rect, power_rect, modal_rect) = {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let report = compositor.render(&closed_scene, &mut fb);
            let pill_geom = report.metrics().pill().expect("pill");
            let settings_rect = pill_geom.settings_button().expect("settings button");
            let power_rect = pill_geom.power_button().expect("power button");
            let has_ink = |r: Rect| {
                (r.y()..r.bottom())
                    .any(|y| (r.x()..r.right()).any(|x| fb.get_pixel(x, y) == theme.text_soft))
            };
            assert!(has_ink(settings_rect), "Settings gear glyph must paint ink");
            assert!(has_ink(power_rect), "Power glyph must paint ink");
            (
                settings_rect,
                power_rect,
                report.metrics().overlays().power_modal(),
            )
        };
        let hash_closed = PixelChecksum::new(&buf).value();
        assert!(settings_rect.right() <= power_rect.x());

        let open_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::new(
                NavFocus::Typing,
                telemetry,
                RailView::new(None, false),
                PowerModalState::Open { selected: 2 },
            ),
            theme,
            None,
        );
        let (border_pixel, shutdown_fill, power_icon_active) = {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let report = compositor.render(&open_scene, &mut fb);
            let shutdown_row = report
                .metrics()
                .power_modal_option_rect(2)
                .expect("shutdown row");
            let active_power_ink = (power_rect.y()..power_rect.bottom()).any(|y| {
                (power_rect.x()..power_rect.right()).any(|x| fb.get_pixel(x, y) == theme.accent)
            });
            (
                fb.get_pixel(modal_rect.x(), modal_rect.y()),
                fb.get_pixel(shutdown_row.x() + 2, shutdown_row.y() + 2),
                active_power_ink,
            )
        };
        let hash_open = PixelChecksum::new(&buf).value();

        assert_eq!(border_pixel, theme.accent);
        assert_eq!(shutdown_fill, theme.err);
        assert!(
            power_icon_active,
            "Power icon must highlight when modal is open"
        );
        assert_ne!(hash_closed, hash_open);
    }

    #[test]
    fn status_pill_paints_wifi_battery_icons_and_keyboard_focus_highlight() {
        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "Notes", "Draft", TaskStatus::Idle, true)
            .unwrap();

        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let proposals = Intents::new().resolve("");
        let compositor = DesktopCompositor::new();
        let mut buf = [0u32; 640 * 360];

        let low_battery_telemetry = StatusTelemetry::new("10:00", "WED 09 DEC", true, 15);
        let focused_settings_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::basic(NavFocus::NavStatus, low_battery_telemetry)
                .with_pill_action(crate::scene::StatusPillAction::Settings),
            theme,
            None,
        );
        let (has_wifi_ok, has_low_bat_err, settings_focused_accent, power_unfocused) = {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let report = compositor.render(&focused_settings_scene, &mut fb);
            let pill_geom = report.metrics().pill().expect("pill");
            let pill = pill_geom.bounds();
            let kbd_rect = pill_geom.keyboard_button().expect("keyboard button");
            let settings_rect = pill_geom.settings_button().expect("settings button");
            let power_rect = pill_geom.power_button().expect("power button");
            let wifi_region = Rect::new(
                pill.right().saturating_sub(124),
                pill.y(),
                16,
                pill.height(),
            );
            let bat_region = Rect::new(
                pill.right().saturating_sub(104),
                pill.y(),
                20,
                pill.height(),
            );
            let has_color = |r: Rect, color: crate::surface::Color| {
                (r.y()..r.bottom()).any(|y| (r.x()..r.right()).any(|x| fb.get_pixel(x, y) == color))
            };
            assert!(
                has_color(kbd_rect, theme.text_soft),
                "Keyboard layout trigger must paint US/DE ink"
            );
            (
                has_color(wifi_region, theme.ok),
                has_color(bat_region, theme.err),
                has_color(settings_rect.inset(4), theme.accent),
                !has_color(power_rect.inset(4), theme.accent),
            )
        };
        assert!(has_wifi_ok, "Wi-Fi icon must paint connected ink");
        assert!(has_low_bat_err, "Low battery icon must paint warning fill");
        assert!(
            settings_focused_accent,
            "Settings trigger must highlight with accent in NavStatus"
        );
        assert!(
            power_unfocused,
            "Unselected Power trigger must not highlight with accent"
        );
    }

    #[test]
    fn search_bar_renders_sharp_corners_and_extends_to_left_screen_edge() {
        let ws = Workspace::new();
        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let telemetry = StatusTelemetry::new("10:00", "WED 09 DEC", true, 100);
        let proposals = Intents::new().resolve("");
        let compositor = DesktopCompositor::new();
        let mut buf = [0u32; 640 * 360];

        let scene = DesktopScene::new(
            &ws,
            IntentOverlay::new(proposals, "", SearchVisibility::Open, 0),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );
        let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
        let report = compositor.render(&scene, &mut fb);
        let bar = report.metrics().search_bar().expect("search bar");

        assert_eq!(bar.x(), 0, "stacked search bar must reach left screen edge");
        assert_eq!(fb.get_pixel(bar.x(), bar.y()), theme.accent);
        assert_eq!(fb.get_pixel(bar.right() - 1, bar.y()), theme.accent);
        assert_eq!(fb.get_pixel(bar.x(), bar.bottom() - 1), theme.accent);
        assert_eq!(
            fb.get_pixel(bar.right() - 1, bar.bottom() - 1),
            theme.accent
        );
    }

    #[test]
    fn status_pill_renders_sharp_corners_and_extends_to_left_screen_edge() {
        let ws = Workspace::new();
        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let telemetry = StatusTelemetry::new("10:00", "WED 09 DEC", true, 100);
        let proposals = Intents::new().resolve("");
        let compositor = DesktopCompositor::new();
        let mut buf = [0u32; 640 * 360];

        let scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::basic(NavFocus::NavStatus, telemetry)
                .with_pill_action(crate::scene::StatusPillAction::Settings),
            theme,
            None,
        );
        let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
        let report = compositor.render(&scene, &mut fb);
        let pill_geom = report.metrics().pill().expect("status pill");
        let pill = pill_geom.bounds();
        let settings_rect = pill_geom.settings_button().expect("settings button");

        assert_eq!(pill.x(), 0, "status bar must reach left screen edge");
        assert_eq!(fb.get_pixel(pill.x(), pill.y()), theme.accent);
        assert_eq!(fb.get_pixel(pill.right() - 1, pill.y()), theme.accent);
        assert_eq!(fb.get_pixel(pill.x(), pill.bottom() - 1), theme.accent);
        assert_eq!(
            fb.get_pixel(pill.right() - 1, pill.bottom() - 1),
            theme.accent
        );
        assert_eq!(
            fb.get_pixel(settings_rect.x(), settings_rect.y()),
            theme.accent
        );
        assert_eq!(
            fb.get_pixel(settings_rect.right() - 1, settings_rect.bottom() - 1),
            theme.accent
        );
    }

    #[test]
    fn task_card_paints_bottom_right_resize_triangle_corner() {
        let mut ws = Workspace::new();
        ws.open_task(
            TaskKind::Note,
            "Notes",
            "Resizable card",
            TaskStatus::Idle,
            true,
        )
        .unwrap();

        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let telemetry = StatusTelemetry::new("10:00", "WED 09 DEC", true, 100);
        let proposals = Intents::new().resolve("");
        let compositor = DesktopCompositor::new();
        let mut buf = [0u32; 640 * 360];

        let scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );
        let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
        let report = compositor.render(&scene, &mut fb);
        let card = report.metrics().stage().primary_card();

        // Bottom-right interior corner (1px inside the sharp border) is filled by the triangle.
        assert_eq!(
            fb.get_pixel(card.right() - 2, card.bottom() - 2),
            theme.accent
        );
        // Upper-left pixel of the same corner square stays card background (forming a triangle).
        assert_eq!(
            fb.get_pixel(card.right() - 12, card.bottom() - 12),
            theme.card_bg
        );
    }

    #[test]
    fn high_contrast_and_text_scale_render_thick_focus_ring_and_distinct_native_snapshots() {
        use crate::theme::{TextScale, VisualPreferences};
        use crate::{UiFrame, UiNode, UiTree};

        let mut ws = Workspace::new();
        let id = ws
            .open_task(
                TaskKind::Settings,
                "System Settings",
                "Accessibility",
                TaskStatus::Idle,
                true,
            )
            .unwrap();
        let tree = UiTree::empty()
            .with(0, UiNode::heading("ACCESSIBILITY").unwrap())
            .unwrap()
            .with(0, UiNode::text("LARGE TEXT MODE").unwrap())
            .unwrap();
        let ui = UiFrame::new(id, Ok(&tree));
        let telemetry = StatusTelemetry::new("10:00", "WED 09 DEC", true, 100);
        let proposals = Intents::new().resolve("");
        let compositor = DesktopCompositor::new();

        let mut buf_std = [0u32; 640 * 360];
        let std_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::basic(NavFocus::Typing, telemetry),
            VisualPreferences::standard().resolved_theme(),
            Some(ui),
        );
        let mut fb_std = SliceFramebuffer::new(&mut buf_std, 640, 360).unwrap();
        let _ = compositor.render(&std_scene, &mut fb_std);
        let hash_std = PixelChecksum::new(&buf_std).value();

        let mut buf_acc = [0u32; 640 * 360];
        let acc_theme =
            VisualPreferences::new(ThemeMode::HighContrast, TextScale::ExtraLarge).resolved_theme();
        let acc_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::basic(NavFocus::Typing, telemetry),
            acc_theme,
            Some(ui),
        );
        let mut fb_acc = SliceFramebuffer::new(&mut buf_acc, 640, 360).unwrap();
        let report = compositor.render(&acc_scene, &mut fb_acc);
        let card = report.metrics().stage().primary_card();
        // 3px thick yellow High-Contrast focus ring at ExtraLarge text scale.
        assert_eq!(fb_acc.get_pixel(card.x(), card.y()), acc_theme.accent);
        assert_eq!(
            fb_acc.get_pixel(card.x() + 1, card.y() + 1),
            acc_theme.accent
        );
        assert_eq!(
            fb_acc.get_pixel(card.x() + 2, card.y() + 2),
            acc_theme.accent
        );
        // Top apex of the bottom-right resize triangle must remain intact (not clipped by UiTreeLayer).
        let apex_x = card.right() - 2;
        let apex_y = card.bottom() - 1 - (crate::scene::RESIZE_GRIP_SIZE - 2);
        assert_eq!(fb_acc.get_pixel(apex_x, apex_y), acc_theme.accent);
        let hash_acc = PixelChecksum::new(&buf_acc).value();
        assert_ne!(hash_std, hash_acc);
    }

    #[test]
    fn intent_proposals_panel_is_sharp_cornered_and_docked_beneath_search_bar() {
        let ws = Workspace::new();
        let telemetry = StatusTelemetry::new("10:00", "WED 09 DEC", true, 100);
        let proposals = Intents::new().resolve("rechner");
        let theme = DesktopTheme::calm_light();
        let scene = DesktopScene::new(
            &ws,
            IntentOverlay::new(proposals, "rechner", SearchVisibility::Open, 0),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );
        let mut buf = [0u32; 640 * 360];
        let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
        let report = DesktopCompositor::new().render(&scene, &mut fb);

        let bar = report.metrics().search_bar().expect("search bar visible");
        let panel = report.metrics().overlays().intent_panel();
        assert_eq!(panel.x(), bar.x());
        assert_eq!(panel.width(), bar.width());
        assert_eq!(panel.y(), bar.bottom() - 1);

        // Sharp-cornered border paints exact outer corner pixels with accent color.
        assert_eq!(fb.get_pixel(panel.x(), panel.y()), theme.accent);
        assert_eq!(fb.get_pixel(panel.right() - 1, panel.y()), theme.accent);
        assert_eq!(fb.get_pixel(panel.x(), panel.bottom() - 1), theme.accent);
        assert_eq!(
            fb.get_pixel(panel.right() - 1, panel.bottom() - 1),
            theme.accent
        );
    }

    #[test]
    fn shortcut_popup_layer_and_intent_shortcut_badge_paint_distinct_frames() {
        use badger_intent::{
            AppCommandLookup, AppCommandSpec, FakeIntentLookup, IntentLookup, ProposalList,
        };

        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "Notes", "Hello", TaskStatus::Idle, true)
            .unwrap();
        let telemetry = StatusTelemetry::new("10:00", "WED 09 DEC", true, 90);
        let theme = DesktopTheme::calm_light();

        // 1. ShortcutPopupLayer open vs closed changes rendered pixels.
        let closed_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(ProposalList::empty()),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );
        let open_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(ProposalList::empty()),
            Chrome::basic(NavFocus::Typing, telemetry).with_shortcut_popup(
                crate::scene::ShortcutPopupState::open(NavFocus::NavStatus.shortcut_sheet()),
            ),
            theme,
            None,
        );
        let mut buf_a = [0u32; 640 * 360];
        let mut fb_a = SliceFramebuffer::new(&mut buf_a, 640, 360).unwrap();
        DesktopCompositor::new().render(&closed_scene, &mut fb_a);

        let mut buf_b = [0u32; 640 * 360];
        let mut fb_b = SliceFramebuffer::new(&mut buf_b, 640, 360).unwrap();
        DesktopCompositor::new().render(&open_scene, &mut fb_b);
        assert_ne!(buf_a, buf_b);

        // 2. IntentOverlayLayer paints right-aligned shortcut badge for AppCommand proposals.
        const WITH_BADGE: [AppCommandSpec; 1] = [AppCommandSpec::new(1, "Undo", "undo", "U")];
        const NO_BADGE: [AppCommandSpec; 1] = [AppCommandSpec::new(1, "Undo", "undo", "")];
        let p_with =
            AppCommandLookup::new(FakeIntentLookup::new(ProposalList::empty()), 1, &WITH_BADGE)
                .resolve("undo");
        let p_without =
            AppCommandLookup::new(FakeIntentLookup::new(ProposalList::empty()), 1, &NO_BADGE)
                .resolve("undo");

        let s_with = DesktopScene::new(
            &ws,
            IntentOverlay::new(p_with, "undo", SearchVisibility::Open, 0),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );
        let s_without = DesktopScene::new(
            &ws,
            IntentOverlay::new(p_without, "undo", SearchVisibility::Open, 0),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );
        let mut fb_c = SliceFramebuffer::new(&mut buf_a, 640, 360).unwrap();
        DesktopCompositor::new().render(&s_with, &mut fb_c);
        let mut fb_d = SliceFramebuffer::new(&mut buf_b, 640, 360).unwrap();
        DesktopCompositor::new().render(&s_without, &mut fb_d);
        assert_ne!(buf_a, buf_b);

        // 3. Font-measured ShortcutPopupCard scales cleanly at ExtraLarge with German labels.
        let de_strings = crate::scene::DesktopStrings::german();
        let xl_theme = crate::theme::VisualPreferences::new(
            ThemeMode::Light,
            crate::theme::TextScale::ExtraLarge,
        )
        .resolved_theme();
        let xl_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(ProposalList::empty()),
            Chrome::basic(NavFocus::Typing, telemetry)
                .with_shortcut_popup(crate::scene::ShortcutPopupState::open(
                    NavFocus::NavStatus.shortcut_sheet_in(de_strings),
                ))
                .with_strings(de_strings),
            xl_theme,
            None,
        );
        let mut fb_xl = SliceFramebuffer::new(&mut buf_b, 640, 360).unwrap();
        let xl_report = DesktopCompositor::new().render(&xl_scene, &mut fb_xl);
        assert!(xl_report.dirty().is_some());
        assert_ne!(buf_a, buf_b);
    }

    #[test]
    fn search_bar_renders_distinct_command_badge_and_localized_placeholder() {
        use badger_intent::{
            ContentCommands, FakePromptGrammar, IntentPrompt, NoCommands, PromptCommandKind,
            ProposalList,
        };

        let ws = Workspace::new();
        let telemetry = StatusTelemetry::new("14:32", "TUE 08 DEC", true, 92);
        let theme = DesktopTheme::calm_light();

        // 1. Same raw input renders differently when recognized as a command badge vs plain text.
        let commands = ContentCommands::new();
        let command_prompt = IntentPrompt::recognize("title Einkaufsliste", &commands);
        let plain_prompt = IntentPrompt::recognize("title Einkaufsliste", &NoCommands);
        assert!(command_prompt.command().is_some());
        assert!(plain_prompt.command().is_none());

        let cmd_scene = DesktopScene::new(
            &ws,
            IntentOverlay::with_prompt(
                ProposalList::empty(),
                command_prompt,
                SearchVisibility::Open,
                0,
            ),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );
        let plain_scene = DesktopScene::new(
            &ws,
            IntentOverlay::with_prompt(
                ProposalList::empty(),
                plain_prompt,
                SearchVisibility::Open,
                0,
            ),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );

        let mut buf_cmd = [0u32; 640 * 360];
        let mut fb_cmd = SliceFramebuffer::new(&mut buf_cmd, 640, 360).unwrap();
        let report = DesktopCompositor::new().render(&cmd_scene, &mut fb_cmd);
        let bar = report.metrics().search_bar().expect("search bar visible");

        let mut buf_plain = [0u32; 640 * 360];
        let mut fb_plain = SliceFramebuffer::new(&mut buf_plain, 640, 360).unwrap();
        DesktopCompositor::new().render(&plain_scene, &mut fb_plain);

        // Command badge draws accented border/fill inside the search bar, distinct from plain text.
        assert_ne!(buf_cmd, buf_plain);
        let accent_px = theme.accent.raw();
        let mut interior_accent_pixels = 0usize;
        for y in (bar.y() + 2)..bar.bottom().saturating_sub(2) {
            for x in (bar.x() + 2)..(bar.x() + 64).min(bar.right().saturating_sub(2)) {
                if buf_cmd[(y * 640 + x) as usize] == accent_px {
                    interior_accent_pixels += 1;
                }
            }
        }
        assert!(
            interior_accent_pixels > 20,
            "expected accented command badge pixels inside search bar, got {interior_accent_pixels}"
        );

        // 2. Empty argument after a recognized command paints a localized parameter placeholder
        //    (verified via FakePromptGrammar so compositor stays decoupled from command names).
        let fake = FakePromptGrammar::new(PromptCommandKind::Rename, "export");
        let empty_arg_prompt = IntentPrompt::recognize("export ", &fake);
        let de_scene = DesktopScene::new(
            &ws,
            IntentOverlay::with_prompt(
                ProposalList::empty(),
                empty_arg_prompt,
                SearchVisibility::Open,
                0,
            ),
            Chrome::basic(NavFocus::Typing, telemetry)
                .with_strings(crate::scene::DesktopStrings::german()),
            theme,
            None,
        );
        let en_scene = DesktopScene::new(
            &ws,
            IntentOverlay::with_prompt(
                ProposalList::empty(),
                empty_arg_prompt,
                SearchVisibility::Open,
                0,
            ),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );
        let mut fb_de = SliceFramebuffer::new(&mut buf_cmd, 640, 360).unwrap();
        DesktopCompositor::new().render(&de_scene, &mut fb_de);
        let mut fb_en = SliceFramebuffer::new(&mut buf_plain, 640, 360).unwrap();
        DesktopCompositor::new().render(&en_scene, &mut fb_en);
        assert_ne!(buf_cmd, buf_plain);
    }

    #[test]
    fn error_modal_layer_paints_centered_err_bordered_card_in_en_and_de() {
        use crate::scene::{DesktopStrings, ErrorModalState, ErrorNoticeKind};

        let ws = Workspace::new();
        let telemetry = StatusTelemetry::new("14:32", "TUE 08 DEC", true, 92);
        let theme = DesktopTheme::calm_light();

        let closed_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(badger_intent::ProposalList::empty()),
            Chrome::basic(NavFocus::Typing, telemetry),
            theme,
            None,
        );
        let en_error = DesktopScene::new(
            &ws,
            IntentOverlay::closed(badger_intent::ProposalList::empty()),
            Chrome::basic(NavFocus::Typing, telemetry)
                .with_error_modal(ErrorModalState::open(ErrorNoticeKind::StorageFull)),
            theme,
            None,
        );
        let de_error = DesktopScene::new(
            &ws,
            IntentOverlay::closed(badger_intent::ProposalList::empty()),
            Chrome::basic(NavFocus::Typing, telemetry)
                .with_error_modal(ErrorModalState::open(ErrorNoticeKind::StorageFull))
                .with_strings(DesktopStrings::german()),
            theme,
            None,
        );

        let mut buf_a = [0u32; 480 * 320];
        let mut fb_closed = SliceFramebuffer::new(&mut buf_a, 480, 320).unwrap();
        DesktopCompositor::new().render(&closed_scene, &mut fb_closed);

        let mut buf_b = [0u32; 480 * 320];
        let mut fb_en = SliceFramebuffer::new(&mut buf_b, 480, 320).unwrap();
        DesktopCompositor::new().render(&en_error, &mut fb_en);

        assert_ne!(buf_a, buf_b);
        let err_px = theme.err.raw();
        assert!(
            buf_b.iter().filter(|&&px| px == err_px).count() > 200,
            "expected centered ErrorModalCard red border and tag pixels"
        );

        // Re-render German error modal into `buf_a` and assert localized pixels differ from EN.
        let mut fb_de = SliceFramebuffer::new(&mut buf_a, 480, 320).unwrap();
        DesktopCompositor::new().render(&de_error, &mut fb_de);
        assert_ne!(buf_a, buf_b);
    }

    #[test]
    fn status_pill_without_date_leaves_slot_next_to_clock_clear_and_keeps_keyboard_trigger() {
        use crate::scene::DesktopStrings;

        let ws = Workspace::new();
        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let telemetry = StatusTelemetry::without_date("14:32", true, 90);
        let scene_us = DesktopScene::new(
            &ws,
            IntentOverlay::closed(badger_intent::ProposalList::empty()),
            Chrome::basic(NavFocus::Typing, telemetry)
                .with_strings(DesktopStrings::german())
                .with_keyboard_code("US"),
            theme,
            None,
        );
        let scene_de = DesktopScene::new(
            &ws,
            IntentOverlay::closed(badger_intent::ProposalList::empty()),
            Chrome::basic(NavFocus::Typing, telemetry)
                .with_strings(DesktopStrings::german())
                .with_keyboard_code("DE"),
            theme,
            None,
        );
        let mut buf = [0u32; 640 * 360];
        let (has_clock, has_next_to_clock, has_kbd) = {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let report = DesktopCompositor::new().render(&scene_us, &mut fb);
            let pill_geom = report.metrics().pill().expect("status pill");
            let pill = pill_geom.bounds();
            let kbd_rect = pill_geom.keyboard_button().expect("keyboard button");
            let has_color = |r: Rect, color: crate::surface::Color| {
                (r.y()..r.bottom()).any(|y| (r.x()..r.right()).any(|x| fb.get_pixel(x, y) == color))
            };
            let clock_slot = Rect::new(pill.x() + 10, pill.y() + 4, 34, pill.height() - 8);
            let next_to_clock_slot = Rect::new(pill.x() + 46, pill.y() + 4, 60, pill.height() - 8);
            (
                has_color(clock_slot, theme.text),
                has_color(next_to_clock_slot, theme.text_soft),
                has_color(kbd_rect, theme.text_soft),
            )
        };
        let hash_us = PixelChecksum::new(&buf).value();
        {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            DesktopCompositor::new().render(&scene_de, &mut fb);
        }
        let hash_de = PixelChecksum::new(&buf).value();

        assert!(
            has_clock,
            "clock ink must render on the left of the status bar"
        );
        assert!(
            !has_next_to_clock,
            "no duplicate keyboard/date ink should render next to the clock"
        );
        assert!(
            has_kbd,
            "single interactive keyboard layout trigger must remain visible in action cluster"
        );
        assert_ne!(
            hash_us, hash_de,
            "keyboard layout badge pixels must reflect US vs DE independently of UI language"
        );
    }

    #[test]
    fn status_pill_renders_graphical_volume_bar_and_mute_state() {
        use badger_intent::ProposalList;

        let ws = Workspace::new();
        let theme = DesktopTheme::calm_light();
        let render = |audio: (u8, bool)| -> u64 {
            let telemetry =
                StatusTelemetry::without_date("14:32", true, 90).with_audio(audio.0, audio.1);
            let scene = DesktopScene::new(
                &ws,
                IntentOverlay::new(ProposalList::empty(), "", SearchVisibility::Closed, 0),
                Chrome::new(
                    NavFocus::Typing,
                    telemetry,
                    RailView::new(None, false),
                    PowerModalState::Closed,
                ),
                theme,
                None,
            );
            let mut buf = [0u32; 640 * 360];
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            DesktopCompositor::new().render(&scene, &mut fb);
            PixelChecksum::new(&buf).value()
        };

        let hash_75 = render((75, false));
        let hash_30 = render((30, false));
        let hash_muted = render((30, true));
        assert_ne!(
            hash_75, hash_30,
            "graphical volume bar pixels must reflect volume percentage changes"
        );
        assert_ne!(
            hash_30, hash_muted,
            "graphical volume indicator must visually distinguish muted from active audio"
        );
    }

    #[test]
    fn text_scale_scales_all_desktop_chrome_layers_and_metrics_globally() {
        use crate::theme::{TextScale, VisualPreferences};

        const W: u32 = 960;
        const H: u32 = 480;
        let mut ws = Workspace::new();
        let task_id = ws
            .open_task(
                TaskKind::Settings,
                "Settings",
                "Display",
                TaskStatus::Idle,
                true,
            )
            .unwrap();
        let telemetry = StatusTelemetry::new("14:32", "TUE 08 DEC", true, 88);
        let proposals = Intents::new().resolve("calc");
        let compositor = DesktopCompositor::new();

        let render_scale = |scale: TextScale| -> (RenderReport, u64) {
            let theme = VisualPreferences::new(ThemeMode::Light, scale).resolved_theme();
            let scene = DesktopScene::new(
                &ws,
                IntentOverlay::new(proposals, "calc", SearchVisibility::Open, 0),
                Chrome::new(
                    NavFocus::Typing,
                    telemetry,
                    RailView::new(None, false),
                    PowerModalState::Open { selected: 0 },
                ),
                theme,
                None,
            );
            let mut buf = [0u32; (W as usize) * (H as usize)];
            let mut fb = SliceFramebuffer::new(&mut buf, W, H).unwrap();
            let report = compositor.render(&scene, &mut fb);
            (report, PixelChecksum::new(&buf).value())
        };

        let (std_rep, std_hash) = render_scale(TextScale::Standard);
        let (lg_rep, lg_hash) = render_scale(TextScale::Large);
        let (xl_rep, xl_hash) = render_scale(TextScale::ExtraLarge);

        assert_ne!(std_hash, lg_hash);
        assert_ne!(lg_hash, xl_hash);

        let std_m = std_rep.metrics();
        let lg_m = lg_rep.metrics();
        let xl_m = xl_rep.metrics();

        // Status pill height & interactive buttons scale monotonically across Standard -> Large -> ExtraLarge.
        let std_pill = std_m.pill().expect("std pill");
        let lg_pill = lg_m.pill().expect("lg pill");
        let xl_pill = xl_m.pill().expect("xl pill");
        assert!(std_pill.bounds().height() < lg_pill.bounds().height());
        assert!(lg_pill.bounds().height() < xl_pill.bounds().height());
        assert!(
            std_pill.settings_button().unwrap().width()
                < lg_pill.settings_button().unwrap().width()
        );
        assert!(
            lg_pill.settings_button().unwrap().width() < xl_pill.settings_button().unwrap().width()
        );

        // Search bar, intent dropdown, bottom command bar, card header, and Power modal all grow.
        assert!(std_m.search_bar().unwrap().height() < lg_m.search_bar().unwrap().height());
        assert!(lg_m.search_bar().unwrap().height() < xl_m.search_bar().unwrap().height());
        assert!(std_m.overlays().intent_panel().height() < lg_m.overlays().intent_panel().height());
        assert!(
            std_m.overlays().command_bar().unwrap().height()
                < lg_m.overlays().command_bar().unwrap().height()
        );
        assert!(
            lg_m.overlays().command_bar().unwrap().height()
                < xl_m.overlays().command_bar().unwrap().height()
        );
        assert!(std_m.overlays().power_modal().height() < lg_m.overlays().power_modal().height());
        assert!(lg_m.overlays().power_modal().height() < xl_m.overlays().power_modal().height());

        let std_hdr = CardBody::header_for_task(&ws, std_m, task_id).expect("std header");
        let lg_hdr = CardBody::header_for_task(&ws, lg_m, task_id).expect("lg header");
        let xl_hdr = CardBody::header_for_task(&ws, xl_m, task_id).expect("xl header");
        assert!(std_hdr.height() < lg_hdr.height());
        assert!(lg_hdr.height() < xl_hdr.height());
    }
}
