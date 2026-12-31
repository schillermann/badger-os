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
use crate::theme::{TextScale, UiScale};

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

/// Encapsulated stage geometry (canvas, primary card, optional split card, optional task rail,
/// and active effective [`UiScale`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageGeometry {
    canvas: Rect,
    primary_card: Rect,
    split_right_card: Option<Rect>,
    rail: Option<Rect>,
    ui_scale: UiScale,
}

impl StageGeometry {
    /// Code-free primary constructor specifying the active native [`UiScale`].
    #[must_use]
    pub const fn with_ui_scale(
        canvas: Rect,
        primary_card: Rect,
        split_right_card: Option<Rect>,
        rail: Option<Rect>,
        ui_scale: UiScale,
    ) -> Self {
        Self {
            canvas,
            primary_card,
            split_right_card,
            rail,
            ui_scale,
        }
    }

    /// Secondary constructor specifying a semantic [`TextScale`] at `1×` display density.
    #[must_use]
    pub const fn with_scale(
        canvas: Rect,
        primary_card: Rect,
        split_right_card: Option<Rect>,
        rail: Option<Rect>,
        text_scale: TextScale,
    ) -> Self {
        Self::with_ui_scale(
            canvas,
            primary_card,
            split_right_card,
            rail,
            UiScale::from_text(text_scale),
        )
    }

    /// Secondary constructor defaulting to [`UiScale::standard`].
    #[must_use]
    pub const fn new(
        canvas: Rect,
        primary_card: Rect,
        split_right_card: Option<Rect>,
        rail: Option<Rect>,
    ) -> Self {
        Self::with_ui_scale(
            canvas,
            primary_card,
            split_right_card,
            rail,
            UiScale::standard(),
        )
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

    /// Active native [`UiScale`] driving card headers, resize grips, and touch targets.
    #[must_use]
    pub const fn ui_scale(self) -> UiScale {
        self.ui_scale
    }
}

/// Encapsulated top-left floating status pill geometry (pill bounds + `US`/`DE` Keyboard layout,
/// `⚙` Settings & `⏻` Power triggers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PillGeometry {
    bounds: Rect,
    keyboard_button: Option<Rect>,
    settings_button: Option<Rect>,
    power_button: Option<Rect>,
}

impl PillGeometry {
    /// Code-free primary constructor including all pill trigger rects.
    #[must_use]
    pub const fn from_parts(
        bounds: Rect,
        keyboard_button: Option<Rect>,
        settings_button: Option<Rect>,
        power_button: Option<Rect>,
    ) -> Self {
        Self {
            bounds,
            keyboard_button,
            settings_button,
            power_button,
        }
    }

    /// Secondary constructor without a keyboard layout toggle trigger.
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

    /// Keyboard layout (`US`/`DE`) toggle button bounds inside the pill.
    #[must_use]
    pub const fn keyboard_button(self) -> Option<Rect> {
        self.keyboard_button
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
            self.keyboard_button,
            self.settings_button,
            self.power_button,
        )
    }

    /// Hit-tests pointer `(x, y)` against the pill's triggers and body.
    #[must_use]
    pub const fn hit_region(self, x: u32, y: u32) -> Option<HitRegion> {
        if let Some(btn) = self.keyboard_button {
            if btn.contains(x, y) {
                return Some(HitRegion::KeyboardButton);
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

/// Immutable top-left frosted status pill placement derived from a desktop `canvas` and active
/// native [`UiScale`].
#[derive(Clone, Copy, Debug)]
struct TopLeftPill {
    canvas: Rect,
    ui_scale: UiScale,
}

impl TopLeftPill {
    const fn with_scale(canvas: Rect, ui_scale: UiScale) -> Self {
        Self { canvas, ui_scale }
    }

    fn geometry(self) -> Option<PillGeometry> {
        let extra = self.ui_scale.extra();
        let side_pad = (self.canvas.width() / 18).clamp(12, 32);
        let preferred_w = 274u32.saturating_add(extra.saturating_mul(165));
        let pill_w = preferred_w.min(
            self.canvas
                .width()
                .saturating_sub(side_pad.saturating_mul(2)),
        );
        let pill_h = self.ui_scale.pill_height();
        if pill_w < 80 || self.canvas.height() < 80 {
            return None;
        }
        let bounds = Rect::new(self.canvas.x().saturating_add(side_pad), 12, pill_w, pill_h);
        let btn_pad_y = 3u32.saturating_add(extra.saturating_mul(2));
        let btn_h = bounds.height().saturating_sub(btn_pad_y.saturating_mul(2));
        let btn_y = bounds.y().saturating_add(btn_pad_y);
        let btn_gap = 2u32.saturating_add(extra.saturating_mul(2));
        let icon_w = 22u32.saturating_add(extra.saturating_mul(16));
        let kbd_w = 26u32.saturating_add(extra.saturating_mul(18));
        let power_x = bounds
            .right()
            .saturating_sub(btn_gap.saturating_add(icon_w));
        let settings_x = power_x.saturating_sub(btn_gap.saturating_add(icon_w));
        let kbd_x = settings_x.saturating_sub(btn_gap.saturating_add(kbd_w));
        let min_all_w = 170u32.saturating_add(extra.saturating_mul(100));
        let min_pair_w = 140u32.saturating_add(extra.saturating_mul(80));
        let (keyboard_btn, settings_btn, power_btn) = if bounds.width() >= min_all_w {
            (
                Some(Rect::new(kbd_x, btn_y, kbd_w, btn_h)),
                Some(Rect::new(settings_x, btn_y, icon_w, btn_h)),
                Some(Rect::new(power_x, btn_y, icon_w, btn_h)),
            )
        } else if bounds.width() >= min_pair_w {
            (
                None,
                Some(Rect::new(settings_x, btn_y, icon_w, btn_h)),
                Some(Rect::new(power_x, btn_y, icon_w, btn_h)),
            )
        } else {
            (None, None, None)
        };
        Some(PillGeometry::from_parts(
            bounds,
            keyboard_btn,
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
/// search bar (used whenever horizontal width cannot host both side-by-side).
#[derive(Clone, Copy, Debug, Default)]
pub struct StackedTopBar {
    ui_scale: UiScale,
}

impl StackedTopBar {
    /// Maximum width of the centered persistent search bar at [`UiScale::standard`].
    pub const MAX_SEARCH_WIDTH: u32 = 460;

    /// Code-free primary constructor specifying the effective native [`UiScale`].
    #[must_use]
    pub const fn with_ui_scale(ui_scale: UiScale) -> Self {
        Self { ui_scale }
    }

    /// Secondary constructor specifying [`TextScale`] at `1×` display density.
    #[must_use]
    pub const fn with_scale(text_scale: TextScale) -> Self {
        Self::with_ui_scale(UiScale::from_text(text_scale))
    }

    /// Secondary constructor defaulting to [`UiScale::standard`].
    #[must_use]
    pub const fn new() -> Self {
        Self::with_ui_scale(UiScale::standard())
    }

    const fn max_search_width(ui_scale: UiScale) -> u32 {
        Self::MAX_SEARCH_WIDTH.saturating_add(ui_scale.extra().saturating_mul(220))
    }
}

impl TopBarLayout for StackedTopBar {
    fn resolve(&self, canvas: Rect) -> TopBarGeometry {
        let pill = TopLeftPill::with_scale(canvas, self.ui_scale).geometry();
        let side_pad = (canvas.width() / 18).clamp(12, 32);
        let content_w = canvas.width().saturating_sub(side_pad.saturating_mul(2));
        let search_w = content_w.min(Self::max_search_width(self.ui_scale));
        let search_x = side_pad.saturating_add(content_w.saturating_sub(search_w) / 2);
        let search_y = match pill {
            Some(p) => p.bounds().bottom().saturating_add(6),
            None => 12,
        };
        let search_h = self
            .ui_scale
            .search_height()
            .min(canvas.height().saturating_sub(search_y));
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
/// centered** when room permits, or right-aligned beside enlarged scaled status pills so tall
/// HiDPI/accessibility bars preserve vertical workspace height).
#[derive(Clone, Copy, Debug)]
pub struct ResponsiveTopBar<L> {
    origin: L,
    ui_scale: UiScale,
}

impl<L> ResponsiveTopBar<L> {
    /// Minimum centered search bar width required to keep status pill and search bar side-by-side.
    pub const MIN_CENTERED_SEARCH_WIDTH: u32 = 280;
    /// Horizontal breathing gap between the status pill and the centered search bar.
    pub const HORIZONTAL_GAP: u32 = 12;

    /// Code-free primary constructor specifying the effective native [`UiScale`].
    #[must_use]
    pub const fn with_ui_scale(origin: L, ui_scale: UiScale) -> Self {
        Self { origin, ui_scale }
    }

    /// Secondary constructor specifying [`TextScale`] at `1×` display density.
    #[must_use]
    pub const fn with_scale(origin: L, text_scale: TextScale) -> Self {
        Self::with_ui_scale(origin, UiScale::from_text(text_scale))
    }

    /// Secondary constructor defaulting to [`UiScale::standard`].
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self::with_ui_scale(origin, UiScale::standard())
    }
}

impl<L: TopBarLayout> TopBarLayout for ResponsiveTopBar<L> {
    fn resolve(&self, canvas: Rect) -> TopBarGeometry {
        let stacked = self.origin.resolve(canvas);
        let Some(pill) = stacked.pill() else {
            return stacked;
        };
        let extra = self.ui_scale.extra();
        let min_w = Self::MIN_CENTERED_SEARCH_WIDTH.saturating_add(extra.saturating_mul(60));
        let max_w = StackedTopBar::max_search_width(self.ui_scale);
        let gap = Self::HORIZONTAL_GAP.saturating_add(extra.saturating_mul(4));
        let left_reserve = pill.bounds().right().saturating_add(gap);
        let symmetric_available = canvas
            .width()
            .saturating_sub(left_reserve.saturating_mul(2));
        let (search_x, search_w) = if symmetric_available >= min_w {
            let w = symmetric_available.min(max_w);
            (canvas.width().saturating_sub(w) / 2, w)
        } else if self.ui_scale.factor() > 1 {
            let right_pad = (canvas.width() / 18).clamp(12, 32);
            let right_available = canvas
                .width()
                .saturating_sub(left_reserve.saturating_add(right_pad));
            if right_available < min_w {
                return stacked;
            }
            (left_reserve, right_available.min(max_w))
        } else {
            return stacked;
        };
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
    ui_scale: UiScale,
}

impl PowerModalGeometry {
    const MAX_WIDTH: u32 = 248;
    const HEADER_H: u32 = 46;
    const ROW_H: u32 = 26;
    const ROW_GAP: u32 = 6;
    const FOOTER_H: u32 = 28;

    /// Code-free primary constructor specifying the active native [`UiScale`].
    #[must_use]
    pub const fn with_ui_scale(bounds: Rect, option_count: usize, ui_scale: UiScale) -> Self {
        Self {
            bounds,
            option_count,
            ui_scale,
        }
    }

    /// Secondary constructor specifying [`TextScale`] at `1×` display density.
    #[must_use]
    pub const fn with_scale(bounds: Rect, option_count: usize, text_scale: TextScale) -> Self {
        Self::with_ui_scale(bounds, option_count, UiScale::from_text(text_scale))
    }

    /// Secondary constructor defaulting to [`UiScale::standard`].
    #[must_use]
    pub const fn new(bounds: Rect, option_count: usize) -> Self {
        Self::with_ui_scale(bounds, option_count, UiScale::standard())
    }

    const fn header_h_for(ui_scale: UiScale) -> u32 {
        Self::HEADER_H.saturating_add(ui_scale.extra().saturating_mul(24))
    }

    const fn row_h_for(ui_scale: UiScale) -> u32 {
        Self::ROW_H.saturating_add(ui_scale.extra().saturating_mul(16))
    }

    const fn row_gap_for(ui_scale: UiScale) -> u32 {
        Self::ROW_GAP.saturating_add(ui_scale.extra().saturating_mul(3))
    }

    const fn footer_h_for(ui_scale: UiScale) -> u32 {
        Self::FOOTER_H.saturating_add(ui_scale.extra().saturating_mul(14))
    }

    /// Secondary constructor computing centered Trusted-Path Power modal bounds inside `screen`
    /// for `option_count` vertical action rows at native `ui_scale`.
    #[must_use]
    pub const fn compute_with_ui_scale(
        screen: Rect,
        option_count: usize,
        ui_scale: UiScale,
    ) -> Self {
        let extra = ui_scale.extra();
        let max_width = Self::MAX_WIDTH.saturating_add(extra.saturating_mul(140));
        let header_h = Self::header_h_for(ui_scale);
        let row_h = Self::row_h_for(ui_scale);
        let row_gap = Self::row_gap_for(ui_scale);
        let footer_h = Self::footer_h_for(ui_scale);

        let rows = option_count as u32;
        let rows_h = if rows == 0 {
            0
        } else {
            rows.saturating_mul(row_h)
                .saturating_add(rows.saturating_sub(1).saturating_mul(row_gap))
        };
        let preferred_h = header_h.saturating_add(rows_h).saturating_add(footer_h);
        let width = screen.width();
        let height = screen.height();
        let avail_w = width.saturating_sub(24);
        let capped_w = if avail_w < max_width {
            avail_w
        } else {
            max_width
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
        Self::with_ui_scale(bounds, option_count, ui_scale)
    }

    /// Secondary constructor computing centered Trusted-Path Power modal bounds at `text_scale`.
    #[must_use]
    pub const fn compute_with_scale(
        screen: Rect,
        option_count: usize,
        text_scale: TextScale,
    ) -> Self {
        Self::compute_with_ui_scale(screen, option_count, UiScale::from_text(text_scale))
    }

    /// Secondary constructor computing centered Trusted-Path Power modal bounds at
    /// [`UiScale::standard`].
    #[must_use]
    pub const fn compute(screen: Rect, option_count: usize) -> Self {
        Self::compute_with_ui_scale(screen, option_count, UiScale::standard())
    }

    /// Outer modal bounds centered on screen.
    #[must_use]
    pub const fn bounds(self) -> Rect {
        self.bounds
    }

    /// Vertical header space reserved above the first action button.
    #[must_use]
    pub const fn header_height(self) -> u32 {
        Self::header_h_for(self.ui_scale)
    }

    /// Vertical footer space reserved below the last action button.
    #[must_use]
    pub const fn footer_height(self) -> u32 {
        Self::footer_h_for(self.ui_scale)
    }

    /// Active native [`UiScale`] used to compute this modal's bounds.
    #[must_use]
    pub const fn ui_scale(self) -> UiScale {
        self.ui_scale
    }

    /// Deterministic option button rectangle for index `0..option_count`.
    #[must_use]
    pub const fn option_rect(self, index: usize) -> Option<Rect> {
        if index >= self.option_count {
            return None;
        }
        let pad_x = 14u32.saturating_add(self.ui_scale.extra().saturating_mul(4));
        let w = self.bounds.width().saturating_sub(pad_x * 2);
        if w < 40 {
            return None;
        }
        let header_h = Self::header_h_for(self.ui_scale);
        let row_h = Self::row_h_for(self.ui_scale);
        let row_gap = Self::row_gap_for(self.ui_scale);
        let footer_reserve = Self::footer_h_for(self.ui_scale).saturating_sub(10);
        let y = self
            .bounds
            .y()
            .saturating_add(header_h)
            .saturating_add((index as u32).saturating_mul(row_h + row_gap));
        let rect = Rect::new(self.bounds.x().saturating_add(pad_x), y, w, row_h);
        if rect.bottom() <= self.bounds.bottom().saturating_sub(footer_reserve) {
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

    /// Persistent bottom context-aware shortcut bar (remains visible in Fullscreen).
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
    /// Keyboard layout (`US`/`DE`) toggle button inside the floating top-left status pill.
    KeyboardButton,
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
    /// Persistent bottom context-aware shortcut bar.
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

    /// Active native [`UiScale`] driving chrome, card header, and resize-grip metrics.
    #[must_use]
    pub const fn ui_scale(&self) -> UiScale {
        self.stage.ui_scale()
    }

    /// Maps a pointer/touch coordinate `(x, y)` inside the open Intent Search dropdown to the
    /// 0-based proposal index (`0..proposal_count`), sharing exact Single-Source-of-Truth row
    /// geometry with [`crate::layer::IntentOverlayLayer`].
    #[must_use]
    pub const fn intent_proposal_index_at(
        &self,
        x: u32,
        y: u32,
        proposal_count: usize,
    ) -> Option<usize> {
        let panel = self.overlays.intent_panel();
        if !panel.contains(x, y) || proposal_count == 0 {
            return None;
        }
        let scale = self.stage.ui_scale();
        let row_h = scale.intent_row_height();
        let list_top = if self.top_bar.is_some() {
            panel.y().saturating_add(8)
        } else {
            panel.y().saturating_add(row_h).saturating_add(18)
        };
        let row_x = panel.x().saturating_add(10);
        let row_w = panel.width().saturating_sub(20);
        let mut idx = 0usize;
        let mut row_y = list_top;
        while idx < proposal_count {
            if row_y.saturating_add(row_h) > panel.bottom().saturating_sub(6) {
                break;
            }
            let row_rect = Rect::new(row_x, row_y, row_w, row_h);
            if row_rect.contains(x, y) {
                return Some(idx);
            }
            row_y = row_y.saturating_add(row_h.saturating_add(2));
            idx += 1;
        }
        None
    }

    /// Maps a pointer/touch coordinate `(x, y)` inside the expanded Active Tasks rail to the
    /// 0-based task index (`0..task_count`), sharing exact Single-Source-of-Truth tile geometry
    /// with [`crate::layer::StatusRailLayer`].
    #[must_use]
    pub const fn rail_task_index_at(&self, x: u32, y: u32, task_count: usize) -> Option<usize> {
        let Some(rail) = self.stage.rail() else {
            return None;
        };
        if !rail.contains(x, y) || task_count == 0 {
            return None;
        }
        let scale = self.stage.ui_scale();
        let tiles_top = rail.y().saturating_add(scale.rail_tiles_top_offset());
        if y < tiles_top {
            return None;
        }
        let tile_h = scale.rail_tile_height();
        if tile_h == 0 {
            return None;
        }
        let idx = ((y - tiles_top) / tile_h) as usize;
        if idx < task_count {
            Some(idx)
        } else {
            None
        }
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
        let grip_size = self.stage.ui_scale().resize_grip_size();
        if let Some(right) = self.stage.split_right_card() {
            if self.top_bar.is_some() && right.bottom_right_corner(grip_size).contains(x, y) {
                return HitRegion::SplitRightResizeGrip;
            }
            if right.contains(x, y) {
                return HitRegion::SplitRightCard;
            }
        }
        let primary = self.stage.primary_card();
        if self.top_bar.is_some() && primary.bottom_right_corner(grip_size).contains(x, y) {
            return HitRegion::PrimaryResizeGrip;
        }
        if primary.contains(x, y) {
            return HitRegion::PrimaryCard;
        }
        HitRegion::Canvas
    }

    /// Computes responsive native layout metrics for `(width, height)`, `workspace`, and
    /// effective [`UiScale`].
    #[must_use]
    pub fn compute_with_ui_scale(
        width: u32,
        height: u32,
        workspace: &Workspace,
        ui_scale: UiScale,
    ) -> Self {
        let extra = ui_scale.extra();
        let screen = Rect::new(0, 0, width, height);
        let power_modal =
            PowerModalGeometry::compute_with_ui_scale(screen, PowerAction::ALL.len(), ui_scale);
        let command_bar = ui_scale.command_bar_rect(screen);
        let cmd_h = match command_bar {
            Some(bar) => bar.height(),
            None => 0,
        };
        let stage_h = height.saturating_sub(cmd_h);

        if workspace.is_fullscreen() {
            let stage_area = Rect::new(0, 0, width, stage_h);
            let intent_w = width.saturating_mul(56) / 100;
            let intent_x = width.saturating_sub(intent_w) / 2;
            let intent_h = 144u32
                .saturating_add(extra.saturating_mul(72))
                .min(stage_h.saturating_sub(24));
            let intent_panel = Rect::new(intent_x, 24, intent_w.max(160).min(width), intent_h);
            return Self::new(
                screen,
                StageGeometry::with_ui_scale(stage_area, stage_area, None, None, ui_scale),
                None,
                OverlayGeometry::new(intent_panel, power_modal, command_bar),
            );
        }

        let min_rail = 120u32.saturating_add(extra.saturating_mul(80));
        let max_rail = 260u32.saturating_add(extra.saturating_mul(110));
        let rail_width = match workspace.rail_mode() {
            RailMode::Expanded => (width / 4).clamp(min_rail, max_rail).min(width / 2),
            RailMode::Hidden => 0,
        };
        let canvas_w = width.saturating_sub(rail_width);
        let canvas = Rect::new(0, 0, canvas_w, stage_h);
        let rail = if rail_width > 0 {
            Some(Rect::new(canvas_w, 0, rail_width, stage_h))
        } else {
            None
        };

        let stacked = StackedTopBar::with_ui_scale(ui_scale);
        let search_left = LeftFlushedSearchTopBar::new(&stacked as &dyn TopBarLayout);
        let responsive =
            ResponsiveTopBar::with_ui_scale(&search_left as &dyn TopBarLayout, ui_scale);
        let top_bar =
            LeftFlushedStatusTopBar::new(&responsive as &dyn TopBarLayout).resolve(canvas);

        let top_pad = top_bar.content_top().min(stage_h);
        let bottom_pad = cmd_h.saturating_add(10);
        let side_pad = (canvas_w / 18).clamp(12, 32);
        let content_w = canvas_w.saturating_sub(side_pad.saturating_mul(2));
        let content_h = height.saturating_sub(top_pad.saturating_add(bottom_pad));

        let content = Rect::new(side_pad, top_pad, content_w, content_h);
        let (primary_card, split_right_card) =
            SizedStageLayout::new(SlotStageLayout::new()).resolve(content, workspace);

        let search_bar = top_bar.search_bar();
        let row_h = ui_scale.intent_row_height();
        let intent_pref_h = 20u32.saturating_add(4u32.saturating_mul(row_h.saturating_add(2)));
        let intent_panel =
            DockedBelow::new(search_bar, intent_pref_h, height.saturating_sub(bottom_pad)).rect();

        Self::new(
            screen,
            StageGeometry::with_ui_scale(canvas, primary_card, split_right_card, rail, ui_scale),
            Some(top_bar),
            OverlayGeometry::new(intent_panel, power_modal, command_bar),
        )
    }

    /// Computes responsive layout metrics for `(width, height)`, `workspace`, and `text_scale`
    /// at `1×` display density.
    #[must_use]
    pub fn compute_with_scale(
        width: u32,
        height: u32,
        workspace: &Workspace,
        text_scale: TextScale,
    ) -> Self {
        Self::compute_with_ui_scale(width, height, workspace, UiScale::from_text(text_scale))
    }

    /// Computes responsive layout metrics for `(width, height)` and `workspace` at
    /// [`UiScale::standard`].
    #[must_use]
    pub fn compute(width: u32, height: u32, workspace: &Workspace) -> Self {
        Self::compute_with_ui_scale(width, height, workspace, UiScale::standard())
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
