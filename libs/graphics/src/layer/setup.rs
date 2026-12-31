//! Composable First-Boot Device Owner Setup compositor rendering [`FirstBootScene`] onto any
//! [`Framebuffer`] with the same Calm Light/Dark palette and top-left `⏻ POWER` corner trigger
//! as [`crate::RealmGateCompositor`].

use super::bar::BottomShortcutBar;
use super::cards::{FilledBox, SharpBordered};
use super::gate::{
    GatePowerMenuPopover, GatePowerTriggerPill, GateRenderReport, GATE_POWER_MENU_HINTS,
};
use crate::font::{DiagonalGradient, Font};
use crate::scene::{
    FirstBootScene, GateGeometry, GatePowerMenuState, KeyHint, SetupFocus, SetupGeometry,
};
use crate::surface::{ClippedFramebuffer, DirtyTrackedFramebuffer, Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;

const SETUP_FORM_HINTS: [KeyHint; 3] = [
    KeyHint::new("TAB", "NEXT"),
    KeyHint::new("ENTER", "CONFIRM"),
    KeyHint::new("ALT+A/D", "POWER"),
];

/// Honest algebraic content of a [`SetupInputBox`] (zero mutually-exclusive `Option` leaks).
#[derive(Clone, Copy)]
enum InputFieldContent<'a> {
    Plain(&'a str),
    Masked(usize),
}

/// Immutable [`Drawable`] painting a labeled text or masked password input box (4 honest fields).
#[derive(Clone, Copy)]
struct SetupInputBox<'a> {
    rect: Rect,
    content: InputFieldContent<'a>,
    focused: bool,
    theme: DesktopTheme,
}

impl<'a> SetupInputBox<'a> {
    const fn new(
        rect: Rect,
        content: InputFieldContent<'a>,
        focused: bool,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            content,
            focused,
            theme,
        }
    }

    const fn plain(rect: Rect, text: &'a str, focused: bool, theme: DesktopTheme) -> Self {
        Self::new(rect, InputFieldContent::Plain(text), focused, theme)
    }

    const fn masked(rect: Rect, masked_len: usize, focused: bool, theme: DesktopTheme) -> Self {
        Self::new(rect, InputFieldContent::Masked(masked_len), focused, theme)
    }
}

impl Drawable for SetupInputBox<'_> {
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
        let mut buf = [b' '; 40];
        let end = match self.content {
            InputFieldContent::Masked(count) => {
                let stars = count.min(buf.len() - 1);
                buf[..stars].fill(b'*');
                if self.focused {
                    buf[stars] = b'_';
                    stars + 1
                } else {
                    stars
                }
            }
            InputFieldContent::Plain(text) => {
                let bytes = text.as_bytes();
                let len = bytes.len().min(buf.len() - 1);
                buf[..len].copy_from_slice(&bytes[..len]);
                if self.focused {
                    buf[len] = b'_';
                    len + 1
                } else {
                    len
                }
            }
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

/// Immutable [`Drawable`] painting the First-Boot Setup header strip.
#[derive(Clone, Copy)]
struct FirstBootHeader<'a> {
    rect: Rect,
    storage_label: &'a str,
    theme: DesktopTheme,
}

impl<'a> FirstBootHeader<'a> {
    const fn new(rect: Rect, storage_label: &'a str, theme: DesktopTheme) -> Self {
        Self {
            rect,
            storage_label,
            theme,
        }
    }
}

impl Drawable for FirstBootHeader<'_> {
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
            "BADGER OS - FIRST-BOOT SETUP",
            self.theme.accent,
        );
        font.paint_text(
            fb,
            self.rect.x().saturating_add(12u32.saturating_mul(s)),
            self.rect.y().saturating_add(22u32.saturating_mul(s)),
            self.storage_label,
            self.theme.text_soft,
        );
    }
}

/// Immutable [`Drawable`] painting the primary `CREATE OWNER & FORMAT` button.
#[derive(Clone, Copy)]
struct CreateOwnerButton {
    rect: Rect,
    focused: bool,
    theme: DesktopTheme,
}

impl CreateOwnerButton {
    const fn new(rect: Rect, focused: bool, theme: DesktopTheme) -> Self {
        Self {
            rect,
            focused,
            theme,
        }
    }
}

impl Drawable for CreateOwnerButton {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (bg, border, ink) = if self.focused {
            (self.theme.accent, self.theme.text, self.theme.card_bg)
        } else {
            (self.theme.accent_soft, self.theme.accent, self.theme.accent)
        };
        SharpBordered::new(FilledBox::new(self.rect, bg), self.rect, border).draw(fb);
        let font = self.theme.chrome_font();
        let label = "CREATE OWNER & FORMAT";
        let text_w = font.measure_width(label);
        let text_x = self
            .rect
            .x()
            .saturating_add(self.rect.width().saturating_sub(text_w) / 2);
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(fb, text_x, text_y, label, ink);
    }
}

/// Immutable [`Drawable`] painting the centered First-Boot Device Owner Setup card.
#[derive(Clone, Copy)]
struct FirstBootCard<'a> {
    geometry: SetupGeometry,
    scene: &'a FirstBootScene<'a>,
}

impl<'a> FirstBootCard<'a> {
    const fn new(geometry: SetupGeometry, scene: &'a FirstBootScene<'a>) -> Self {
        Self { geometry, scene }
    }
}

impl Drawable for FirstBootCard<'_> {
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
        let fields = self.scene.fields();
        let header = Rect::new(
            card.x().saturating_add(2),
            card.y().saturating_add(2),
            card.width().saturating_sub(4),
            44u32.saturating_mul(s),
        );
        FirstBootHeader::new(header, fields.storage_label(), theme).draw(&mut clipped);

        let font = theme.chrome_font();
        let inner_x = card.x().saturating_add(16u32.saturating_mul(s));
        let chrome = self.scene.chrome();
        let focus = chrome.focus();
        let menu_open = chrome.power_menu().is_open();

        font.paint_text(
            &mut clipped,
            inner_x,
            card.y().saturating_add(58u32.saturating_mul(s)),
            "DEVICE OWNER NAME:",
            theme.text_muted,
        );
        SetupInputBox::plain(
            self.geometry.name_rect(),
            fields.owner_name(),
            !menu_open && focus == SetupFocus::OwnerName,
            theme,
        )
        .draw(&mut clipped);

        font.paint_text(
            &mut clipped,
            inner_x,
            card.y().saturating_add(104u32.saturating_mul(s)),
            "PASSWORD:",
            theme.text_muted,
        );
        SetupInputBox::masked(
            self.geometry.passphrase_rect(),
            fields.passphrase_len(),
            !menu_open && focus == SetupFocus::Passphrase,
            theme,
        )
        .draw(&mut clipped);

        font.paint_text(
            &mut clipped,
            inner_x,
            card.y().saturating_add(148u32.saturating_mul(s)),
            "CONFIRM PASSWORD:",
            theme.text_muted,
        );
        SetupInputBox::masked(
            self.geometry.confirm_rect(),
            fields.confirm_len(),
            !menu_open && focus == SetupFocus::ConfirmPassphrase,
            theme,
        )
        .draw(&mut clipped);

        CreateOwnerButton::new(
            self.geometry.create_button(),
            !menu_open && focus == SetupFocus::CreateButton,
            theme,
        )
        .draw(&mut clipped);

        let status = self.scene.status();
        let status_ink = if status.is_error() {
            theme.err
        } else {
            theme.text_soft
        };
        font.paint_text(
            &mut clipped,
            inner_x,
            card.y().saturating_add(242u32.saturating_mul(s)),
            status.label(),
            status_ink,
        );
    }
}

/// Facade compositor rendering [`FirstBootScene`] onto any [`Framebuffer`].
#[derive(Clone, Copy, Debug, Default)]
pub struct FirstBootCompositor;

impl FirstBootCompositor {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Renders `scene` onto `fb`, returning dirty-rect bounds for scanout flushes.
    pub fn render<F: Framebuffer>(
        &self,
        scene: &FirstBootScene<'_>,
        fb: &mut F,
    ) -> GateRenderReport {
        let screen = Rect::new(0, 0, fb.width(), fb.height());
        let mut tracked = DirtyTrackedFramebuffer::new(fb);
        let theme = scene.theme();
        DiagonalGradient::new(
            screen,
            theme.canvas_start,
            theme.canvas_mid,
            theme.canvas_end,
        )
        .draw(&mut tracked);

        let ui_scale = theme.ui_scale();
        let setup_geom = SetupGeometry::compute_with_scale(screen, ui_scale);
        FirstBootCard::new(setup_geom, scene).draw(&mut tracked);

        let chrome = scene.chrome();
        let bar_hints: &[KeyHint] = if chrome.power_menu().is_open() {
            &GATE_POWER_MENU_HINTS
        } else {
            &SETUP_FORM_HINTS
        };
        BottomShortcutBar::new(screen, bar_hints, theme).draw(&mut tracked);

        let gate_geom = GateGeometry::compute_with_scale(screen, ui_scale);
        GatePowerTriggerPill::new(
            gate_geom.power_trigger(),
            chrome.focus() == SetupFocus::PowerTrigger,
            chrome.power_menu().is_open(),
            theme,
        )
        .draw(&mut tracked);
        if let GatePowerMenuState::Open { selected } = chrome.power_menu() {
            GatePowerMenuPopover::new(gate_geom, selected, theme).draw(&mut tracked);
        }

        GateRenderReport::new(tracked.dirty_rect(), tracked.pixels_written())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{SetupChrome, SetupFields, SetupFocus, SetupStatus};
    use crate::surface::{PixelChecksum, SliceFramebuffer};
    use crate::theme::ThemeMode;

    #[test]
    fn first_boot_compositor_renders_fields_error_status_and_corner_power_popover() {
        let mut pixels = [0u32; 480 * 360];
        let compositor = FirstBootCompositor::new();
        let theme = DesktopTheme::for_mode(ThemeMode::Light);

        let hash_ready = {
            let mut fb = SliceFramebuffer::new(&mut pixels, 480, 360).unwrap();
            let scene = FirstBootScene::new(
                SetupFields::new("Alice", 0, 0, "SATA AHCI PARTITION 4"),
                SetupStatus::Ready,
                SetupChrome::new(SetupFocus::OwnerName, GatePowerMenuState::Closed),
                theme,
            );
            let report = compositor.render(&scene, &mut fb);
            assert!(report.dirty().is_some());
            assert!(report.pixels_written() > 0);
            PixelChecksum::new(&pixels).value()
        };

        let hash_err = {
            let mut fb = SliceFramebuffer::new(&mut pixels, 480, 360).unwrap();
            let scene = FirstBootScene::new(
                SetupFields::new("Alice", 6, 4, "SATA AHCI PARTITION 4"),
                SetupStatus::PassphraseMismatch,
                SetupChrome::new(SetupFocus::ConfirmPassphrase, GatePowerMenuState::Closed),
                theme,
            );
            compositor.render(&scene, &mut fb);
            PixelChecksum::new(&pixels).value()
        };

        let hash_power = {
            let mut fb = SliceFramebuffer::new(&mut pixels, 480, 360).unwrap();
            let scene = FirstBootScene::new(
                SetupFields::new("Alice", 6, 6, "SATA AHCI PARTITION 4"),
                SetupStatus::Ready,
                SetupChrome::new(SetupFocus::PowerTrigger, GatePowerMenuState::open()),
                theme,
            );
            compositor.render(&scene, &mut fb);
            PixelChecksum::new(&pixels).value()
        };

        assert_ne!(
            hash_ready, hash_err,
            "error status must alter rendered frame"
        );
        assert_ne!(
            hash_ready, hash_power,
            "power popover must alter rendered frame"
        );

        // Bottom shortcuts bar is always painted with accent-blue shortcut keys.
        let bar_h = theme.ui_scale().command_bar_height();
        let fb = SliceFramebuffer::new(&mut pixels, 480, 360).unwrap();
        let has_bar_accent =
            ((360 - bar_h)..360).any(|y| (0..480).any(|x| fb.get_pixel(x, y) == theme.accent));
        assert!(
            has_bar_accent,
            "First-Boot must render bottom shortcuts bar"
        );
    }
}
