//! Composable graphical System Installer [`InstallerLayer`] pipeline
//! (`InstallerCanvasLayer` -> `InstallerCardLayer` -> `InstallerStatusPillLayer` ->
//! `InstallerPowerModalLayer`) rendering [`InstallerScene`] onto any [`Framebuffer`] using
//! Badger OS's Calm Light/Dark/High-Contrast palette.
//!
//! Strictly hardware-blind, `#![no_std]`, `#![forbid(unsafe_code)]`, and 100% language-agnostic:
//! every visible string comes pre-resolved from [`InstallerScene`], shortcuts reuse [`ShortcutRow`]
//! from [`super::bar`], the top-left Status Pill reuses [`PillBadgeSlot`] & [`PillPowerSlot`]
//! from [`super::pill`], and the centered Trusted-Path Power modal reuses [`PowerModalCard`]
//! directly from [`super::overlay`].

use core::fmt::Write;

use super::bar::ShortcutRow;
use super::cards::{FilledBox, SharpBordered};
use super::gate::GateRenderReport;
use super::overlay::{PowerActionList, PowerModalCard};
use super::pill::{PillBadgeSlot, PillPowerSlot, PillTriggerState};
use crate::font::{DiagonalGradient, Font};
use crate::scene::{
    BannerCopy, DiskSizeLabel, FixedText, InstallerChrome, InstallerDetail, InstallerFooter,
    InstallerGeometry, InstallerIssue, InstallerLanguage, InstallerMode, InstallerPillAction,
    InstallerPillGeometry, InstallerPillLayout, InstallerPowerAction, InstallerProgress,
    InstallerScene, InstallerStep, InstallerStrings, InstallerTarget, InstallerView, LanguageFocus,
    LanguageOptionCopy, OutcomeFocus, PartitionBarCopy, PowerModalGeometry, PreFlightErrorFocus,
    ReviewFocus, SlotVisualRole, StepBadgeState,
};
use crate::surface::{
    ClippedFramebuffer, Color, DirtyTrackedFramebuffer, Drawable, Framebuffer, Rect,
};
use crate::theme::DesktopTheme;

/// Polymorphic System Installer rendering layer composed via decorators (`R14`).
pub trait InstallerLayer {
    /// Paints this layer onto `fb` within `screen`.
    fn paint<F: Framebuffer>(&self, scene: &InstallerScene, screen: Rect, fb: &mut F);
}

/// Base [`InstallerLayer`] painting the calm diagonal gradient canvas.
#[derive(Clone, Copy, Debug, Default)]
pub struct InstallerCanvasLayer;

impl InstallerCanvasLayer {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl InstallerLayer for InstallerCanvasLayer {
    fn paint<F: Framebuffer>(&self, scene: &InstallerScene, screen: Rect, fb: &mut F) {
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

/// Visual tone of a styled installer action button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonTone {
    Primary,
    Secondary,
    Destructive,
}

/// Immutable [`Drawable`] painting a clipped, centered action button (5 fields).
#[derive(Clone, Copy)]
struct ActionButton<'a> {
    rect: Rect,
    label: &'a str,
    focused: bool,
    tone: ButtonTone,
    theme: DesktopTheme,
}

impl<'a> ActionButton<'a> {
    const fn new(
        rect: Rect,
        label: &'a str,
        focused: bool,
        tone: ButtonTone,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            label,
            focused,
            tone,
            theme,
        }
    }
}

impl Drawable for ActionButton<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (bg, border, ink) = match (self.tone, self.focused) {
            (ButtonTone::Primary, true) => (self.theme.accent, self.theme.text, self.theme.card_bg),
            (ButtonTone::Primary, false) => {
                (self.theme.accent_soft, self.theme.accent, self.theme.accent)
            }
            (ButtonTone::Destructive, true) => {
                (self.theme.err, self.theme.text, self.theme.card_bg)
            }
            (ButtonTone::Destructive, false) => {
                (self.theme.err_bg, self.theme.err_border, self.theme.err)
            }
            (ButtonTone::Secondary, true) => {
                (self.theme.accent_soft, self.theme.accent, self.theme.text)
            }
            (ButtonTone::Secondary, false) => (
                self.theme.pill_bg,
                self.theme.border_soft,
                self.theme.text_soft,
            ),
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

/// Combined selection & keyboard-focus state for a radio option card.
#[derive(Clone, Copy)]
struct OptionState {
    selected: bool,
    focused: bool,
}

impl OptionState {
    const fn new(selected: bool, focused: bool) -> Self {
        Self { selected, focused }
    }
}

/// Immutable [`Drawable`] painting one selectable language option card with radio marker (4 fields).
#[derive(Clone, Copy)]
struct LanguageOptionCard {
    rect: Rect,
    copy: LanguageOptionCopy,
    state: OptionState,
    theme: DesktopTheme,
}

impl LanguageOptionCard {
    const fn new(
        rect: Rect,
        copy: LanguageOptionCopy,
        state: OptionState,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            copy,
            state,
            theme,
        }
    }
}

impl Drawable for LanguageOptionCard {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let bg = if self.state.selected || self.state.focused {
            self.theme.accent_soft
        } else {
            self.theme.pill_bg
        };
        let border = if self.state.focused {
            self.theme.accent
        } else if self.state.selected {
            self.theme.card_border
        } else {
            self.theme.border_soft
        };
        SharpBordered::new(FilledBox::new(self.rect, bg), self.rect, border).draw(fb);

        let marker = Rect::new(
            self.rect.x().saturating_add(12),
            self.rect
                .y()
                .saturating_add(self.rect.height().saturating_sub(12) / 2),
            12,
            12,
        );
        SharpBordered::new(
            FilledBox::new(marker, self.theme.card_bg),
            marker,
            if self.state.selected {
                self.theme.accent
            } else {
                self.theme.border_soft
            },
        )
        .draw(fb);
        if self.state.selected {
            FilledBox::new(marker.inset(3), self.theme.accent).draw(fb);
        }

        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(2));
        let font = self.theme.chrome_font();
        let text_x = self.rect.x().saturating_add(34);
        font.paint_text(
            &mut clipped,
            text_x,
            self.rect.y().saturating_add(7),
            self.copy.title(),
            self.theme.text,
        );
        font.paint_text(
            &mut clipped,
            text_x,
            self.rect.y().saturating_add(22),
            self.copy.detail(),
            self.theme.text_muted,
        );
    }
}

/// Cohesive 3-color token bundle for a [`CalloutBox`].
#[derive(Clone, Copy)]
struct CalloutPalette {
    bg: Color,
    border: Color,
    accent: Color,
}

impl CalloutPalette {
    const fn new(bg: Color, border: Color, accent: Color) -> Self {
        Self { bg, border, accent }
    }

    const fn error(theme: DesktopTheme) -> Self {
        Self::new(theme.err_bg, theme.err_border, theme.err)
    }

    const fn ok(theme: DesktopTheme) -> Self {
        Self::new(theme.ok_bg, theme.ok_border, theme.ok)
    }
}

/// Immutable [`Drawable`] painting a styled bordered callout box (4 cohesive fields).
#[derive(Clone, Copy)]
struct CalloutBox {
    rect: Rect,
    banner: BannerCopy,
    colors: CalloutPalette,
    theme: DesktopTheme,
}

impl CalloutBox {
    const fn new(
        rect: Rect,
        banner: BannerCopy,
        colors: CalloutPalette,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            banner,
            colors,
            theme,
        }
    }
}

impl Drawable for CalloutBox {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        SharpBordered::new(
            FilledBox::new(self.rect, self.colors.bg),
            self.rect,
            self.colors.border,
        )
        .draw(fb);
        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(4));
        let font = self.theme.chrome_font();
        font.paint_text(
            &mut clipped,
            self.rect.x().saturating_add(12),
            self.rect.y().saturating_add(12),
            self.banner.title(),
            self.colors.accent,
        );
        font.paint_text(
            &mut clipped,
            self.rect.x().saturating_add(12),
            self.rect.y().saturating_add(30),
            self.banner.detail(),
            self.theme.text_soft,
        );
    }
}

/// Immutable [`Drawable`] painting the horizontal installation progress bar (`0..=100%`).
#[derive(Clone, Copy)]
struct ProgressBar {
    rect: Rect,
    percent: u8,
    theme: DesktopTheme,
}

impl ProgressBar {
    const fn new(rect: Rect, percent: u8, theme: DesktopTheme) -> Self {
        Self {
            rect,
            percent,
            theme,
        }
    }
}

impl Drawable for ProgressBar {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        SharpBordered::new(
            FilledBox::new(self.rect, self.theme.pill_bg),
            self.rect,
            self.theme.border_soft,
        )
        .draw(fb);

        let inner = self.rect.inset(3);
        let clamped = self.percent.min(100) as u32;
        let fill_w = inner.width().saturating_mul(clamped) / 100;
        if fill_w > 0 {
            FilledBox::new(
                Rect::new(inner.x(), inner.y(), fill_w, inner.height()),
                self.theme.accent,
            )
            .draw(fb);
        }

        let mut pct_buf = FixedText::<8>::empty();
        let _ = write!(pct_buf, "{clamped}%");
        let label = pct_buf.as_str();
        let font = self.theme.chrome_font();
        let text_w = font.measure_width(label);
        let text_x = self
            .rect
            .x()
            .saturating_add(self.rect.width().saturating_sub(text_w) / 2);
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        let ink = if clamped >= 52 {
            self.theme.card_bg
        } else {
            self.theme.text
        };
        font.paint_text(fb, text_x, text_y, label, ink);
    }
}

/// Immutable [`Drawable`] painting the installer header strip and honest 3-step pills.
#[derive(Clone, Copy)]
struct InstallerHeader<'a> {
    rect: Rect,
    subtitle: &'a str,
    view: InstallerView,
    theme: DesktopTheme,
}

impl<'a> InstallerHeader<'a> {
    const fn new(rect: Rect, subtitle: &'a str, view: InstallerView, theme: DesktopTheme) -> Self {
        Self {
            rect,
            subtitle,
            view,
            theme,
        }
    }
}

impl Drawable for InstallerHeader<'_> {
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
        font.paint_text(
            fb,
            self.rect.x().saturating_add(14),
            self.rect.y().saturating_add(8),
            "BADGER OS",
            self.theme.accent,
        );
        font.paint_text(
            fb,
            self.rect.x().saturating_add(14),
            self.rect.y().saturating_add(23),
            self.subtitle,
            self.theme.text_soft,
        );

        let pill_w = 22u32;
        let pill_h = 20u32;
        let gap = 6u32;
        let total_w = pill_w * 3 + gap * 2;
        let start_x = self.rect.right().saturating_sub(total_w + 14);
        let pill_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(pill_h) / 2);

        for (idx, step) in InstallerStep::ALL.iter().copied().enumerate() {
            let x = start_x.saturating_add((idx as u32) * (pill_w + gap));
            let pill = Rect::new(x, pill_y, pill_w, pill_h);
            let (bg, border, ink) = match self.view.step_state(step) {
                StepBadgeState::Active => {
                    (self.theme.accent, self.theme.accent, self.theme.card_bg)
                }
                StepBadgeState::Done => (self.theme.ok_bg, self.theme.ok_border, self.theme.ok),
                StepBadgeState::Failed => {
                    (self.theme.err_bg, self.theme.err_border, self.theme.err)
                }
                StepBadgeState::Pending => (
                    self.theme.card_bg,
                    self.theme.border_soft,
                    self.theme.text_muted,
                ),
            };
            SharpBordered::new(FilledBox::new(pill, bg), pill, border).draw(fb);
            let digit = step.digit();
            let tw = font.measure_width(digit);
            let tx = pill.x().saturating_add(pill.width().saturating_sub(tw) / 2);
            let ty = pill
                .y()
                .saturating_add(pill.height().saturating_sub(font.line_height()) / 2);
            font.paint_text(fb, tx, ty, digit, ink);
        }
    }
}

/// Immutable [`Drawable`] painting Step 1 (Language & Keyboard Layout selection).
#[derive(Clone, Copy)]
struct LanguageStepBody<'a> {
    geom: InstallerGeometry,
    selected: InstallerLanguage,
    focus: Option<LanguageFocus>,
    strings: &'a InstallerStrings,
    theme: DesktopTheme,
}

impl<'a> LanguageStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        selected: InstallerLanguage,
        focus: Option<LanguageFocus>,
        strings: &'a InstallerStrings,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            selected,
            focus,
            strings,
            theme,
        }
    }
}

impl Drawable for LanguageStepBody<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let card = self.geom.card();
        let inner_x = card.x().saturating_add(18);
        let font = self.theme.chrome_font();
        let copy = self.strings.language();

        font.paint_text(
            fb,
            inner_x,
            card.y().saturating_add(62),
            copy.heading(),
            self.theme.text,
        );
        font.paint_text(
            fb,
            inner_x,
            card.y().saturating_add(78),
            copy.prompt(),
            self.theme.text_soft,
        );

        LanguageOptionCard::new(
            self.geom.option_a(),
            InstallerStrings::ENGLISH_OPTION,
            OptionState::new(
                self.selected == InstallerLanguage::English,
                self.focus == Some(LanguageFocus::English),
            ),
            self.theme,
        )
        .draw(fb);
        LanguageOptionCard::new(
            self.geom.option_b(),
            InstallerStrings::GERMAN_OPTION,
            OptionState::new(
                self.selected == InstallerLanguage::German,
                self.focus == Some(LanguageFocus::German),
            ),
            self.theme,
        )
        .draw(fb);

        font.paint_text(
            fb,
            inner_x,
            card.y().saturating_add(202),
            copy.layout_note(),
            self.theme.text_muted,
        );
        ActionButton::new(
            self.geom.continue_button(),
            copy.continue_btn(),
            self.focus == Some(LanguageFocus::Continue),
            ButtonTone::Primary,
            self.theme,
        )
        .draw(fb);
    }
}

/// Minimalist `14×10` flat drive icon (neutral for HDD and SSD) painted next to the target disk.
#[derive(Clone, Copy)]
struct DriveGlyph {
    x: u32,
    y: u32,
    outline: Color,
    led: Color,
}

impl DriveGlyph {
    const WIDTH: u32 = 14;
    const HEIGHT: u32 = 10;

    const fn new(x: u32, y: u32, outline: Color, led: Color) -> Self {
        Self { x, y, outline, led }
    }
}

impl Drawable for DriveGlyph {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        // Outer casing frame (14×10, 1px stroke, non-overlapping corners).
        fb.fill_rect(Rect::new(self.x, self.y, Self::WIDTH, 1), self.outline);
        fb.fill_rect(
            Rect::new(
                self.x,
                self.y.saturating_add(Self::HEIGHT - 1),
                Self::WIDTH,
                1,
            ),
            self.outline,
        );
        fb.fill_rect(
            Rect::new(self.x, self.y.saturating_add(1), 1, Self::HEIGHT - 2),
            self.outline,
        );
        fb.fill_rect(
            Rect::new(
                self.x.saturating_add(Self::WIDTH - 1),
                self.y.saturating_add(1),
                1,
                Self::HEIGHT - 2,
            ),
            self.outline,
        );
        // Horizontal drive bay divider.
        fb.fill_rect(
            Rect::new(
                self.x.saturating_add(1),
                self.y.saturating_add(6),
                Self::WIDTH - 2,
                1,
            ),
            self.outline,
        );
        // Bottom-right 2×1 activity LED.
        fb.fill_rect(
            Rect::new(self.x.saturating_add(10), self.y.saturating_add(7), 2, 1),
            self.led,
        );
    }
}

/// Crisp `7×9` padlock glyph painted inside the encrypted `badger-store` partition segment.
#[derive(Clone, Copy)]
struct LockGlyph {
    x: u32,
    y: u32,
    ink: Color,
}

impl LockGlyph {
    const WIDTH: u32 = 7;
    const HEIGHT: u32 = 9;

    const fn new(x: u32, y: u32, ink: Color) -> Self {
        Self { x, y, ink }
    }
}

impl Drawable for LockGlyph {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        // Shackle arch (top bar + left/right legs).
        fb.fill_rect(Rect::new(self.x.saturating_add(2), self.y, 3, 1), self.ink);
        fb.fill_rect(
            Rect::new(self.x.saturating_add(1), self.y.saturating_add(1), 1, 3),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(self.x.saturating_add(5), self.y.saturating_add(1), 1, 3),
            self.ink,
        );
        // Lock body (7×5) painted around the centered 1×2 keyhole so translucent backgrounds
        // show through cleanly without over-blending.
        fb.fill_rect(
            Rect::new(self.x, self.y.saturating_add(4), Self::WIDTH, 1),
            self.ink,
        );
        fb.fill_rect(Rect::new(self.x, self.y.saturating_add(5), 3, 2), self.ink);
        fb.fill_rect(
            Rect::new(self.x.saturating_add(4), self.y.saturating_add(5), 3, 2),
            self.ink,
        );
        fb.fill_rect(
            Rect::new(self.x, self.y.saturating_add(7), Self::WIDTH, 2),
            self.ink,
        );
    }
}

/// Immutable [`Drawable`] painting one A/B system slot segment inside [`DiskPartitionBar`].
#[derive(Clone, Copy)]
struct PartitionSlotCell {
    rect: Rect,
    slot_letter: char,
    role: SlotVisualRole,
    copy: PartitionBarCopy,
    theme: DesktopTheme,
}

impl PartitionSlotCell {
    const fn new(
        rect: Rect,
        slot_letter: char,
        role: SlotVisualRole,
        copy: PartitionBarCopy,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            slot_letter,
            role,
            copy,
            theme,
        }
    }
}

impl Drawable for PartitionSlotCell {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (bg, ink, top_stripe) = match self.role {
            SlotVisualRole::InstallTarget => (self.theme.accent, self.theme.card_bg, None),
            SlotVisualRole::Standby => (self.theme.pill_bg, self.theme.text_muted, None),
            SlotVisualRole::UpdateKept => (self.theme.pill_bg, self.theme.text_soft, None),
            SlotVisualRole::UpdateTarget => (self.theme.ok_bg, self.theme.ok, Some(self.theme.ok)),
        };
        FilledBox::new(self.rect, bg).draw(fb);
        if let Some(stripe) = top_stripe {
            fb.fill_rect(
                Rect::new(self.rect.x(), self.rect.y(), self.rect.width(), 2),
                stripe,
            );
        }
        let mut label = FixedText::<24>::empty();
        let _ = write!(
            label,
            "{}: {}",
            self.slot_letter,
            self.copy.role_tag(self.role)
        );
        let content = self.rect.inset(2);
        let mut clipped = ClippedFramebuffer::new(fb, content);
        let font = self.theme.chrome_font();
        let tw = font.measure_width(label.as_str());
        let tx = content
            .x()
            .saturating_add(content.width().saturating_sub(tw) / 2);
        let ty = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(&mut clipped, tx, ty, label.as_str(), ink);
    }
}

/// Immutable [`Drawable`] painting the full-width 3-segment GPT A/B disk layout bar
/// (`Slot A | Slot B | [Lock] Encrypted Data`) on the Review step.
#[derive(Clone, Copy)]
struct DiskPartitionBar {
    rect: Rect,
    target: InstallerTarget,
    copy: PartitionBarCopy,
    theme: DesktopTheme,
}

impl DiskPartitionBar {
    const fn new(
        rect: Rect,
        target: InstallerTarget,
        copy: PartitionBarCopy,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            target,
            copy,
            theme,
        }
    }
}

impl Drawable for DiskPartitionBar {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        // Draw only the 1px outer border so translucent segments blend cleanly once over card_bg.
        let r = self.rect;
        if r.width() < 8 || r.height() < 6 {
            return;
        }
        fb.fill_rect(
            Rect::new(r.x(), r.y(), r.width(), 1),
            self.theme.border_soft,
        );
        fb.fill_rect(
            Rect::new(r.x(), r.bottom().saturating_sub(1), r.width(), 1),
            self.theme.border_soft,
        );
        fb.fill_rect(
            Rect::new(
                r.x(),
                r.y().saturating_add(1),
                1,
                r.height().saturating_sub(2),
            ),
            self.theme.border_soft,
        );
        fb.fill_rect(
            Rect::new(
                r.right().saturating_sub(1),
                r.y().saturating_add(1),
                1,
                r.height().saturating_sub(2),
            ),
            self.theme.border_soft,
        );

        let inner = r.inset(1);
        // Keep A/B slots compact yet readable while giving the encrypted store the lion's share.
        let slot_w = (inner.width() / 5).clamp(64, 90);
        let max_slot_w = inner.width().saturating_sub(2) / 3;
        let slot_w = slot_w.min(max_slot_w);
        let div1_x = inner.x().saturating_add(slot_w);
        let slot_b_x = div1_x.saturating_add(1);
        let div2_x = slot_b_x.saturating_add(slot_w);
        let data_x = div2_x.saturating_add(1);
        let data_w = inner.right().saturating_sub(data_x);

        let slot_a_rect = Rect::new(inner.x(), inner.y(), slot_w, inner.height());
        let slot_b_rect = Rect::new(slot_b_x, inner.y(), slot_w, inner.height());
        let data_rect = Rect::new(data_x, inner.y(), data_w, inner.height());

        let (role_a, role_b) = self.target.mode().slot_roles();
        PartitionSlotCell::new(slot_a_rect, 'A', role_a, self.copy, self.theme).draw(fb);
        fb.fill_rect(
            Rect::new(div1_x, inner.y(), 1, inner.height()),
            self.theme.border_soft,
        );
        PartitionSlotCell::new(slot_b_rect, 'B', role_b, self.copy, self.theme).draw(fb);
        fb.fill_rect(
            Rect::new(div2_x, inner.y(), 1, inner.height()),
            self.theme.border_soft,
        );

        let (data_bg, lock_ink) = if self.target.mode().is_update() {
            (self.theme.ok_bg, self.theme.ok)
        } else {
            (self.theme.accent_soft, self.theme.accent)
        };
        FilledBox::new(data_rect, data_bg).draw(fb);

        let store_size = DiskSizeLabel::from_mib(self.target.store_mib());
        let mut data_text = FixedText::<40>::empty();
        let _ = write!(
            data_text,
            "{} ({})",
            self.copy.data_label(),
            store_size.as_str()
        );
        let font = self.theme.chrome_font();
        let text_w = font.measure_width(data_text.as_str());
        let gap = 5u32;
        let total_w = LockGlyph::WIDTH.saturating_add(gap).saturating_add(text_w);
        let content = data_rect.inset(2);
        let content_x = content
            .x()
            .saturating_add(content.width().saturating_sub(total_w) / 2);
        let lock_y = data_rect
            .y()
            .saturating_add(data_rect.height().saturating_sub(LockGlyph::HEIGHT) / 2);
        let text_y = data_rect
            .y()
            .saturating_add(data_rect.height().saturating_sub(font.line_height()) / 2);

        let mut clipped = ClippedFramebuffer::new(fb, content);
        LockGlyph::new(content_x, lock_y, lock_ink).draw(&mut clipped);
        font.paint_text(
            &mut clipped,
            content_x
                .saturating_add(LockGlyph::WIDTH)
                .saturating_add(gap),
            text_y,
            data_text.as_str(),
            self.theme.text,
        );
    }
}

/// Immutable [`Drawable`] painting Step 2 (Review & Confirm Fresh Install or A/B Slot Update).
#[derive(Clone, Copy)]
struct ReviewStepBody<'a> {
    geom: InstallerGeometry,
    target: InstallerTarget,
    focus: Option<ReviewFocus>,
    strings: &'a InstallerStrings,
    theme: DesktopTheme,
}

impl<'a> ReviewStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        target: InstallerTarget,
        focus: Option<ReviewFocus>,
        strings: &'a InstallerStrings,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            target,
            focus,
            strings,
            theme,
        }
    }
}

impl Drawable for ReviewStepBody<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let card = self.geom.card();
        let inner_x = card.x().saturating_add(18);
        let inner_w = card.width().saturating_sub(36);
        let font = self.theme.chrome_font();
        let review = self.strings.review_for(self.target.mode());
        let fields = review.fields();

        let body_top = card.y().saturating_add(46);
        let body_bottom = self.geom.primary_button().y().saturating_sub(6);
        let body_clip = Rect::new(
            inner_x,
            body_top,
            inner_w,
            body_bottom.saturating_sub(body_top),
        );
        let mut body_fb = ClippedFramebuffer::new(&mut *fb, body_clip);

        font.paint_text(
            &mut body_fb,
            inner_x,
            card.y().saturating_add(56),
            review.heading(),
            self.theme.text,
        );

        let mut line1 = FixedText::<80>::empty();
        let _ = write!(line1, "{}{}", fields.version(), self.target.version());
        font.paint_text(
            &mut body_fb,
            inner_x,
            card.y().saturating_add(74),
            line1.as_str(),
            self.theme.text_soft,
        );

        let target_y = card.y().saturating_add(90);
        font.paint_text(
            &mut body_fb,
            inner_x,
            target_y,
            fields.target(),
            self.theme.text_soft,
        );
        let target_prefix_w = font.measure_width(fields.target());
        let drive_x = inner_x.saturating_add(target_prefix_w);
        let drive_y = target_y.saturating_add(
            font.line_height()
                .saturating_sub(DriveGlyph::HEIGHT)
                .saturating_div(2),
        );
        DriveGlyph::new(drive_x, drive_y, self.theme.text_soft, self.theme.accent)
            .draw(&mut body_fb);
        let disk_size = DiskSizeLabel::from_mib(self.target.disk_mib());
        let mut disk_text = FixedText::<64>::empty();
        let _ = write!(disk_text, "{} ({})", fields.disk_name(), disk_size.as_str());
        font.paint_text(
            &mut body_fb,
            drive_x.saturating_add(DriveGlyph::WIDTH).saturating_add(5),
            target_y,
            disk_text.as_str(),
            self.theme.text_soft,
        );

        let mut line3 = FixedText::<80>::empty();
        match self.target.mode() {
            InstallerMode::FreshInstall => {
                let _ = write!(
                    line3,
                    "{}{}",
                    fields.storage(),
                    self.strings.fresh_storage_summary()
                );
            }
            InstallerMode::SlotUpdate { from_slot, to_slot } => {
                let _ = write!(line3, "{}{} -> {}", fields.slots(), from_slot, to_slot);
            }
        }
        font.paint_text(
            &mut body_fb,
            inner_x,
            card.y().saturating_add(106),
            line3.as_str(),
            self.theme.text_soft,
        );

        let bar_rect = Rect::new(inner_x, card.y().saturating_add(122), inner_w, 24);
        DiskPartitionBar::new(
            bar_rect,
            self.target,
            self.strings.partition_bar(),
            self.theme,
        )
        .draw(&mut body_fb);

        font.paint_text(
            &mut body_fb,
            inner_x,
            card.y().saturating_add(150),
            self.strings.partition_legend(self.target.mode()),
            self.theme.text_muted,
        );

        let (palette, confirm_tone) = match self.target.mode() {
            InstallerMode::FreshInstall => {
                (CalloutPalette::error(self.theme), ButtonTone::Destructive)
            }
            InstallerMode::SlotUpdate { .. } => {
                (CalloutPalette::ok(self.theme), ButtonTone::Primary)
            }
        };
        let callout = Rect::new(inner_x, card.y().saturating_add(168), inner_w, 60);
        CalloutBox::new(callout, review.banner(), palette, self.theme).draw(&mut body_fb);

        ActionButton::new(
            self.geom.secondary_button(),
            review.back_btn(),
            self.focus == Some(ReviewFocus::Back),
            ButtonTone::Secondary,
            self.theme,
        )
        .draw(fb);
        ActionButton::new(
            self.geom.primary_button(),
            review.confirm_btn(),
            self.focus == Some(ReviewFocus::Confirm),
            confirm_tone,
            self.theme,
        )
        .draw(fb);
    }
}

/// Cohesive pre-flight failure diagnostic payload (`issue` + optional single-line `detail`).
#[derive(Clone, Copy)]
struct PreFlightInfo {
    issue: InstallerIssue,
    detail: InstallerDetail,
}

impl PreFlightInfo {
    const fn new(issue: InstallerIssue, detail: InstallerDetail) -> Self {
        Self { issue, detail }
    }
}

/// Immutable [`Drawable`] painting Step 2 Pre-Flight Error with Back, Shut Down & Restart actions
/// (5 cohesive fields).
#[derive(Clone, Copy)]
struct PreFlightErrorStepBody<'a> {
    geom: InstallerGeometry,
    info: PreFlightInfo,
    focus: Option<PreFlightErrorFocus>,
    strings: &'a InstallerStrings,
    theme: DesktopTheme,
}

impl<'a> PreFlightErrorStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        info: PreFlightInfo,
        focus: Option<PreFlightErrorFocus>,
        strings: &'a InstallerStrings,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            info,
            focus,
            strings,
            theme,
        }
    }
}

impl Drawable for PreFlightErrorStepBody<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let card = self.geom.card();
        let inner_x = card.x().saturating_add(18);
        let inner_w = card.width().saturating_sub(36);
        let banner = Rect::new(inner_x, card.y().saturating_add(74), inner_w, 60);
        CalloutBox::new(
            banner,
            self.strings.preflight_error_banner(self.info.issue),
            CalloutPalette::error(self.theme),
            self.theme,
        )
        .draw(fb);

        if !self.info.detail.is_empty() {
            self.theme.chrome_font().paint_text(
                fb,
                inner_x,
                card.y().saturating_add(152),
                self.info.detail.as_str(),
                self.theme.text_muted,
            );
        }

        let actions = self.strings.actions();
        ActionButton::new(
            self.geom.tri_button(0),
            actions.back(),
            self.focus == Some(PreFlightErrorFocus::Back),
            ButtonTone::Secondary,
            self.theme,
        )
        .draw(fb);
        ActionButton::new(
            self.geom.tri_button(1),
            actions.shutdown(),
            self.focus == Some(PreFlightErrorFocus::ShutDown),
            ButtonTone::Secondary,
            self.theme,
        )
        .draw(fb);
        ActionButton::new(
            self.geom.tri_button(2),
            actions.restart(),
            self.focus == Some(PreFlightErrorFocus::Restart),
            ButtonTone::Primary,
            self.theme,
        )
        .draw(fb);
    }
}

/// Immutable [`Drawable`] painting Step 3 Active Progress Bar.
#[derive(Clone, Copy)]
struct ProgressStepBody<'a> {
    geom: InstallerGeometry,
    mode: InstallerMode,
    progress: InstallerProgress,
    strings: &'a InstallerStrings,
    theme: DesktopTheme,
}

impl<'a> ProgressStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        mode: InstallerMode,
        progress: InstallerProgress,
        strings: &'a InstallerStrings,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            mode,
            progress,
            strings,
            theme,
        }
    }
}

impl Drawable for ProgressStepBody<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let card = self.geom.card();
        let inner_x = card.x().saturating_add(18);
        let font = self.theme.chrome_font();

        font.paint_text(
            fb,
            inner_x,
            card.y().saturating_add(72),
            self.strings.progress_heading(self.mode),
            self.theme.text,
        );
        font.paint_text(
            fb,
            inner_x,
            card.y().saturating_add(102),
            self.strings.phase_label(self.progress.phase()),
            self.theme.text_soft,
        );

        ProgressBar::new(
            self.geom.progress_bar(),
            self.progress.percent(),
            self.theme,
        )
        .draw(fb);

        font.paint_text(
            fb,
            inner_x,
            card.y().saturating_add(176),
            self.strings.do_not_power_off(),
            self.theme.text_muted,
        );
    }
}

/// Cohesive completion summary payload (`active_slot` + `mode`).
#[derive(Clone, Copy)]
struct CompletionInfo {
    active_slot: &'static str,
    mode: InstallerMode,
}

impl CompletionInfo {
    const fn new(active_slot: &'static str, mode: InstallerMode) -> Self {
        Self { active_slot, mode }
    }
}

/// Immutable [`Drawable`] painting Step 3 Completion with Restart & Shut Down actions (5 fields).
#[derive(Clone, Copy)]
struct CompleteStepBody<'a> {
    geom: InstallerGeometry,
    info: CompletionInfo,
    focus: Option<OutcomeFocus>,
    strings: &'a InstallerStrings,
    theme: DesktopTheme,
}

impl<'a> CompleteStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        info: CompletionInfo,
        focus: Option<OutcomeFocus>,
        strings: &'a InstallerStrings,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            info,
            focus,
            strings,
            theme,
        }
    }
}

impl Drawable for CompleteStepBody<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let card = self.geom.card();
        let inner_x = card.x().saturating_add(18);
        let inner_w = card.width().saturating_sub(36);
        let banner = Rect::new(inner_x, card.y().saturating_add(70), inner_w, 60);
        CalloutBox::new(
            banner,
            self.strings.completion_banner(self.info.mode),
            CalloutPalette::ok(self.theme),
            self.theme,
        )
        .draw(fb);

        let mut slot_line = FixedText::<80>::empty();
        let _ = write!(
            slot_line,
            "{}{}",
            self.strings.active_slot_prefix(),
            self.info.active_slot
        );
        self.theme.chrome_font().paint_text(
            fb,
            inner_x,
            card.y().saturating_add(150),
            slot_line.as_str(),
            self.theme.text_soft,
        );

        let actions = self.strings.actions();
        ActionButton::new(
            self.geom.secondary_button(),
            actions.shutdown(),
            self.focus == Some(OutcomeFocus::ShutDown),
            ButtonTone::Secondary,
            self.theme,
        )
        .draw(fb);
        ActionButton::new(
            self.geom.primary_button(),
            actions.restart(),
            self.focus == Some(OutcomeFocus::Restart),
            ButtonTone::Primary,
            self.theme,
        )
        .draw(fb);
    }
}

/// Cohesive post-write failure diagnostic payload (`issue` + `mode` + `detail`).
#[derive(Clone, Copy)]
struct WriteFailureInfo {
    issue: InstallerIssue,
    mode: InstallerMode,
    detail: InstallerDetail,
}

impl WriteFailureInfo {
    const fn new(issue: InstallerIssue, mode: InstallerMode, detail: InstallerDetail) -> Self {
        Self {
            issue,
            mode,
            detail,
        }
    }
}

/// Immutable [`Drawable`] painting Step 3 Write Failure with mode-honest recovery guidance
/// (5 cohesive fields).
#[derive(Clone, Copy)]
struct WriteErrorStepBody<'a> {
    geom: InstallerGeometry,
    info: WriteFailureInfo,
    focus: Option<OutcomeFocus>,
    strings: &'a InstallerStrings,
    theme: DesktopTheme,
}

impl<'a> WriteErrorStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        info: WriteFailureInfo,
        focus: Option<OutcomeFocus>,
        strings: &'a InstallerStrings,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            info,
            focus,
            strings,
            theme,
        }
    }
}

impl Drawable for WriteErrorStepBody<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let card = self.geom.card();
        let inner_x = card.x().saturating_add(18);
        let inner_w = card.width().saturating_sub(36);
        let banner = Rect::new(inner_x, card.y().saturating_add(70), inner_w, 60);
        CalloutBox::new(
            banner,
            self.strings.write_error_banner(self.info.issue),
            CalloutPalette::error(self.theme),
            self.theme,
        )
        .draw(fb);

        self.theme.chrome_font().paint_text(
            fb,
            inner_x,
            card.y().saturating_add(150),
            self.strings.write_error_note(self.info.mode),
            self.theme.text_soft,
        );

        if !self.info.detail.is_empty() {
            self.theme.chrome_font().paint_text(
                fb,
                inner_x,
                card.y().saturating_add(176),
                self.info.detail.as_str(),
                self.theme.text_muted,
            );
        }

        let actions = self.strings.actions();
        ActionButton::new(
            self.geom.secondary_button(),
            actions.shutdown(),
            self.focus == Some(OutcomeFocus::ShutDown),
            ButtonTone::Secondary,
            self.theme,
        )
        .draw(fb);
        ActionButton::new(
            self.geom.primary_button(),
            actions.restart(),
            self.focus == Some(OutcomeFocus::Restart),
            ButtonTone::Primary,
            self.theme,
        )
        .draw(fb);
    }
}

/// Immutable [`Drawable`] painting the installer card footer strip inside `rect`, delegating
/// interactive shortcuts directly to [`ShortcutRow`] (accent-blue keys + neutral labels).
#[derive(Clone, Copy)]
struct InstallerFooterStrip {
    rect: Rect,
    content: InstallerFooter,
    theme: DesktopTheme,
}

impl InstallerFooterStrip {
    const fn new(rect: Rect, content: InstallerFooter, theme: DesktopTheme) -> Self {
        Self {
            rect,
            content,
            theme,
        }
    }
}

impl Drawable for InstallerFooterStrip {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        match self.content {
            InstallerFooter::Hidden => {}
            InstallerFooter::Notice(text) => {
                let font = self.theme.chrome_font();
                let y = self
                    .rect
                    .y()
                    .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
                font.paint_text(fb, self.rect.x(), y, text, self.theme.text_muted);
            }
            InstallerFooter::Hints(hints) => {
                ShortcutRow::new(self.rect, hints, self.theme).draw(fb);
            }
        }
    }
}

/// [`InstallerLayer`] decorator painting the centered System Installer card above `origin`.
#[derive(Clone, Copy, Debug)]
pub struct InstallerCardLayer<L> {
    origin: L,
}

impl<L> InstallerCardLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: InstallerLayer> InstallerLayer for InstallerCardLayer<L> {
    fn paint<F: Framebuffer>(&self, scene: &InstallerScene, screen: Rect, fb: &mut F) {
        self.origin.paint(scene, screen, fb);

        let geom = InstallerGeometry::compute(screen);
        let card = geom.card();
        let theme = scene.theme();
        let view = scene.view();
        let show_card_focus = scene.chrome().is_card() && !view.is_busy();
        if show_card_focus {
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
        } else {
            SharpBordered::new(FilledBox::new(card, theme.card_bg), card, theme.border_soft)
                .draw(fb);
        }

        let mut clipped = ClippedFramebuffer::new(fb, card.inset(2));
        let strings = scene.strings();

        let header = Rect::new(
            card.x().saturating_add(2),
            card.y().saturating_add(2),
            card.width().saturating_sub(4),
            44,
        );
        InstallerHeader::new(header, strings.language().subtitle(), view, theme).draw(&mut clipped);

        match view {
            InstallerView::Language { selected, focus } => {
                LanguageStepBody::new(
                    geom,
                    InstallerLanguage::from_tag(selected),
                    show_card_focus.then_some(focus),
                    strings,
                    theme,
                )
                .draw(&mut clipped);
            }
            InstallerView::Review { target, focus } => {
                ReviewStepBody::new(
                    geom,
                    target,
                    show_card_focus.then_some(focus),
                    strings,
                    theme,
                )
                .draw(&mut clipped);
            }
            InstallerView::PreFlightError {
                issue,
                detail,
                focus,
            } => {
                PreFlightErrorStepBody::new(
                    geom,
                    PreFlightInfo::new(issue, detail),
                    show_card_focus.then_some(focus),
                    strings,
                    theme,
                )
                .draw(&mut clipped);
            }
            InstallerView::Installing { target, progress } => {
                ProgressStepBody::new(geom, target.mode(), progress, strings, theme)
                    .draw(&mut clipped);
            }
            InstallerView::Complete {
                active_slot,
                mode,
                focus,
            } => {
                CompleteStepBody::new(
                    geom,
                    CompletionInfo::new(active_slot, mode),
                    show_card_focus.then_some(focus),
                    strings,
                    theme,
                )
                .draw(&mut clipped);
            }
            InstallerView::WriteError {
                issue,
                mode,
                detail,
                focus,
            } => {
                WriteErrorStepBody::new(
                    geom,
                    WriteFailureInfo::new(issue, mode, detail),
                    show_card_focus.then_some(focus),
                    strings,
                    theme,
                )
                .draw(&mut clipped);
            }
        }

        let footer_rect = Rect::new(
            card.x().saturating_add(18),
            card.bottom().saturating_sub(22),
            card.width().saturating_sub(36),
            16,
        );
        InstallerFooterStrip::new(footer_rect, strings.footer_for(view, scene.chrome()), theme)
            .draw(&mut clipped);
    }
}

/// Immutable [`Drawable`] painting the installer's flush-left top-corner Status Pill using the
/// shared desktop [`PillBadgeSlot`] & [`PillPowerSlot`] widgets (zero `bool` parameters).
#[derive(Clone, Copy)]
struct InstallerStatusPill<'a> {
    geom: InstallerPillGeometry,
    clock: &'a str,
    language_label: &'a str,
    chrome: InstallerChrome,
    theme: DesktopTheme,
}

impl<'a> InstallerStatusPill<'a> {
    const fn new(
        geom: InstallerPillGeometry,
        clock: &'a str,
        language_label: &'a str,
        chrome: InstallerChrome,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geom,
            clock,
            language_label,
            chrome,
            theme,
        }
    }
}

impl Drawable for InstallerStatusPill<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let pill = self.geom.bounds();
        let pill_border = if self.chrome.is_status_pill() {
            self.theme.accent
        } else {
            self.theme.pill_border
        };
        SharpBordered::new(FilledBox::new(pill, self.theme.pill_bg), pill, pill_border).draw(fb);

        let font = self.theme.chrome_font();
        let text_y = pill
            .y()
            .saturating_add(pill.height().saturating_sub(font.line_height()) / 2);
        let mut clipped = ClippedFramebuffer::new(fb, pill.inset(2));
        if !self.clock.is_empty() {
            font.paint_text(
                &mut clipped,
                pill.x().saturating_add(10),
                text_y,
                self.clock,
                self.theme.text,
            );
        }

        if let Some(sep_x) = self.geom.divider_x() {
            clipped.fill_rect(
                Rect::new(
                    sep_x,
                    pill.y().saturating_add(6),
                    1,
                    pill.height().saturating_sub(12),
                ),
                self.theme.border_soft,
            );
        }

        let focused_action = self.chrome.pill_action();
        if let Some(lang_rect) = self.geom.language_button() {
            let lang_state = if focused_action == Some(InstallerPillAction::Language) {
                PillTriggerState::Focused
            } else {
                PillTriggerState::Idle
            };
            PillBadgeSlot::new(lang_rect, self.language_label, lang_state, self.theme)
                .draw(&mut clipped);
        }

        if let Some(power_rect) = self.geom.power_button() {
            let power_state = if focused_action == Some(InstallerPillAction::Power) {
                PillTriggerState::Focused
            } else if self.chrome.is_power_modal() {
                PillTriggerState::Active
            } else {
                PillTriggerState::Idle
            };
            PillPowerSlot::new(power_rect, power_state, self.theme).draw(&mut clipped);
        }
    }
}

/// [`InstallerLayer`] decorator painting only the flush-left top-corner Installer Status Pill
/// above `origin`.
#[derive(Clone, Copy, Debug)]
pub struct InstallerStatusPillLayer<L> {
    origin: L,
}

impl<L> InstallerStatusPillLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: InstallerLayer> InstallerLayer for InstallerStatusPillLayer<L> {
    fn paint<F: Framebuffer>(&self, scene: &InstallerScene, screen: Rect, fb: &mut F) {
        self.origin.paint(scene, screen, fb);
        let layout = InstallerPillLayout::for_state(scene.view(), scene.clock());
        let Some(pill_geom) = InstallerPillGeometry::compute(screen, layout) else {
            return;
        };
        let chrome = if scene.view().is_busy() {
            InstallerChrome::Card
        } else {
            scene.chrome()
        };
        InstallerStatusPill::new(
            pill_geom,
            scene.clock(),
            scene.language_code(),
            chrome,
            scene.theme(),
        )
        .draw(fb);
    }
}

/// [`InstallerLayer`] decorator painting only the shared centered Trusted-Path [`PowerModalCard`]
/// above `origin` when [`InstallerChrome::PowerModal`] is open.
#[derive(Clone, Copy, Debug)]
pub struct InstallerPowerModalLayer<L> {
    origin: L,
}

impl<L> InstallerPowerModalLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: InstallerLayer> InstallerLayer for InstallerPowerModalLayer<L> {
    fn paint<F: Framebuffer>(&self, scene: &InstallerScene, screen: Rect, fb: &mut F) {
        self.origin.paint(scene, screen, fb);
        if scene.view().is_busy() {
            return;
        }
        if let Some(selected) = scene.chrome().selected_power_action() {
            let modal_geom = PowerModalGeometry::compute(screen, InstallerPowerAction::ALL.len());
            PowerModalCard::new(
                modal_geom,
                PowerActionList::new(&InstallerPowerAction::POWER_ACTIONS, selected.index()),
                scene.power_copy(),
                scene.theme(),
            )
            .draw(fb);
        }
    }
}

/// Terminal no-op [`InstallerLayer`] enabling flat `#![no_std]` pass composition inside
/// [`InstallerCompositor`] without generic decorator towers (`R15`).
#[derive(Clone, Copy, Debug, Default)]
struct BlankInstallerLayer;

impl InstallerLayer for BlankInstallerLayer {
    fn paint<F: Framebuffer>(&self, _scene: &InstallerScene, _screen: Rect, _fb: &mut F) {}
}

trait InstallerPass: Sync {
    fn paint(&self, scene: &InstallerScene, screen: Rect, fb: &mut dyn Framebuffer);
}

impl<L: InstallerLayer + Sync> InstallerPass for L {
    fn paint(&self, scene: &InstallerScene, screen: Rect, fb: &mut dyn Framebuffer) {
        InstallerLayer::paint(self, scene, screen, &mut &mut *fb);
    }
}

static CANVAS_PASS: InstallerCanvasLayer = InstallerCanvasLayer::new();
static CARD_PASS: InstallerCardLayer<BlankInstallerLayer> =
    InstallerCardLayer::new(BlankInstallerLayer);
static STATUS_PILL_PASS: InstallerStatusPillLayer<BlankInstallerLayer> =
    InstallerStatusPillLayer::new(BlankInstallerLayer);
static POWER_MODAL_PASS: InstallerPowerModalLayer<BlankInstallerLayer> =
    InstallerPowerModalLayer::new(BlankInstallerLayer);

static INSTALLER_PASSES: [&'static dyn InstallerPass; 4] = [
    &CANVAS_PASS,
    &CARD_PASS,
    &STATUS_PILL_PASS,
    &POWER_MODAL_PASS,
];

/// Facade compositor encapsulating the 4-pass installer pipeline over a flat `#![no_std]`
/// [`InstallerPass`] slice (`R15`, zero generic tower, zero heap) with dirty tracking.
#[derive(Clone, Copy)]
pub struct InstallerCompositor {
    passes: &'static [&'static dyn InstallerPass],
}

impl core::fmt::Debug for InstallerCompositor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("InstallerCompositor")
            .field("passes", &self.passes.len())
            .finish()
    }
}

impl Default for InstallerCompositor {
    fn default() -> Self {
        Self::new()
    }
}

impl InstallerCompositor {
    /// Code-free primary constructor binding the ordered 4-pass installer pipeline.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            passes: &INSTALLER_PASSES,
        }
    }

    /// Renders `scene` onto `fb`, returning dirty-rect bounds for scanout flushes.
    pub fn render<F: Framebuffer>(&self, scene: &InstallerScene, fb: &mut F) -> GateRenderReport {
        let screen = Rect::new(0, 0, fb.width(), fb.height());
        let mut tracked = DirtyTrackedFramebuffer::new(fb);
        for pass in self.passes {
            pass.paint(scene, screen, &mut tracked);
        }
        GateRenderReport::new(tracked.dirty_rect(), tracked.pixels_written())
    }
}

#[cfg(test)]
mod tests {
    use badger_abi::LanguageTag;

    use super::*;
    use crate::scene::{InstallerPhase, InstallerProgress, InstallerTarget, InstallerVersion};
    use crate::surface::{PixelChecksum, SliceFramebuffer};
    use crate::theme::ThemeMode;

    fn render_hash(scene: &InstallerScene) -> u64 {
        let mut pixels = [0u32; 520 * 360];
        let mut fb = SliceFramebuffer::new(&mut pixels, 520, 360).unwrap();
        let report = InstallerCompositor::new().render(scene, &mut fb);
        assert!(report.dirty().is_some());
        assert!(report.pixels_written() > 0);
        PixelChecksum::new(&pixels).value()
    }

    #[test]
    fn installer_compositor_renders_distinct_frames_across_languages_steps_errors_and_chrome() {
        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let fresh_target = InstallerTarget::new(
            InstallerVersion::new(0, 1, 1),
            244_198,
            244_068,
            InstallerMode::FreshInstall,
        );
        let update_mode = InstallerMode::SlotUpdate {
            from_slot: "Slot A",
            to_slot: "Slot B",
        };
        let update_target = InstallerTarget::new(
            InstallerVersion::new(0, 1, 2),
            244_198,
            244_068,
            update_mode,
        );

        let h_lang_en = render_hash(&InstallerScene::for_language(
            InstallerView::Language {
                selected: LanguageTag::EN,
                focus: LanguageFocus::English,
            },
            InstallerChrome::Card,
            "14:32",
            LanguageTag::EN,
            theme,
        ));
        let h_lang_de = render_hash(&InstallerScene::for_language(
            InstallerView::Language {
                selected: LanguageTag::DE,
                focus: LanguageFocus::German,
            },
            InstallerChrome::Card,
            "14:32",
            LanguageTag::DE,
            theme,
        ));
        let h_status_focused = render_hash(&InstallerScene::for_language(
            InstallerView::Language {
                selected: LanguageTag::EN,
                focus: LanguageFocus::English,
            },
            InstallerChrome::focus_status_pill(),
            "14:32",
            LanguageTag::EN,
            theme,
        ));
        let h_power_modal = render_hash(&InstallerScene::for_language(
            InstallerView::Language {
                selected: LanguageTag::EN,
                focus: LanguageFocus::English,
            },
            InstallerChrome::open_power_modal(),
            "14:32",
            LanguageTag::EN,
            theme,
        ));
        let h_review_fresh = render_hash(&InstallerScene::for_language(
            InstallerView::Review {
                target: fresh_target,
                focus: ReviewFocus::Confirm,
            },
            InstallerChrome::Card,
            "",
            LanguageTag::EN,
            theme,
        ));
        let h_review_update = render_hash(&InstallerScene::for_language(
            InstallerView::Review {
                target: update_target,
                focus: ReviewFocus::Confirm,
            },
            InstallerChrome::Card,
            "",
            LanguageTag::DE,
            theme,
        ));
        let h_prog_25 = render_hash(&InstallerScene::for_language(
            InstallerView::Installing {
                target: fresh_target,
                progress: InstallerProgress::new(InstallerPhase::WritingSystem, 25),
            },
            InstallerChrome::Card,
            "",
            LanguageTag::EN,
            theme,
        ));
        let h_prog_80 = render_hash(&InstallerScene::for_language(
            InstallerView::Installing {
                target: fresh_target,
                progress: InstallerProgress::new(InstallerPhase::VerifyingIntegrity, 80),
            },
            InstallerChrome::Card,
            "",
            LanguageTag::EN,
            theme,
        ));
        let h_done = render_hash(&InstallerScene::for_language(
            InstallerView::Complete {
                active_slot: "Slot A",
                mode: InstallerMode::FreshInstall,
                focus: OutcomeFocus::Restart,
            },
            InstallerChrome::Card,
            "",
            LanguageTag::EN,
            theme,
        ));
        let h_preflight_err = render_hash(&InstallerScene::for_language(
            InstallerView::PreFlightError {
                issue: InstallerIssue::NoTargetDisk,
                detail: InstallerDetail::empty(),
                focus: PreFlightErrorFocus::Restart,
            },
            InstallerChrome::Card,
            "",
            LanguageTag::DE,
            theme,
        ));
        let h_preflight_err_detail = render_hash(&InstallerScene::for_language(
            InstallerView::PreFlightError {
                issue: InstallerIssue::NoTargetDisk,
                detail: InstallerDetail::from_args(format_args!(
                    "AHCI timeout ci=0x1 tfd=0x80 is=0x0 ssts=0x103"
                )),
                focus: PreFlightErrorFocus::Restart,
            },
            InstallerChrome::Card,
            "",
            LanguageTag::DE,
            theme,
        ));
        let h_write_err_fresh = render_hash(&InstallerScene::for_language(
            InstallerView::WriteError {
                issue: InstallerIssue::WriteFailed,
                mode: InstallerMode::FreshInstall,
                detail: InstallerDetail::empty(),
                focus: OutcomeFocus::Restart,
            },
            InstallerChrome::Card,
            "",
            LanguageTag::EN,
            theme,
        ));
        let h_write_err_fresh_detail = render_hash(&InstallerScene::for_language(
            InstallerView::WriteError {
                issue: InstallerIssue::WriteFailed,
                mode: InstallerMode::FreshInstall,
                detail: InstallerDetail::from_args(format_args!(
                    "AHCI timeout ci=0x1 tfd=0x80 is=0x0 ssts=0x103"
                )),
                focus: OutcomeFocus::Restart,
            },
            InstallerChrome::Card,
            "",
            LanguageTag::EN,
            theme,
        ));
        let h_write_err_update = render_hash(&InstallerScene::for_language(
            InstallerView::WriteError {
                issue: InstallerIssue::VerifyFailed,
                mode: update_mode,
                detail: InstallerDetail::empty(),
                focus: OutcomeFocus::Restart,
            },
            InstallerChrome::Card,
            "",
            LanguageTag::EN,
            theme,
        ));

        assert_ne!(h_lang_en, h_lang_de);
        assert_ne!(h_lang_en, h_status_focused);
        assert_ne!(h_lang_en, h_power_modal);
        assert_ne!(h_review_fresh, h_review_update);
        assert_ne!(h_prog_25, h_prog_80);
        assert_ne!(h_done, h_preflight_err);
        assert_ne!(h_preflight_err, h_preflight_err_detail);
        assert_ne!(h_write_err_fresh, h_write_err_fresh_detail);
        assert_ne!(h_write_err_fresh, h_write_err_update);
    }

    #[test]
    fn installer_paints_blue_footer_shortcuts_desktop_status_pill_and_centered_power_modal() {
        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let screen = Rect::new(0, 0, 640, 420);
        let mut pixels = [0u32; 640 * 420];

        // 1. Card footer paints accent-blue shortcut keys via shared ShortcutRow.
        let card_scene = InstallerScene::for_language(
            InstallerView::Language {
                selected: LanguageTag::EN,
                focus: LanguageFocus::English,
            },
            InstallerChrome::Card,
            "14:32",
            LanguageTag::EN,
            theme,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut pixels, 640, 420).unwrap();
            let _ = InstallerCompositor::new().render(&card_scene, &mut fb);
            let card = InstallerGeometry::compute(screen).card();
            let footer_band = Rect::new(
                card.x().saturating_add(18),
                card.bottom().saturating_sub(22),
                card.width().saturating_sub(36),
                16,
            );
            let has_blue_shortcut = (footer_band.y()..footer_band.bottom()).any(|y| {
                (footer_band.x()..footer_band.right()).any(|x| fb.get_pixel(x, y) == theme.accent)
            });
            assert!(
                has_blue_shortcut,
                "Installer footer shortcuts must render in theme.accent blue"
            );
        }

        // 2. Centered Power modal matches desktop PowerModalCard (accent border + destructive Shut Down row).
        let power_scene = InstallerScene::for_language(
            InstallerView::Language {
                selected: LanguageTag::EN,
                focus: LanguageFocus::English,
            },
            InstallerChrome::PowerModal(InstallerPowerAction::ShutDown),
            "14:32",
            LanguageTag::EN,
            theme,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut pixels, 640, 420).unwrap();
            let _ = InstallerCompositor::new().render(&power_scene, &mut fb);
            let pill = InstallerPillGeometry::compute(screen, InstallerPillLayout::ClockAndActions)
                .unwrap();
            let modal = PowerModalGeometry::compute(screen, InstallerPowerAction::ALL.len());
            let shutdown_row = modal.option_rect(1).expect("shutdown row");

            assert_eq!(pill.bounds().x(), 0, "status pill must sit flush left");
            assert_eq!(
                fb.get_pixel(modal.bounds().x(), modal.bounds().y()),
                theme.accent
            );
            assert_eq!(
                fb.get_pixel(shutdown_row.x() + 2, shutdown_row.y() + 2),
                theme.err
            );
        }

        // 3. Busy Installing state renders a calm neutral card border (no interactive accent focus ring).
        let busy_scene = InstallerScene::for_language(
            InstallerView::Installing {
                target: InstallerTarget::new(
                    InstallerVersion::new(0, 1, 1),
                    244_198,
                    244_068,
                    InstallerMode::FreshInstall,
                ),
                progress: InstallerProgress::new(InstallerPhase::WritingSystem, 40),
            },
            InstallerChrome::Card,
            "14:32",
            LanguageTag::EN,
            theme,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut pixels, 640, 420).unwrap();
            let _ = InstallerCompositor::new().render(&busy_scene, &mut fb);
            let card = InstallerGeometry::compute(screen).card();
            assert_ne!(
                fb.get_pixel(card.x(), card.y()),
                theme.accent,
                "Installing card must not display an interactive focus ring"
            );
        }
    }

    #[test]
    fn review_step_paints_mode_aware_ab_partition_bar_and_fits_compact_screens() {
        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let screen = Rect::new(0, 0, 640, 420);
        let mut pixels = [0u32; 640 * 420];
        let card = InstallerGeometry::compute(screen).card();
        let bar_y = card.y() + 122;
        let inner_x = card.x() + 18;
        let inner_w = card.width() - 36;
        let slot_w = ((inner_w - 2) / 5).clamp(64, 90);

        let expected_standby = theme.pill_bg.blend_over(theme.card_bg);
        let expected_data_fresh = theme.accent_soft.blend_over(theme.card_bg);
        let expected_data_update = theme.ok_bg.blend_over(theme.card_bg);

        // 1. Fresh Install: Slot A is highlighted in theme.accent, Slot B is standby pill_bg,
        //    and the encrypted data segment uses theme.accent_soft.
        let fresh_scene = InstallerScene::for_language(
            InstallerView::Review {
                target: InstallerTarget::new(
                    InstallerVersion::new(0, 1, 1),
                    244_198,
                    244_068,
                    InstallerMode::FreshInstall,
                ),
                focus: ReviewFocus::Confirm,
            },
            InstallerChrome::Card,
            "14:32",
            LanguageTag::DE,
            theme,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut pixels, 640, 420).unwrap();
            let _ = InstallerCompositor::new().render(&fresh_scene, &mut fb);
            assert_eq!(fb.get_pixel(inner_x + 3, bar_y + 3), theme.accent);
            assert_eq!(
                fb.get_pixel(inner_x + 1 + slot_w + 1 + 3, bar_y + 3),
                expected_standby
            );
            assert_eq!(
                fb.get_pixel(inner_x + inner_w - 4, bar_y + 3),
                expected_data_fresh
            );
        }

        // 2. A -> B Update: Slot A stays neutral standby (safe fallback), Slot B receives the
        //    theme.ok top stripe, and encrypted data uses theme.ok_bg.
        let update_b_scene = InstallerScene::for_language(
            InstallerView::Review {
                target: InstallerTarget::new(
                    InstallerVersion::new(0, 1, 2),
                    244_198,
                    244_068,
                    InstallerMode::SlotUpdate {
                        from_slot: "Slot A",
                        to_slot: "Slot B",
                    },
                ),
                focus: ReviewFocus::Confirm,
            },
            InstallerChrome::Card,
            "14:32",
            LanguageTag::DE,
            theme,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut pixels, 640, 420).unwrap();
            let _ = InstallerCompositor::new().render(&update_b_scene, &mut fb);
            assert_eq!(fb.get_pixel(inner_x + 3, bar_y + 2), expected_standby);
            assert_eq!(
                fb.get_pixel(inner_x + 1 + slot_w + 1 + 3, bar_y + 2),
                theme.ok
            );
            assert_eq!(
                fb.get_pixel(inner_x + inner_w - 4, bar_y + 3),
                expected_data_update
            );
        }

        // 3. B -> A Update: Slot A receives the theme.ok top stripe and Slot B stays standby.
        let update_a_scene = InstallerScene::for_language(
            InstallerView::Review {
                target: InstallerTarget::new(
                    InstallerVersion::new(0, 1, 3),
                    244_198,
                    244_068,
                    InstallerMode::SlotUpdate {
                        from_slot: "Slot B",
                        to_slot: "Slot A",
                    },
                ),
                focus: ReviewFocus::Confirm,
            },
            InstallerChrome::Card,
            "14:32",
            LanguageTag::EN,
            theme,
        );
        {
            let mut fb = SliceFramebuffer::new(&mut pixels, 640, 420).unwrap();
            let _ = InstallerCompositor::new().render(&update_a_scene, &mut fb);
            assert_eq!(fb.get_pixel(inner_x + 3, bar_y + 2), theme.ok);
            assert_eq!(
                fb.get_pixel(inner_x + 1 + slot_w + 1 + 3, bar_y + 2),
                expected_standby
            );
        }

        // 4. Compact 320×240 screen renders cleanly without underflow or panic.
        let mut small_pixels = [0u32; 320 * 240];
        let mut small_fb = SliceFramebuffer::new(&mut small_pixels, 320, 240).unwrap();
        let _ = InstallerCompositor::new().render(&fresh_scene, &mut small_fb);
    }
}
