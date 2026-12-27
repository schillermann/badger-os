//! Always-visible persistent Central Intent Search bar ([`SearchBarLayer`]), in-place ranked
//! proposals dropdown ([`IntentOverlayLayer`]), and centered, focus-locked Trusted-Path Power
//! modal ([`PowerModalLayer`]).

use badger_intent::{CommandInvocation, IntentPrompt};

use super::cards::{FilledBox, SharpBordered};
use super::RenderLayer;
use crate::font::Font;
use crate::scene::{
    DesktopLayoutMetrics, DesktopScene, DesktopStrings, ErrorModalState, ErrorModalText, KeyHint,
    PowerAction, PowerModalCopy, PowerModalGeometry, PowerModalState, ShortcutPopupState,
    ShortcutSheet,
};
use crate::surface::{ClippedFramebuffer, Color, Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;

/// Immutable [`Drawable`] painting plain free-text or placeholder prompt content inside `rect`.
#[derive(Clone, Copy)]
struct PlainPrompt<'a> {
    rect: Rect,
    text: &'a str,
    placeholder: &'a str,
    theme: DesktopTheme,
}

impl<'a> PlainPrompt<'a> {
    const fn new(rect: Rect, text: &'a str, placeholder: &'a str, theme: DesktopTheme) -> Self {
        Self {
            rect,
            text,
            placeholder,
            theme,
        }
    }
}

impl Drawable for PlainPrompt<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (label, color) = if self.text.is_empty() {
            (self.placeholder, self.theme.text_muted)
        } else {
            (self.text, self.theme.text)
        };
        let font = self.theme.chrome_font();
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(fb, self.rect.x().saturating_add(10), text_y, label, color);
    }
}

/// Immutable [`Drawable`] painting a crisp accented badge for a recognized Intent command token
/// (e.g. `[ title ]`, `[ titel ]`, `[ tag ]`).
#[derive(Clone, Copy)]
struct CommandBadge<'a> {
    rect: Rect,
    token: &'a str,
    theme: DesktopTheme,
}

impl<'a> CommandBadge<'a> {
    const PAD_X: u32 = 6;
    const PAD_Y: u32 = 3;

    const fn new(rect: Rect, token: &'a str, theme: DesktopTheme) -> Self {
        Self { rect, token, theme }
    }

    fn bounds(&self) -> Rect {
        let font = self.theme.chrome_font();
        let max_h = self.rect.height().saturating_sub(6);
        let badge_h = font
            .line_height()
            .saturating_add(Self::PAD_Y * 2)
            .min(max_h);
        let badge_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(badge_h) / 2);
        let badge_w = font
            .measure_width(self.token)
            .saturating_add(Self::PAD_X * 2);
        Rect::new(self.rect.x().saturating_add(6), badge_y, badge_w, badge_h)
    }

    fn right(&self) -> u32 {
        self.bounds().right()
    }
}

impl Drawable for CommandBadge<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let badge = self.bounds();
        if badge.is_empty() {
            return;
        }
        SharpBordered::new(
            FilledBox::new(badge, self.theme.accent_soft),
            badge,
            self.theme.accent,
        )
        .draw(fb);
        let font = self.theme.chrome_font();
        let text_x = badge.x().saturating_add(Self::PAD_X);
        let text_y = badge
            .y()
            .saturating_add(badge.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(fb, text_x, text_y, self.token, self.theme.accent);
    }
}

/// Immutable [`Drawable`] composing a [`CommandBadge`] with its parameter slice (or localized
/// parameter placeholder while empty).
#[derive(Clone, Copy)]
struct CommandPrompt<'a> {
    rect: Rect,
    invocation: CommandInvocation<'a>,
    placeholder: &'a str,
    theme: DesktopTheme,
}

impl<'a> CommandPrompt<'a> {
    const fn new(
        rect: Rect,
        invocation: CommandInvocation<'a>,
        placeholder: &'a str,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            invocation,
            placeholder,
            theme,
        }
    }
}

impl Drawable for CommandPrompt<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let badge = CommandBadge::new(self.rect, self.invocation.token(), self.theme);
        badge.draw(fb);
        let (label, color) = if self.invocation.argument().is_empty() {
            (self.placeholder, self.theme.text_muted)
        } else {
            (self.invocation.argument(), self.theme.text)
        };
        let font = self.theme.chrome_font();
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(fb, badge.right().saturating_add(8), text_y, label, color);
    }
}

/// Immutable [`Drawable`] painting a sharp-cornered query/placeholder input box inside `rect`
/// (compose with [`SharpBordered`] when an outer frame is required).
#[derive(Clone, Copy)]
struct SearchPromptBox<'a> {
    rect: Rect,
    bg: Color,
    scene: &'a DesktopScene<'a>,
}

impl<'a> SearchPromptBox<'a> {
    const fn new(rect: Rect, bg: Color, scene: &'a DesktopScene<'a>) -> Self {
        Self { rect, bg, scene }
    }
}

impl Drawable for SearchPromptBox<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let intent = self.scene.intent();
        let theme = self.scene.theme();
        let strings = self.scene.chrome().strings();
        FilledBox::new(self.rect, self.bg).draw(fb);
        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(2));
        match intent.prompt() {
            IntentPrompt::Plain(text) => {
                PlainPrompt::new(self.rect, text, strings.search_placeholder(), theme)
                    .draw(&mut clipped);
            }
            IntentPrompt::Command(invocation) => {
                let pack = strings.language_pack();
                CommandPrompt::new(
                    self.rect,
                    invocation,
                    invocation.placeholder_for(&pack),
                    theme,
                )
                .draw(&mut clipped);
            }
        }
    }
}

/// [`RenderLayer`] decorator painting the always-visible persistent Intent Search bar cleanly
/// above workspace apps (side-by-side with the status pill on wide displays, stacked below it on
/// narrow displays, hidden in Fullscreen).
#[derive(Clone, Copy, Debug)]
pub struct SearchBarLayer<L> {
    origin: L,
}

impl<L> SearchBarLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for SearchBarLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        if let Some(bar) = metrics.search_bar() {
            let theme = scene.theme();
            let active = scene.is_search_active();
            let bg = if active { theme.card_bg } else { theme.pill_bg };
            let border = if active {
                theme.accent
            } else {
                theme.pill_border
            };
            SharpBordered::new(SearchPromptBox::new(bar, bg, scene), bar, border).draw(fb);
        }
    }
}

/// Immutable [`Drawable`] painting the non-dimming Central Intent proposals card inside `panel`
/// Immutable [`Drawable`] painting one ranked Intent Search proposal row (highlight + label).
#[derive(Clone, Copy)]
struct ProposalRow<'a> {
    rect: Rect,
    label: &'a str,
    selected: bool,
    theme: DesktopTheme,
}

impl<'a> ProposalRow<'a> {
    const fn new(rect: Rect, label: &'a str, selected: bool, theme: DesktopTheme) -> Self {
        Self {
            rect,
            label,
            selected,
            theme,
        }
    }
}

impl Drawable for ProposalRow<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        if self.selected {
            FilledBox::new(self.rect, self.theme.accent_soft).draw(fb);
        }
        let font = self.theme.chrome_font();
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(
            fb,
            self.rect.x().saturating_add(8),
            text_y,
            self.label,
            self.theme.text,
        );
    }
}

/// [`Drawable`] decorator overlaying a right-aligned shortcut legend onto `origin` whenever the
/// proposal exposes an associated keyboard shortcut.
#[derive(Clone, Copy)]
struct WithShortcutBadge<'a, D> {
    origin: D,
    rect: Rect,
    badge: &'a str,
    theme: DesktopTheme,
}

impl<'a, D> WithShortcutBadge<'a, D> {
    const fn new(origin: D, rect: Rect, badge: &'a str, theme: DesktopTheme) -> Self {
        Self {
            origin,
            rect,
            badge,
            theme,
        }
    }
}

impl<D: Drawable> Drawable for WithShortcutBadge<'_, D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);
        if self.badge.is_empty() {
            return;
        }
        let font = self.theme.chrome_font();
        let text_w = font.measure_width(self.badge);
        let text_x = self.rect.right().saturating_sub(text_w.saturating_add(8));
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(fb, text_x, text_y, self.badge, self.theme.accent);
    }
}

/// starting at `list_top`.
#[derive(Clone, Copy)]
struct IntentProposalsCard<'a> {
    panel: Rect,
    list_top: u32,
    scene: &'a DesktopScene<'a>,
}

impl<'a> IntentProposalsCard<'a> {
    const fn new(panel: Rect, list_top: u32, scene: &'a DesktopScene<'a>) -> Self {
        Self {
            panel,
            list_top,
            scene,
        }
    }
}

impl Drawable for IntentProposalsCard<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let intent = self.scene.intent();
        let theme = self.scene.theme();

        let border = if self.scene.is_search_active() {
            theme.accent
        } else {
            theme.border_soft
        };
        SharpBordered::new(
            FilledBox::new(self.panel, theme.card_bg),
            self.panel,
            border,
        )
        .draw(fb);

        let mut clipped = ClippedFramebuffer::new(fb, self.panel.inset(2));
        let mut row_y = self.list_top;
        let row_h = theme.ui_scale().intent_row_height();
        let pack = self.scene.chrome().strings().language_pack();
        for (idx, item) in intent.proposals().iter().enumerate() {
            if row_y.saturating_add(row_h) > self.panel.bottom().saturating_sub(6) {
                break;
            }
            let row_rect = Rect::new(
                self.panel.x().saturating_add(10),
                row_y,
                self.panel.width().saturating_sub(20),
                row_h,
            );
            let label = item.label_for(&pack);
            let row = ProposalRow::new(row_rect, label.as_str(), idx == intent.selected(), theme);
            let badge = item.shortcut_badge().unwrap_or("");
            WithShortcutBadge::new(row, row_rect, badge, theme).draw(&mut clipped);
            row_y = row_y.saturating_add(row_h.saturating_add(2));
        }
    }
}

/// [`Drawable`] decorator overlaying an embedded [`SearchPromptBox`] at the top of `origin`
/// (used in Fullscreen where the persistent top bar is hidden).
#[derive(Clone, Copy)]
struct WithEmbeddedSearchPrompt<'a, D> {
    origin: D,
    panel: Rect,
    scene: &'a DesktopScene<'a>,
}

impl<'a, D> WithEmbeddedSearchPrompt<'a, D> {
    const fn new(origin: D, panel: Rect, scene: &'a DesktopScene<'a>) -> Self {
        Self {
            origin,
            panel,
            scene,
        }
    }
}

impl<D: Drawable> Drawable for WithEmbeddedSearchPrompt<'_, D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);
        let theme = self.scene.theme();
        let input_h = theme.ui_scale().intent_row_height();
        let input_rect = Rect::new(
            self.panel.x().saturating_add(10),
            self.panel.y().saturating_add(10),
            self.panel.width().saturating_sub(20),
            input_h,
        );
        let mut clipped = ClippedFramebuffer::new(fb, self.panel.inset(2));
        SearchPromptBox::new(input_rect, theme.card_subtle_bg, self.scene).draw(&mut clipped);
    }
}

/// [`RenderLayer`] decorator painting the non-dimming in-place Central Intent Surface proposals
/// dropdown (including `Switch to: …` open tasks).
#[derive(Clone, Copy, Debug)]
pub struct IntentOverlayLayer<L> {
    origin: L,
}

impl<L> IntentOverlayLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for IntentOverlayLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        if !scene.intent().is_open() {
            return;
        }
        let panel = metrics.overlays().intent_panel();
        if metrics.search_bar().is_some() {
            IntentProposalsCard::new(panel, panel.y().saturating_add(8), scene).draw(fb);
        } else {
            let input_h = scene.theme().ui_scale().intent_row_height();
            let list_top = panel.y().saturating_add(input_h).saturating_add(18);
            WithEmbeddedSearchPrompt::new(
                IntentProposalsCard::new(panel, list_top, scene),
                panel,
                scene,
            )
            .draw(fb);
        }
    }
}

/// Immutable [`Drawable`] painting the Trusted-Path header strip of the Power modal.
#[derive(Clone, Copy)]
struct PowerModalHeader {
    rect: Rect,
    copy: PowerModalCopy,
    theme: DesktopTheme,
}

impl PowerModalHeader {
    const fn new(rect: Rect, copy: PowerModalCopy, theme: DesktopTheme) -> Self {
        Self { rect, copy, theme }
    }
}

impl Drawable for PowerModalHeader {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let font = self.theme.chrome_font();
        fb.fill_rect(self.rect, self.theme.accent_soft);
        fb.fill_rect(
            Rect::new(
                self.rect.x(),
                self.rect.bottom().saturating_sub(1),
                self.rect.width(),
                1,
            ),
            self.theme.border_soft,
        );
        let tag_y = self.rect.y().saturating_add(7);
        font.paint_text(
            fb,
            self.rect.x().saturating_add(12),
            tag_y,
            self.copy.tag(),
            self.theme.accent,
        );
        let title_y = tag_y.saturating_add(font.line_height()).saturating_add(5);
        font.paint_text(
            fb,
            self.rect.x().saturating_add(12),
            title_y,
            self.copy.title(),
            self.theme.text,
        );
    }
}

/// Immutable [`Drawable`] painting one selectable option row inside the Trusted-Path Power modal.
#[derive(Clone, Copy)]
struct PowerModalOptionRow {
    rect: Rect,
    action: PowerAction,
    selected: bool,
    copy: PowerModalCopy,
    theme: DesktopTheme,
}

impl PowerModalOptionRow {
    const fn new(
        rect: Rect,
        action: PowerAction,
        selected: bool,
        copy: PowerModalCopy,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            action,
            selected,
            copy,
            theme,
        }
    }

    const fn palette(&self) -> (Color, Color, Color) {
        if self.selected {
            let fill = if self.action.is_destructive() {
                self.theme.err
            } else {
                self.theme.accent
            };
            (fill, fill, Color::rgb(0xff, 0xff, 0xff))
        } else if self.action.is_destructive() {
            (self.theme.err_bg, self.theme.err_border, self.theme.err)
        } else {
            (
                self.theme.card_chrome_bg,
                self.theme.border_soft,
                self.theme.text,
            )
        }
    }
}

impl Drawable for PowerModalOptionRow {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let font = self.theme.chrome_font();
        let (bg, border, ink) = self.palette();
        SharpBordered::new(FilledBox::new(self.rect, bg), self.rect, border).draw(fb);
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        let marker = if self.selected { ">" } else { " " };
        let marker_x = self.rect.x().saturating_add(8);
        font.paint_text(fb, marker_x, text_y, marker, ink);
        let label_x = marker_x
            .saturating_add(font.measure_width(">"))
            .saturating_add(7);
        font.paint_text(
            fb,
            label_x,
            text_y,
            self.copy.action_label(self.action),
            ink,
        );
    }
}

/// Immutable slice of [`PowerAction`] rows paired with its currently highlighted index.
#[derive(Clone, Copy)]
pub(super) struct PowerActionList<'a> {
    actions: &'a [PowerAction],
    selected: usize,
}

impl<'a> PowerActionList<'a> {
    pub(super) const fn new(actions: &'a [PowerAction], selected: usize) -> Self {
        Self { actions, selected }
    }
}

/// Immutable [`Drawable`] composing the centered Trusted-Path Power modal surface (shared
/// identically between the installed desktop and the standalone System Installer, 4 fields).
#[derive(Clone, Copy)]
pub(super) struct PowerModalCard<'a> {
    geometry: PowerModalGeometry,
    options: PowerActionList<'a>,
    copy: PowerModalCopy,
    theme: DesktopTheme,
}

impl<'a> PowerModalCard<'a> {
    pub(super) const fn new(
        geometry: PowerModalGeometry,
        options: PowerActionList<'a>,
        copy: PowerModalCopy,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            geometry,
            options,
            copy,
            theme,
        }
    }
}

impl Drawable for PowerModalCard<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let modal = self.geometry.bounds();
        SharpBordered::new(
            SharpBordered::new(
                FilledBox::new(modal, self.theme.card_bg),
                modal.inset(1),
                self.theme.accent,
            ),
            modal,
            self.theme.accent,
        )
        .draw(fb);

        let mut clipped = ClippedFramebuffer::new(fb, modal.inset(2));
        let header_h = self.geometry.header_height().saturating_sub(10);
        let header = Rect::new(
            modal.x().saturating_add(2),
            modal.y().saturating_add(2),
            modal.width().saturating_sub(4),
            header_h,
        );
        PowerModalHeader::new(header, self.copy, self.theme).draw(&mut clipped);

        for (idx, action) in self.options.actions.iter().copied().enumerate() {
            if let Some(row) = self.geometry.option_rect(idx) {
                PowerModalOptionRow::new(
                    row,
                    action,
                    idx == self.options.selected,
                    self.copy,
                    self.theme,
                )
                .draw(&mut clipped);
            }
        }

        let footer_font = self.theme.chrome_font();
        let footer_h = self.geometry.footer_height();
        let footer_y = modal
            .bottom()
            .saturating_sub(footer_h)
            .saturating_add(footer_h.saturating_sub(footer_font.line_height()) / 2);
        footer_font.paint_text(
            &mut clipped,
            modal.x().saturating_add(14),
            footer_y,
            self.copy.footer(),
            self.theme.text_muted,
        );
    }
}

/// [`RenderLayer`] decorator painting the centered, focus-locked Trusted-Path Power & Session
/// modal (`Log Out`, `Restart`, `Shut Down`, `Cancel`) above all workspace chrome.
#[derive(Clone, Copy, Debug)]
pub struct PowerModalLayer<L> {
    origin: L,
}

impl<L> PowerModalLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for PowerModalLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        if let PowerModalState::Open { selected } = scene.chrome().power_modal() {
            PowerModalCard::new(
                metrics.overlays().power_modal_geometry(),
                PowerActionList::new(&PowerAction::ALL, selected),
                scene.chrome().strings().power_modal_copy(),
                scene.theme(),
            )
            .draw(fb);
        }
    }
}

/// Immutable [`Drawable`] painting the header band of [`ShortcutPopupCard`].
#[derive(Clone, Copy)]
struct ShortcutPopupHeader<'a> {
    rect: Rect,
    heading: &'a str,
    title: &'a str,
    theme: DesktopTheme,
}

impl<'a> ShortcutPopupHeader<'a> {
    const fn new(rect: Rect, heading: &'a str, title: &'a str, theme: DesktopTheme) -> Self {
        Self {
            rect,
            heading,
            title,
            theme,
        }
    }
}

impl Drawable for ShortcutPopupHeader<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        FilledBox::new(self.rect, self.theme.accent_soft).draw(fb);
        let font = self.theme.chrome_font();
        let header_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        font.paint_text(
            fb,
            self.rect.x().saturating_add(14),
            header_y,
            self.heading,
            self.theme.text,
        );
        if !self.title.is_empty() {
            let title_w = font.measure_width(self.title);
            let title_x = self.rect.right().saturating_sub(title_w.saturating_add(14));
            font.paint_text(fb, title_x, header_y, self.title, self.theme.accent);
        }
        FilledBox::new(
            Rect::new(self.rect.x(), self.rect.bottom(), self.rect.width(), 1),
            self.theme.border_soft,
        )
        .draw(fb);
    }
}

/// Immutable [`Drawable`] painting one `(key, action)` row inside [`ShortcutPopupCard`].
#[derive(Clone, Copy)]
struct ShortcutPopupRow {
    rect: Rect,
    action_offset_x: u32,
    hint: KeyHint,
    theme: DesktopTheme,
}

impl ShortcutPopupRow {
    const fn new(rect: Rect, action_offset_x: u32, hint: KeyHint, theme: DesktopTheme) -> Self {
        Self {
            rect,
            action_offset_x,
            hint,
            theme,
        }
    }
}

impl Drawable for ShortcutPopupRow {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let font = self.theme.chrome_font();
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        let key_x = self.rect.x().saturating_add(14);
        let action_x = self.rect.x().saturating_add(self.action_offset_x);
        font.paint_text(fb, key_x, text_y, self.hint.key(), self.theme.accent);
        font.paint_text(
            fb,
            action_x,
            text_y,
            self.hint.action(),
            self.theme.text_soft,
        );
    }
}

/// Immutable font-measured layout geometry for [`ShortcutPopupCard`], preventing column overlap or
/// text clipping across text scales and localized labels.
#[derive(Clone, Copy)]
struct ShortcutPopupMetrics {
    modal: Rect,
    header_h: u32,
    row_h: u32,
    footer_h: u32,
    action_offset_x: u32,
}

impl ShortcutPopupMetrics {
    const PAD_Y: u32 = 10;

    fn compute(
        sheet: ShortcutSheet,
        strings: DesktopStrings,
        theme: DesktopTheme,
        screen_w: u32,
        screen_h: u32,
    ) -> Self {
        let font = theme.chrome_font();
        let line_h = font.line_height();
        let row_h = line_h.saturating_add(10).max(22);
        let header_h = line_h.saturating_add(20).max(34);
        let footer_h = line_h.saturating_add(14).max(24);

        let mut max_key_w = 0u32;
        let mut max_action_w = 0u32;
        for &hint in sheet.entries() {
            max_key_w = max_key_w.max(font.measure_width(hint.key()));
            max_action_w = max_action_w.max(font.measure_width(hint.action()));
        }
        let action_offset_x = max_key_w.saturating_add(34).max(140);
        let rows_w = action_offset_x
            .saturating_add(max_action_w)
            .saturating_add(20);
        let header_w = font
            .measure_width(strings.shortcuts_header())
            .saturating_add(font.measure_width(sheet.title()))
            .saturating_add(56);
        let footer_w = font
            .measure_width(strings.shortcuts_footer())
            .saturating_add(36);
        let max_w = screen_w.saturating_sub(40);
        let max_h = screen_h.saturating_sub(48);
        let width = rows_w.max(header_w).max(footer_w).max(360).min(max_w);
        let rows = sheet.entries().len().max(1) as u32;
        let ideal_h = header_h
            .saturating_add(Self::PAD_Y * 2)
            .saturating_add(rows.saturating_mul(row_h))
            .saturating_add(footer_h);
        let height = ideal_h.min(max_h);
        let x = screen_w.saturating_sub(width) / 2;
        let y = screen_h.saturating_sub(height) / 2;
        Self {
            modal: Rect::new(x, y, width, height),
            header_h,
            row_h,
            footer_h,
            action_offset_x,
        }
    }
}

/// Immutable [`Drawable`] composing the centered `Alt+?` shortcut reference popup for the active mode.
#[derive(Clone, Copy)]
struct ShortcutPopupCard {
    sheet: ShortcutSheet,
    strings: DesktopStrings,
    theme: DesktopTheme,
}

impl ShortcutPopupCard {
    const fn new(sheet: ShortcutSheet, strings: DesktopStrings, theme: DesktopTheme) -> Self {
        Self {
            sheet,
            strings,
            theme,
        }
    }
}

impl Drawable for ShortcutPopupCard {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let layout = ShortcutPopupMetrics::compute(
            self.sheet,
            self.strings,
            self.theme,
            fb.width(),
            fb.height(),
        );
        let modal = layout.modal;
        SharpBordered::new(
            SharpBordered::new(
                FilledBox::new(modal, self.theme.card_bg),
                modal.inset(1),
                self.theme.accent,
            ),
            modal,
            self.theme.accent,
        )
        .draw(fb);

        let mut clipped = ClippedFramebuffer::new(fb, modal.inset(2));
        let header = Rect::new(
            modal.x().saturating_add(2),
            modal.y().saturating_add(2),
            modal.width().saturating_sub(4),
            layout.header_h,
        );
        ShortcutPopupHeader::new(
            header,
            self.strings.shortcuts_header(),
            self.sheet.title(),
            self.theme,
        )
        .draw(&mut clipped);

        let list_top = header.bottom().saturating_add(ShortcutPopupMetrics::PAD_Y);
        let list_bottom = modal.bottom().saturating_sub(layout.footer_h);
        for (idx, &hint) in self.sheet.entries().iter().enumerate() {
            let row_y = list_top.saturating_add((idx as u32).saturating_mul(layout.row_h));
            if row_y.saturating_add(layout.row_h) > list_bottom {
                break;
            }
            let row = Rect::new(
                modal.x().saturating_add(2),
                row_y,
                modal.width().saturating_sub(4),
                layout.row_h,
            );
            ShortcutPopupRow::new(row, layout.action_offset_x, hint, self.theme).draw(&mut clipped);
        }

        let font = self.theme.chrome_font();
        let footer_y = modal
            .bottom()
            .saturating_sub(layout.footer_h)
            .saturating_add(layout.footer_h.saturating_sub(font.line_height()) / 2);
        font.paint_text(
            &mut clipped,
            modal.x().saturating_add(16),
            footer_y,
            self.strings.shortcuts_footer(),
            self.theme.text_muted,
        );
    }
}

/// [`RenderLayer`] decorator painting the centered `?` shortcut reference popup for the active
/// mode above workspace cards and the command bar (and below [`PowerModalLayer`]).
#[derive(Clone, Copy, Debug)]
pub struct ShortcutPopupLayer<L> {
    origin: L,
}

impl<L> ShortcutPopupLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for ShortcutPopupLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        if let ShortcutPopupState::Open(sheet) = scene.chrome().shortcut_popup() {
            ShortcutPopupCard::new(sheet, scene.chrome().strings(), scene.theme()).draw(fb);
        }
    }
}

/// Immutable layout snapshot computed for the centered compositor Error modal.
#[derive(Clone, Copy)]
struct ErrorModalMetrics {
    modal: Rect,
    header_h: u32,
    footer_h: u32,
}

impl ErrorModalMetrics {
    const PAD_X: u32 = 18;
    const PAD_Y: u32 = 14;

    fn compute(text: ErrorModalText, theme: DesktopTheme, screen_w: u32, screen_h: u32) -> Self {
        let chrome_font = theme.chrome_font();
        let body_font = theme.body_font();
        let max_text_w = chrome_font
            .measure_width(text.tag())
            .max(body_font.measure_width(text.title()))
            .max(body_font.measure_width(text.detail()))
            .max(chrome_font.measure_width(text.footer()));

        let width = max_text_w
            .saturating_add(Self::PAD_X * 2 + 8)
            .max(320)
            .min(screen_w.saturating_sub(40));
        let header_h = chrome_font
            .line_height()
            .saturating_add(body_font.line_height())
            .saturating_add(22);
        let detail_h = body_font.line_height().saturating_add(Self::PAD_Y * 2);
        let footer_h = chrome_font.line_height().saturating_add(18);
        let height = header_h
            .saturating_add(detail_h)
            .saturating_add(footer_h)
            .min(screen_h.saturating_sub(40));
        let modal = Rect::new(
            screen_w.saturating_sub(width) / 2,
            screen_h.saturating_sub(height) / 2,
            width,
            height,
        );
        Self {
            modal,
            header_h,
            footer_h,
        }
    }
}

/// Immutable [`Drawable`] painting the tinted error header band (`tag` + `title` + hairline).
#[derive(Clone, Copy)]
struct ErrorModalHeader {
    rect: Rect,
    text: ErrorModalText,
    theme: DesktopTheme,
}

impl ErrorModalHeader {
    const fn new(rect: Rect, text: ErrorModalText, theme: DesktopTheme) -> Self {
        Self { rect, text, theme }
    }
}

impl Drawable for ErrorModalHeader {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        FilledBox::new(self.rect, self.theme.err_bg).draw(fb);
        FilledBox::new(
            Rect::new(
                self.rect.x(),
                self.rect.bottom().saturating_sub(1),
                self.rect.width(),
                1,
            ),
            self.theme.err_border,
        )
        .draw(fb);

        let chrome_font = self.theme.chrome_font();
        let body_font = self.theme.body_font();
        let text_x = self.rect.x().saturating_add(ErrorModalMetrics::PAD_X - 2);
        let tag_y = self.rect.y().saturating_add(8);
        chrome_font.paint_text(fb, text_x, tag_y, self.text.tag(), self.theme.err);
        let title_y = tag_y
            .saturating_add(chrome_font.line_height())
            .saturating_add(6);
        body_font.paint_text(fb, text_x, title_y, self.text.title(), self.theme.text);
    }
}

/// Immutable [`Drawable`] composing the centered compositor Error modal card from
/// [`ErrorModalMetrics`], [`SharpBordered`], [`FilledBox`], and [`ErrorModalHeader`].
#[derive(Clone, Copy)]
struct ErrorModalCard {
    text: ErrorModalText,
    theme: DesktopTheme,
}

impl ErrorModalCard {
    const fn new(text: ErrorModalText, theme: DesktopTheme) -> Self {
        Self { text, theme }
    }
}

impl Drawable for ErrorModalCard {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let layout = ErrorModalMetrics::compute(self.text, self.theme, fb.width(), fb.height());
        let modal = layout.modal;
        SharpBordered::with_thickness(
            FilledBox::new(modal, self.theme.card_bg),
            modal,
            self.theme.err,
            2,
        )
        .draw(fb);

        let mut clipped = ClippedFramebuffer::new(fb, modal.inset(2));
        let header = Rect::new(
            modal.x().saturating_add(2),
            modal.y().saturating_add(2),
            modal.width().saturating_sub(4),
            layout.header_h,
        );
        ErrorModalHeader::new(header, self.text, self.theme).draw(&mut clipped);

        let text_x = modal.x().saturating_add(ErrorModalMetrics::PAD_X);
        let body_font = self.theme.body_font();
        let chrome_font = self.theme.chrome_font();
        body_font.paint_text(
            &mut clipped,
            text_x,
            header.bottom().saturating_add(ErrorModalMetrics::PAD_Y),
            self.text.detail(),
            self.theme.text_soft,
        );
        let footer_y = modal
            .bottom()
            .saturating_sub(layout.footer_h)
            .saturating_add(layout.footer_h.saturating_sub(chrome_font.line_height()) / 2);
        chrome_font.paint_text(
            &mut clipped,
            text_x,
            footer_y,
            self.text.footer(),
            self.theme.text_muted,
        );
    }
}

/// [`RenderLayer`] decorator painting the centered compositor Error modal whenever
/// [`ErrorModalState::Open`] is active (above workspace cards & shortcut popup, below
/// [`PowerModalLayer`]).
#[derive(Clone, Copy, Debug)]
pub struct ErrorModalLayer<L> {
    origin: L,
}

impl<L> ErrorModalLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for ErrorModalLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        if let ErrorModalState::Open(kind) = scene.chrome().error_modal() {
            let text = scene.chrome().strings().error_modal_text(kind);
            ErrorModalCard::new(text, scene.theme()).draw(fb);
        }
    }
}
