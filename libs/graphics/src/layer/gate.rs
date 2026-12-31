//! Composable Elegant Objects [`GateLayer`] pipeline rendering the Sign-In / Realm Gate
//! (`GatePowerLayer<GateCardLayer<GateCanvasLayer>>`) onto any [`Framebuffer`] with zero
//! workspace/app layers present.

use super::bar::BottomShortcutBar;
use super::cards::{FilledBox, SharpBordered};
use super::pill::PowerShape;
use crate::font::{DiagonalGradient, Font};
use crate::scene::{
    GateAuthInput, GateFocus, GateGeometry, GatePowerMenuState, GatePowerOption, KeyHint,
    RealmGateScene, RealmGateStatus,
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
        let font = self.theme.chrome_font();
        let s = self.theme.ui_scale().factor();
        font.paint_text(
            fb,
            self.rect.x().saturating_add(12u32.saturating_mul(s)),
            self.rect.y().saturating_add(6u32.saturating_mul(s)),
            "BADGER OS",
            self.theme.accent,
        );
        font.paint_text(
            fb,
            self.rect.x().saturating_add(12u32.saturating_mul(s)),
            self.rect.y().saturating_add(20u32.saturating_mul(s)),
            "SIGN IN",
            self.theme.text,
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
        let font = self.theme.chrome_font();
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(
            &mut clipped,
            self.rect.x().saturating_add(10),
            text_y,
            display,
            self.theme.text,
        );
    }
}

/// Immutable [`Drawable`] painting an honest volatile-RAM session banner in place of a password
/// input box when [`GateAuthInput::EphemeralResume`] is active (`G5`).
#[derive(Clone, Copy)]
struct EphemeralSessionBanner {
    rect: Rect,
    theme: DesktopTheme,
}

impl EphemeralSessionBanner {
    const fn new(rect: Rect, theme: DesktopTheme) -> Self {
        Self { rect, theme }
    }
}

impl Drawable for EphemeralSessionBanner {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        SharpBordered::new(
            FilledBox::new(self.rect, self.theme.pill_bg),
            self.rect,
            self.theme.border_soft,
        )
        .draw(fb);
        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(2));
        let font = self.theme.chrome_font();
        let label = "VOLATILE RAM - NO PASSWORD";
        let text_w = font.measure_width(label);
        let text_x = self
            .rect
            .x()
            .saturating_add(self.rect.width().saturating_sub(text_w) / 2);
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(&mut clipped, text_x, text_y, label, self.theme.text_soft);
    }
}

/// Immutable [`Drawable`] painting the primary action button inside the Sign-In card.
#[derive(Clone, Copy)]
struct SignInButton {
    rect: Rect,
    label: &'static str,
    focused: bool,
    theme: DesktopTheme,
}

impl SignInButton {
    const fn new(rect: Rect, label: &'static str, focused: bool, theme: DesktopTheme) -> Self {
        Self {
            rect,
            label,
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
        let font = self.theme.chrome_font();
        let text_w = font.measure_width(self.label);
        let text_x = self
            .rect
            .x()
            .saturating_add(self.rect.width().saturating_sub(text_w) / 2);
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(&mut clipped, text_x, text_y, self.label, ink);
    }
}

pub(super) const GATE_POWER_MENU_HINTS: [KeyHint; 3] = [
    KeyHint::new("W/S", "PICK"),
    KeyHint::new("ENTER", "CONFIRM"),
    KeyHint::new("ESC", "CANCEL"),
];
const GATE_LOCKED_OUT_HINTS: [KeyHint; 2] = [
    KeyHint::new("ALT+A/D", "POWER"),
    KeyHint::new("ESC", "CLEAR"),
];
const GATE_SIGNIN_SINGLE_HINTS: [KeyHint; 3] = [
    KeyHint::new("ENTER", "SIGN IN"),
    KeyHint::new("TAB", "NEXT"),
    KeyHint::new("ALT+A/D", "POWER"),
];
const GATE_SIGNIN_MULTI_HINTS: [KeyHint; 4] = [
    KeyHint::new("UP/DOWN", "USER"),
    KeyHint::new("ENTER", "SIGN IN"),
    KeyHint::new("TAB", "NEXT"),
    KeyHint::new("ALT+A/D", "POWER"),
];
const GATE_RESUME_SINGLE_HINTS: [KeyHint; 3] = [
    KeyHint::new("ENTER", "RESUME"),
    KeyHint::new("TAB", "NEXT"),
    KeyHint::new("ALT+A/D", "POWER"),
];
const GATE_RESUME_MULTI_HINTS: [KeyHint; 4] = [
    KeyHint::new("UP/DOWN", "USER"),
    KeyHint::new("ENTER", "RESUME"),
    KeyHint::new("TAB", "NEXT"),
    KeyHint::new("ALT+A/D", "POWER"),
];

/// Immutable presentation copy derived from [`GateAuthInput`], [`RealmGateStatus`], and account
/// count (strictly 4 cohesive fields, keeping [`RealmGateCard::draw`] free of inline branching).
#[derive(Clone, Copy)]
struct GateAuthPresentation {
    button_label: &'static str,
    status_text: &'static str,
    status_ink: crate::surface::Color,
    bar_hints: &'static [KeyHint],
}

impl GateAuthPresentation {
    const fn for_scene(scene: &RealmGateScene<'_>) -> Self {
        let theme = scene.theme();
        let multi_user = scene.user_header().total() > 1;
        let menu_open = scene.chrome().power_menu().is_open();
        let (button_label, status_text, status_ink, default_hints): (
            &'static str,
            &'static str,
            crate::surface::Color,
            &'static [KeyHint],
        ) = match scene.auth_input() {
            GateAuthInput::Passphrase { .. } => {
                let status = scene.status();
                let status_ink = if status.is_error() {
                    theme.err
                } else {
                    theme.text_soft
                };
                let hints: &'static [KeyHint] = match status {
                    RealmGateStatus::LockedOut => &GATE_LOCKED_OUT_HINTS,
                    RealmGateStatus::Ready | RealmGateStatus::Rejected => {
                        if multi_user {
                            &GATE_SIGNIN_MULTI_HINTS
                        } else {
                            &GATE_SIGNIN_SINGLE_HINTS
                        }
                    }
                };
                ("SIGN IN", status.label(), status_ink, hints)
            }
            GateAuthInput::EphemeralResume => (
                "RESUME LIVE-DEMO",
                "PRESS ENTER TO RESUME SESSION",
                theme.text_soft,
                if multi_user {
                    &GATE_RESUME_MULTI_HINTS
                } else {
                    &GATE_RESUME_SINGLE_HINTS
                },
            ),
        };
        let bar_hints = if menu_open {
            &GATE_POWER_MENU_HINTS
        } else {
            default_hints
        };
        Self {
            button_label,
            status_text,
            status_ink,
            bar_hints,
        }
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

    fn paint_auth_field<F: Framebuffer>(&self, fb: &mut F, menu_open: bool) {
        let theme = self.scene.theme();
        match self.scene.auth_input() {
            GateAuthInput::Passphrase { masked_len } => {
                MaskedPassphraseBox::new(
                    self.geometry.input_rect(),
                    masked_len,
                    !menu_open && self.scene.chrome().focus() == GateFocus::Passphrase,
                    theme,
                )
                .draw(fb);
            }
            GateAuthInput::EphemeralResume => {
                EphemeralSessionBanner::new(self.geometry.input_rect(), theme).draw(fb);
            }
        }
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

        let s = theme.ui_scale().factor();
        let mut clipped = ClippedFramebuffer::new(fb, card.inset(2));
        let header = Rect::new(
            card.x().saturating_add(2),
            card.y().saturating_add(2),
            card.width().saturating_sub(4),
            36u32.saturating_mul(s),
        );
        GateCardHeader::new(header, theme).draw(&mut clipped);

        let font = theme.chrome_font();
        let inner_x = card.x().saturating_add(16u32.saturating_mul(s));
        let user_y = card.y().saturating_add(50u32.saturating_mul(s));
        let label_offset = 44u32.saturating_mul(s);

        font.paint_text(&mut clipped, inner_x, user_y, "USER:", theme.text_muted);
        let user_header = self.scene.user_header();
        if user_header.total() > 1 {
            let mut label_buf = [0u8; 40];
            let mut pos = 0usize;
            for &b in b"< " {
                label_buf[pos] = b;
                pos += 1;
            }
            for &b in user_header.label().as_bytes() {
                if pos + 8 >= label_buf.len() {
                    break;
                }
                label_buf[pos] = b;
                pos += 1;
            }
            let idx_char = b'1'.saturating_add((user_header.index() as u8).min(8));
            let tot_char =
                b'1'.saturating_add((user_header.total().saturating_sub(1) as u8).min(8));
            for &b in &[b' ', b'(', idx_char, b'/', tot_char, b')', b' ', b'>'] {
                if pos < label_buf.len() {
                    label_buf[pos] = b;
                    pos += 1;
                }
            }
            let text = core::str::from_utf8(&label_buf[..pos]).unwrap_or(user_header.label());
            font.paint_text(
                &mut clipped,
                inner_x.saturating_add(label_offset),
                user_y,
                text,
                theme.accent,
            );
        } else {
            font.paint_text(
                &mut clipped,
                inner_x.saturating_add(label_offset),
                user_y,
                user_header.label(),
                theme.text,
            );
        }

        let chrome = self.scene.chrome();
        let menu_open = chrome.power_menu().is_open();
        let copy = GateAuthPresentation::for_scene(self.scene);

        self.paint_auth_field(&mut clipped, menu_open);
        SignInButton::new(
            self.geometry.signin_button(),
            copy.button_label,
            !menu_open && chrome.focus() == GateFocus::SignIn,
            theme,
        )
        .draw(&mut clipped);

        font.paint_text(
            &mut clipped,
            inner_x,
            card.y().saturating_add(152u32.saturating_mul(s)),
            copy.status_text,
            copy.status_ink,
        );
    }
}

/// Localized label table for the corner Power trigger pill and popover menu (4 cohesive fields).
#[derive(Clone, Copy)]
pub(super) struct PowerMenuLabels {
    trigger: &'static str,
    restart: &'static str,
    shutdown: &'static str,
    cancel: &'static str,
}

impl PowerMenuLabels {
    pub(super) const ENGLISH: Self = Self::new("POWER", "RESTART", "SHUT DOWN", "CANCEL");

    pub(super) const fn new(
        trigger: &'static str,
        restart: &'static str,
        shutdown: &'static str,
        cancel: &'static str,
    ) -> Self {
        Self {
            trigger,
            restart,
            shutdown,
            cancel,
        }
    }

    const fn option_label(self, option: GatePowerOption) -> &'static str {
        match option {
            GatePowerOption::Restart => self.restart,
            GatePowerOption::ShutDown => self.shutdown,
            GatePowerOption::Cancel => self.cancel,
        }
    }
}

/// Immutable [`Drawable`] painting the top-left corner `⏻ POWER` trigger pill (matching the
/// desktop Status Pill corner).
#[derive(Clone, Copy)]
pub(super) struct GatePowerTriggerPill {
    rect: Rect,
    label: &'static str,
    focused: bool,
    open: bool,
    theme: DesktopTheme,
}

impl GatePowerTriggerPill {
    pub(super) const fn with_label(
        rect: Rect,
        label: &'static str,
        focused: bool,
        open: bool,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            label,
            focused,
            open,
            theme,
        }
    }

    pub(super) const fn new(rect: Rect, focused: bool, open: bool, theme: DesktopTheme) -> Self {
        Self::with_label(rect, PowerMenuLabels::ENGLISH.trigger, focused, open, theme)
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
        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(1));
        let s = self.theme.ui_scale().factor();
        let icon_side = 14u32.saturating_mul(s);
        let glyph_rect = Rect::new(
            self.rect.x().saturating_add(8u32.saturating_mul(s)),
            self.rect
                .y()
                .saturating_add(self.rect.height().saturating_sub(icon_side) / 2),
            icon_side,
            icon_side,
        );
        AntiAliased::new(PowerShape::new(), glyph_rect, ink).draw(&mut clipped);
        let font = self.theme.chrome_font();
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(
            &mut clipped,
            self.rect.x().saturating_add(28u32.saturating_mul(s)),
            text_y,
            self.label,
            ink,
        );
    }
}

/// Immutable [`Drawable`] painting one option row inside the corner Power menu popover.
#[derive(Clone, Copy)]
struct GatePowerMenuRow {
    rect: Rect,
    label: &'static str,
    destructive: bool,
    selected: bool,
    theme: DesktopTheme,
}

impl GatePowerMenuRow {
    const fn new(
        rect: Rect,
        label: &'static str,
        destructive: bool,
        selected: bool,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            label,
            destructive,
            selected,
            theme,
        }
    }
}

impl Drawable for GatePowerMenuRow {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (bg, border, ink) = if self.selected {
            if self.destructive {
                (self.theme.err_bg, self.theme.err, self.theme.err)
            } else {
                (self.theme.accent_soft, self.theme.accent, self.theme.accent)
            }
        } else if self.destructive {
            (self.theme.pill_bg, self.theme.err_border, self.theme.err)
        } else {
            (self.theme.pill_bg, self.theme.border_soft, self.theme.text)
        };
        SharpBordered::new(FilledBox::new(self.rect, bg), self.rect, border).draw(fb);
        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(2));
        let font = self.theme.chrome_font();
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(
            &mut clipped,
            self.rect.x().saturating_add(10),
            text_y,
            self.label,
            ink,
        );
    }
}

/// Immutable [`Drawable`] composing the corner Power menu popover (`RESTART`, `SHUT DOWN`,
/// `CANCEL`) anchored below the top-left `⏻ POWER` pill.
#[derive(Clone, Copy)]
pub(super) struct GatePowerMenuPopover {
    geometry: GateGeometry,
    selected: usize,
    labels: PowerMenuLabels,
    theme: DesktopTheme,
}

impl GatePowerMenuPopover {
    pub(super) const fn with_labels(
        geometry: GateGeometry,
        selected: usize,
        labels: PowerMenuLabels,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geometry,
            selected,
            labels,
            theme,
        }
    }

    pub(super) const fn new(geometry: GateGeometry, selected: usize, theme: DesktopTheme) -> Self {
        Self::with_labels(geometry, selected, PowerMenuLabels::ENGLISH, theme)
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
                GatePowerMenuRow::new(
                    row,
                    self.labels.option_label(option),
                    option.is_destructive(),
                    idx == self.selected,
                    self.theme,
                )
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
        let theme = scene.theme();
        let geom = GateGeometry::compute_with_scale(screen, theme.ui_scale());
        RealmGateCard::new(geom, scene).draw(fb);
        let copy = GateAuthPresentation::for_scene(scene);
        BottomShortcutBar::new(screen, copy.bar_hints, theme).draw(fb);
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
        let theme = scene.theme();
        let geometry = GateGeometry::compute_with_scale(screen, theme.ui_scale());
        let chrome = scene.chrome();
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

        let demo_scene = RealmGateScene::ephemeral_resume(
            "Demo",
            GateChrome::new(GateFocus::SignIn, GatePowerMenuState::Closed),
            theme,
        );
        assert_eq!(demo_scene.auth_input(), GateAuthInput::EphemeralResume);
        assert_eq!(demo_scene.masked_len(), 0);
        let report_e = {
            let mut fb = SliceFramebuffer::new(&mut pixels, 480, 320).unwrap();
            compositor.render(&demo_scene, &mut fb)
        };
        let hash_e = PixelChecksum::new(&pixels).value();

        assert!(report_a.dirty().is_some());
        assert!(report_a.pixels_written() > 0);
        assert_ne!(hash_a, hash_b, "focusing SIGN IN button must update pixels");
        assert_ne!(
            hash_a, hash_c,
            "opening corner Power popover must update pixels"
        );
        assert_ne!(hash_a, hash_d, "rejected status must update pixels");
        assert_ne!(
            hash_a, hash_e,
            "ephemeral resume card must render distinct pixels from passphrase card"
        );
        assert_eq!(report_b.dirty(), report_c.dirty());
        assert_eq!(report_b.dirty(), report_d.dirty());
        assert_eq!(report_b.dirty(), report_e.dirty());

        // Bottom shortcuts bar is always painted with accent-blue shortcut keys.
        let bar_h = theme.ui_scale().command_bar_height();
        let fb = SliceFramebuffer::new(&mut pixels, 480, 320).unwrap();
        let has_bar_accent =
            ((320 - bar_h)..320).any(|y| (0..480).any(|x| fb.get_pixel(x, y) == theme.accent));
        assert!(has_bar_accent, "Sign-In must render bottom shortcuts bar");
    }
}
