//! Pure `#![no_std]`, zero-heap TV console pixel compositor rendering [`ConsoleSession`]
//! onto any hardware-blind [`Framebuffer`] (pure black background, game preview tiles with
//! procedural covers, 3 live gameplay screenshots for the selected tile, and fullscreen gameplay).

use core::fmt::{self, Write};

use badger_compositor::{
    Color, Drawable, Font, Framebuffer, GameHudLayout, GameHudPainter, MediaSurfaceSource, Rect,
    RoundedBox, RoundedOutline, ScaledFont, SystemFont,
};

use crate::catalog::{BuiltinCoverArt, GameId, COVER_HEIGHT, COVER_WIDTH, SCREENSHOT_COUNT};
use crate::help::{
    ControllerHelpArt, ControllerHelpContext, CONTROLLER_HELP_HEIGHT, CONTROLLER_HELP_SURFACE_ID,
    CONTROLLER_HELP_WIDTH,
};
use crate::layout::ConsoleLayout;
use crate::session::{
    ConsoleModal, ConsoleMode, ConsoleSession, ConsoleStatusBar, MenuAction, RenderDirty,
    SLIDESHOW_FRAME_COUNT,
};

// --- Badger Arcade Dark OLED Palette ---
const BG_BLACK: Color = Color::rgb(0x00, 0x00, 0x00);
const HEADER_DIVIDER: Color = Color::rgb(0x16, 0x22, 0x38);
const ACCENT_BLUE_GLOW: Color = Color::rgb(0x1E, 0x78, 0xFF);
const ACCENT_BLUE_SOFT: Color = Color::rgb(0x10, 0x36, 0x74);
const DANGER_FILL: Color = Color::rgb(0x46, 0x16, 0x1E);
const DANGER_BORDER: Color = Color::rgb(0xF0, 0x48, 0x56);
const TILE_BORDER_IDLE: Color = Color::rgb(0x28, 0x30, 0x3E);
const TILE_BORDER_ACTIVE: Color = Color::rgb(0xF2, 0xF7, 0xFF);
const CARD_BG: Color = Color::rgb(0x0E, 0x11, 0x18);
const CARD_BORDER: Color = Color::rgb(0x26, 0x32, 0x46);
const TEXT_PRIMARY: Color = Color::rgb(0xF4, 0xF7, 0xFC);
const TEXT_SECONDARY: Color = Color::rgb(0x98, 0xA8, 0xC2);
const TEXT_MUTED: Color = Color::rgb(0x68, 0x76, 0x8E);
const PILL_BG: Color = Color::rgb(0x16, 0x20, 0x32);

/// Stateless Badger Arcade TV desktop renderer operating on `&mut dyn Framebuffer`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConsoleCompositor;

impl ConsoleCompositor {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Renders the complete current [`ConsoleSession`] frame (either the black-background tile
    /// launcher or the active fullscreen game) into `fb`.
    pub fn render<F: Framebuffer + ?Sized>(&self, session: &ConsoleSession, fb: &mut F) {
        let layout = ConsoleLayout::for_screen(fb.width(), fb.height());

        match session.mode() {
            ConsoleMode::Launcher => {
                fb.fill_rect(layout.screen(), BG_BLACK);
                self.render_launcher(session, layout, fb);
            }
            ConsoleMode::Playing(_) => self.render_playing(session, layout, fb),
        }

        match session.modal() {
            ConsoleModal::None => {}
            ConsoleModal::Menu { selected } => {
                self.render_menu_modal(session, selected, layout, fb);
            }
            ConsoleModal::Controls { return_to_menu } => {
                self.render_help_modal(session, return_to_menu, layout, fb);
            }
            ConsoleModal::About => {
                self.render_about_modal(session, layout, fb);
            }
        }
    }

    /// Renders only the damaged [`RenderDirty`] region of `session` into `fb`, avoiding full-screen
    /// repaints on 1 Hz modal ticks, in-tile slideshow advances, or modal interactions.
    pub fn render_dirty<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        dirty: RenderDirty,
        fb: &mut F,
    ) {
        let layout = ConsoleLayout::for_screen(fb.width(), fb.height());
        match dirty {
            RenderDirty::None => {}
            RenderDirty::Full => self.render(session, fb),
            RenderDirty::SelectedTile if session.mode() == ConsoleMode::Launcher => {
                self.render_single_tile(session, layout, session.selected_index(), fb);
            }
            RenderDirty::LauncherSelection { prev, next }
                if session.mode() == ConsoleMode::Launcher =>
            {
                self.render_single_tile(session, layout, prev, fb);
                if next != prev {
                    self.render_single_tile(session, layout, next, fb);
                }
                fb.fill_rect(layout.info_band(), BG_BLACK);
                self.render_selected_info(session, layout, fb);
            }
            RenderDirty::Modal => match session.modal() {
                ConsoleModal::None => self.render(session, fb),
                ConsoleModal::Menu { selected } => {
                    self.render_menu_modal(session, selected, layout, fb);
                }
                ConsoleModal::Controls { return_to_menu } => {
                    self.render_help_modal(session, return_to_menu, layout, fb);
                }
                ConsoleModal::About => {
                    self.render_about_modal(session, layout, fb);
                }
            },
            _ => self.render(session, fb),
        }
    }

    fn render_launcher<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        self.render_header(session, layout, fb);
        self.render_tiles(session, layout, fb);
        self.render_selected_info(session, layout, fb);
    }

    fn render_header<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        let header = layout.header();
        let scale = layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let text_y = header.y() + header.height().saturating_sub(font.line_height()) / 2;

        // Subtle blue accent bar on the left.
        let badge_h = font.line_height();
        let badge_w = 4 * scale;
        fb.fill_rect(
            Rect::new(header.x(), text_y, badge_w, badge_h),
            ACCENT_BLUE_GLOW,
        );

        let mut fb_ref = fb;
        font.paint_text(
            &mut fb_ref,
            header.x() + badge_w + 8 * scale,
            text_y,
            "BADGER ARCADE",
            TEXT_PRIMARY,
        );

        // Connected controller status label on the right (plain text, not a button badge).
        let pad_label = match session.connected_gamepad_count() {
            0 => "NO GAMEPAD",
            1 => "GAMEPAD: 1 CONNECTED",
            2 => "GAMEPAD: 2 CONNECTED",
            3 => "GAMEPAD: 3 CONNECTED",
            _ => "GAMEPAD: 4 CONNECTED",
        };
        let label_w = font.measure_width(pad_label);
        let label_x = header.right().saturating_sub(label_w);
        font.paint_text(
            &mut fb_ref,
            label_x,
            text_y,
            pad_label,
            if session.connected_gamepad_count() > 0 {
                Color::rgb(0x64, 0xE6, 0x9C)
            } else {
                TEXT_SECONDARY
            },
        );

        // Centered top-edge Menu shortcut hint (`[SELECT] MENU`).
        let menu_hint = ButtonHint::menu(scale);
        let (help_w, help_h) = menu_hint.size();
        let help_x = header.x() + header.width().saturating_sub(help_w) / 2;
        let help_y = header.y() + header.height().saturating_sub(help_h) / 2;
        menu_hint.paint(&mut fb_ref, help_x, help_y);

        // Thin horizontal divider beneath the header.
        fb_ref.fill_rect(
            Rect::new(
                header.x(),
                header.bottom().saturating_sub(1),
                header.width(),
                1,
            ),
            HEADER_DIVIDER,
        );
    }

    fn render_tiles<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        for index in 0..GameId::ALL.len() {
            self.render_single_tile(session, layout, index, fb);
        }
    }

    fn render_single_tile<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        layout: ConsoleLayout,
        index: usize,
        fb: &mut F,
    ) {
        let Some(&game) = GameId::ALL.get(index) else {
            return;
        };
        let Some(placement) =
            layout.grid_tile_placement(index, session.selected_index(), session.scroll_row())
        else {
            return;
        };

        let meta = game.metadata();
        let outer = placement.outer();
        let mut fb_ref = fb;

        if placement.is_selected() {
            // Sharp-cornered glowing blue outer accent + crisp white inner highlight frame.
            fb_ref.fill_rect(outer, ACCENT_BLUE_SOFT);
            RoundedOutline::new(outer, 0, ACCENT_BLUE_GLOW).draw(&mut fb_ref);
            RoundedOutline::new(outer.inset(1), 0, ACCENT_BLUE_GLOW).draw(&mut fb_ref);
            RoundedOutline::new(outer.inset(2), 0, TILE_BORDER_ACTIVE).draw(&mut fb_ref);
        } else {
            fb_ref.fill_rect(outer, CARD_BG);
            RoundedOutline::new(outer, 0, TILE_BORDER_IDLE).draw(&mut fb_ref);
        }

        let inner = placement.cover();
        let scale = layout.text_scale();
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
        fb_ref.fill_rect(inner, BG_BLACK);

        let slide = if placement.is_selected() {
            session.slideshow_frame()
        } else {
            0
        };
        if placement.is_selected() && slide > 0 {
            let reel = session.preview_reel();
            let (surface_id, src_w, src_h) = reel.surface_spec();
            let slot = (slide - 1).min(SCREENSHOT_COUNT - 1);
            let fit = ConsoleLayout::fit_aspect(art_area, src_w, src_h);
            blit_media_surface(
                &mut fb_ref,
                fit,
                reel.screenshot(slot),
                surface_id,
                src_w,
                src_h,
                false,
            );
        } else {
            let covers = BuiltinCoverArt::new();
            let fit = ConsoleLayout::fit_aspect(art_area, COVER_WIDTH, COVER_HEIGHT);
            blit_media_surface(
                &mut fb_ref,
                fit,
                &covers,
                meta.cover_surface_id(),
                COVER_WIDTH,
                COVER_HEIGHT,
                !placement.is_selected(),
            );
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
                fb_ref.fill_rect(Rect::new(x, dot_y, dot, dot), color);
            }
        }
    }

    fn render_selected_info<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        let band = layout.info_band();
        let meta = session.selected_metadata();
        let scale = layout.text_scale();
        let title_font = ScaledFont::new(SystemFont::new(), scale + 1);
        let sub_font = ScaledFont::new(SystemFont::new(), scale);
        let mut fb_ref = fb;

        title_font.paint_text(&mut fb_ref, band.x(), band.y(), meta.title(), TEXT_PRIMARY);

        let sub_y = band.y() + title_font.line_height() + 4 * scale;
        sub_font.paint_text(&mut fb_ref, band.x(), sub_y, meta.subtitle(), meta.accent());

        let tag_x = band.x() + sub_font.measure_width(meta.subtitle()) + 16 * scale;
        if tag_x + sub_font.measure_width(meta.tagline()) <= band.right() {
            sub_font.paint_text(&mut fb_ref, tag_x, sub_y, meta.tagline(), TEXT_SECONDARY);
        }

        // Right-aligned gamepad launch hint (`[B3] PLAY`).
        let cta_hint = ButtonHint::new("B3", "PLAY", ACCENT_BLUE_GLOW, ACCENT_BLUE_GLOW, scale);
        let (cta_w, _) = cta_hint.size();
        cta_hint.paint(
            &mut fb_ref,
            band.right().saturating_sub(cta_w),
            band.y() + 2 * scale,
        );
    }

    fn render_playing<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        let Some((surface, meta)) = session.active_game_surface() else {
            fb.fill_rect(layout.screen(), BG_BLACK);
            return;
        };
        let screen = layout.screen();
        let hud = surface.game_hud(meta.game_surface_id());
        let hud_layout = hud.map(|h| {
            GameHudLayout::compute_for_hud(screen, meta.game_width(), meta.game_height(), &h)
        });
        let viewport = hud_layout
            .map(GameHudLayout::frame_rect)
            .unwrap_or_else(|| layout.game_viewport(meta.game_width(), meta.game_height()));
        let play_rect = hud_layout.map(GameHudLayout::play_rect).unwrap_or(viewport);
        let mut fb_ref = fb;

        // Fill only the outer black letterbox/pillarbox margins around the game viewport
        // (avoids painting the entire gameplay area twice on every ARMv6 frame).
        let frame = Rect::new(
            viewport.x().saturating_sub(2),
            viewport.y().saturating_sub(2),
            viewport.width().saturating_add(4),
            viewport.height().saturating_add(4),
        );
        if viewport.y() > screen.y() {
            fb_ref.fill_rect(
                Rect::new(screen.x(), screen.y(), screen.width(), viewport.y()),
                BG_BLACK,
            );
        }
        if viewport.bottom() < screen.bottom() {
            fb_ref.fill_rect(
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
            fb_ref.fill_rect(
                Rect::new(screen.x(), viewport.y(), viewport.x(), viewport.height()),
                BG_BLACK,
            );
        }
        if viewport.right() < screen.right() {
            fb_ref.fill_rect(
                Rect::new(
                    viewport.right(),
                    viewport.y(),
                    screen.right().saturating_sub(viewport.right()),
                    viewport.height(),
                ),
                BG_BLACK,
            );
        }

        // Subtle dark frame around the centered TV game viewport.
        RoundedOutline::new(frame, 4, CARD_BORDER).draw(&mut fb_ref);

        blit_media_surface(
            &mut fb_ref,
            play_rect,
            surface,
            meta.game_surface_id(),
            meta.game_width(),
            meta.game_height(),
            false,
        );

        if let (Some(hud), Some(hl)) = (hud, hud_layout) {
            GameHudPainter::new(hl).paint(&mut fb_ref, &hud);
        }

        // Compact top-edge Menu shortcut hint (`[SELECT] MENU`) placed in the top-right black margin.
        let scale = layout.text_scale();
        let menu_hint = ButtonHint::menu(scale);
        let (hint_w, hint_h) = menu_hint.size();
        let pad = 8 * scale;
        if screen.width() >= hint_w + pad * 2 {
            let hint_x = screen.right().saturating_sub(hint_w + pad);
            menu_hint.paint(&mut fb_ref, hint_x, pad);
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
                    &mut fb_ref,
                    Rect::new(side_x, side_y, side_w, side_h),
                    &hud,
                );
            }
        }
    }

    fn render_menu_modal<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        selected: usize,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        let scale = layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let actions = session.menu_actions();
        let menu = MenuModalLayout::for_session(session, layout);
        let modal = menu.bounds;
        let mut fb_ref = fb;

        // Sharp-cornered elevated OLED modal card with bright blue accent border.
        ModalFrame(modal).draw(&mut fb_ref);

        // Centered top modal title bar (English).
        let title_w = font.measure_width(menu.title);
        let title_x = modal.x() + modal.width().saturating_sub(title_w) / 2;
        let title_y = modal.y() + menu.pad_y;
        font.paint_text(&mut fb_ref, title_x, title_y, menu.title, TEXT_PRIMARY);

        let header_div_y = modal.y() + menu.pad_y + menu.header_h;
        fb_ref.fill_rect(
            Rect::new(
                modal.x() + menu.pad_x,
                header_div_y,
                modal.width().saturating_sub(menu.pad_x * 2),
                1,
            ),
            HEADER_DIVIDER,
        );

        // Stacked action buttons (`SOUND`, `CONTROLS`, `ABOUT`, `EXIT GAME` / `POWER OFF`).
        let btn_w = modal.width().saturating_sub(menu.pad_x * 2);
        let mut btn_y = header_div_y + 9 * scale;
        for (idx, &action) in actions.iter().enumerate() {
            let is_selected = idx == selected;
            let btn_rect = Rect::new(modal.x() + menu.pad_x, btn_y, btn_w, menu.btn_h);

            let (fill, border, text_color) = if is_selected {
                if matches!(action, MenuAction::ExitGame | MenuAction::PowerOff) {
                    (DANGER_FILL, DANGER_BORDER, TEXT_PRIMARY)
                } else {
                    (ACCENT_BLUE_SOFT, ACCENT_BLUE_GLOW, TEXT_PRIMARY)
                }
            } else {
                (PILL_BG, CARD_BORDER, TEXT_SECONDARY)
            };

            fb_ref.fill_rect(btn_rect, fill);
            RoundedOutline::new(btn_rect, 0, border).draw(&mut fb_ref);
            if is_selected {
                RoundedOutline::new(btn_rect.inset(1), 0, TILE_BORDER_ACTIVE).draw(&mut fb_ref);
            }

            if action == MenuAction::Sound {
                let pct = session.audio_volume().percent();
                let label_obj = SoundButtonLabel::new(pct, is_selected);
                let label = label_obj.as_str();
                let label_w = font.measure_width(label);
                let text_x = btn_rect.x() + btn_rect.width().saturating_sub(label_w) / 2;
                let text_y = btn_rect.y()
                    + btn_rect
                        .height()
                        .saturating_sub(font.line_height() + 4 * scale)
                        / 2;
                font.paint_text(&mut fb_ref, text_x, text_y, label, text_color);

                // Compact retro volume meter bar along the bottom edge of the SOUND button.
                let bar_margin = 14 * scale;
                let bar_w = btn_rect.width().saturating_sub(bar_margin * 2);
                let bar_h = (3 * scale).max(2);
                let bar_x = btn_rect.x() + bar_margin;
                let bar_y = btn_rect.bottom().saturating_sub(bar_h + 4 * scale);
                fb_ref.fill_rect(Rect::new(bar_x, bar_y, bar_w, bar_h), CARD_BORDER);
                let fill_w = (bar_w * u32::from(pct)) / 100;
                if fill_w > 0 {
                    let bar_color = if is_selected {
                        ACCENT_BLUE_GLOW
                    } else {
                        TEXT_SECONDARY
                    };
                    fb_ref.fill_rect(Rect::new(bar_x, bar_y, fill_w, bar_h), bar_color);
                }
            } else {
                let label = action.label();
                let label_w = font.measure_width(label);
                let text_x = btn_rect.x() + btn_rect.width().saturating_sub(label_w) / 2;
                let text_y =
                    btn_rect.y() + btn_rect.height().saturating_sub(font.line_height()) / 2;
                font.paint_text(&mut fb_ref, text_x, text_y, label, text_color);
            }

            btn_y = btn_y.saturating_add(menu.btn_h + menu.btn_gap);
        }

        // Bottom control hint bar (English).
        let footer_div_y = modal
            .bottom()
            .saturating_sub(menu.footer_h + menu.pad_y / 2);
        fb_ref.fill_rect(
            Rect::new(
                modal.x() + menu.pad_x,
                footer_div_y,
                modal.width().saturating_sub(menu.pad_x * 2),
                1,
            ),
            HEADER_DIVIDER,
        );
        let focused = actions[selected.min(actions.len().saturating_sub(1))];
        let footer_text = MenuModalLayout::footer_for(focused);
        let footer_w = font.measure_width(footer_text);
        let footer_x = modal.x() + modal.width().saturating_sub(footer_w) / 2;
        let footer_y = footer_div_y
            + (modal
                .bottom()
                .saturating_sub(footer_div_y)
                .saturating_sub(font.line_height()))
                / 2;
        font.paint_text(&mut fb_ref, footer_x, footer_y, footer_text, TEXT_SECONDARY);
    }

    fn render_help_modal<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        return_to_menu: bool,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        let screen = layout.screen();
        let scale = layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let ctx = ControllerHelpContext::from_mode(session.mode());
        let mut fb_ref = fb;

        let modal_w = (screen.width() * 82 / 100).max(240).min(screen.width());
        let modal_h = (screen.height() * 80 / 100).max(180).min(screen.height());
        let modal_x = screen.x() + screen.width().saturating_sub(modal_w) / 2;
        let modal_y = screen.y() + screen.height().saturating_sub(modal_h) / 2;
        let modal = Rect::new(modal_x, modal_y, modal_w, modal_h);

        // Sharp-cornered elevated OLED modal card with bright blue accent border.
        ModalFrame(modal).draw(&mut fb_ref);

        let pad_x = 14 * scale;
        let pad_y = 10 * scale;
        let header_h = font.line_height() + 12 * scale;
        let footer_h = font.line_height() + 12 * scale;

        // Top modal title bar (English).
        let title_y = modal.y() + pad_y;
        font.paint_text(
            &mut fb_ref,
            modal.x() + pad_x,
            title_y,
            ctx.title(),
            TEXT_PRIMARY,
        );

        let close_label = if return_to_menu {
            "B2: BACK"
        } else {
            "B2: CLOSE"
        };
        let close_w = font.measure_width(close_label);
        let close_x = modal.right().saturating_sub(close_w + pad_x);
        if close_x > modal.x() + pad_x + font.measure_width(ctx.title()) + 8 * scale {
            font.paint_text(&mut fb_ref, close_x, title_y, close_label, ACCENT_BLUE_GLOW);
        }

        let header_div_y = modal.y() + header_h + pad_y / 2;
        fb_ref.fill_rect(
            Rect::new(
                modal.x() + pad_x,
                header_div_y,
                modal.width().saturating_sub(pad_x * 2),
                1,
            ),
            HEADER_DIVIDER,
        );

        // Centered procedural controller illustration with English button callouts.
        let art_top = header_div_y + 6 * scale;
        let footer_div_y = modal.bottom().saturating_sub(footer_h + pad_y / 2);
        let art_bounds = Rect::new(
            modal.x() + pad_x,
            art_top,
            modal.width().saturating_sub(pad_x * 2),
            footer_div_y.saturating_sub(art_top + 4 * scale),
        );
        let art_rect =
            ConsoleLayout::fit_aspect(art_bounds, CONTROLLER_HELP_WIDTH, CONTROLLER_HELP_HEIGHT);
        let art = ControllerHelpArt::new(ctx);
        blit_media_surface(
            &mut fb_ref,
            art_rect,
            &art,
            CONTROLLER_HELP_SURFACE_ID,
            CONTROLLER_HELP_WIDTH,
            CONTROLLER_HELP_HEIGHT,
            false,
        );

        // Bottom exit-shortcut summary bar (English).
        fb_ref.fill_rect(
            Rect::new(
                modal.x() + pad_x,
                footer_div_y,
                modal.width().saturating_sub(pad_x * 2),
                1,
            ),
            HEADER_DIVIDER,
        );
        let footer_text = "SELECT: MENU  |  START + SELECT: EXIT GAME";
        let footer_w = font.measure_width(footer_text);
        let footer_x = modal.x() + modal.width().saturating_sub(footer_w) / 2;
        let footer_y = footer_div_y
            + (modal
                .bottom()
                .saturating_sub(footer_div_y)
                .saturating_sub(font.line_height()))
                / 2;
        font.paint_text(&mut fb_ref, footer_x, footer_y, footer_text, TEXT_SECONDARY);
    }

    fn render_about_modal<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        let screen = layout.screen();
        let scale = layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let diag = AboutDiagnostics::from_status(session.status_bar());
        let rows = diag.rows();
        let mut fb_ref = fb;

        let pad_x = 16 * scale;
        let pad_y = 12 * scale;
        let header_h = font.line_height() + 10 * scale;
        let footer_h = font.line_height() + 10 * scale;
        let row_h = font.line_height() + 10 * scale;
        let body_h = (rows.len() as u32) * row_h + 16 * scale;

        let modal_w = (screen.width() * 68 / 100)
            .max(280 * scale)
            .min(screen.width().saturating_sub(16 * scale));
        let modal_h = (pad_y * 2 + header_h + body_h + footer_h)
            .min(screen.height().saturating_sub(16 * scale));
        let modal_x = screen.x() + screen.width().saturating_sub(modal_w) / 2;
        let modal_y = screen.y() + screen.height().saturating_sub(modal_h) / 2;
        let modal = Rect::new(modal_x, modal_y, modal_w, modal_h);

        // Sharp-cornered elevated OLED modal card with bright blue accent border.
        ModalFrame(modal).draw(&mut fb_ref);

        // Top modal title bar (English).
        let title = "ABOUT";
        let title_y = modal.y() + pad_y;
        font.paint_text(&mut fb_ref, modal.x() + pad_x, title_y, title, TEXT_PRIMARY);

        let close_label = "B2: BACK";
        let close_w = font.measure_width(close_label);
        let close_x = modal.right().saturating_sub(close_w + pad_x);
        if close_x > modal.x() + pad_x + font.measure_width(title) + 8 * scale {
            font.paint_text(&mut fb_ref, close_x, title_y, close_label, ACCENT_BLUE_GLOW);
        }

        let header_div_y = modal.y() + pad_y + header_h;
        fb_ref.fill_rect(
            Rect::new(
                modal.x() + pad_x,
                header_div_y,
                modal.width().saturating_sub(pad_x * 2),
                1,
            ),
            HEADER_DIVIDER,
        );

        let label_x = modal.x() + pad_x;
        let value_col_x = label_x + font.measure_width("HID REPORT") + 14 * scale;
        let mut row_y = header_div_y + 10 * scale;
        for (label, value, value_color) in rows {
            let text_y = row_y + row_h.saturating_sub(font.line_height()) / 2;
            font.paint_text(&mut fb_ref, label_x, text_y, label, TEXT_MUTED);
            let value_w = font.measure_width(value);
            let value_x = modal
                .right()
                .saturating_sub(pad_x + value_w)
                .max(value_col_x);
            font.paint_text(&mut fb_ref, value_x, text_y, value, value_color);
            row_y = row_y.saturating_add(row_h);
        }

        // Bottom control hint bar (English).
        let footer_div_y = modal.bottom().saturating_sub(footer_h + pad_y / 2);
        fb_ref.fill_rect(
            Rect::new(
                modal.x() + pad_x,
                footer_div_y,
                modal.width().saturating_sub(pad_x * 2),
                1,
            ),
            HEADER_DIVIDER,
        );
        let footer_text = "B2 / ESC: BACK";
        let footer_w = font.measure_width(footer_text);
        let footer_x = modal.x() + modal.width().saturating_sub(footer_w) / 2;
        let footer_y = footer_div_y
            + (modal
                .bottom()
                .saturating_sub(footer_div_y)
                .saturating_sub(font.line_height()))
                / 2;
        font.paint_text(&mut fb_ref, footer_x, footer_y, footer_text, TEXT_SECONDARY);
    }
}

/// Immutable zero-heap formatted diagnostic rows displayed inside the `ABOUT` modal.
struct AboutDiagnostics {
    version: &'static str,
    uptime: StackStr<32>,
    usb_link: StackStr<32>,
    usb_poll: StackStr<64>,
    hid_report: StackStr<32>,
}

impl AboutDiagnostics {
    /// Code-free primary constructor.
    const fn new(
        version: &'static str,
        uptime: StackStr<32>,
        usb_link: StackStr<32>,
        usb_poll: StackStr<64>,
        hid_report: StackStr<32>,
    ) -> Self {
        Self {
            version,
            uptime,
            usb_link,
            usb_poll,
            hid_report,
        }
    }

    /// Formats a [`ConsoleStatusBar`] snapshot into immutable display strings.
    fn from_status(status: ConsoleStatusBar) -> Self {
        let mut uptime = StackStr::<32>::new();
        let secs = status.uptime_secs();
        let hours = secs / 3_600;
        let mins = (secs % 3_600) / 60;
        let rem_secs = secs % 60;
        let _ = write!(uptime, "{hours:02}:{mins:02}:{rem_secs:02} ({secs}S)");

        let mut usb_link = StackStr::<32>::new();
        let mut usb_poll = StackStr::<64>::new();
        let mut hid_report = StackStr::<32>::new();

        match status.usb() {
            Some(usb) if usb.endpoint_num() > 0 => {
                let _ = write!(usb_link, "EP{}/{}", usb.endpoint_num(), usb.speed().tag());
                let _ = write!(
                    usb_poll,
                    "OK:{}  N:{}  E:{}",
                    usb.ok_count(),
                    usb.nak_count(),
                    usb.err_count()
                );
                match usb.last_err() {
                    0 => {}
                    1 => {
                        let _ = usb_poll.write_str(" (TMO)");
                    }
                    2 => {
                        let _ = usb_poll.write_str(" (STL)");
                    }
                    code => {
                        let _ = write!(usb_poll, " ({:04X})", code & 0xFFFF);
                    }
                }
                let raw_len = usize::from(usb.last_report_len()).min(8);
                if raw_len > 0 {
                    let raw = usb.last_report();
                    for (idx, &b) in raw[..raw_len].iter().enumerate() {
                        if idx > 0 {
                            let _ = hid_report.write_str(" ");
                        }
                        let _ = write!(hid_report, "{b:02X}");
                    }
                } else {
                    let _ = hid_report.write_str("--");
                }
            }
            Some(_) => {
                let _ = usb_link.write_str("IDLE");
                let _ = usb_poll.write_str("--");
                let _ = hid_report.write_str("--");
            }
            None => {
                let _ = usb_link.write_str("NONE");
                let _ = usb_poll.write_str("--");
                let _ = hid_report.write_str("--");
            }
        }

        Self::new(
            status.build_version(),
            uptime,
            usb_link,
            usb_poll,
            hid_report,
        )
    }

    /// Key/value rows in display order.
    fn rows(&self) -> [(&str, &str, Color); 5] {
        [
            ("VERSION", self.version, TEXT_PRIMARY),
            ("UPTIME", self.uptime.as_str(), TEXT_SECONDARY),
            ("USB LINK", self.usb_link.as_str(), TEXT_SECONDARY),
            ("USB POLL", self.usb_poll.as_str(), TEXT_SECONDARY),
            ("HID REPORT", self.hid_report.as_str(), TEXT_MUTED),
        ]
    }
}

/// Fixed-capacity zero-heap ASCII formatter for `#![no_std]` status bar strings.
struct StackStr<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> StackStr<N> {
    const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for StackStr<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.len >= N {
                break;
            }
            self.bytes[self.len] = b;
            self.len += 1;
        }
        Ok(())
    }
}

/// Immutable gamepad button badge + borderless action label (`[BUTTON] LABEL`) so only the
/// button keycap is drawn as a pill and its description remains plain text.
#[derive(Clone, Copy)]
struct ButtonHint {
    button: &'static str,
    label: &'static str,
    badge_fill: Color,
    badge_border: Color,
    scale: u32,
}

impl ButtonHint {
    const fn new(
        button: &'static str,
        label: &'static str,
        badge_fill: Color,
        badge_border: Color,
        scale: u32,
    ) -> Self {
        Self {
            button,
            label,
            badge_fill,
            badge_border,
            scale,
        }
    }

    const fn menu(scale: u32) -> Self {
        Self::new("SELECT", "MENU", ACCENT_BLUE_SOFT, ACCENT_BLUE_GLOW, scale)
    }

    fn font(&self) -> ScaledFont<SystemFont> {
        ScaledFont::new(SystemFont::new(), self.scale)
    }

    fn badge_width(&self) -> u32 {
        self.font().measure_width(self.button) + 12 * self.scale
    }

    fn gap(&self) -> u32 {
        6 * self.scale
    }

    fn size(&self) -> (u32, u32) {
        let font = self.font();
        (
            self.badge_width() + self.gap() + font.measure_width(self.label),
            font.line_height() + 8 * self.scale,
        )
    }

    fn paint<F: Framebuffer + ?Sized>(&self, fb: &mut F, x: u32, y: u32) {
        let font = self.font();
        let pad_x = 6 * self.scale;
        let pad_y = 4 * self.scale;
        let badge_w = self.badge_width();
        let badge_h = font.line_height() + pad_y * 2;
        let badge_rect = Rect::new(x, y, badge_w, badge_h);
        let mut fb_ref = fb;

        RoundedBox::new(badge_rect, 6 * self.scale, self.badge_fill).draw(&mut fb_ref);
        RoundedOutline::new(badge_rect, 6 * self.scale, self.badge_border).draw(&mut fb_ref);
        font.paint_text(&mut fb_ref, x + pad_x, y + pad_y, self.button, TEXT_PRIMARY);

        let label_x = x + badge_w + self.gap();
        font.paint_text(&mut fb_ref, label_x, y + pad_y, self.label, TEXT_PRIMARY);
    }
}

/// Fast, zero-heap, zero-per-pixel-division integer DDA nearest-neighbor blit from any
/// [`MediaSurfaceSource`] into `dest`. When `dimmed` is `true`, pixels are darkened by ~35%
/// for unselected launcher tiles.
fn blit_media_surface<F: Framebuffer + ?Sized>(
    fb: &mut F,
    dest: Rect,
    source: &dyn MediaSurfaceSource,
    surface_id: u32,
    src_w: u32,
    src_h: u32,
    dimmed: bool,
) {
    let clipped = Rect::new(0, 0, fb.width(), fb.height()).intersect(dest);
    if clipped.is_empty() || src_w == 0 || src_h == 0 {
        return;
    }
    let dst_w = dest.width();
    let dst_h = dest.height();

    // Exact integer DDA starting coordinates & remainders (only 2 divisions for the entire blit,
    // avoiding hundreds of thousands of software `__aeabi_uidiv` calls on ARMv6).
    let y_num = (clipped.y() - dest.y()).saturating_mul(src_h);
    let mut sy = y_num / dst_h;
    let mut y_rem = y_num % dst_h;

    let x_num = (clipped.x() - dest.x()).saturating_mul(src_w);
    let sx_start = x_num / dst_w;
    let x_rem_start = x_num % dst_w;

    // Sample each unique source scanline once via `MediaSurfaceSource::sample_row` into a
    // compact L1-resident stack buffer (up to 512 px wide) to avoid per-pixel dynamic dispatch
    // and redundant per-tile work on ARMv6.
    const ROW_BUF_CAP: usize = 512;
    let mut row_buf = [BG_BLACK; ROW_BUF_CAP];
    let x_end_num = (clipped.right().saturating_sub(1) - dest.x()).saturating_mul(src_w);
    let sx_last = (x_end_num / dst_w).min(src_w.saturating_sub(1));
    let src_span = (sx_last.saturating_sub(sx_start) as usize) + 1;
    let use_row_buf = src_span <= ROW_BUF_CAP;
    let mut cached_sy = u32::MAX;

    for py in clipped.y()..clipped.bottom() {
        let mut sx = sx_start;
        let mut x_rem = x_rem_start;

        if use_row_buf {
            if sy != cached_sy {
                source.sample_row(surface_id, sx_start, sy, &mut row_buf[..src_span]);
                if dimmed {
                    for slot in &mut row_buf[..src_span] {
                        let c = *slot;
                        *slot = Color::rgb(
                            ((u16::from(c.red()) * 165) >> 8) as u8,
                            ((u16::from(c.green()) * 165) >> 8) as u8,
                            ((u16::from(c.blue()) * 165) >> 8) as u8,
                        );
                    }
                }
                cached_sy = sy;
            }
            for px in clipped.x()..clipped.right() {
                let idx = (sx - sx_start) as usize;
                fb.put_pixel(px, py, row_buf[idx]);

                x_rem += src_w;
                while x_rem >= dst_w {
                    x_rem -= dst_w;
                    sx += 1;
                }
            }
        } else {
            let mut cached_sx = u32::MAX;
            let mut cached_color = BG_BLACK;

            for px in clipped.x()..clipped.right() {
                if sx != cached_sx {
                    let mut color = source.sample(surface_id, sx, sy);
                    if dimmed {
                        color = Color::rgb(
                            ((u16::from(color.red()) * 165) >> 8) as u8,
                            ((u16::from(color.green()) * 165) >> 8) as u8,
                            ((u16::from(color.blue()) * 165) >> 8) as u8,
                        );
                    }
                    cached_sx = sx;
                    cached_color = color;
                }
                fb.put_pixel(px, py, cached_color);

                x_rem += src_w;
                while x_rem >= dst_w {
                    x_rem -= dst_w;
                    sx += 1;
                }
            }
        }

        y_rem += src_h;
        while y_rem >= dst_h {
            y_rem -= dst_h;
            sy += 1;
        }
    }
}

/// Immutable zero-heap stack label for the modal `SOUND` volume control (`< SOUND: 75% >`).
struct SoundButtonLabel {
    buf: [u8; 20],
    len: usize,
}

impl SoundButtonLabel {
    fn new(percent: u8, selected: bool) -> Self {
        use core::fmt::Write as _;
        struct BufWriter<'a> {
            buf: &'a mut [u8],
            len: usize,
        }
        impl core::fmt::Write for BufWriter<'_> {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                let bytes = s.as_bytes();
                let n = bytes.len().min(self.buf.len().saturating_sub(self.len));
                self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
                self.len += n;
                Ok(())
            }
        }
        let mut buf = [0u8; 20];
        let mut w = BufWriter {
            buf: &mut buf,
            len: 0,
        };
        let (prefix, suffix) = if selected { ("< ", " >") } else { ("", "") };
        let _ = if percent == 0 {
            write!(w, "{prefix}SOUND: OFF{suffix}")
        } else {
            write!(w, "{prefix}SOUND: {percent}%{suffix}")
        };
        let len = w.len;
        Self { buf, len }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("SOUND")
    }
}

/// Sharp-cornered elevated OLED modal card with bright blue accent border.
#[derive(Clone, Copy)]
struct ModalFrame(Rect);

impl Drawable for ModalFrame {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        fb.fill_rect(self.0, CARD_BG);
        RoundedOutline::new(self.0, 0, ACCENT_BLUE_GLOW).draw(fb);
        RoundedOutline::new(self.0.inset(1), 0, CARD_BORDER).draw(fb);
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
    const SOUND_LABEL_WIDEST: &'static str = "< SOUND: 100% >";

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
                font.measure_width(Self::SOUND_LABEL_WIDEST)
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
}

#[cfg(test)]
mod tests {
    extern crate alloc;

    use alloc::vec;
    use badger_compositor::{Framebuffer, SliceFramebuffer};

    use super::*;
    use crate::session::ConsoleInput;

    #[test]
    fn button_hint_frames_only_button_and_keeps_description_borderless() {
        let hint = ButtonHint::menu(1);
        let (w, h) = hint.size();
        let mut pixels = vec![BG_BLACK.raw(); ((w + 4) * (h + 4)) as usize];
        let mut fb = SliceFramebuffer::new(&mut pixels, w + 4, h + 4).expect("valid fb");

        hint.paint(&mut fb, 2, 2);

        let badge_w = hint.badge_width();
        let label_start_x = 2 + badge_w + hint.gap();

        // Inside the button badge, we expect the blue fill/outline colors.
        let mut saw_badge_fill = false;
        let mut saw_badge_border = false;
        for y in 2..(2 + h) {
            for x in 2..(2 + badge_w) {
                let c = fb.get_pixel(x, y);
                if c == ACCENT_BLUE_SOFT {
                    saw_badge_fill = true;
                }
                if c == ACCENT_BLUE_GLOW {
                    saw_badge_border = true;
                }
            }
        }
        assert!(saw_badge_fill, "button keycap must have badge fill");
        assert!(saw_badge_border, "button keycap must have badge outline");

        // In the description region (`MENU`), every pixel must be either plain black background
        // or primary text — never a badge fill or border.
        let mut saw_label_ink = false;
        for y in 2..(2 + h) {
            for x in label_start_x..(2 + w) {
                let c = fb.get_pixel(x, y);
                assert!(
                    c == BG_BLACK || c == TEXT_PRIMARY,
                    "description pixel ({x}, {y}) must stay borderless, got {c:?}"
                );
                if c == TEXT_PRIMARY {
                    saw_label_ink = true;
                }
            }
        }
        assert!(saw_label_ink, "description text must be painted");
    }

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

        // Must be noticeably narrower than the old 48% screen width and sized to the text.
        assert!(
            modal.width() < width * 48 / 100,
            "modal width {} must be narrower than 48% of screen ({})",
            modal.width(),
            width * 48 / 100
        );

        let mut pixels = vec![BG_BLACK.raw(); (width * height) as usize];
        let mut fb = SliceFramebuffer::new(&mut pixels, width, height).expect("valid fb");
        ConsoleCompositor::new().render(&session, &mut fb);

        // Sharp-cornered outer border: all four exact corner pixels must be ACCENT_BLUE_GLOW.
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

        // Title "GAME MENU" must be horizontally centered inside the modal.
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
