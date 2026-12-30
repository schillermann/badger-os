//! Resolution-independent, immutable TV layout geometry for the Badger Arcade
//! desktop (scales cleanly from `640×360` up to `1280×720` / `1920×1080`).

use badger_compositor::Rect;

/// Number of square game tiles per horizontal row in the launcher grid.
pub const GRID_COLUMNS: usize = 4;
/// Number of visible square tile rows in the scrollable launcher viewport.
pub const GRID_VISIBLE_ROWS: usize = 2;
/// Maximum number of game tiles visible simultaneously in the launcher grid (`4 × 2`).
pub const MAX_VISIBLE_TILES: usize = GRID_COLUMNS * GRID_VISIBLE_ROWS;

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

/// Immutable full-screen layout computed deterministically from TV framebuffer dimensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleLayout {
    screen: Rect,
    header: Rect,
    tiles_band: Rect,
    info_band: Rect,
    footer: Rect,
    text_scale: u32,
}

impl ConsoleLayout {
    /// Computes a clean, balanced 16:9 TV layout for `(width, height)` with a scrollable
    /// square-tile grid, selected game info band, and bottom status footer.
    #[must_use]
    pub const fn for_screen(width: u32, height: u32) -> Self {
        let screen = Rect::new(0, 0, width, height);
        let pad_x = width / 20;
        let inner_w = width.saturating_sub(pad_x * 2);
        let text_scale = if height >= 700 { 2 } else { 1 };

        let header_h = height * 9 / 100;
        let footer_h = height * 7 / 100;
        let info_h = height * 11 / 100;
        let gap_y = height * 2 / 100;

        let tiles_y = header_h + gap_y;
        let footer_y = height.saturating_sub(footer_h);
        let info_y = footer_y.saturating_sub(info_h + gap_y);
        let tiles_h = info_y.saturating_sub(tiles_y + gap_y);

        Self {
            screen,
            header: Rect::new(pad_x, 0, inner_w, header_h),
            tiles_band: Rect::new(pad_x, tiles_y, inner_w, tiles_h),
            info_band: Rect::new(pad_x, info_y, inner_w, info_h),
            footer: Rect::new(pad_x, footer_y, inner_w, footer_h),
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

    /// Scrollable grid area hosting square game cover/slideshow tiles.
    #[must_use]
    pub const fn tiles_band(self) -> Rect {
        self.tiles_band
    }

    /// Band displaying the selected game's title, metadata, and launch pill.
    #[must_use]
    pub const fn info_band(self) -> Rect {
        self.info_band
    }

    /// Bottom control hints & status bar.
    #[must_use]
    pub const fn footer(self) -> Rect {
        self.footer
    }

    /// Integer UI text scale (`1` on compact screens, `2` on 720p+).
    #[must_use]
    pub const fn text_scale(self) -> u32 {
        self.text_scale
    }

    /// Side length (width = height) of each square tile in the launcher grid.
    #[must_use]
    pub const fn square_tile_size(self) -> u32 {
        let band = self.tiles_band;
        let gap = band.width() / 36;
        let max_w = band
            .width()
            .saturating_sub(gap.saturating_mul((GRID_COLUMNS as u32).saturating_sub(1)))
            / (GRID_COLUMNS as u32);
        let max_h = band
            .height()
            .saturating_sub(gap.saturating_mul((GRID_VISIBLE_ROWS as u32).saturating_sub(1)))
            / (GRID_VISIBLE_ROWS as u32);
        if max_w < max_h {
            max_w
        } else {
            max_h
        }
    }

    /// Computes the square [`TilePlacement`] for game `index` inside the scrollable grid starting
    /// at `scroll_row`, returning `None` when `index` is scrolled out of view.
    #[must_use]
    pub const fn grid_tile_placement(
        self,
        index: usize,
        selected: usize,
        scroll_row: usize,
    ) -> Option<TilePlacement> {
        let row = index / GRID_COLUMNS;
        if row < scroll_row || row >= scroll_row + GRID_VISIBLE_ROWS {
            return None;
        }
        let vis_row = (row - scroll_row) as u32;
        let col = (index % GRID_COLUMNS) as u32;

        let band = self.tiles_band;
        let gap = band.width() / 36;
        let size = self.square_tile_size();
        let x = band.x().saturating_add(col.saturating_mul(size + gap));
        let y = band.y().saturating_add(vis_row.saturating_mul(size + gap));

        let is_selected = index == selected;
        let outer = Rect::new(x, y, size, size).intersect(band);
        let pad = if is_selected { 4 } else { 3 };
        let cover = outer.inset(pad);
        Some(TilePlacement::new(outer, cover, is_selected))
    }

    /// Convenience wrapper for row-0 placement (`scroll_row = 0`).
    #[must_use]
    pub const fn tile_placement(
        self,
        index: usize,
        _count: usize,
        selected: usize,
    ) -> TilePlacement {
        match self.grid_tile_placement(index, selected, 0) {
            Some(p) => p,
            None => TilePlacement::new(Rect::new(0, 0, 0, 0), Rect::new(0, 0, 0, 0), false),
        }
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

    /// Fullscreen centered gameplay viewport with a small TV overscan margin (used for games
    /// without a declarative [`badger_compositor::GameHud`]).
    #[must_use]
    pub const fn game_viewport(self, src_w: u32, src_h: u32) -> Rect {
        let margin = self.screen.height() / 36;
        let safe = self.screen.inset(margin);
        Self::fit_aspect(safe, src_w, src_h)
    }
}
