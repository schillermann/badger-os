//! Resolution-independent, immutable TV layout geometry for the PlayStation-style console
//! desktop (scales cleanly from `640×360` up to `1280×720` / `1920×1080`).

use badger_compositor::Rect;

use crate::catalog::SCREENSHOT_COUNT;

/// Maximum number of game tiles laid out simultaneously in the launcher row.
pub const MAX_VISIBLE_TILES: usize = 4;

/// Immutable placement of one game tile in the horizontal launcher strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TilePlacement {
    outer: Rect,
    cover: Rect,
    selected: bool,
}

impl TilePlacement {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(outer: Rect, cover: Rect, selected: bool) -> Self {
        Self {
            outer,
            cover,
            selected,
        }
    }

    /// Full tile card bounding rectangle (including selection frame).
    #[must_use]
    pub const fn outer(self) -> Rect {
        self.outer
    }

    /// Inner cover-art destination rectangle inside the tile card.
    #[must_use]
    pub const fn cover(self) -> Rect {
        self.cover
    }

    /// Whether this tile is the currently selected game.
    #[must_use]
    pub const fn is_selected(self) -> bool {
        self.selected
    }
}

/// Immutable placement of one gameplay screenshot card in the bottom preview strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenshotPlacement {
    card: Rect,
    image: Rect,
    caption_y: u32,
}

impl ScreenshotPlacement {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(card: Rect, image: Rect, caption_y: u32) -> Self {
        Self {
            card,
            image,
            caption_y,
        }
    }

    /// Outer rounded screenshot card rectangle.
    #[must_use]
    pub const fn card(self) -> Rect {
        self.card
    }

    /// Inner rectangle where the gameplay screenshot surface is blitted.
    #[must_use]
    pub const fn image(self) -> Rect {
        self.image
    }

    /// Baseline Y coordinate for the short screenshot caption inside the card.
    #[must_use]
    pub const fn caption_y(self) -> u32 {
        self.caption_y
    }
}

/// Immutable full-screen layout computed deterministically from TV framebuffer dimensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleLayout {
    screen: Rect,
    header: Rect,
    tiles_band: Rect,
    info_band: Rect,
    screenshots_band: Rect,
    footer: Rect,
    text_scale: u32,
}

impl ConsoleLayout {
    /// Computes a clean, balanced 16:9 TV layout for `(width, height)`.
    #[must_use]
    pub const fn for_screen(width: u32, height: u32) -> Self {
        let screen = Rect::new(0, 0, width, height);
        let pad_x = width / 20;
        let inner_w = width.saturating_sub(pad_x * 2);
        let text_scale = if height >= 700 { 2 } else { 1 };

        let header_h = height * 9 / 100;
        let footer_h = height * 7 / 100;
        let tiles_y = header_h + height * 2 / 100;
        let tiles_h = height * 31 / 100;
        let info_y = tiles_y + tiles_h + height * 2 / 100;
        let info_h = height * 11 / 100;
        let shots_y = info_y + info_h + height * 2 / 100;
        let shots_bottom = height.saturating_sub(footer_h + height * 2 / 100);
        let shots_h = shots_bottom.saturating_sub(shots_y);

        Self {
            screen,
            header: Rect::new(pad_x, 0, inner_w, header_h),
            tiles_band: Rect::new(pad_x, tiles_y, inner_w, tiles_h),
            info_band: Rect::new(pad_x, info_y, inner_w, info_h),
            screenshots_band: Rect::new(pad_x, shots_y, inner_w, shots_h),
            footer: Rect::new(pad_x, height.saturating_sub(footer_h), inner_w, footer_h),
            text_scale,
        }
    }

    /// Full framebuffer rectangle.
    #[must_use]
    pub const fn screen(self) -> Rect {
        self.screen
    }

    /// Top console header strip.
    #[must_use]
    pub const fn header(self) -> Rect {
        self.header
    }

    /// Horizontal band hosting the game cover tiles.
    #[must_use]
    pub const fn tiles_band(self) -> Rect {
        self.tiles_band
    }

    /// Band displaying the selected game's title, metadata, and launch pill.
    #[must_use]
    pub const fn info_band(self) -> Rect {
        self.info_band
    }

    /// Band displaying the 3 gameplay preview screenshots for the selected game.
    #[must_use]
    pub const fn screenshots_band(self) -> Rect {
        self.screenshots_band
    }

    /// Bottom control hints bar.
    #[must_use]
    pub const fn footer(self) -> Rect {
        self.footer
    }

    /// Integer UI text scale (`1` on compact screens, `2` on 720p+).
    #[must_use]
    pub const fn text_scale(self) -> u32 {
        self.text_scale
    }

    /// Computes the [`TilePlacement`] for game `index` out of `count` with `selected` highlighted.
    #[must_use]
    pub const fn tile_placement(
        self,
        index: usize,
        count: usize,
        selected: usize,
    ) -> TilePlacement {
        let band = self.tiles_band;
        let clamped_count = if count == 0 {
            1
        } else if count > MAX_VISIBLE_TILES {
            MAX_VISIBLE_TILES
        } else {
            count
        };
        let gap = band.width() / 28;
        let sel_h = band.height();
        let sel_w = sel_h * 16 / 10;
        let unsel_h = band.height() * 82 / 100;
        let unsel_w = unsel_h * 16 / 10;

        // Compute horizontal starting x so all tiles sit cleanly left-aligned with TV breathing room.
        let mut x = band.x();
        let mut i = 0;
        while i < index && i < clamped_count {
            let w = if i == selected { sel_w } else { unsel_w };
            x = x.saturating_add(w).saturating_add(gap);
            i += 1;
        }

        let is_selected = index == selected;
        let (w, h, y) = if is_selected {
            (sel_w, sel_h, band.y())
        } else {
            (unsel_w, unsel_h, band.y() + (sel_h - unsel_h) / 2)
        };
        let outer = Rect::new(x, y, w, h).intersect(band);
        let pad = if is_selected { 5 } else { 3 };
        let cover = outer.inset(pad);
        TilePlacement::new(outer, cover, is_selected)
    }

    /// Computes the 3 evenly spaced [`ScreenshotPlacement`] cards inside `screenshots_band`.
    #[must_use]
    pub const fn screenshot_placements(self) -> [ScreenshotPlacement; SCREENSHOT_COUNT] {
        let band = self.screenshots_band;
        let label_h = 12 * self.text_scale + 6;
        let cards_y = band.y().saturating_add(label_h);
        let cards_h = band.height().saturating_sub(label_h);
        let gap = band.width() / 36;
        let total_gaps = gap.saturating_mul((SCREENSHOT_COUNT as u32).saturating_sub(1));
        let card_w = band.width().saturating_sub(total_gaps) / (SCREENSHOT_COUNT as u32);
        let caption_h = 10 * self.text_scale + 8;

        [
            Self::screenshot_slot(band.x(), cards_y, card_w, cards_h, gap, caption_h, 0),
            Self::screenshot_slot(band.x(), cards_y, card_w, cards_h, gap, caption_h, 1),
            Self::screenshot_slot(band.x(), cards_y, card_w, cards_h, gap, caption_h, 2),
        ]
    }

    const fn screenshot_slot(
        band_x: u32,
        cards_y: u32,
        card_w: u32,
        cards_h: u32,
        gap: u32,
        caption_h: u32,
        slot: u32,
    ) -> ScreenshotPlacement {
        let x = band_x.saturating_add(slot * (card_w + gap));
        let card = Rect::new(x, cards_y, card_w, cards_h);
        let inner = card.inset(4);
        let img_h = inner.height().saturating_sub(caption_h);
        let image = Rect::new(inner.x(), inner.y(), inner.width(), img_h);
        let caption_y = image.bottom().saturating_add(4);
        ScreenshotPlacement::new(card, image, caption_y)
    }

    /// Computes a centered, aspect-ratio-preserving rectangle inside `bounds` for a `src_w × src_h`
    /// game surface (used for both screenshot thumbnails and fullscreen TV gameplay).
    #[must_use]
    pub const fn fit_aspect(bounds: Rect, src_w: u32, src_h: u32) -> Rect {
        if bounds.is_empty() || src_w == 0 || src_h == 0 {
            return Rect::new(bounds.x(), bounds.y(), 0, 0);
        }
        let by_width_h = bounds.width().saturating_mul(src_h) / src_w;
        let (dst_w, dst_h) = if by_width_h <= bounds.height() {
            (bounds.width(), by_width_h)
        } else {
            let by_height_w = bounds.height().saturating_mul(src_w) / src_h;
            (by_height_w, bounds.height())
        };
        let x = bounds
            .x()
            .saturating_add(bounds.width().saturating_sub(dst_w) / 2);
        let y = bounds
            .y()
            .saturating_add(bounds.height().saturating_sub(dst_h) / 2);
        Rect::new(x, y, dst_w, dst_h)
    }

    /// Fullscreen centered gameplay viewport with a small TV overscan margin.
    #[must_use]
    pub const fn game_viewport(self, src_w: u32, src_h: u32) -> Rect {
        let margin = self.screen.height() / 36;
        let safe = self.screen.inset(margin);
        Self::fit_aspect(safe, src_w, src_h)
    }
}
