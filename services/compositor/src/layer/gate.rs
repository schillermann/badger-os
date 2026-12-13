//! Composable Elegant Objects [`GateLayer`] pipeline rendering the Sign-In / Realm Gate
//! (`GatePowerLayer<GateCardLayer<GateCanvasLayer>>`) onto any [`Framebuffer`] with zero
//! workspace/app layers present.

use super::cards::{FilledBox, SharpBordered};
use super::pill::PowerShape;
use crate::font::{BitmapFont, DiagonalGradient};
use crate::scene::{
    GateFocus, GateGeometry, GatePowerMenuState, GatePowerOption, RealmGateScene, RealmGateStatus,
};
use crate::shape::AntiAliased;
use crate::surface::{ClippedFramebuffer, DirtyTrackedFramebuffer, Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;

/// Polymorphic Sign-In / Realm Gate rendering layer composed via decorators.
pub trait GateLayer {
    /// Paints this gate layer onto `fb` within `screen`.
    fn paint<F: Framebuffer>(&self, scene: &RealmGateScene<'_>, screen: Rect, fb: &mut F);
}

/// Base [`GateLayer`] painting the calm diagonal gradient canvas.
#[derive(Clone, Copy, Debug, Default)]
pub struct GateCanvasLayer;

impl GateCanvasLayer {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl GateLayer for GateCanvasLayer {
    fn paint<F: Framebuffer>(&self, scene: &RealmGateScene<'_>, screen: Rect, fb: &mut F) {
        let theme = scene.theme();
        DiagonalGradient::new(
            screen,
            theme.canvas_start,
            theme.canvas_mid,
            theme.canvas_end,
        )
        .draw(fb);
    }
}

/// Immutable [`Drawable`] painting the Sign-In header strip (`BADGER OS / SIGN IN`).
#[derive(Clone, Copy)]
struct GateCardHeader {
    rect: Rect,
    theme: DesktopTheme,
}

impl GateCardHeader {
    const fn new(rect: Rect, theme: DesktopTheme) -> Self {
        Self { rect, theme }
    }
}

impl Drawable for GateCardHeader {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        FilledBox::new(self.rect, self.theme.pill_bg).draw(fb);
        fb.fill_rect(
            Rect::new(
                self.rect.x(),
                self.rect.bottom().saturating_sub(1),
                self.rect.width(),
                1,
            ),
            self.theme.border_soft,
        );
        let font = BitmapFont::new();
        font.draw_text(
            fb,
            self.rect.x().saturating_add(12),
            self.rect.y().saturating_add(6),
            "BADGER OS",
            self.theme.accent,
            1,
        );
        font.draw_text(
            fb,
            self.rect.x().saturating_add(12),
            self.rect.y().saturating_add(20),
            "SIGN IN",
            self.theme.text,
            1,
        );
    }
}

/// Immutable [`Drawable`] painting the masked password entry box (`***_`).
#[derive(Clone, Copy)]
struct MaskedPassphraseBox {
    rect: Rect,
    masked_len: usize,
    focused: bool,
    theme: DesktopTheme,
}

impl MaskedPassphraseBox {
    const fn new(rect: Rect, masked_len: usize, focused: bool, theme: DesktopTheme) -> Self {
        Self {
            rect,
            masked_len,
            focused,
            theme,
        }
    }
}

impl Drawable for MaskedPassphraseBox {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let border = if self.focused {
            self.theme.accent
        } else {
            self.theme.border_soft
        };
        SharpBordered::new(
            FilledBox::new(self.rect, self.theme.pill_bg),
            self.rect,
            border,
        )
        .draw(fb);
        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(2));
        let mut buf = [b' '; 32];
        let stars = self.masked_len.min(buf.len() - 1);
        let mut idx = 0usize;
        while idx < stars {
            buf[idx] = b'*';
            idx += 1;
        }
        let end = if self.focused {
            buf[stars] = b'_';
            stars + 1
        } else {
            stars
        };
        let display = core::str::from_utf8(&buf[..end]).unwrap_or("");
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(8) / 2);
        BitmapFont::new().draw_text(
            &mut clipped,
            self.rect.x().saturating_add(10),
            text_y,
            display,
            self.theme.text,
            1,
        );
    }
}

/// Immutable [`Drawable`] painting the primary `SIGN IN` action button inside the Sign-In card.
#[derive(Clone, Copy)]
struct SignInButton {
    rect: Rect,
    focused: bool,
    theme: DesktopTheme,
}

impl SignInButton {
    const fn new(rect: Rect, focused: bool, theme: DesktopTheme) -> Self {
        Self {
            rect,
            focused,
            theme,
        }
    }
}

impl Drawable for SignInButton {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (bg, border, ink) = if self.focused {
            (self.theme.accent, self.theme.text, self.theme.card_bg)
        } else {
            (self.theme.accent_soft, self.theme.accent, self.theme.accent)
        };
        SharpBordered::new(FilledBox::new(self.rect, bg), self.rect, border).draw(fb);
        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(2));
        let label = "SIGN IN";
        let text_w = (label.len() as u32).saturating_mul(6);
        let text_x = self
            .rect
            .x()
            .saturating_add(self.rect.width().saturating_sub(text_w) / 2);
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(7) / 2);
        BitmapFont::new().draw_text(&mut clipped, text_x, text_y, label, ink, 1);
    }
}

/// Immutable [`Drawable`] composing the pure, centered Sign-In card (zero power clutter).
#[derive(Clone, Copy)]
struct RealmGateCard<'a> {
    geometry: GateGeometry,
    scene: &'a RealmGateScene<'a>,
}

impl<'a> RealmGateCard<'a> {
    const fn new(geometry: GateGeometry, scene: &'a RealmGateScene<'a>) -> Self {
        Self { geometry, scene }
    }
}

impl Drawable for RealmGateCard<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let card = self.geometry.card();
        let theme = self.scene.theme();
        SharpBordered::new(
            SharpBordered::new(
                FilledBox::new(card, theme.card_bg),
                card.inset(1),
                theme.accent,
            ),
            card,
            theme.accent,
        )
        .draw(fb);

        let mut clipped = ClippedFramebuffer::new(fb, card.inset(2));
        let header = Rect::new(
            card.x().saturating_add(2),
            card.y().saturating_add(2),
            card.width().saturating_sub(4),
            36,
        );
        GateCardHeader::new(header, theme).draw(&mut clipped);

        let font = BitmapFont::new();
        let inner_x = card.x().saturating_add(16);

        font.draw_text(
            &mut clipped,
            inner_x,
            card.y().saturating_add(50),
            "USER:",
            theme.text_muted,
            1,
        );
        font.draw_text(
            &mut clipped,
            inner_x.saturating_add(44),
            card.y().saturating_add(50),
            self.scene.user_label(),
            theme.text,
            1,
        );

        let chrome = self.scene.chrome();
        let focus = chrome.focus();
        let menu_open = chrome.power_menu().is_open();

        MaskedPassphraseBox::new(
            self.geometry.input_rect(),
            self.scene.masked_len(),
            !menu_open && focus == GateFocus::Passphrase,
            theme,
        )
        .draw(&mut clipped);

        SignInButton::new(
            self.geometry.signin_button(),
            !menu_open && focus == GateFocus::SignIn,
            theme,
        )
        .draw(&mut clipped);

        let status = self.scene.status();
        let status_ink = if status.is_error() {
            theme.err
        } else {
            theme.text_soft
        };
        font.draw_text(
            &mut clipped,
            inner_x,
            card.y().saturating_add(152),
            status.label(),
            status_ink,
            1,
        );

        let hint = match status {
            RealmGateStatus::LockedOut => "[ALT+A/D] POWER  [ESC] CLEAR",
            RealmGateStatus::Ready | RealmGateStatus::Rejected => {
                "[ENTER] SIGN IN  [ALT+A/D] POWER"
            }
        };
        font.draw_text(
            &mut clipped,
            inner_x,
            card.bottom().saturating_sub(16),
            hint,
            theme.text_muted,
            1,
        );
    }
}

/// Immutable [`Drawable`] painting the top-left corner `⏻ POWER` trigger pill (matching the
/// desktop Status Pill corner).
#[derive(Clone, Copy)]
struct GatePowerTriggerPill {
    rect: Rect,
    focused: bool,
    open: bool,
    theme: DesktopTheme,
}

impl GatePowerTriggerPill {
    const fn new(rect: Rect, focused: bool, open: bool, theme: DesktopTheme) -> Self {
        Self {
            rect,
            focused,
            open,
            theme,
        }
    }
}

impl Drawable for GatePowerTriggerPill {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (bg, border, ink) = if self.focused || self.open {
            (self.theme.accent_soft, self.theme.accent, self.theme.accent)
        } else {
            (
                self.theme.pill_bg,
                self.theme.pill_border,
                self.theme.text_soft,
            )
        };
        SharpBordered::new(FilledBox::new(self.rect, bg), self.rect, border).draw(fb);
        let glyph_rect = Rect::new(
            self.rect.x().saturating_add(8),
            self.rect
                .y()
                .saturating_add(self.rect.height().saturating_sub(14) / 2),
            14,
            14,
        );
        AntiAliased::new(PowerShape::new(), glyph_rect, ink).draw(fb);
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(7) / 2);
        BitmapFont::new().draw_text(
            fb,
            self.rect.x().saturating_add(28),
            text_y,
            "POWER",
            ink,
            1,
        );
    }
}

/// Immutable [`Drawable`] painting one option row inside the corner Power menu popover.
#[derive(Clone, Copy)]
struct GatePowerMenuRow {
    rect: Rect,
    option: GatePowerOption,
    selected: bool,
    theme: DesktopTheme,
}

impl GatePowerMenuRow {
    const fn new(rect: Rect, option: GatePowerOption, selected: bool, theme: DesktopTheme) -> Self {
        Self {
            rect,
            option,
            selected,
            theme,
        }
    }
}

impl Drawable for GatePowerMenuRow {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (bg, border, ink) = if self.selected {
            if self.option.is_destructive() {
                (self.theme.err_bg, self.theme.err, self.theme.err)
            } else {
                (self.theme.accent_soft, self.theme.accent, self.theme.accent)
            }
        } else if self.option.is_destructive() {
            (self.theme.pill_bg, self.theme.err_border, self.theme.err)
        } else {
            (self.theme.pill_bg, self.theme.border_soft, self.theme.text)
        };
        SharpBordered::new(FilledBox::new(self.rect, bg), self.rect, border).draw(fb);
        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(2));
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(7) / 2);
        BitmapFont::new().draw_text(
            &mut clipped,
            self.rect.x().saturating_add(10),
            text_y,
            self.option.label(),
            ink,
            1,
        );
    }
}

/// Immutable [`Drawable`] composing the corner Power menu popover (`RESTART`, `SHUT DOWN`,
/// `CANCEL`) anchored below the top-left `⏻ POWER` pill.
#[derive(Clone, Copy)]
struct GatePowerMenuPopover {
    geometry: GateGeometry,
    selected: usize,
    theme: DesktopTheme,
}

impl GatePowerMenuPopover {
    const fn new(geometry: GateGeometry, selected: usize, theme: DesktopTheme) -> Self {
        Self {
            geometry,
            selected,
            theme,
        }
    }
}

impl Drawable for GatePowerMenuPopover {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let menu = self.geometry.power_menu();
        SharpBordered::new(
            FilledBox::new(menu, self.theme.card_bg),
            menu,
            self.theme.accent,
        )
        .draw(fb);
        let mut clipped = ClippedFramebuffer::new(fb, menu.inset(1));
        for (idx, option) in GatePowerOption::ALL.iter().copied().enumerate() {
            if let Some(row) = self.geometry.power_option_rect(idx) {
                GatePowerMenuRow::new(row, option, idx == self.selected, self.theme)
                    .draw(&mut clipped);
            }
        }
    }
}

/// [`GateLayer`] decorator painting the centered, distraction-free Sign-In card above `origin`.
#[derive(Clone, Copy, Debug)]
pub struct GateCardLayer<L> {
    origin: L,
}

impl<L> GateCardLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: GateLayer> GateLayer for GateCardLayer<L> {
    fn paint<F: Framebuffer>(&self, scene: &RealmGateScene<'_>, screen: Rect, fb: &mut F) {
        self.origin.paint(scene, screen, fb);
        RealmGateCard::new(GateGeometry::compute(screen), scene).draw(fb);
    }
}

/// [`GateLayer`] decorator painting the separate top-left `⏻ POWER` trigger pill and (when open)
/// its Power menu popover above `origin`.
#[derive(Clone, Copy, Debug)]
pub struct GatePowerLayer<L> {
    origin: L,
}

impl<L> GatePowerLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: GateLayer> GateLayer for GatePowerLayer<L> {
    fn paint<F: Framebuffer>(&self, scene: &RealmGateScene<'_>, screen: Rect, fb: &mut F) {
        self.origin.paint(scene, screen, fb);
        let geometry = GateGeometry::compute(screen);
        let chrome = scene.chrome();
        let theme = scene.theme();
        GatePowerTriggerPill::new(
            geometry.power_trigger(),
            chrome.focus() == GateFocus::PowerTrigger,
            chrome.power_menu().is_open(),
            theme,
        )
        .draw(fb);
        if let GatePowerMenuState::Open { selected } = chrome.power_menu() {
            GatePowerMenuPopover::new(geometry, selected, theme).draw(fb);
        }
    }
}

/// Immutable telemetry summary returned after rendering one Sign-In frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateRenderReport {
    dirty: Option<Rect>,
    pixels_written: u64,
}

impl GateRenderReport {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(dirty: Option<Rect>, pixels_written: u64) -> Self {
        Self {
            dirty,
            pixels_written,
        }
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

/// Facade envelope composing the Sign-In / Realm Gate [`GateLayer`] decorator stack
/// (`GatePowerLayer<GateCardLayer<GateCanvasLayer>>`).
#[derive(Clone, Copy, Debug)]
pub struct RealmGateCompositor {
    pipeline: GatePowerLayer<GateCardLayer<GateCanvasLayer>>,
}

impl RealmGateCompositor {
    /// Code-free primary constructor assembling the Sign-In decorator pipeline.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pipeline: GatePowerLayer::new(GateCardLayer::new(GateCanvasLayer::new())),
        }
    }

    /// Renders `scene` onto any [`Framebuffer`], returning dirty-rect bounds for scanout flushes.
    pub fn render<F: Framebuffer>(
        &self,
        scene: &RealmGateScene<'_>,
        fb: &mut F,
    ) -> GateRenderReport {
        let screen = Rect::new(0, 0, fb.width(), fb.height());
        let mut tracked = DirtyTrackedFramebuffer::new(fb);
        self.pipeline.paint(scene, screen, &mut tracked);
        GateRenderReport::new(tracked.dirty_rect(), tracked.pixels_written())
    }
}

impl Default for RealmGateCompositor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::GateChrome;
    use crate::surface::{PixelChecksum, SliceFramebuffer};
    use crate::theme::ThemeMode;

    #[test]
    fn realm_gate_compositor_renders_signin_button_and_separate_corner_power_popover() {
        let mut pixels = [0u32; 480 * 320];
        let compositor = RealmGateCompositor::new();
        let theme = DesktopTheme::for_mode(ThemeMode::Light);

        let report_a = {
            let mut fb = SliceFramebuffer::new(&mut pixels, 480, 320).unwrap();
            compositor.render(
                &RealmGateScene::new("MARIO", 0, RealmGateStatus::Ready, theme),
                &mut fb,
            )
        };
        let hash_a = PixelChecksum::new(&pixels).value();

        let report_b = {
            let mut fb = SliceFramebuffer::new(&mut pixels, 480, 320).unwrap();
            compositor.render(
                &RealmGateScene::from_parts(
                    "MARIO",
                    4,
                    RealmGateStatus::Ready,
                    GateChrome::new(GateFocus::SignIn, GatePowerMenuState::Closed),
                    theme,
                ),
                &mut fb,
            )
        };
        let hash_b = PixelChecksum::new(&pixels).value();

        let report_c = {
            let mut fb = SliceFramebuffer::new(&mut pixels, 480, 320).unwrap();
            compositor.render(
                &RealmGateScene::from_parts(
                    "MARIO",
                    0,
                    RealmGateStatus::Ready,
                    GateChrome::new(GateFocus::PowerTrigger, GatePowerMenuState::open()),
                    theme,
                ),
                &mut fb,
            )
        };
        let hash_c = PixelChecksum::new(&pixels).value();

        let report_d = {
            let mut fb = SliceFramebuffer::new(&mut pixels, 480, 320).unwrap();
            compositor.render(
                &RealmGateScene::new("MARIO", 0, RealmGateStatus::Rejected, theme),
                &mut fb,
            )
        };
        let hash_d = PixelChecksum::new(&pixels).value();

        assert!(report_a.dirty().is_some());
        assert!(report_a.pixels_written() > 0);
        assert_ne!(hash_a, hash_b, "focusing SIGN IN button must update pixels");
        assert_ne!(
            hash_a, hash_c,
            "opening corner Power popover must update pixels"
        );
        assert_ne!(hash_a, hash_d, "rejected status must update pixels");
        assert_eq!(report_b.dirty(), report_c.dirty());
        assert_eq!(report_b.dirty(), report_d.dirty());
    }
}
