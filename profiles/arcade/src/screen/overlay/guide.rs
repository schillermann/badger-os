//! Centered controller guide (`CONTROLS`) modal overlay.

use badger_compositor::{Drawable, Font, Framebuffer, Rect, ScaledFont, SystemFont};

use crate::help::{
    ControllerHelpArt, ControllerHelpContext, CONTROLLER_HELP_HEIGHT, CONTROLLER_HELP_SURFACE_ID,
    CONTROLLER_HELP_WIDTH,
};
use crate::layout::ConsoleLayout;
use crate::session::ConsoleSession;

use super::super::surface::MediaBlit;
use super::{ModalCard, ModalMetrics, ModalTitle};

/// Centered controller diagram modal with mode-aware button callouts.
pub(crate) struct HelpModal<'a> {
    session: &'a ConsoleSession,
    return_to_menu: bool,
    layout: ConsoleLayout,
}

impl<'a> HelpModal<'a> {
    const fn footer_for(ctx: ControllerHelpContext, return_to_menu: bool) -> &'static str {
        match (ctx, return_to_menu) {
            (ControllerHelpContext::Launcher, _) => "B2: BACK TO MENU",
            (_, true) => "B2: BACK TO MENU  |  START + SELECT: EXIT GAME",
            (_, false) => "B2 / SELECT: CLOSE  |  START + SELECT: EXIT GAME",
        }
    }

    pub(crate) const fn new(
        session: &'a ConsoleSession,
        return_to_menu: bool,
        layout: ConsoleLayout,
    ) -> Self {
        Self {
            session,
            return_to_menu,
            layout,
        }
    }
}

impl Drawable for HelpModal<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let screen = self.layout.screen();
        let scale = self.layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let ctx = ControllerHelpContext::from_mode(self.session.mode());

        let modal_w = (screen.width() * 82 / 100).max(240).min(screen.width());
        let modal_h = (screen.height() * 80 / 100).max(180).min(screen.height());
        let modal_x = screen.x() + screen.width().saturating_sub(modal_w) / 2;
        let modal_y = screen.y() + screen.height().saturating_sub(modal_h) / 2;
        let modal = Rect::new(modal_x, modal_y, modal_w, modal_h);

        let pad_x = 14 * scale;
        let pad_y = 10 * scale;
        let header_h = font.line_height() + 12 * scale;
        let footer_h = font.line_height() + 12 * scale;
        let metrics = ModalMetrics::new(
            modal,
            pad_x,
            pad_y,
            modal.y() + header_h + pad_y / 2,
            modal.bottom().saturating_sub(footer_h + pad_y / 2),
        );

        let close = if self.return_to_menu {
            "B2: BACK"
        } else {
            "B2: CLOSE"
        };
        let card = ModalCard::new(
            metrics,
            ModalTitle::LeftWithClose {
                title: ctx.title(),
                close,
            },
            Self::footer_for(ctx, self.return_to_menu),
            scale,
        );
        card.draw(fb);

        // Centered procedural controller illustration with English button callouts.
        let art_top = metrics.header_div_y() + 6 * scale;
        let art_bounds = Rect::new(
            modal.x() + pad_x,
            art_top,
            modal.width().saturating_sub(pad_x * 2),
            metrics.footer_div_y().saturating_sub(art_top + 4 * scale),
        );
        let art_rect =
            ConsoleLayout::fit_aspect(art_bounds, CONTROLLER_HELP_WIDTH, CONTROLLER_HELP_HEIGHT);
        let art = ControllerHelpArt::new(ctx);
        MediaBlit::new(
            art_rect,
            &art,
            CONTROLLER_HELP_SURFACE_ID,
            CONTROLLER_HELP_WIDTH,
            CONTROLLER_HELP_HEIGHT,
        )
        .draw(fb);
    }
}
