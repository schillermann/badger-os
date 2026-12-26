//! Pure deterministic layout geometry and pointer/touch hit-testing for any framebuffer size,
//! decomposed into cohesive encapsulated value objects ([`StageGeometry`], [`PillGeometry`],
//! [`TopBarGeometry`], [`OverlayGeometry`], and [`DesktopLayoutMetrics`]) and composable
//! [`TopBarLayout`] decorators ([`StackedTopBar`], [`LeftFlushedSearchTopBar`],
//! [`ResponsiveTopBar`], [`LeftFlushedStatusTopBar`]).

use badger_intent::MAX_RECORD_TAGS;
use badger_workspace::{AppSize, RailMode, Workspace, WorkspaceLayout};

use super::nav::{CardTags, HeaderItem, PowerAction};
use crate::font::Font;
use crate::surface::Rect;

/// Side length in pixels of the bottom-right resize triangle grip on every workspace app card.
pub const RESIZE_GRIP_SIZE: u32 = 14;

/// Maximum interactive slots laid out inside one saved card header (`Title` + tags + `AddTag`).
pub const MAX_HEADER_SLOTS: usize = MAX_RECORD_TAGS + 2;

/// One measured interactive header slot pairing a [`HeaderItem`] with its pixel [`Rect`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeaderSlot {
    item: HeaderItem,
    rect: Rect,
}

impl HeaderSlot {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(item: HeaderItem, rect: Rect) -> Self {
        Self { item, rect }
    }

    /// Logical [`HeaderItem`] represented by this slot.
    #[must_use]
    pub const fn item(self) -> HeaderItem {
        self.item
    }

    /// Pixel bounds of this slot inside the card header.
    #[must_use]
    pub const fn rect(self) -> Rect {
        self.rect
    }
}

/// Immutable Single-Source-of-Truth layout for a card header's interactive title, tag chips,
/// and add-tag button — shared identically between rendering and pointer hit-testing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeaderLayout {
    slots: [Option<HeaderSlot>; MAX_HEADER_SLOTS],
    len: usize,
    content_right: u32,
}

impl HeaderLayout {
    const PAD_LEFT: u32 = 12;
    const PAD_RIGHT: u32 = 12;
    const TITLE_PAD_X: u32 = 4;
    const CHIP_PAD_X: u32 = 6;
    const CHIP_GAP: u32 = 6;
    const TITLE_TO_CHIPS_GAP: u32 = 10;
    const META_GAP: u32 = 12;
    const CHIP_INSET_Y: u32 = 4;

    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(
        slots: [Option<HeaderSlot>; MAX_HEADER_SLOTS],
        len: usize,
        content_right: u32,
    ) -> Self {
        Self {
            slots,
            len,
            content_right,
        }
    }

    /// Secondary constructor for an empty header layout (no interactive slots).
    #[must_use]
    pub const fn empty() -> Self {
        Self::from_parts([None; MAX_HEADER_SLOTS], 0, 0)
    }

    /// Computes exact interactive slot rectangles inside `header` using `font`.
    ///
    /// For [`CardTags::Transient`], returns an empty layout (`content_right` still tracks the
    /// painted title width so right-aligned metadata never overlaps it).
    #[must_use]
    pub fn compute<F: Font>(
        header: Rect,
        title: &str,
        tags: CardTags,
        meta_width: u32,
        add_label: &str,
        font: F,
    ) -> Self {
        let title_x = header.x().saturating_add(Self::PAD_LEFT);
        let title_w = font.measure_width(title);
        let title_end = title_x.saturating_add(title_w);
        if !tags.is_saved() || header.width() < 48 || header.height() < 12 {
            return Self::from_parts([None; MAX_HEADER_SLOTS], 0, title_end);
        }

        let chip_y = header.y().saturating_add(Self::CHIP_INSET_Y);
        let chip_h = header
            .height()
            .saturating_sub(Self::CHIP_INSET_Y.saturating_mul(2))
            .max(font.line_height().saturating_add(2))
            .min(header.height());

        let meta_reserve = if meta_width > 0 {
            meta_width.saturating_add(Self::META_GAP)
        } else {
            0
        };
        let right_limit = header
            .right()
            .saturating_sub(Self::PAD_RIGHT)
            .saturating_sub(meta_reserve);

        let mut slots = [None; MAX_HEADER_SLOTS];
        let mut len = 0usize;

        let title_rect_x = title_x
            .saturating_sub(Self::TITLE_PAD_X)
            .max(header.x().saturating_add(2));
        let title_rect_w = title_w
            .saturating_add(Self::TITLE_PAD_X.saturating_mul(2))
            .min(header.right().saturating_sub(title_rect_x));
        let title_rect = Rect::new(title_rect_x, chip_y, title_rect_w, chip_h);
        slots[len] = Some(HeaderSlot::new(HeaderItem::Title, title_rect));
        len += 1;

        let mut cursor = title_rect.right().saturating_add(Self::TITLE_TO_CHIPS_GAP);
        let mut content_right = title_rect.right();

        let add_text = if tags.is_empty() { add_label } else { "+" };
        let add_w = font
            .measure_width(add_text)
            .saturating_add(Self::CHIP_PAD_X.saturating_mul(2));
        let hash_w = font.measure_width("#");

        for (idx, tag) in tags.iter().enumerate() {
            if len + 1 >= MAX_HEADER_SLOTS {
                break;
            }
            let chip_w = hash_w
                .saturating_add(font.measure_width(tag.as_str()))
                .saturating_add(Self::CHIP_PAD_X.saturating_mul(2));
            let needed = chip_w.saturating_add(Self::CHIP_GAP).saturating_add(add_w);
            if cursor.saturating_add(needed) > right_limit {
                break;
            }
            let rect = Rect::new(cursor, chip_y, chip_w, chip_h);
            slots[len] = Some(HeaderSlot::new(HeaderItem::Tag(idx), rect));
            len += 1;
            content_right = rect.right();
            cursor = rect.right().saturating_add(Self::CHIP_GAP);
        }

        if len < MAX_HEADER_SLOTS && cursor.saturating_add(add_w) <= right_limit {
            let rect = Rect::new(cursor, chip_y, add_w, chip_h);
            slots[len] = Some(HeaderSlot::new(HeaderItem::AddTag, rect));
            len += 1;
            content_right = rect.right();
        }

        Self::from_parts(slots, len, content_right)
    }

    /// Number of interactive slots currently laid out.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when zero interactive slots are available.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Rightmost X coordinate occupied by the title and visible tag chips.
    #[must_use]
    pub const fn content_right(&self) -> u32 {
        self.content_right
    }

    /// Iterates over all laid-out [`HeaderSlot`]s in left-to-right visual order.
    pub fn slots(&self) -> impl Iterator<Item = HeaderSlot> + '_ {
        self.slots[..self.len].iter().flatten().copied()
    }

    /// Looks up the pixel [`Rect`] for `item`, if visible.
    #[must_use]
    pub fn rect_of(&self, item: HeaderItem) -> Option<Rect> {
        self.slots()
            .find(|slot| slot.item() == item)
            .map(HeaderSlot::rect)
    }

    /// Hit-tests pointer/touch coordinate `(x, y)` against every visible header slot.
    #[must_use]
    pub fn item_at(&self, x: u32, y: u32) -> Option<HeaderItem> {
        self.slots()
            .find(|slot| slot.rect().contains(x, y))
            .map(HeaderSlot::item)
    }
}

/// Encapsulated stage geometry (canvas, primary card, optional split card, optional task rail).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageGeometry {
    canvas: Rect,
    primary_card: Rect,
    split_right_card: Option<Rect>,
    rail: Option<Rect>,
}

impl StageGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        canvas: Rect,
        primary_card: Rect,
        split_right_card: Option<Rect>,
        rail: Option<Rect>,
    ) -> Self {
        Self {
            canvas,
            primary_card,
            split_right_card,
            rail,
        }
    }

    /// Left/center calm desktop canvas (excluding right status rail).
    #[must_use]
    pub const fn canvas(self) -> Rect {
        self.canvas
    }

    /// Primary workspace card (`Empty`, `SingleFocus`, `Fullscreen`, or left `Split` slot).
    #[must_use]
    pub const fn primary_card(self) -> Rect {
        self.primary_card
    }

    /// Secondary right-side split card (`Some` only in 2-Slot Split).
    #[must_use]
    pub const fn split_right_card(self) -> Option<Rect> {
        self.split_right_card
    }

    /// Right-side Live Task Status Rail (`None` when Hidden or Fullscreen).
    #[must_use]
    pub const fn rail(self) -> Option<Rect> {
        self.rail
    }
}

/// Encapsulated top-left floating status pill geometry (pill bounds + `EN`/`DE` Language,
/// `⚙` Settings & `⏻` Power triggers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PillGeometry {
    bounds: Rect,
    language_button: Option<Rect>,
    settings_button: Option<Rect>,
    power_button: Option<Rect>,
}

impl PillGeometry {
    /// Code-free primary constructor including all pill trigger rects.
    #[must_use]
    pub const fn from_parts(
        bounds: Rect,
        language_button: Option<Rect>,
        settings_button: Option<Rect>,
        power_button: Option<Rect>,
    ) -> Self {
        Self {
            bounds,
            language_button,
            settings_button,
            power_button,
        }
    }

    /// Secondary constructor without a language toggle trigger.
    #[must_use]
    pub const fn new(
        bounds: Rect,
        settings_button: Option<Rect>,
        power_button: Option<Rect>,
    ) -> Self {
        Self::from_parts(bounds, None, settings_button, power_button)
    }

    /// Outer frosted pill bounds.
    #[must_use]
    pub const fn bounds(self) -> Rect {
        self.bounds
    }

    /// Language (`EN`/`DE`) toggle button bounds inside the pill.
    #[must_use]
    pub const fn language_button(self) -> Option<Rect> {
        self.language_button
    }

    /// Settings (`⚙`) button bounds inside the pill.
    #[must_use]
    pub const fn settings_button(self) -> Option<Rect> {
        self.settings_button
    }

    /// Power (`⏻`) button bounds inside the pill.
    #[must_use]
    pub const fn power_button(self) -> Option<Rect> {
        self.power_button
    }

    /// Returns a copy with outer bounds extended left to `left_x` while keeping the right edge
    /// and action buttons anchored in place.
    #[must_use]
    pub const fn extended_left_to(self, left_x: u32) -> Self {
        Self::from_parts(
            self.bounds.extended_left_to(left_x),
            self.language_button,
            self.settings_button,
            self.power_button,
        )
    }

    /// Hit-tests pointer `(x, y)` against the pill's triggers and body.
    #[must_use]
    pub const fn hit_region(self, x: u32, y: u32) -> Option<HitRegion> {
        if let Some(btn) = self.language_button {
            if btn.contains(x, y) {
                return Some(HitRegion::LanguageButton);
            }
        }
        if let Some(btn) = self.settings_button {
            if btn.contains(x, y) {
                return Some(HitRegion::SettingsButton);
            }
        }
        if let Some(btn) = self.power_button {
            if btn.contains(x, y) {
                return Some(HitRegion::PowerButton);
            }
        }
        if self.bounds.contains(x, y) {
            Some(HitRegion::StatusPill)
        } else {
            None
        }
    }
}

/// Immutable top-left frosted status pill placement derived from a desktop `canvas`.
#[derive(Clone, Copy, Debug)]
struct TopLeftPill {
    canvas: Rect,
}

impl TopLeftPill {
    const fn new(canvas: Rect) -> Self {
        Self { canvas }
    }

    fn geometry(self) -> Option<PillGeometry> {
        let side_pad = (self.canvas.width() / 18).clamp(12, 32);
        let pill_w = 274u32.min(
            self.canvas
                .width()
                .saturating_sub(side_pad.saturating_mul(2)),
        );
        if pill_w < 80 || self.canvas.height() < 80 {
            return None;
        }
        let bounds = Rect::new(self.canvas.x().saturating_add(side_pad), 12, pill_w, 30);
        let (language_btn, settings_btn, power_btn) = if bounds.width() >= 170 {
            let btn_y = bounds.y().saturating_add(3);
            let btn_h = bounds.height().saturating_sub(6);
            (
                Some(Rect::new(
                    bounds.right().saturating_sub(76),
                    btn_y,
                    26,
                    btn_h,
                )),
                Some(Rect::new(
                    bounds.right().saturating_sub(48),
                    btn_y,
                    22,
                    btn_h,
                )),
                Some(Rect::new(
                    bounds.right().saturating_sub(24),
                    btn_y,
                    22,
                    btn_h,
                )),
            )
        } else if bounds.width() >= 140 {
            let btn_y = bounds.y().saturating_add(3);
            let btn_h = bounds.height().saturating_sub(6);
            (
                None,
                Some(Rect::new(
                    bounds.right().saturating_sub(48),
                    btn_y,
                    22,
                    btn_h,
                )),
                Some(Rect::new(
                    bounds.right().saturating_sub(24),
                    btn_y,
                    22,
                    btn_h,
                )),
            )
        } else {
            (None, None, None)
        };
        Some(PillGeometry::from_parts(
            bounds,
            language_btn,
            settings_btn,
            power_btn,
        ))
    }
}

/// Encapsulated desktop top-bar geometry combining the optional status pill, the always-visible
/// persistent search bar above workspace apps, the resulting stage `content_top`, and whether
/// narrow-viewport stacking is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopBarGeometry {
    pill: Option<PillGeometry>,
    search_bar: Rect,
    content_top: u32,
    stacked: bool,
}

impl TopBarGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        pill: Option<PillGeometry>,
        search_bar: Rect,
        content_top: u32,
        stacked: bool,
    ) -> Self {
        Self {
            pill,
            search_bar,
            content_top,
            stacked,
        }
    }

    /// Optional status pill geometry (`None` on tiny viewports).
    #[must_use]
    pub const fn pill(self) -> Option<PillGeometry> {
        self.pill
    }

    /// Always-visible persistent Intent Search bar positioned above the workspace apps.
    #[must_use]
    pub const fn search_bar(self) -> Rect {
        self.search_bar
    }

    /// Top Y coordinate where workspace app cards begin cleanly below the top bar.
    #[must_use]
    pub const fn content_top(self) -> u32 {
        self.content_top
    }

    /// Returns `true` when narrow viewport width forced the status pill above the search bar.
    #[must_use]
    pub const fn is_stacked(self) -> bool {
        self.stacked
    }

    /// Returns a copy replacing the status pill geometry.
    #[must_use]
    pub const fn with_pill(self, pill: Option<PillGeometry>) -> Self {
        Self::new(pill, self.search_bar, self.content_top, self.stacked)
    }

    /// Returns a copy replacing the persistent search bar bounds.
    #[must_use]
    pub const fn with_search_bar(self, search_bar: Rect) -> Self {
        Self::new(self.pill, search_bar, self.content_top, self.stacked)
    }

    /// Hit-tests pointer `(x, y)` against the status pill and persistent search bar.
    #[must_use]
    pub const fn hit_region(self, x: u32, y: u32) -> Option<HitRegion> {
        if let Some(pill) = self.pill {
            if let Some(hit) = pill.hit_region(x, y) {
                return Some(hit);
            }
        }
        if self.search_bar.contains(x, y) {
            Some(HitRegion::SearchBar)
        } else {
            None
        }
    }
}

/// Minimal 1-method contract resolving the top bar (`status pill` + persistent `search bar`) for
/// a given desktop `canvas`.
pub trait TopBarLayout {
    /// Computes the immutable [`TopBarGeometry`] for `canvas`.
    #[must_use]
    fn resolve(&self, canvas: Rect) -> TopBarGeometry;
}

impl<T: TopBarLayout + ?Sized> TopBarLayout for &T {
    fn resolve(&self, canvas: Rect) -> TopBarGeometry {
        (**self).resolve(canvas)
    }
}

/// Base [`TopBarLayout`] stacking the top-left status pill cleanly above the centered persistent
/// search bar (used whenever horizontal width cannot symmetrically host both side-by-side).
#[derive(Clone, Copy, Debug, Default)]
pub struct StackedTopBar;

impl StackedTopBar {
    /// Maximum width of the centered persistent search bar.
    pub const MAX_SEARCH_WIDTH: u32 = 460;

    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl TopBarLayout for StackedTopBar {
    fn resolve(&self, canvas: Rect) -> TopBarGeometry {
        let pill = TopLeftPill::new(canvas).geometry();
        let side_pad = (canvas.width() / 18).clamp(12, 32);
        let content_w = canvas.width().saturating_sub(side_pad.saturating_mul(2));
        let search_w = content_w.min(Self::MAX_SEARCH_WIDTH);
        let search_x = side_pad.saturating_add(content_w.saturating_sub(search_w) / 2);
        let search_y = match pill {
            Some(p) => p.bounds().bottom().saturating_add(6),
            None => 12,
        };
        let search_h = 26u32.min(canvas.height().saturating_sub(search_y));
        let search_bar = Rect::new(search_x, search_y, search_w, search_h);
        let content_top = search_bar.bottom().saturating_add(10);
        TopBarGeometry::new(pill, search_bar, content_top, true)
    }
}

/// [`TopBarLayout`] decorator extending the origin's persistent search bar to the left screen edge
/// (`canvas.x()`) while keeping its right edge anchored in place.
#[derive(Clone, Copy, Debug)]
pub struct LeftFlushedSearchTopBar<L> {
    origin: L,
}

impl<L> LeftFlushedSearchTopBar<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: TopBarLayout> TopBarLayout for LeftFlushedSearchTopBar<L> {
    fn resolve(&self, canvas: Rect) -> TopBarGeometry {
        let resolved = self.origin.resolve(canvas);
        resolved.with_search_bar(resolved.search_bar().extended_left_to(canvas.x()))
    }
}

/// [`TopBarLayout`] decorator extending the origin's status pill to the left screen edge
/// (`canvas.x()`) while keeping its right edge and action triggers anchored in place.
#[derive(Clone, Copy, Debug)]
pub struct LeftFlushedStatusTopBar<L> {
    origin: L,
}

impl<L> LeftFlushedStatusTopBar<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: TopBarLayout> TopBarLayout for LeftFlushedStatusTopBar<L> {
    fn resolve(&self, canvas: Rect) -> TopBarGeometry {
        let resolved = self.origin.resolve(canvas);
        resolved.with_pill(
            resolved
                .pill()
                .map(|pill| pill.extended_left_to(canvas.x())),
        )
    }
}

/// [`TopBarLayout`] decorator promoting the stacked [`TopBarGeometry`] from `origin` into a
/// single side-by-side row (status pill on the left, persistent search bar **symmetrically
/// centered**) whenever `canvas` is wide enough.
#[derive(Clone, Copy, Debug)]
pub struct ResponsiveTopBar<L> {
    origin: L,
}

impl<L> ResponsiveTopBar<L> {
    /// Minimum centered search bar width required to keep status pill and search bar side-by-side.
    pub const MIN_CENTERED_SEARCH_WIDTH: u32 = 280;
    /// Horizontal breathing gap between the status pill and the centered search bar.
    pub const HORIZONTAL_GAP: u32 = 12;

    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: TopBarLayout> TopBarLayout for ResponsiveTopBar<L> {
    fn resolve(&self, canvas: Rect) -> TopBarGeometry {
        let stacked = self.origin.resolve(canvas);
        let Some(pill) = stacked.pill() else {
            return stacked;
        };
        let left_reserve = pill.bounds().right().saturating_add(Self::HORIZONTAL_GAP);
        let symmetric_available = canvas
            .width()
            .saturating_sub(left_reserve.saturating_mul(2));
        if symmetric_available < Self::MIN_CENTERED_SEARCH_WIDTH {
            return stacked;
        }
        let search_w = symmetric_available.min(StackedTopBar::MAX_SEARCH_WIDTH);
        let search_x = canvas.width().saturating_sub(search_w) / 2;
        let search_bar = Rect::new(
            search_x,
            pill.bounds().y(),
            search_w,
            pill.bounds().height(),
        );
        let content_top = pill.bounds().bottom().saturating_add(12);
        TopBarGeometry::new(Some(pill), search_bar, content_top, false)
    }
}

/// Deterministic centered geometry for the Trusted-Path Power modal supporting any vertical
/// slice of `option_count` [`PowerAction`] rows (shared between the installed desktop and the
/// standalone System Installer so rendering and pointer hit-testing stay identical).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerModalGeometry {
    bounds: Rect,
    option_count: usize,
}

impl PowerModalGeometry {
    const MAX_WIDTH: u32 = 248;
    const HEADER_H: u32 = 46;
    const ROW_H: u32 = 26;
    const ROW_GAP: u32 = 6;
    const FOOTER_H: u32 = 28;

    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(bounds: Rect, option_count: usize) -> Self {
        Self {
            bounds,
            option_count,
        }
    }

    /// Secondary constructor computing centered Trusted-Path Power modal bounds inside `screen`
    /// for `option_count` vertical action rows.
    #[must_use]
    pub const fn compute(screen: Rect, option_count: usize) -> Self {
        let rows = option_count as u32;
        let rows_h = if rows == 0 {
            0
        } else {
            rows.saturating_mul(Self::ROW_H)
                .saturating_add(rows.saturating_sub(1).saturating_mul(Self::ROW_GAP))
        };
        let preferred_h = Self::HEADER_H
            .saturating_add(rows_h)
            .saturating_add(Self::FOOTER_H);
        let width = screen.width();
        let height = screen.height();
        let avail_w = width.saturating_sub(24);
        let capped_w = if avail_w < Self::MAX_WIDTH {
            avail_w
        } else {
            Self::MAX_WIDTH
        };
        let min_w = if width < 120 { width } else { 120 };
        let modal_w = if capped_w > min_w { capped_w } else { min_w };

        let avail_h = height.saturating_sub(24);
        let capped_h = if avail_h < preferred_h {
            avail_h
        } else {
            preferred_h
        };
        let min_h = if height < 120 { height } else { 120 };
        let modal_h = if capped_h > min_h { capped_h } else { min_h };

        let bounds = Rect::new(
            screen.x().saturating_add(width.saturating_sub(modal_w) / 2),
            screen
                .y()
                .saturating_add(height.saturating_sub(modal_h) / 2),
            modal_w,
            modal_h,
        );
        Self::new(bounds, option_count)
    }

    /// Outer modal bounds centered on screen.
    #[must_use]
    pub const fn bounds(self) -> Rect {
        self.bounds
    }

    /// Deterministic option button rectangle for index `0..option_count`.
    #[must_use]
    pub const fn option_rect(self, index: usize) -> Option<Rect> {
        if index >= self.option_count {
            return None;
        }
        let pad_x = 14u32;
        let w = self.bounds.width().saturating_sub(pad_x * 2);
        if w < 40 {
            return None;
        }
        let y = self
            .bounds
            .y()
            .saturating_add(Self::HEADER_H)
            .saturating_add((index as u32).saturating_mul(Self::ROW_H + Self::ROW_GAP));
        let rect = Rect::new(self.bounds.x().saturating_add(pad_x), y, w, Self::ROW_H);
        if rect.bottom() <= self.bounds.bottom().saturating_sub(18) {
            Some(rect)
        } else {
            None
        }
    }

    /// Maps a pointer coordinate `(x, y)` inside the open Power modal to its 0-based row index.
    #[must_use]
    pub const fn option_index_at(self, x: u32, y: u32) -> Option<usize> {
        let mut idx = 0usize;
        while idx < self.option_count {
            if let Some(rect) = self.option_rect(idx) {
                if rect.contains(x, y) {
                    return Some(idx);
                }
            }
            idx += 1;
        }
        None
    }
}

/// Encapsulated overlay geometry (in-place Intent Search panel, centered Power modal, bottom bar).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayGeometry {
    intent_panel: Rect,
    power_modal: PowerModalGeometry,
    command_bar: Option<Rect>,
}

impl OverlayGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        intent_panel: Rect,
        power_modal: PowerModalGeometry,
        command_bar: Option<Rect>,
    ) -> Self {
        Self {
            intent_panel,
            power_modal,
            command_bar,
        }
    }

    /// In-place Intent Search overlay panel bounds.
    #[must_use]
    pub const fn intent_panel(self) -> Rect {
        self.intent_panel
    }

    /// Centered Trusted-Path Power modal outer bounds.
    #[must_use]
    pub const fn power_modal(self) -> Rect {
        self.power_modal.bounds()
    }

    /// Shared [`PowerModalGeometry`] for the full 4-option desktop Power modal.
    #[must_use]
    pub const fn power_modal_geometry(self) -> PowerModalGeometry {
        self.power_modal
    }

    /// Bottom context-aware `CapsLock` + `WASD` hint bar (`None` in Fullscreen).
    #[must_use]
    pub const fn command_bar(self) -> Option<Rect> {
        self.command_bar
    }

    /// Deterministic option button rectangle for index `0..PowerAction::ALL.len()` inside
    /// [`Self::power_modal`].
    #[must_use]
    pub const fn power_modal_option_rect(self, index: usize) -> Option<Rect> {
        self.power_modal.option_rect(index)
    }

    /// Maps a pointer coordinate `(x, y)` inside the open Power modal to its [`PowerAction`].
    #[must_use]
    pub const fn power_modal_action_at(self, x: u32, y: u32) -> Option<PowerAction> {
        match self.power_modal.option_index_at(x, y) {
            Some(idx) => PowerAction::from_index(idx),
            None => None,
        }
    }
}

/// Minimal 1-method contract resolving primary and optional split-right app card bounds
/// inside the available `content` stage area.
pub trait StageCardLayout {
    /// Returns `(primary_card, split_right_card)` inside `content` for `workspace`.
    #[must_use]
    fn resolve(&self, content: Rect, workspace: &Workspace) -> (Rect, Option<Rect>);
}

/// Base [`StageCardLayout`] computing full-slot `SingleFocus` or 50/50 2-Slot `Split` card
/// rectangles inside `content`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SlotStageLayout;

impl SlotStageLayout {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl StageCardLayout for SlotStageLayout {
    fn resolve(&self, content: Rect, workspace: &Workspace) -> (Rect, Option<Rect>) {
        match workspace.layout() {
            WorkspaceLayout::Split { .. } => {
                let gap = 12u32;
                let half_w = content.width().saturating_sub(gap) / 2;
                let left = Rect::new(content.x(), content.y(), half_w, content.height());
                let right = Rect::new(
                    content.x().saturating_add(half_w).saturating_add(gap),
                    content.y(),
                    content.width().saturating_sub(half_w).saturating_sub(gap),
                    content.height(),
                );
                (left, Some(right))
            }
            _ => (content, None),
        }
    }
}

/// [`StageCardLayout`] decorator scaling each resolved card slot by its task's [`AppSize`]
/// percentage (`width_percent% × height_percent%`).
#[derive(Clone, Copy, Debug)]
pub struct SizedStageLayout<L> {
    origin: L,
}

impl<L> SizedStageLayout<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: StageCardLayout> StageCardLayout for SizedStageLayout<L> {
    fn resolve(&self, content: Rect, workspace: &Workspace) -> (Rect, Option<Rect>) {
        let (primary_slot, split_slot) = self.origin.resolve(content, workspace);
        match workspace.layout() {
            WorkspaceLayout::Split { left, right, .. } => {
                let left_size = workspace.task(left).map_or(AppSize::full(), |t| t.size());
                let right_size = workspace.task(right).map_or(AppSize::full(), |t| t.size());
                let left_card = primary_slot
                    .scaled_inside(left_size.width_percent(), left_size.height_percent());
                let right_card = split_slot.map(|slot| {
                    slot.scaled_inside(right_size.width_percent(), right_size.height_percent())
                });
                (left_card, right_card)
            }
            WorkspaceLayout::SingleFocus(id) => {
                let size = workspace.task(id).map_or(AppSize::full(), |t| t.size());
                (
                    primary_slot.scaled_inside(size.width_percent(), size.height_percent()),
                    split_slot,
                )
            }
            _ => (primary_slot, split_slot),
        }
    }
}

/// Logical desktop region identified by pointer/touch hit-testing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HitRegion {
    /// Language (`EN`/`DE`) toggle button inside the floating top-left status pill.
    LanguageButton,
    /// Settings (`⚙`) button inside the floating top-left status pill.
    SettingsButton,
    /// Power (`⏻`) button inside the floating top-left status pill.
    PowerButton,
    /// Floating top-left status pill.
    StatusPill,
    /// Persistent Intent Search bar above workspace apps.
    SearchBar,
    /// In-place Intent Search proposals dropdown panel.
    IntentPanel,
    /// Right-side Live Task Status Rail.
    Rail,
    /// Primary workspace card (`Empty`, `SingleFocus`, `Fullscreen`, or left `Split` slot).
    PrimaryCard,
    /// Bottom-right resize triangle handle of the primary app card.
    PrimaryResizeGrip,
    /// Secondary right-side `Split` card.
    SplitRightCard,
    /// Bottom-right resize triangle handle of the right-side `Split` app card.
    SplitRightResizeGrip,
    /// Bottom context-aware `CapsLock` + `WASD` command bar.
    CommandBar,
    /// Open background canvas.
    Canvas,
}

/// Pure deterministic layout geometry derived from framebuffer dimensions and workspace state
/// (strictly 4 private attributes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopLayoutMetrics {
    screen: Rect,
    stage: StageGeometry,
    top_bar: Option<TopBarGeometry>,
    overlays: OverlayGeometry,
}

impl DesktopLayoutMetrics {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        screen: Rect,
        stage: StageGeometry,
        top_bar: Option<TopBarGeometry>,
        overlays: OverlayGeometry,
    ) -> Self {
        Self {
            screen,
            stage,
            top_bar,
            overlays,
        }
    }

    /// Full display bounds.
    #[must_use]
    pub const fn screen(&self) -> Rect {
        self.screen
    }

    /// Workspace stage geometry (canvas, cards, rail).
    #[must_use]
    pub const fn stage(&self) -> StageGeometry {
        self.stage
    }

    /// Responsive top-bar geometry (`None` in Fullscreen).
    #[must_use]
    pub const fn top_bar(&self) -> Option<TopBarGeometry> {
        self.top_bar
    }

    /// Floating status pill geometry (`None` in Fullscreen or on tiny viewports).
    #[must_use]
    pub const fn pill(&self) -> Option<PillGeometry> {
        match self.top_bar {
            Some(bar) => bar.pill(),
            None => None,
        }
    }

    /// Always-visible persistent Intent Search bar above workspace apps (`None` in Fullscreen).
    #[must_use]
    pub const fn search_bar(&self) -> Option<Rect> {
        match self.top_bar {
            Some(bar) => Some(bar.search_bar()),
            None => None,
        }
    }

    /// Overlay geometry (Intent panel, Power modal, command bar).
    #[must_use]
    pub const fn overlays(&self) -> OverlayGeometry {
        self.overlays
    }

    /// Deterministic option button rectangle for index `0..PowerAction::ALL.len()` inside the
    /// centered Power modal.
    #[must_use]
    pub const fn power_modal_option_rect(&self, index: usize) -> Option<Rect> {
        self.overlays.power_modal_option_rect(index)
    }

    /// Maps a pointer coordinate `(x, y)` inside the open Power modal to its [`PowerAction`].
    #[must_use]
    pub const fn power_modal_action_at(&self, x: u32, y: u32) -> Option<PowerAction> {
        self.overlays.power_modal_action_at(x, y)
    }

    /// Maps a pointer/touch coordinate `(x, y)` to the top-most [`HitRegion`].
    #[must_use]
    pub const fn hit_region(&self, x: u32, y: u32, intent_open: bool) -> HitRegion {
        if intent_open && self.overlays.intent_panel().contains(x, y) {
            return HitRegion::IntentPanel;
        }
        if let Some(top_bar) = self.top_bar {
            if let Some(hit) = top_bar.hit_region(x, y) {
                return hit;
            }
        }
        if let Some(bar) = self.overlays.command_bar() {
            if bar.contains(x, y) {
                return HitRegion::CommandBar;
            }
        }
        if let Some(rail) = self.stage.rail() {
            if rail.contains(x, y) {
                return HitRegion::Rail;
            }
        }
        if let Some(right) = self.stage.split_right_card() {
            if self.top_bar.is_some() && right.bottom_right_corner(RESIZE_GRIP_SIZE).contains(x, y)
            {
                return HitRegion::SplitRightResizeGrip;
            }
            if right.contains(x, y) {
                return HitRegion::SplitRightCard;
            }
        }
        let primary = self.stage.primary_card();
        if self.top_bar.is_some() && primary.bottom_right_corner(RESIZE_GRIP_SIZE).contains(x, y) {
            return HitRegion::PrimaryResizeGrip;
        }
        if primary.contains(x, y) {
            return HitRegion::PrimaryCard;
        }
        HitRegion::Canvas
    }

    /// Computes responsive layout metrics for `(width, height)` and `workspace`.
    #[must_use]
    pub fn compute(width: u32, height: u32, workspace: &Workspace) -> Self {
        let screen = Rect::new(0, 0, width, height);
        let power_modal = PowerModalGeometry::compute(screen, PowerAction::ALL.len());

        if workspace.is_fullscreen() {
            let intent_w = width.saturating_mul(56) / 100;
            let intent_x = width.saturating_sub(intent_w) / 2;
            let intent_panel =
                Rect::new(intent_x, 24, intent_w.max(160).min(width), 144.min(height));
            return Self::new(
                screen,
                StageGeometry::new(screen, screen, None, None),
                None,
                OverlayGeometry::new(intent_panel, power_modal, None),
            );
        }

        let rail_width = match workspace.rail_mode() {
            RailMode::Expanded => (width / 4).clamp(120, 260).min(width / 2),
            RailMode::Hidden => 0,
        };
        let canvas_w = width.saturating_sub(rail_width);
        let canvas = Rect::new(0, 0, canvas_w, height);
        let rail = if rail_width > 0 {
            Some(Rect::new(canvas_w, 0, rail_width, height))
        } else {
            None
        };

        let stacked = StackedTopBar::new();
        let search_left = LeftFlushedSearchTopBar::new(&stacked as &dyn TopBarLayout);
        let responsive = ResponsiveTopBar::new(&search_left as &dyn TopBarLayout);
        let top_bar =
            LeftFlushedStatusTopBar::new(&responsive as &dyn TopBarLayout).resolve(canvas);

        let cmd_h = if height >= 160 { 24 } else { 0 };
        let command_bar = if cmd_h > 0 {
            Some(Rect::new(0, height.saturating_sub(cmd_h), canvas_w, cmd_h))
        } else {
            None
        };

        let top_pad = top_bar.content_top().min(height.saturating_sub(cmd_h));
        let bottom_pad = cmd_h.saturating_add(14);
        let side_pad = (canvas_w / 18).clamp(12, 32);
        let content_w = canvas_w.saturating_sub(side_pad.saturating_mul(2));
        let content_h = height.saturating_sub(top_pad.saturating_add(bottom_pad));

        let content = Rect::new(side_pad, top_pad, content_w, content_h);
        let (primary_card, split_right_card) =
            SizedStageLayout::new(SlotStageLayout::new()).resolve(content, workspace);

        let search_bar = top_bar.search_bar();
        let intent_panel =
            DockedBelow::new(search_bar, 124, height.saturating_sub(bottom_pad)).rect();

        Self::new(
            screen,
            StageGeometry::new(canvas, primary_card, split_right_card, rail),
            Some(top_bar),
            OverlayGeometry::new(intent_panel, power_modal, command_bar),
        )
    }
}

/// Immutable geometry value object docking a sharp-cornered panel seamlessly beneath an anchor
/// bar, sharing a 1 px border seam so adjacent outlines never double up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DockedBelow {
    anchor: Rect,
    preferred_height: u32,
    max_bottom: u32,
}

impl DockedBelow {
    const fn new(anchor: Rect, preferred_height: u32, max_bottom: u32) -> Self {
        Self {
            anchor,
            preferred_height,
            max_bottom,
        }
    }

    const fn rect(self) -> Rect {
        let top = self.anchor.bottom().saturating_sub(1);
        let available = self.max_bottom.saturating_sub(top);
        let height = if self.preferred_height < available {
            self.preferred_height
        } else {
            available
        };
        Rect::new(self.anchor.x(), top, self.anchor.width(), height)
    }
}
