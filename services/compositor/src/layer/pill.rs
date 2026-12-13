//! Floating top-left frosted status pill (`clock`, `date`, Wi-Fi/battery indicators, `⚙`
//! Settings trigger, and `⏻` Power trigger) composed from immutable [`Drawable`] glyphs.

use super::cards::{FilledBox, SharpBordered};
use super::RenderLayer;
use crate::font::{BitmapFont, FilledDisc};
use crate::scene::{DesktopLayoutMetrics, DesktopScene, NavFocus, PillGeometry, StatusPillAction};
use crate::surface::{ClippedFramebuffer, Color, Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;

/// Immutable [`Drawable`] glyph rendering a crisp pixel-art Wi-Fi signal fan centered in `rect`.
#[derive(Clone, Copy)]
struct WifiGlyph {
    rect: Rect,
    ink: Color,
}

impl WifiGlyph {
    const fn new(rect: Rect, ink: Color) -> Self {
        Self { rect, ink }
    }
}

impl Drawable for WifiGlyph {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let cx = self.rect.x().saturating_add(self.rect.width() / 2);
        let top = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(9) / 2);
        // Outer arc
        fb.fill_rect(Rect::new(cx.saturating_sub(3), top, 7, 1), self.ink);
        fb.fill_rect(
            Rect::new(cx.saturating_sub(5), top.saturating_add(1), 2, 1),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_add(4), top.saturating_add(1), 2, 1),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_sub(6), top.saturating_add(2), 1, 1),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_add(6), top.saturating_add(2), 1, 1),
            self.ink,
        );
        // Middle arc
        fb.fill_rect(
            Rect::new(cx.saturating_sub(2), top.saturating_add(3), 5, 1),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_sub(4), top.saturating_add(4), 2, 1),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_add(3), top.saturating_add(4), 2, 1),
            self.ink,
        );
        // Signal origin dot
        fb.fill_rect(
            Rect::new(cx.saturating_sub(1), top.saturating_add(6), 3, 2),
            self.ink,
        );
    }
}

/// Immutable [`Drawable`] glyph rendering a crisp pixel-art battery outline, terminal nub, and
/// charge fill bar proportional to `percent`.
#[derive(Clone, Copy)]
struct BatteryGlyph {
    rect: Rect,
    percent: u8,
    outline: Color,
    fill: Color,
}

impl BatteryGlyph {
    const fn new(rect: Rect, percent: u8, outline: Color, fill: Color) -> Self {
        Self {
            rect,
            percent,
            outline,
            fill,
        }
    }
}

impl Drawable for BatteryGlyph {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let x = self.rect.x();
        let y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(10) / 2);
        let body_w = 15u32;
        let body_h = 10u32;
        // Battery body outline
        fb.fill_rect(Rect::new(x, y, body_w, 1), self.outline);
        fb.fill_rect(
            Rect::new(x, y.saturating_add(body_h - 1), body_w, 1),
            self.outline,
        );
        fb.fill_rect(Rect::new(x, y, 1, body_h), self.outline);
        fb.fill_rect(
            Rect::new(x.saturating_add(body_w - 1), y, 1, body_h),
            self.outline,
        );
        // Positive terminal nub on the right
        fb.fill_rect(
            Rect::new(x.saturating_add(body_w), y.saturating_add(3), 2, 4),
            self.outline,
        );
        // Proportional charge fill bar (inner 11x6 area)
        let pct = u32::from(self.percent.min(100));
        let inner_w = 11u32;
        let fill_w = if pct == 0 {
            0
        } else {
            ((pct.saturating_mul(inner_w).saturating_add(50)) / 100).clamp(1, inner_w)
        };
        if fill_w > 0 {
            fb.fill_rect(
                Rect::new(x.saturating_add(2), y.saturating_add(2), fill_w, 6),
                self.fill,
            );
        }
    }
}

/// Immutable [`Drawable`] glyph rendering a crisp pixel-art Settings gear (`⚙`) centered in `rect`.
#[derive(Clone, Copy)]
struct SettingsGearGlyph {
    rect: Rect,
    ink: Color,
    cutout: Color,
}

impl SettingsGearGlyph {
    const fn new(rect: Rect, ink: Color, cutout: Color) -> Self {
        Self { rect, ink, cutout }
    }
}

impl Drawable for SettingsGearGlyph {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let cx = self.rect.x().saturating_add(self.rect.width() / 2);
        let cy = self.rect.y().saturating_add(self.rect.height() / 2);
        fb.fill_rect(
            Rect::new(cx.saturating_sub(1), cy.saturating_sub(6), 3, 2),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_sub(1), cy.saturating_add(5), 3, 2),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_sub(6), cy.saturating_sub(1), 2, 3),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_add(5), cy.saturating_sub(1), 2, 3),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_sub(5), cy.saturating_sub(5), 2, 2),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_add(4), cy.saturating_sub(5), 2, 2),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_sub(5), cy.saturating_add(4), 2, 2),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_add(4), cy.saturating_add(4), 2, 2),
            self.ink,
        );
        FilledDisc::new(cx, cy, 4, self.ink).draw(fb);
        FilledDisc::new(cx, cy, 2, self.cutout).draw(fb);
    }
}

/// Immutable [`Drawable`] glyph rendering a crisp pixel-art Power symbol (`⏻`) centered in `rect`.
#[derive(Clone, Copy)]
pub(super) struct PowerGlyph {
    rect: Rect,
    ink: Color,
    cutout: Color,
}

impl PowerGlyph {
    pub(super) const fn new(rect: Rect, ink: Color, cutout: Color) -> Self {
        Self { rect, ink, cutout }
    }
}

impl Drawable for PowerGlyph {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let cx = self.rect.x().saturating_add(self.rect.width() / 2);
        let cy = self.rect.y().saturating_add(self.rect.height() / 2);
        FilledDisc::new(cx, cy.saturating_add(1), 5, self.ink).draw(fb);
        FilledDisc::new(cx, cy.saturating_add(1), 3, self.cutout).draw(fb);
        fb.fill_rect(
            Rect::new(cx.saturating_sub(2), cy.saturating_sub(5), 5, 4),
            self.cutout,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_sub(1), cy.saturating_sub(5), 2, 6),
            self.ink,
        );
    }
}

/// [`Drawable`] decorator painting a sharp-cornered keyboard-focus frame around a status-pill
/// trigger before delegating glyph rendering to `origin`.
#[derive(Clone, Copy)]
struct FocusedPillTrigger<D> {
    origin: D,
    rect: Rect,
    theme: DesktopTheme,
}

impl<D> FocusedPillTrigger<D> {
    const fn new(origin: D, rect: Rect, theme: DesktopTheme) -> Self {
        Self {
            origin,
            rect,
            theme,
        }
    }
}

impl<D: Drawable> Drawable for FocusedPillTrigger<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        SharpBordered::new(
            FilledBox::new(self.rect, self.theme.accent_soft),
            self.rect,
            self.theme.accent,
        )
        .draw(fb);
        self.origin.draw(fb);
    }
}

/// Immutable [`Drawable`] cluster painting the status-pill Wi-Fi and battery icons.
#[derive(Clone, Copy)]
struct PillTelemetryCluster<'a> {
    geom: PillGeometry,
    telemetry: crate::scene::StatusTelemetry<'a>,
    theme: DesktopTheme,
}

impl<'a> PillTelemetryCluster<'a> {
    const fn new(
        geom: PillGeometry,
        telemetry: crate::scene::StatusTelemetry<'a>,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            telemetry,
            theme,
        }
    }
}

impl Drawable for PillTelemetryCluster<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let pill = self.geom.bounds();
        let wifi_col = if self.telemetry.wifi_connected() {
            self.theme.ok
        } else {
            self.theme.text_muted
        };
        let bat_low = self.telemetry.battery_percent() <= 20;
        let bat_fill = if bat_low {
            self.theme.err
        } else {
            self.theme.ok
        };
        let bat_outline = if bat_low {
            self.theme.err
        } else {
            self.theme.text_soft
        };
        let icon_y = pill
            .y()
            .saturating_add(pill.height().saturating_sub(12) / 2);
        let has_actions =
            self.geom.settings_button().is_some() && self.geom.power_button().is_some();
        let (wifi_x, bat_x) = if has_actions {
            (
                pill.right().saturating_sub(94),
                pill.right().saturating_sub(74),
            )
        } else {
            (
                pill.right().saturating_sub(42),
                pill.right().saturating_sub(22),
            )
        };
        WifiGlyph::new(Rect::new(wifi_x, icon_y, 13, 12), wifi_col).draw(fb);
        BatteryGlyph::new(
            Rect::new(bat_x, icon_y, 17, 12),
            self.telemetry.battery_percent(),
            bat_outline,
            bat_fill,
        )
        .draw(fb);
    }
}

/// Immutable [`Drawable`] cluster painting the status-pill divider, `⚙` Settings trigger,
/// and `⏻` Power trigger (with [`FocusedPillTrigger`] decorator when `focused_action` is `Some`).
#[derive(Clone, Copy)]
struct PillActionCluster {
    geom: PillGeometry,
    focused_action: Option<StatusPillAction>,
    power_active: bool,
    theme: DesktopTheme,
}

impl PillActionCluster {
    const fn new(
        geom: PillGeometry,
        focused_action: Option<StatusPillAction>,
        power_active: bool,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            focused_action,
            power_active,
            theme,
        }
    }
}

impl Drawable for PillActionCluster {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (Some(settings_rect), Some(power_rect)) =
            (self.geom.settings_button(), self.geom.power_button())
        else {
            return;
        };
        let pill = self.geom.bounds();
        let sep_x = settings_rect.x().saturating_sub(4);
        fb.fill_rect(
            Rect::new(
                sep_x,
                pill.y().saturating_add(6),
                1,
                pill.height().saturating_sub(12),
            ),
            self.theme.border_soft,
        );
        if self.focused_action == Some(StatusPillAction::Settings) {
            FocusedPillTrigger::new(
                SettingsGearGlyph::new(settings_rect, self.theme.accent, self.theme.accent_soft),
                settings_rect,
                self.theme,
            )
            .draw(fb);
        } else {
            SettingsGearGlyph::new(settings_rect, self.theme.text_soft, self.theme.pill_bg)
                .draw(fb);
        }

        if self.focused_action == Some(StatusPillAction::Power) {
            FocusedPillTrigger::new(
                PowerGlyph::new(power_rect, self.theme.accent, self.theme.accent_soft),
                power_rect,
                self.theme,
            )
            .draw(fb);
        } else {
            let power_ink = if self.power_active {
                self.theme.accent
            } else {
                self.theme.text_soft
            };
            PowerGlyph::new(power_rect, power_ink, self.theme.pill_bg).draw(fb);
        }
    }
}

/// [`RenderLayer`] decorator painting the floating top-left frosted status pill (clock, date,
/// Wi-Fi/battery indicators, `⚙` Settings trigger, and `⏻` Power trigger).
#[derive(Clone, Copy, Debug)]
pub struct StatusPillLayer<L> {
    origin: L,
}

impl<L> StatusPillLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for StatusPillLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        let Some(pill_geom) = metrics.pill() else {
            return;
        };
        let pill = pill_geom.bounds();

        let theme = scene.theme();
        let font = BitmapFont::new();
        let chrome = scene.chrome();
        let telemetry = chrome.telemetry();

        let pill_focused = chrome.nav_focus() == NavFocus::NavStatus;
        let pill_border = if pill_focused {
            theme.accent
        } else {
            theme.pill_border
        };
        SharpBordered::new(FilledBox::new(pill, theme.pill_bg), pill, pill_border).draw(fb);

        let text_y = pill.y().saturating_add(11);
        let mut clipped = ClippedFramebuffer::new(fb, pill.inset(2));
        font.draw_text(
            &mut clipped,
            pill.x().saturating_add(10),
            text_y,
            telemetry.clock(),
            theme.text,
            1,
        );
        font.draw_text(
            &mut clipped,
            pill.x().saturating_add(46),
            text_y,
            telemetry.date(),
            theme.text_soft,
            1,
        );

        PillTelemetryCluster::new(pill_geom, telemetry, theme).draw(&mut clipped);

        if pill_geom.settings_button().is_some() && pill_geom.power_button().is_some() {
            let focused_action = pill_focused.then_some(chrome.pill_action());
            PillActionCluster::new(
                pill_geom,
                focused_action,
                chrome.power_modal().is_open(),
                theme,
            )
            .draw(&mut clipped);
        }
    }
}
