//! Composable graphical System Installer [`InstallerLayer`] pipeline
//! (`InstallerPowerLayer<InstallerCardLayer<InstallerCanvasLayer>>`) rendering [`InstallerScene`]
//! onto any [`Framebuffer`] using Badger OS's Calm Light/Dark/High-Contrast palette.
//!
//! Strictly hardware-blind, `#![no_std]`, `#![forbid(unsafe_code)]`, and 100% language-agnostic
//! (every visible string — including the top-left Power pill & popover — comes pre-resolved from
//! [`InstallerScene`]).

use core::fmt::Write;

use badger_abi::LanguageTag;

use super::cards::{FilledBox, SharpBordered};
use super::gate::{GatePowerMenuPopover, GatePowerTriggerPill, GateRenderReport, PowerMenuLabels};
use crate::font::{DiagonalGradient, Font};
use crate::scene::{
    BannerCopy, DiskSizeLabel, FixedText, GateGeometry, GatePowerMenuState, InstallerDetail,
    InstallerGeometry, InstallerIssue, InstallerMode, InstallerProgress, InstallerScene,
    InstallerStep, InstallerStrings, InstallerTarget, InstallerView, LanguageFocus,
    LanguageOptionCopy, OutcomeFocus, PreFlightErrorFocus, ReviewFocus, StepBadgeState,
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
    selected: LanguageTag,
    focus: LanguageFocus,
    strings: &'a InstallerStrings,
    theme: DesktopTheme,
}

impl<'a> LanguageStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        selected: LanguageTag,
        focus: LanguageFocus,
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

        let is_de = self.selected.matches_base(LanguageTag::DE);
        LanguageOptionCard::new(
            self.geom.option_a(),
            InstallerStrings::ENGLISH_OPTION,
            OptionState::new(!is_de, self.focus == LanguageFocus::English),
            self.theme,
        )
        .draw(fb);
        LanguageOptionCard::new(
            self.geom.option_b(),
            InstallerStrings::GERMAN_OPTION,
            OptionState::new(is_de, self.focus == LanguageFocus::German),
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
            self.geom.primary_button(),
            copy.continue_btn(),
            self.focus == LanguageFocus::Continue,
            ButtonTone::Primary,
            self.theme,
        )
        .draw(fb);
    }
}

/// Immutable [`Drawable`] painting Step 2 (Review & Confirm Fresh Install or A/B Slot Update).
#[derive(Clone, Copy)]
struct ReviewStepBody<'a> {
    geom: InstallerGeometry,
    target: InstallerTarget,
    focus: ReviewFocus,
    strings: &'a InstallerStrings,
    theme: DesktopTheme,
}

impl<'a> ReviewStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        target: InstallerTarget,
        focus: ReviewFocus,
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

        font.paint_text(
            fb,
            inner_x,
            card.y().saturating_add(62),
            review.heading(),
            self.theme.text,
        );

        let mut line1 = FixedText::<80>::empty();
        let _ = write!(line1, "{}{}", fields.version(), self.target.version());
        font.paint_text(
            fb,
            inner_x,
            card.y().saturating_add(82),
            line1.as_str(),
            self.theme.text_soft,
        );

        let disk_size = DiskSizeLabel::from_mib(self.target.disk_mib());
        let mut line2 = FixedText::<80>::empty();
        let _ = write!(
            line2,
            "{}{} ({})",
            fields.target(),
            fields.disk_name(),
            disk_size.as_str()
        );
        font.paint_text(
            fb,
            inner_x,
            card.y().saturating_add(98),
            line2.as_str(),
            self.theme.text_soft,
        );

        let mut line3 = FixedText::<80>::empty();
        match self.target.mode() {
            InstallerMode::FreshInstall => {
                let store_size = DiskSizeLabel::from_mib(self.target.store_mib());
                let _ = write!(
                    line3,
                    "{}{} ({})",
                    fields.storage(),
                    self.strings.fresh_storage_summary(),
                    store_size.as_str()
                );
            }
            InstallerMode::SlotUpdate { from_slot, to_slot } => {
                let _ = write!(line3, "{}{} -> {}", fields.slots(), from_slot, to_slot);
            }
        }
        font.paint_text(
            fb,
            inner_x,
            card.y().saturating_add(114),
            line3.as_str(),
            self.theme.text_soft,
        );

        let (palette, confirm_tone) = match self.target.mode() {
            InstallerMode::FreshInstall => {
                (CalloutPalette::error(self.theme), ButtonTone::Destructive)
            }
            InstallerMode::SlotUpdate { .. } => {
                (CalloutPalette::ok(self.theme), ButtonTone::Primary)
            }
        };
        let callout = Rect::new(inner_x, card.y().saturating_add(140), inner_w, 60);
        CalloutBox::new(callout, review.banner(), palette, self.theme).draw(fb);

        ActionButton::new(
            self.geom.secondary_button(),
            review.back_btn(),
            self.focus == ReviewFocus::Back,
            ButtonTone::Secondary,
            self.theme,
        )
        .draw(fb);
        ActionButton::new(
            self.geom.primary_button(),
            review.confirm_btn(),
            self.focus == ReviewFocus::Confirm,
            confirm_tone,
            self.theme,
        )
        .draw(fb);
    }
}

/// Immutable [`Drawable`] painting Step 2 Pre-Flight Error with Back, Shut Down & Restart actions.
#[derive(Clone, Copy)]
struct PreFlightErrorStepBody<'a> {
    geom: InstallerGeometry,
    issue: InstallerIssue,
    detail: InstallerDetail,
    focus: PreFlightErrorFocus,
    strings: &'a InstallerStrings,
}

impl<'a> PreFlightErrorStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        issue: InstallerIssue,
        detail: InstallerDetail,
        focus: PreFlightErrorFocus,
        strings: &'a InstallerStrings,
    ) -> Self {
        Self {
            geom,
            issue,
            detail,
            focus,
            strings,
        }
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, theme: DesktopTheme) {
        let card = self.geom.card();
        let inner_x = card.x().saturating_add(18);
        let inner_w = card.width().saturating_sub(36);
        let banner = Rect::new(inner_x, card.y().saturating_add(74), inner_w, 60);
        CalloutBox::new(
            banner,
            self.strings.preflight_error_banner(self.issue),
            CalloutPalette::error(theme),
            theme,
        )
        .draw(fb);

        if !self.detail.is_empty() {
            theme.chrome_font().paint_text(
                fb,
                inner_x,
                card.y().saturating_add(152),
                self.detail.as_str(),
                theme.text_muted,
            );
        }

        let actions = self.strings.actions();
        ActionButton::new(
            self.geom.tri_button(0),
            actions.back(),
            self.focus == PreFlightErrorFocus::Back,
            ButtonTone::Secondary,
            theme,
        )
        .draw(fb);
        ActionButton::new(
            self.geom.tri_button(1),
            actions.shutdown(),
            self.focus == PreFlightErrorFocus::ShutDown,
            ButtonTone::Secondary,
            theme,
        )
        .draw(fb);
        ActionButton::new(
            self.geom.tri_button(2),
            actions.restart(),
            self.focus == PreFlightErrorFocus::Restart,
            ButtonTone::Primary,
            theme,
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

/// Immutable [`Drawable`] painting Step 3 Completion with Restart & Shut Down actions.
#[derive(Clone, Copy)]
struct CompleteStepBody<'a> {
    geom: InstallerGeometry,
    active_slot: &'static str,
    mode: InstallerMode,
    focus: OutcomeFocus,
    strings: &'a InstallerStrings,
}

impl<'a> CompleteStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        active_slot: &'static str,
        mode: InstallerMode,
        focus: OutcomeFocus,
        strings: &'a InstallerStrings,
    ) -> Self {
        Self {
            geom,
            active_slot,
            mode,
            focus,
            strings,
        }
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, theme: DesktopTheme) {
        let card = self.geom.card();
        let inner_x = card.x().saturating_add(18);
        let inner_w = card.width().saturating_sub(36);
        let banner = Rect::new(inner_x, card.y().saturating_add(70), inner_w, 60);
        CalloutBox::new(
            banner,
            self.strings.completion_banner(self.mode),
            CalloutPalette::ok(theme),
            theme,
        )
        .draw(fb);

        let mut slot_line = FixedText::<80>::empty();
        let _ = write!(
            slot_line,
            "{}{}",
            self.strings.active_slot_prefix(),
            self.active_slot
        );
        theme.chrome_font().paint_text(
            fb,
            inner_x,
            card.y().saturating_add(150),
            slot_line.as_str(),
            theme.text_soft,
        );

        let actions = self.strings.actions();
        ActionButton::new(
            self.geom.secondary_button(),
            actions.shutdown(),
            self.focus == OutcomeFocus::ShutDown,
            ButtonTone::Secondary,
            theme,
        )
        .draw(fb);
        ActionButton::new(
            self.geom.primary_button(),
            actions.restart(),
            self.focus == OutcomeFocus::Restart,
            ButtonTone::Primary,
            theme,
        )
        .draw(fb);
    }
}

/// Immutable [`Drawable`] painting Step 3 Write Failure with mode-honest recovery guidance.
#[derive(Clone, Copy)]
struct WriteErrorStepBody<'a> {
    geom: InstallerGeometry,
    issue: InstallerIssue,
    mode: InstallerMode,
    detail: InstallerDetail,
    focus: OutcomeFocus,
    strings: &'a InstallerStrings,
}

impl<'a> WriteErrorStepBody<'a> {
    const fn new(
        geom: InstallerGeometry,
        issue: InstallerIssue,
        mode: InstallerMode,
        detail: InstallerDetail,
        focus: OutcomeFocus,
        strings: &'a InstallerStrings,
    ) -> Self {
        Self {
            geom,
            issue,
            mode,
            detail,
            focus,
            strings,
        }
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, theme: DesktopTheme) {
        let card = self.geom.card();
        let inner_x = card.x().saturating_add(18);
        let inner_w = card.width().saturating_sub(36);
        let banner = Rect::new(inner_x, card.y().saturating_add(70), inner_w, 60);
        CalloutBox::new(
            banner,
            self.strings.write_error_banner(self.issue),
            CalloutPalette::error(theme),
            theme,
        )
        .draw(fb);

        theme.chrome_font().paint_text(
            fb,
            inner_x,
            card.y().saturating_add(150),
            self.strings.write_error_note(self.mode),
            theme.text_soft,
        );

        if !self.detail.is_empty() {
            theme.chrome_font().paint_text(
                fb,
                inner_x,
                card.y().saturating_add(176),
                self.detail.as_str(),
                theme.text_muted,
            );
        }

        let actions = self.strings.actions();
        ActionButton::new(
            self.geom.secondary_button(),
            actions.shutdown(),
            self.focus == OutcomeFocus::ShutDown,
            ButtonTone::Secondary,
            theme,
        )
        .draw(fb);
        ActionButton::new(
            self.geom.primary_button(),
            actions.restart(),
            self.focus == OutcomeFocus::Restart,
            ButtonTone::Primary,
            theme,
        )
        .draw(fb);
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
        let strings = scene.strings();
        let view = if scene.power_menu().is_open() {
            scene.view().focus_power_trigger()
        } else {
            scene.view()
        };

        let header = Rect::new(
            card.x().saturating_add(2),
            card.y().saturating_add(2),
            card.width().saturating_sub(4),
            44,
        );
        InstallerHeader::new(header, strings.language().subtitle(), view, theme).draw(&mut clipped);

        match view {
            InstallerView::Language { selected, focus } => {
                LanguageStepBody::new(geom, selected, focus, strings, theme).draw(&mut clipped);
            }
            InstallerView::Review { target, focus } => {
                ReviewStepBody::new(geom, target, focus, strings, theme).draw(&mut clipped);
            }
            InstallerView::PreFlightError {
                issue,
                detail,
                focus,
            } => {
                PreFlightErrorStepBody::new(geom, issue, detail, focus, strings)
                    .paint(&mut clipped, theme);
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
                CompleteStepBody::new(geom, active_slot, mode, focus, strings)
                    .paint(&mut clipped, theme);
            }
            InstallerView::WriteError {
                issue,
                mode,
                detail,
                focus,
            } => {
                WriteErrorStepBody::new(geom, issue, mode, detail, focus, strings)
                    .paint(&mut clipped, theme);
            }
        }

        theme.chrome_font().paint_text(
            &mut clipped,
            card.x().saturating_add(18),
            card.bottom().saturating_sub(18),
            strings.footer_for(view),
            theme.text_muted,
        );
    }
}

/// [`InstallerLayer`] decorator painting the localized top-left `⏻ POWER` pill & popover above
/// `origin` whenever the installer is not mid-write.
#[derive(Clone, Copy, Debug)]
pub struct InstallerPowerLayer<L> {
    origin: L,
}

impl<L> InstallerPowerLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: InstallerLayer> InstallerLayer for InstallerPowerLayer<L> {
    fn paint<F: Framebuffer>(&self, scene: &InstallerScene, screen: Rect, fb: &mut F) {
        self.origin.paint(scene, screen, fb);
        if scene.view().is_busy() {
            return;
        }
        let gate_geom = GateGeometry::compute(screen);
        let theme = scene.theme();
        let power = scene.power_copy();
        let labels = PowerMenuLabels::new(
            power.trigger(),
            power.restart(),
            power.shutdown(),
            power.cancel(),
        );
        GatePowerTriggerPill::with_label(
            gate_geom.power_trigger(),
            power.trigger(),
            scene.view().is_power_focused(),
            scene.power_menu().is_open(),
            theme,
        )
        .draw(fb);
        if let GatePowerMenuState::Open { selected } = scene.power_menu() {
            GatePowerMenuPopover::with_labels(gate_geom, selected, labels, theme).draw(fb);
        }
    }
}

/// Facade compositor encapsulating `InstallerPowerLayer<InstallerCardLayer<InstallerCanvasLayer>>`
/// (`R15`) and rendering [`InstallerScene`] onto any [`Framebuffer`] with dirty tracking.
#[derive(Clone, Copy, Debug, Default)]
pub struct InstallerCompositor;

impl InstallerCompositor {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Renders `scene` onto `fb`, returning dirty-rect bounds for scanout flushes.
    pub fn render<F: Framebuffer>(&self, scene: &InstallerScene, fb: &mut F) -> GateRenderReport {
        let screen = Rect::new(0, 0, fb.width(), fb.height());
        let mut tracked = DirtyTrackedFramebuffer::new(fb);
        let pipeline =
            InstallerPowerLayer::new(InstallerCardLayer::new(InstallerCanvasLayer::new()));
        pipeline.paint(scene, screen, &mut tracked);
        GateRenderReport::new(tracked.dirty_rect(), tracked.pixels_written())
    }
}

#[cfg(test)]
mod tests {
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
    fn installer_compositor_renders_distinct_frames_across_languages_steps_errors_and_power_copy() {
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
            GatePowerMenuState::Closed,
            LanguageTag::EN,
            theme,
        ));
        let h_lang_de = render_hash(&InstallerScene::for_language(
            InstallerView::Language {
                selected: LanguageTag::DE,
                focus: LanguageFocus::German,
            },
            GatePowerMenuState::Closed,
            LanguageTag::DE,
            theme,
        ));
        let h_review_fresh = render_hash(&InstallerScene::for_language(
            InstallerView::Review {
                target: fresh_target,
                focus: ReviewFocus::Confirm,
            },
            GatePowerMenuState::Closed,
            LanguageTag::EN,
            theme,
        ));
        let h_review_update = render_hash(&InstallerScene::for_language(
            InstallerView::Review {
                target: update_target,
                focus: ReviewFocus::Confirm,
            },
            GatePowerMenuState::Closed,
            LanguageTag::DE,
            theme,
        ));
        let h_prog_25 = render_hash(&InstallerScene::for_language(
            InstallerView::Installing {
                target: fresh_target,
                progress: InstallerProgress::new(InstallerPhase::WritingSystem, 25),
            },
            GatePowerMenuState::Closed,
            LanguageTag::EN,
            theme,
        ));
        let h_prog_80 = render_hash(&InstallerScene::for_language(
            InstallerView::Installing {
                target: fresh_target,
                progress: InstallerProgress::new(InstallerPhase::VerifyingIntegrity, 80),
            },
            GatePowerMenuState::Closed,
            LanguageTag::EN,
            theme,
        ));
        let h_done = render_hash(&InstallerScene::for_language(
            InstallerView::Complete {
                active_slot: "Slot A",
                mode: InstallerMode::FreshInstall,
                focus: OutcomeFocus::Restart,
            },
            GatePowerMenuState::Closed,
            LanguageTag::EN,
            theme,
        ));
        let h_preflight_err = render_hash(&InstallerScene::for_language(
            InstallerView::PreFlightError {
                issue: InstallerIssue::NoTargetDisk,
                detail: InstallerDetail::empty(),
                focus: PreFlightErrorFocus::Restart,
            },
            GatePowerMenuState::Closed,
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
            GatePowerMenuState::Closed,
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
            GatePowerMenuState::Closed,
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
            GatePowerMenuState::Closed,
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
            GatePowerMenuState::Closed,
            LanguageTag::EN,
            theme,
        ));

        assert_ne!(h_lang_en, h_lang_de);
        assert_ne!(h_review_fresh, h_review_update);
        assert_ne!(h_prog_25, h_prog_80);
        assert_ne!(h_done, h_preflight_err);
        assert_ne!(h_preflight_err, h_preflight_err_detail);
        assert_ne!(h_write_err_fresh, h_write_err_fresh_detail);
        assert_ne!(h_write_err_fresh, h_write_err_update);
    }
}
