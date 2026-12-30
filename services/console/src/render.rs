//! Pure `#![no_std]`, zero-heap TV console pixel compositor rendering [`ConsoleSession`]
//! onto any hardware-blind [`Framebuffer`] (pure black background, game preview tiles with
//! procedural covers, 3 live gameplay screenshots for the selected tile, and fullscreen gameplay).

use badger_abi::LanguageTag;
use badger_compositor::{
    Color, Drawable, Font, Framebuffer, MediaSurfaceSource, Rect, RoundedBox, RoundedOutline,
    ScaledFont, SystemFont,
};

use crate::catalog::{BuiltinCoverArt, GameId, COVER_HEIGHT, COVER_WIDTH, SCREENSHOT_COUNT};
use crate::layout::ConsoleLayout;
use crate::session::{ConsoleMode, ConsoleSession};

// --- Badger Arcade Dark OLED Palette ---
const BG_BLACK: Color = Color::rgb(0x00, 0x00, 0x00);
const HEADER_DIVIDER: Color = Color::rgb(0x16, 0x22, 0x38);
const ACCENT_BLUE_GLOW: Color = Color::rgb(0x1E, 0x78, 0xFF);
const ACCENT_BLUE_SOFT: Color = Color::rgb(0x10, 0x36, 0x74);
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
        fb.fill_rect(layout.screen(), BG_BLACK);

        match session.mode() {
            ConsoleMode::Launcher => self.render_launcher(session, layout, fb),
            ConsoleMode::Playing(_) => self.render_playing(session, layout, fb),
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
        self.render_screenshots(session, layout, fb);
        self.render_footer(session, layout, fb);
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

        // Connected controller status pill on the right (pure TV gamepad copy, no desktop hints).
        let is_de = session.language() == LanguageTag::DE;
        let pad_label = match (session.connected_gamepad_count(), is_de) {
            (0, true) => "KEIN GAMEPAD",
            (0, false) => "NO GAMEPAD",
            (1, true) => "GAMEPAD: 1 VERBUNDEN",
            (1, false) => "GAMEPAD: 1 CONNECTED",
            (2, true) => "GAMEPAD: 2 VERBUNDEN",
            (2, false) => "GAMEPAD: 2 CONNECTED",
            (3, true) => "GAMEPAD: 3 VERBUNDEN",
            (3, false) => "GAMEPAD: 3 CONNECTED",
            (_, true) => "GAMEPAD: 4 VERBUNDEN",
            (_, false) => "GAMEPAD: 4 CONNECTED",
        };
        let label_w = font.measure_width(pad_label);
        let pill_w = label_w + 16 * scale;
        let pill_h = font.line_height() + 8 * scale;
        let pill_x = header.right().saturating_sub(pill_w);
        let pill_y = header.y() + header.height().saturating_sub(pill_h) / 2;
        let pill_rect = Rect::new(pill_x, pill_y, pill_w, pill_h);
        RoundedBox::new(pill_rect, 6 * scale, PILL_BG).draw(&mut fb_ref);
        RoundedOutline::new(pill_rect, 6 * scale, CARD_BORDER).draw(&mut fb_ref);
        font.paint_text(
            &mut fb_ref,
            pill_x + 8 * scale,
            pill_y + 4 * scale,
            pad_label,
            if session.connected_gamepad_count() > 0 {
                Color::rgb(0x64, 0xE6, 0x9C)
            } else {
                TEXT_SECONDARY
            },
        );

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
        let covers = BuiltinCoverArt::new();
        let count = GameId::ALL.len();
        let selected = session.selected_index();
        let mut fb_ref = fb;

        for (index, &game) in GameId::ALL.iter().enumerate() {
            let placement = layout.tile_placement(index, count, selected);
            let meta = game.metadata(session.language());
            let outer = placement.outer();

            if placement.is_selected() {
                // Glowing blue outer accent + crisp white inner highlight frame.
                RoundedBox::new(outer, 10, ACCENT_BLUE_SOFT).draw(&mut fb_ref);
                RoundedOutline::new(outer, 10, ACCENT_BLUE_GLOW).draw(&mut fb_ref);
                RoundedOutline::new(outer.inset(1), 9, ACCENT_BLUE_GLOW).draw(&mut fb_ref);
                RoundedOutline::new(outer.inset(2), 8, TILE_BORDER_ACTIVE).draw(&mut fb_ref);
            } else {
                RoundedBox::new(outer, 8, CARD_BG).draw(&mut fb_ref);
                RoundedOutline::new(outer, 8, TILE_BORDER_IDLE).draw(&mut fb_ref);
            }

            blit_media_surface(
                &mut fb_ref,
                placement.cover(),
                &covers,
                meta.cover_surface_id(),
                COVER_WIDTH,
                COVER_HEIGHT,
                !placement.is_selected(),
            );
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

        // Right-aligned gamepad launch badge.
        let cta = if session.language() == LanguageTag::DE {
            "A: SPIELEN"
        } else {
            "A: PLAY"
        };
        let cta_w = sub_font.measure_width(cta) + 20 * scale;
        let cta_h = sub_font.line_height() + 10 * scale;
        let cta_rect = Rect::new(
            band.right().saturating_sub(cta_w),
            band.y() + 2 * scale,
            cta_w,
            cta_h,
        );
        RoundedBox::new(cta_rect, 8 * scale, ACCENT_BLUE_GLOW).draw(&mut fb_ref);
        sub_font.paint_text(
            &mut fb_ref,
            cta_rect.x() + 10 * scale,
            cta_rect.y() + 5 * scale,
            cta,
            TEXT_PRIMARY,
        );
    }

    fn render_screenshots<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        let band = layout.screenshots_band();
        let scale = layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let mut fb_ref = fb;

        font.paint_text(
            &mut fb_ref,
            band.x(),
            band.y(),
            "SCREENSHOTS",
            TEXT_SECONDARY,
        );

        let placements = layout.screenshot_placements();
        let reel = session.preview_reel();
        let game = reel.game();
        let (surface_id, src_w, src_h) = reel.surface_spec();

        for (slot, placement) in placements.iter().enumerate().take(SCREENSHOT_COUNT) {
            let card = placement.card();
            RoundedBox::new(card, 8, CARD_BG).draw(&mut fb_ref);
            RoundedOutline::new(card, 8, CARD_BORDER).draw(&mut fb_ref);

            // Preserve native game aspect ratio cleanly inside the screenshot card.
            let fit = ConsoleLayout::fit_aspect(placement.image(), src_w, src_h);
            fb_ref.fill_rect(placement.image(), BG_BLACK);
            blit_media_surface(
                &mut fb_ref,
                fit,
                reel.screenshot(slot),
                surface_id,
                src_w,
                src_h,
                false,
            );

            let caption = game.screenshot_caption(slot, session.language());
            let cap_w = font.measure_width(caption);
            let cap_x = card.x() + card.width().saturating_sub(cap_w) / 2;
            font.paint_text(
                &mut fb_ref,
                cap_x,
                placement.caption_y(),
                caption,
                TEXT_MUTED,
            );
        }
    }

    fn render_footer<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        let footer = layout.footer();
        let scale = layout.text_scale();
        let font = ScaledFont::new(SystemFont::new(), scale);
        let mut fb_ref = fb;

        fb_ref.fill_rect(
            Rect::new(footer.x(), footer.y(), footer.width(), 1),
            HEADER_DIVIDER,
        );
        let text = if session.language() == LanguageTag::DE {
            "D-PAD: KACHEL WAEHLEN    A: STARTEN    START+SELECT: MENUE"
        } else {
            "D-PAD: SELECT TILE    A: START    START+SELECT: MENU"
        };
        let text_y = footer.y() + footer.height().saturating_sub(font.line_height()) / 2;
        font.paint_text(&mut fb_ref, footer.x(), text_y, text, TEXT_MUTED);
    }

    fn render_playing<F: Framebuffer + ?Sized>(
        &self,
        session: &ConsoleSession,
        layout: ConsoleLayout,
        fb: &mut F,
    ) {
        let Some((surface, meta)) = session.active_game_surface() else {
            return;
        };
        let viewport = layout.game_viewport(meta.game_width(), meta.game_height());
        let mut fb_ref = fb;

        // Subtle dark frame around the centered TV game viewport.
        let frame = Rect::new(
            viewport.x().saturating_sub(2),
            viewport.y().saturating_sub(2),
            viewport.width().saturating_add(4),
            viewport.height().saturating_add(4),
        );
        RoundedOutline::new(frame, 4, CARD_BORDER).draw(&mut fb_ref);

        blit_media_surface(
            &mut fb_ref,
            viewport,
            surface,
            meta.game_surface_id(),
            meta.game_width(),
            meta.game_height(),
            false,
        );
    }
}

/// Fast, zero-heap integer nearest-neighbor blit from any [`MediaSurfaceSource`] into `dest`.
/// When `dimmed` is `true`, pixels are darkened by ~35% for unselected launcher tiles.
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
    for py in clipped.y()..clipped.bottom() {
        let sy = (py - dest.y()).saturating_mul(src_h) / dst_h;
        for px in clipped.x()..clipped.right() {
            let sx = (px - dest.x()).saturating_mul(src_w) / dst_w;
            let mut color = source.sample(surface_id, sx, sy);
            if dimmed {
                color = Color::rgb(
                    (u16::from(color.red()) * 165 / 255) as u8,
                    (u16::from(color.green()) * 165 / 255) as u8,
                    (u16::from(color.blue()) * 165 / 255) as u8,
                );
            }
            fb.put_pixel(px, py, color);
        }
    }
}
