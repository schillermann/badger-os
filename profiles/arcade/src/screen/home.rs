//! Badger Arcade home screen (`HomeScreen`, `HomeHeader`, `GameTile`, `SelectedGameBanner`).

use badger_compositor::{
    Drawable, Font, Framebuffer, MediaSurfaceSource, Rect, RoundedOutline, ScaledFont, SystemFont,
};

use crate::catalog::{BuiltinCoverArt, GameId, COVER_HEIGHT, COVER_WIDTH, SCREENSHOT_COUNT};
use crate::layout::ConsoleLayout;
use crate::session::{ConsoleSession, SLIDESHOW_FRAME_COUNT};

use super::label::{ButtonHint, TextLabel};
use super::palette::{
    ACCENT_BLUE_GLOW, ACCENT_BLUE_SOFT, BG_BLACK, CARD_BG, HEADER_DIVIDER, STATUS_ONLINE,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TILE_BORDER_ACTIVE, TILE_BORDER_IDLE,
};
use super::surface::{DimmedSurface, MediaBlit};

/// Full black-background Badger Arcade home screen (header, game tiles, selected info banner).
pub(crate) struct HomeScreen<'a> {
    session: &'a ConsoleSession,
    layout: ConsoleLayout,
}

impl<'a> HomeScreen<'a> {
    pub(crate) const fn new(session: &'a ConsoleSession, layout: ConsoleLayout) -> Self {
        Self { session, layout }
    }
}

impl Drawable for HomeScreen<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        fb.fill_rect(self.layout.screen(), BG_BLACK);
        HomeHeader::new(self.session, self.layout).draw(fb);
        for index in 0..GameId::ALL.len() {
            GameTile::new(self.session, self.layout, index).draw(fb);
        }
        SelectedGameBanner::new(self.session, self.layout).draw(fb);
    }
}

/// Top title bar with brand badge, centered menu shortcut hint, and connected gamepad status.
pub(crate) struct HomeHeader<'a> {
    session: &'a ConsoleSession,
    layout: ConsoleLayout,
}

impl<'a> HomeHeader<'a> {
    pub(crate) const fn new(session: &'a ConsoleSession, layout: ConsoleLayout) -> Self {
        Self { session, layout }
    }

    fn gamepad_status_label(&self) -> &'static str {
        match self.session.connected_gamepad_count() {
            0 => "NO GAMEPAD",
            1 => "GAMEPAD: 1 CONNECTED",
            2 => "GAMEPAD: 2 CONNECTED",
            3 => "GAMEPAD: 3 CONNECTED",
            _ => "GAMEPAD: 4 CONNECTED",
        }
    }
}

impl Drawable for HomeHeader<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let header = self.layout.header();
        let scale = self.layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let text_y = header.y() + header.height().saturating_sub(font.line_height()) / 2;

        // Subtle blue accent bar on the left.
        let badge_h = font.line_height();
        let badge_w = 4 * scale;
        fb.fill_rect(
            Rect::new(header.x(), text_y, badge_w, badge_h),
            ACCENT_BLUE_GLOW,
        );

        let title_x = header.x() + badge_w + 8 * scale;
        TextLabel::left(
            Rect::new(
                title_x,
                header.y(),
                header.right().saturating_sub(title_x),
                header.height(),
            ),
            "BADGER ARCADE",
            scale,
            TEXT_PRIMARY,
        )
        .draw(fb);

        // Connected controller status label on the right (plain text, not a button badge).
        let status_color = if self.session.connected_gamepad_count() > 0 {
            STATUS_ONLINE
        } else {
            TEXT_SECONDARY
        };
        TextLabel::right(header, self.gamepad_status_label(), scale, status_color).draw(fb);

        // Centered top-edge Menu shortcut hint (`[SELECT] MENU`).
        let menu_hint = ButtonHint::menu(scale);
        let (help_w, help_h) = menu_hint.size();
        let help_x = header.x() + header.width().saturating_sub(help_w) / 2;
        let help_y = header.y() + header.height().saturating_sub(help_h) / 2;
        menu_hint.at(help_x, help_y).draw(fb);

        // Thin horizontal divider beneath the header.
        fb.fill_rect(
            Rect::new(
                header.x(),
                header.bottom().saturating_sub(1),
                header.width(),
                1,
            ),
            HEADER_DIVIDER,
        );
    }
}

/// Single square game tile with procedural cover art or active in-tile gameplay slideshow.
pub(crate) struct GameTile<'a> {
    session: &'a ConsoleSession,
    layout: ConsoleLayout,
    index: usize,
}

impl<'a> GameTile<'a> {
    pub(crate) const fn new(
        session: &'a ConsoleSession,
        layout: ConsoleLayout,
        index: usize,
    ) -> Self {
        Self {
            session,
            layout,
            index,
        }
    }
}

impl Drawable for GameTile<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let Some(&game) = GameId::ALL.get(self.index) else {
            return;
        };
        let Some(placement) = self.layout.grid_tile_placement(
            self.index,
            self.session.selected_index(),
            self.session.scroll_row(),
        ) else {
            return;
        };

        let meta = game.metadata();
        let outer = placement.outer();

        if placement.is_selected() {
            // Sharp-cornered glowing blue outer accent + crisp white inner highlight frame.
            fb.fill_rect(outer, ACCENT_BLUE_SOFT);
            RoundedOutline::new(outer, 0, ACCENT_BLUE_GLOW).draw(fb);
            RoundedOutline::new(outer.inset(1), 0, ACCENT_BLUE_GLOW).draw(fb);
            RoundedOutline::new(outer.inset(2), 0, TILE_BORDER_ACTIVE).draw(fb);
        } else {
            fb.fill_rect(outer, CARD_BG);
            RoundedOutline::new(outer, 0, TILE_BORDER_IDLE).draw(fb);
        }

        let inner = placement.cover();
        let scale = self.layout.text_scale();
        let dots_band_h = if placement.is_selected() {
            8 * scale
        } else {
            0
        };
        let art_area = Rect::new(
            inner.x(),
            inner.y(),
            inner.width(),
            inner.height().saturating_sub(dots_band_h),
        );
        fb.fill_rect(inner, BG_BLACK);

        let slide = if placement.is_selected() {
            self.session.slideshow_frame()
        } else {
            0
        };
        if placement.is_selected() && slide > 0 {
            let reel = self.session.preview_reel();
            let (surface_id, src_w, src_h) = reel.surface_spec();
            let slot = (slide - 1).min(SCREENSHOT_COUNT - 1);
            let fit = ConsoleLayout::fit_aspect(art_area, src_w, src_h);
            MediaBlit::new(fit, reel.screenshot(slot), surface_id, src_w, src_h).draw(fb);
        } else {
            let covers = BuiltinCoverArt::new();
            let fit = ConsoleLayout::fit_aspect(art_area, COVER_WIDTH, COVER_HEIGHT);
            let dimmed = DimmedSurface::new(&covers);
            let source: &dyn MediaSurfaceSource = if placement.is_selected() {
                &covers
            } else {
                &dimmed
            };
            MediaBlit::new(
                fit,
                source,
                meta.cover_surface_id(),
                COVER_WIDTH,
                COVER_HEIGHT,
            )
            .draw(fb);
        }

        // Subtle slideshow indicator dots along the bottom edge of the selected square tile.
        if placement.is_selected() && dots_band_h > 0 {
            let dot = 3 * scale;
            let gap = 5 * scale;
            let total_w = (SLIDESHOW_FRAME_COUNT as u32) * dot
                + (SLIDESHOW_FRAME_COUNT as u32).saturating_sub(1) * gap;
            let start_x = inner.x() + inner.width().saturating_sub(total_w) / 2;
            let dot_y = art_area.bottom() + dots_band_h.saturating_sub(dot) / 2;
            for i in 0..SLIDESHOW_FRAME_COUNT {
                let x = start_x + (i as u32) * (dot + gap);
                let color = if i == slide {
                    TILE_BORDER_ACTIVE
                } else {
                    TEXT_MUTED
                };
                fb.fill_rect(Rect::new(x, dot_y, dot, dot), color);
            }
        }
    }
}

/// Bottom banner displaying title, subtitle, tagline, and launch CTA for the selected game.
pub(crate) struct SelectedGameBanner<'a> {
    session: &'a ConsoleSession,
    layout: ConsoleLayout,
}

impl<'a> SelectedGameBanner<'a> {
    pub(crate) const fn new(session: &'a ConsoleSession, layout: ConsoleLayout) -> Self {
        Self { session, layout }
    }
}

impl Drawable for SelectedGameBanner<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let band = self.layout.info_band();
        let meta = self.session.selected_metadata();
        let scale = self.layout.text_scale();
        let title_font = ScaledFont::new(SystemFont::new(), scale + 1);
        let sub_font = ScaledFont::new(SystemFont::new(), scale);

        title_font.paint_text(fb, band.x(), band.y(), meta.title(), TEXT_PRIMARY);

        let sub_y = band.y() + title_font.line_height() + 4 * scale;
        sub_font.paint_text(fb, band.x(), sub_y, meta.subtitle(), meta.accent());

        let tag_x = band.x() + sub_font.measure_width(meta.subtitle()) + 16 * scale;
        if tag_x + sub_font.measure_width(meta.tagline()) <= band.right() {
            sub_font.paint_text(fb, tag_x, sub_y, meta.tagline(), TEXT_SECONDARY);
        }

        // Right-aligned gamepad launch hint (`[B3] PLAY`).
        let cta_hint = ButtonHint::play(scale);
        let (cta_w, _) = cta_hint.size();
        cta_hint
            .at(band.right().saturating_sub(cta_w), band.y() + 2 * scale)
            .draw(fb);
    }
}
