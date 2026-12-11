//! Floating top-left frosted status pill (`clock`, `date`, Wi-Fi/battery indicators, `⚙`
//! Settings trigger, and `⏻` Power trigger) composed from immutable [`Drawable`] glyphs.

use super::RenderLayer;
use crate::font::{BitmapFont, FilledDisc, RoundedBox, RoundedOutline};
use crate::scene::{DesktopLayoutMetrics, DesktopScene};
use crate::surface::{ClippedFramebuffer, Color, Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;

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
struct PowerGlyph {
    rect: Rect,
    ink: Color,
    cutout: Color,
}

impl PowerGlyph {
    const fn new(rect: Rect, ink: Color, cutout: Color) -> Self {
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

/// Immutable [`Drawable`] cluster painting the status-pill divider, `⚙` Settings trigger,
/// and `⏻` Power trigger.
#[derive(Clone, Copy)]
struct PillActionCluster {
    pill: Rect,
    settings_rect: Rect,
    power_rect: Rect,
    power_active: bool,
    theme: DesktopTheme,
}

impl PillActionCluster {
    const fn new(
        pill: Rect,
        settings_rect: Rect,
        power_rect: Rect,
        power_active: bool,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            pill,
            settings_rect,
            power_rect,
            power_active,
            theme,
        }
    }
}

impl Drawable for PillActionCluster {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let sep_x = self.settings_rect.x().saturating_sub(4);
        fb.fill_rect(
            Rect::new(
                sep_x,
                self.pill.y().saturating_add(6),
                1,
                self.pill.height().saturating_sub(12),
            ),
            self.theme.border_soft,
        );
        SettingsGearGlyph::new(self.settings_rect, self.theme.text_soft, self.theme.pill_bg)
            .draw(fb);
        let power_ink = if self.power_active {
            self.theme.accent
        } else {
            self.theme.text_soft
        };
        PowerGlyph::new(self.power_rect, power_ink, self.theme.pill_bg).draw(fb);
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

        RoundedBox::new(pill, 10, theme.pill_bg).draw(fb);
        RoundedOutline::new(pill, 10, theme.pill_border).draw(fb);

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

        let wifi_col = if telemetry.wifi_connected() {
            theme.ok
        } else {
            theme.text_muted
        };
        let bat_col = if telemetry.battery_percent() <= 20 {
            theme.err
        } else {
            theme.ok
        };
        let cy = pill.y().saturating_add(pill.height() / 2);
        let has_actions =
            pill_geom.settings_button().is_some() && pill_geom.power_button().is_some();
        let (wifi_x, bat_x) = if has_actions {
            (
                pill.right().saturating_sub(74),
                pill.right().saturating_sub(62),
            )
        } else {
            (
                pill.right().saturating_sub(24),
                pill.right().saturating_sub(12),
            )
        };
        FilledDisc::new(wifi_x, cy, 3, wifi_col).draw(&mut clipped);
        FilledDisc::new(bat_x, cy, 3, bat_col).draw(&mut clipped);

        if let (Some(settings_rect), Some(power_rect)) =
            (pill_geom.settings_button(), pill_geom.power_button())
        {
            PillActionCluster::new(
                pill,
                settings_rect,
                power_rect,
                chrome.power_modal().is_open(),
                theme,
            )
            .draw(&mut clipped);
        }
    }
}
