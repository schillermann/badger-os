//! Centered Badger Arcade action menu modal (`MenuModal`, `MenuButton`, `SoundButton`).

use core::fmt::Write;

use badger_compositor::{
    Color, Drawable, Font, Framebuffer, Rect, RoundedOutline, ScaledFont, SystemFont,
};

use crate::layout::ConsoleLayout;
use crate::session::{ConsoleMode, ConsoleSession, MenuAction};

use super::super::label::{StackStr, TextLabel};
use super::super::palette::{
    ACCENT_BLUE_GLOW, ACCENT_BLUE_SOFT, CARD_BORDER, DANGER_BORDER, DANGER_FILL, PILL_BG,
    TEXT_PRIMARY, TEXT_SECONDARY, TILE_BORDER_ACTIVE,
};
use super::{ModalCard, ModalMetrics, ModalTitle};

/// Centered menu overlay listing the current mode's [`MenuAction`] buttons.
pub(crate) struct MenuModal<'a> {
    session: &'a ConsoleSession,
    selected: usize,
    layout: ConsoleLayout,
}

impl<'a> MenuModal<'a> {
    pub(crate) const fn new(
        session: &'a ConsoleSession,
        selected: usize,
        layout: ConsoleLayout,
    ) -> Self {
        Self {
            session,
            selected,
            layout,
        }
    }
}

impl Drawable for MenuModal<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let scale = self.layout.text_scale();
        let actions = self.session.menu_actions();
        let menu = MenuModalLayout::for_session(self.session, self.layout);
        let focused = actions[self.selected.min(actions.len().saturating_sub(1))];
        let card = menu.card(focused, scale);
        card.draw(fb);

        let metrics = card.metrics();
        let modal = metrics.bounds();
        let btn_w = modal.width().saturating_sub(metrics.pad_x() * 2);
        let mut btn_y = metrics.header_div_y() + 9 * scale;
        for (idx, &action) in actions.iter().enumerate() {
            let is_selected = idx == self.selected;
            let btn_rect = Rect::new(modal.x() + metrics.pad_x(), btn_y, btn_w, menu.btn_h);

            if action == MenuAction::Sound {
                SoundButton::new(
                    btn_rect,
                    self.session.audio_volume().percent(),
                    is_selected,
                    scale,
                )
                .draw(fb);
            } else {
                MenuButton::new(btn_rect, action, is_selected, scale).draw(fb);
            }

            btn_y = btn_y.saturating_add(menu.btn_h + menu.btn_gap);
        }
    }
}

/// Shared sharp-cornered modal button background and selection outline.
struct ButtonFrame {
    bounds: Rect,
    fill: Color,
    border: Color,
    selected: bool,
}

impl ButtonFrame {
    const fn standard(bounds: Rect, selected: bool) -> Self {
        let (fill, border) = if selected {
            (ACCENT_BLUE_SOFT, ACCENT_BLUE_GLOW)
        } else {
            (PILL_BG, CARD_BORDER)
        };
        Self {
            bounds,
            fill,
            border,
            selected,
        }
    }

    const fn danger(bounds: Rect, selected: bool) -> Self {
        let (fill, border) = if selected {
            (DANGER_FILL, DANGER_BORDER)
        } else {
            (PILL_BG, CARD_BORDER)
        };
        Self {
            bounds,
            fill,
            border,
            selected,
        }
    }

    const fn text_color(&self) -> Color {
        if self.selected {
            TEXT_PRIMARY
        } else {
            TEXT_SECONDARY
        }
    }
}

impl Drawable for ButtonFrame {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        fb.fill_rect(self.bounds, self.fill);
        RoundedOutline::new(self.bounds, 0, self.border).draw(fb);
        if self.selected {
            RoundedOutline::new(self.bounds.inset(1), 0, TILE_BORDER_ACTIVE).draw(fb);
        }
    }
}

/// Standard menu action button with selection glow and danger styling for destructive actions.
struct MenuButton {
    bounds: Rect,
    action: MenuAction,
    selected: bool,
    scale: u32,
}

impl MenuButton {
    const fn new(bounds: Rect, action: MenuAction, selected: bool, scale: u32) -> Self {
        Self {
            bounds,
            action,
            selected,
            scale,
        }
    }

    const fn is_destructive(&self) -> bool {
        matches!(self.action, MenuAction::ExitGame | MenuAction::PowerOff)
    }
}

impl Drawable for MenuButton {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let frame = if self.is_destructive() {
            ButtonFrame::danger(self.bounds, self.selected)
        } else {
            ButtonFrame::standard(self.bounds, self.selected)
        };
        frame.draw(fb);
        TextLabel::centered(
            self.bounds,
            self.action.label(),
            self.scale,
            frame.text_color(),
        )
        .draw(fb);
    }
}

/// Interactive `SOUND` volume button with `< SOUND: 75% >` label and bottom volume meter bar.
struct SoundButton {
    bounds: Rect,
    percent: u8,
    selected: bool,
    scale: u32,
}

impl SoundButton {
    /// Widest possible formatted sound label (keeps modal width calculation coupled to this object).
    const MAX_LABEL: &'static str = "< SOUND: 100% >";

    const fn new(bounds: Rect, percent: u8, selected: bool, scale: u32) -> Self {
        Self {
            bounds,
            percent,
            selected,
            scale,
        }
    }

    fn format_label(&self) -> StackStr<20> {
        let mut out = StackStr::<20>::new();
        let (prefix, suffix) = if self.selected {
            ("< ", " >")
        } else {
            ("", "")
        };
        let _ = if self.percent == 0 {
            write!(out, "{prefix}SOUND: OFF{suffix}")
        } else {
            write!(out, "{prefix}SOUND: {}%{suffix}", self.percent)
        };
        out
    }
}

impl Drawable for SoundButton {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let frame = ButtonFrame::standard(self.bounds, self.selected);
        frame.draw(fb);

        let label = self.format_label();
        let label_rect = Rect::new(
            self.bounds.x(),
            self.bounds.y(),
            self.bounds.width(),
            self.bounds.height().saturating_sub(4 * self.scale),
        );
        TextLabel::centered(label_rect, label.as_str(), self.scale, frame.text_color()).draw(fb);

        // Compact retro volume meter bar along the bottom edge of the SOUND button.
        let bar_margin = 14 * self.scale;
        let bar_w = self.bounds.width().saturating_sub(bar_margin * 2);
        let bar_h = (3 * self.scale).max(2);
        let bar_x = self.bounds.x() + bar_margin;
        let bar_y = self.bounds.bottom().saturating_sub(bar_h + 4 * self.scale);
        fb.fill_rect(Rect::new(bar_x, bar_y, bar_w, bar_h), CARD_BORDER);
        let fill_w = (bar_w * u32::from(self.percent)) / 100;
        if fill_w > 0 {
            let bar_color = if self.selected {
                ACCENT_BLUE_GLOW
            } else {
                TEXT_SECONDARY
            };
            fb.fill_rect(Rect::new(bar_x, bar_y, fill_w, bar_h), bar_color);
        }
    }
}

/// Immutable text-fitted layout geometry for the centered Badger Arcade menu modal.
#[derive(Clone, Copy)]
struct MenuModalLayout {
    title: &'static str,
    bounds: Rect,
    pad_x: u32,
    pad_y: u32,
    header_h: u32,
    footer_h: u32,
    btn_h: u32,
    btn_gap: u32,
}

impl MenuModalLayout {
    const FOOTER_DEFAULT: &'static str = "UP/DOWN: MOVE  B3: OK  B2: BACK";
    const FOOTER_SOUND: &'static str = "LEFT/RIGHT: VOL  B3: OK  B2: BACK";

    const fn footer_for(action: MenuAction) -> &'static str {
        if matches!(action, MenuAction::Sound) {
            Self::FOOTER_SOUND
        } else {
            Self::FOOTER_DEFAULT
        }
    }

    fn for_session(session: &ConsoleSession, layout: ConsoleLayout) -> Self {
        let screen = layout.screen();
        let scale = layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let actions = session.menu_actions();

        let pad_x = 16 * scale;
        let pad_y = 12 * scale;
        let header_h = font.line_height() + 10 * scale;
        let footer_h = font.line_height() + 10 * scale;
        let btn_h = font.line_height() + 14 * scale;
        let btn_gap = 8 * scale;
        let btn_pad_x = 16 * scale;
        let btn_count = actions.len() as u32;
        let buttons_h = btn_count * btn_h + btn_count.saturating_sub(1) * btn_gap + 16 * scale;

        let title = match session.mode() {
            ConsoleMode::Launcher => "BADGER ARCADE MENU",
            ConsoleMode::Playing(_) => "GAME MENU",
        };
        let mut content_w = font.measure_width(title);
        for &action in actions {
            let label_w = if action == MenuAction::Sound {
                font.measure_width(SoundButton::MAX_LABEL)
            } else {
                font.measure_width(action.label())
            };
            content_w = content_w.max(label_w + btn_pad_x * 2);
        }
        let footer_w = font
            .measure_width(Self::FOOTER_DEFAULT)
            .max(font.measure_width(Self::FOOTER_SOUND));
        content_w = content_w.max(footer_w);

        let modal_w = (content_w + pad_x * 2).min(screen.width().saturating_sub(16 * scale));
        let modal_h = (pad_y * 2 + header_h + buttons_h + footer_h)
            .min(screen.height().saturating_sub(16 * scale));
        let modal_x = screen.x() + screen.width().saturating_sub(modal_w) / 2;
        let modal_y = screen.y() + screen.height().saturating_sub(modal_h) / 2;

        Self {
            title,
            bounds: Rect::new(modal_x, modal_y, modal_w, modal_h),
            pad_x,
            pad_y,
            header_h,
            footer_h,
            btn_h,
            btn_gap,
        }
    }

    fn card(&self, focused: MenuAction, scale: u32) -> ModalCard<'static> {
        let header_div_y = self.bounds.y() + self.pad_y + self.header_h;
        let footer_div_y = self
            .bounds
            .bottom()
            .saturating_sub(self.footer_h + self.pad_y / 2);
        let metrics = ModalMetrics::new(
            self.bounds,
            self.pad_x,
            self.pad_y,
            header_div_y,
            footer_div_y,
        );
        ModalCard::new(
            metrics,
            ModalTitle::Centered(self.title),
            Self::footer_for(focused),
            scale,
        )
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;

    use alloc::vec;
    use badger_compositor::{Framebuffer, SliceFramebuffer};

    use super::*;
    use crate::screen::palette::BG_BLACK;
    use crate::screen::ConsoleCompositor;
    use crate::session::ConsoleInput;

    #[test]
    fn game_menu_modal_is_text_fitted_square_and_centers_title() {
        let mut session = ConsoleSession::new();
        session.launch_selected();
        assert!(session.handle_input(ConsoleInput::ToggleMenu));

        let width = 1280;
        let height = 720;
        let layout = ConsoleLayout::for_screen(width, height);
        let menu = MenuModalLayout::for_session(&session, layout);
        let modal = menu.bounds;

        assert!(
            modal.width() < width * 48 / 100,
            "modal width {} must be narrower than 48% of screen ({})",
            modal.width(),
            width * 48 / 100
        );

        let mut pixels = vec![BG_BLACK.raw(); (width * height) as usize];
        let mut fb = SliceFramebuffer::new(&mut pixels, width, height).expect("valid fb");
        ConsoleCompositor::new().render(&session, &mut fb);

        assert_eq!(fb.get_pixel(modal.x(), modal.y()), ACCENT_BLUE_GLOW);
        assert_eq!(fb.get_pixel(modal.right() - 1, modal.y()), ACCENT_BLUE_GLOW);
        assert_eq!(
            fb.get_pixel(modal.x(), modal.bottom() - 1),
            ACCENT_BLUE_GLOW
        );
        assert_eq!(
            fb.get_pixel(modal.right() - 1, modal.bottom() - 1),
            ACCENT_BLUE_GLOW
        );

        let scale = layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let title_y = modal.y() + menu.pad_y;
        let mut min_ink_x = u32::MAX;
        let mut max_ink_x = 0u32;
        for y in title_y..(title_y + font.line_height()) {
            for x in modal.x()..modal.right() {
                if fb.get_pixel(x, y) == TEXT_PRIMARY {
                    min_ink_x = min_ink_x.min(x);
                    max_ink_x = max_ink_x.max(x);
                }
            }
        }
        assert!(min_ink_x <= max_ink_x, "title ink must be rendered");
        let left_gap = min_ink_x - modal.x();
        let right_gap = (modal.right() - 1) - max_ink_x;
        assert!(
            left_gap.abs_diff(right_gap) <= scale * 2,
            "GAME MENU title must be centered (left_gap={left_gap}, right_gap={right_gap})"
        );
    }
}
