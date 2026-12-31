//! Fullscreen TV gameplay viewport with black letterbox margins, declarative HUD, and sidebar.

use badger_compositor::{
    Drawable, Framebuffer, GameHudLayout, GameHudPainter, Rect, RoundedOutline,
};

use crate::layout::ConsoleLayout;
use crate::session::ConsoleSession;

use super::label::ButtonHint;
use super::palette::{BG_BLACK, CARD_BORDER};
use super::surface::MediaBlit;

/// Aspect-ratio-preserving fullscreen gameplay scene for the active game in [`ConsoleSession`].
pub(crate) struct GameViewport<'a> {
    session: &'a ConsoleSession,
    layout: ConsoleLayout,
}

impl<'a> GameViewport<'a> {
    pub(crate) const fn new(session: &'a ConsoleSession, layout: ConsoleLayout) -> Self {
        Self { session, layout }
    }

    fn clear_margins<F: Framebuffer>(fb: &mut F, screen: Rect, viewport: Rect) {
        if viewport.y() > screen.y() {
            fb.fill_rect(
                Rect::new(screen.x(), screen.y(), screen.width(), viewport.y()),
                BG_BLACK,
            );
        }
        if viewport.bottom() < screen.bottom() {
            fb.fill_rect(
                Rect::new(
                    screen.x(),
                    viewport.bottom(),
                    screen.width(),
                    screen.bottom().saturating_sub(viewport.bottom()),
                ),
                BG_BLACK,
            );
        }
        if viewport.x() > screen.x() {
            fb.fill_rect(
                Rect::new(screen.x(), viewport.y(), viewport.x(), viewport.height()),
                BG_BLACK,
            );
        }
        if viewport.right() < screen.right() {
            fb.fill_rect(
                Rect::new(
                    viewport.right(),
                    viewport.y(),
                    screen.right().saturating_sub(viewport.right()),
                    viewport.height(),
                ),
                BG_BLACK,
            );
        }
    }
}

impl Drawable for GameViewport<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let Some((surface, meta)) = self.session.active_game_surface() else {
            fb.fill_rect(self.layout.screen(), BG_BLACK);
            return;
        };
        let screen = self.layout.screen();
        let hud = surface.game_hud(meta.game_surface_id());
        let hud_layout = hud.map(|h| {
            GameHudLayout::compute_for_hud(screen, meta.game_width(), meta.game_height(), &h)
        });
        let viewport = hud_layout
            .map(GameHudLayout::frame_rect)
            .unwrap_or_else(|| {
                self.layout
                    .game_viewport(meta.game_width(), meta.game_height())
            });
        let play_rect = hud_layout.map(GameHudLayout::play_rect).unwrap_or(viewport);

        // Fill only the outer black letterbox/pillarbox margins around the game viewport
        // (avoids painting the entire gameplay area twice on every ARMv6 frame).
        Self::clear_margins(fb, screen, viewport);

        // Subtle dark frame around the TV game viewport (clamped cleanly when flush at x = 0 / y = 0).
        let frame_x = viewport.x().saturating_sub(2);
        let frame_y = viewport.y().saturating_sub(2);
        let frame = Rect::new(
            frame_x,
            frame_y,
            viewport.right().saturating_add(2).saturating_sub(frame_x),
            viewport.bottom().saturating_add(2).saturating_sub(frame_y),
        );
        RoundedOutline::new(frame, 4, CARD_BORDER).draw(fb);

        MediaBlit::new(
            play_rect,
            surface,
            meta.game_surface_id(),
            meta.game_width(),
            meta.game_height(),
        )
        .draw(fb);

        if let (Some(hud), Some(hl)) = (hud, hud_layout) {
            GameHudPainter::new(hl).paint(fb, &hud);
        }

        // Compact top-edge Menu shortcut hint (`[SELECT] MENU`) placed in the top-right black margin.
        let scale = self.layout.text_scale();
        let menu_hint = ButtonHint::menu(scale);
        let (hint_w, hint_h) = menu_hint.size();
        let pad = 8 * scale;
        if screen.width() >= hint_w + pad * 2 {
            let hint_x = screen.right().saturating_sub(hint_w + pad);
            menu_hint.at(hint_x, pad).draw(fb);
        }

        // Optional live right-side ranking panel (e.g. Badger Maze live High Scores) placed in the
        // right pillarbox margin beneath `[SELECT] MENU`.
        if let (Some(hud), Some(hl)) = (hud, hud_layout) {
            let side_x = viewport.right().saturating_add(pad);
            let side_y = pad.saturating_add(hint_h).saturating_add(pad);
            let side_w = screen.right().saturating_sub(side_x).saturating_sub(pad);
            let side_h = screen.bottom().saturating_sub(side_y).saturating_sub(pad);
            if side_w > 0 && side_h > 0 {
                GameHudPainter::new(hl).paint_sidebar(
                    fb,
                    Rect::new(side_x, side_y, side_w, side_h),
                    &hud,
                );
            }
        }
    }
}
