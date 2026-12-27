//! Calm Light, Calm Dark, High Contrast, and Commodore 64 [`DesktopTheme`] palettes plus semantic
//! [`TextScale`] & [`VisualPreferences`] for hardware-blind, native-resolution accessibility.

use crate::font::SystemFont;
use crate::surface::{Color, DisplayScale, Rect};

/// Active color theme of the Badger OS desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    /// Calm Light gradient canvas (default).
    Light,
    /// Calm Dark gradient canvas.
    Dark,
    /// High-contrast WCAG AAA palette (pure black surface, pure white ink, bright yellow focus)
    /// for low-vision accessibility.
    HighContrast,
    /// Retro Commodore 64 (VIC-II) palette with classic light-blue border canvas, deep blue screen
    /// surfaces, light-blue text, and cyan focus accents.
    Commodore64,
}

impl ThemeMode {
    /// Cycles through the available themes (`Light -> Dark -> HighContrast -> Commodore64 -> Light`).
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::HighContrast,
            Self::HighContrast => Self::Commodore64,
            Self::Commodore64 => Self::Light,
        }
    }

    /// Human-readable label for Settings and status displays.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Light => "CALM LIGHT",
            Self::Dark => "CALM DARK",
            Self::HighContrast => "HIGH CONTRAST",
            Self::Commodore64 => "COMMODORE 64",
        }
    }
}

/// Semantic readability preset rendered natively via composed [`SystemFont`] objects without
/// blurry fractional scaling or legacy monitor resolution lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextScale {
    /// Default crisp 1× glyph rendering (`5×9` body, `2×` headings, `1px` focus ring).
    #[default]
    Standard,
    /// Large 2× glyph rendering (`10×18` body, `3×` headings, `2px` focus ring).
    Large,
    /// Extra-large 3× glyph rendering (`15×27` body, `4×` headings, `3px` focus ring) for low
    /// vision and older users.
    ExtraLarge,
}

impl TextScale {
    const fn body_factor(self) -> u32 {
        match self {
            Self::Standard => 1,
            Self::Large => 2,
            Self::ExtraLarge => 3,
        }
    }

    /// Integer scale factor (`1` = `Standard`, `2` = `Large`, `3` = `ExtraLarge`).
    #[must_use]
    pub const fn factor(self) -> u32 {
        self.body_factor()
    }

    /// Composed body [`SystemFont`] scaled for this readability preset.
    #[must_use]
    pub const fn body_font(self) -> SystemFont {
        SystemFont::scaled(self.body_factor())
    }

    /// Composed heading [`SystemFont`] one step larger than body text.
    #[must_use]
    pub const fn heading_font(self) -> SystemFont {
        SystemFont::scaled(self.body_factor() + 1)
    }

    /// Composed chrome [`SystemFont`] scaled consistently with this readability preset across
    /// top/bottom bars, status pill, search bar, rail tiles, and modals.
    #[must_use]
    pub const fn chrome_font(self) -> SystemFont {
        SystemFont::scaled(self.body_factor())
    }

    /// Focus-ring stroke thickness in pixels (`1`, `2`, or `3`) for unmistakable keyboard/pointer
    /// focus visibility.
    #[must_use]
    pub const fn focus_ring_width(self) -> u32 {
        self.body_factor()
    }

    /// Compositor-owned workspace card header height in pixels (`30`, `44`, or `58`).
    #[must_use]
    pub const fn card_header_height(self) -> u32 {
        UiScale::from_text(self).card_header_height()
    }

    /// Side length in pixels of the bottom-right resize triangle grip (`14`, `22`, or `30`).
    #[must_use]
    pub const fn resize_grip_size(self) -> u32 {
        UiScale::from_text(self).resize_grip_size()
    }

    /// Cycles through readability presets (`Standard -> Large -> ExtraLarge -> Standard`).
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Standard => Self::Large,
            Self::Large => Self::ExtraLarge,
            Self::ExtraLarge => Self::Standard,
        }
    }

    /// Human-readable label for Settings and status displays.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "STANDARD",
            Self::Large => "LARGE",
            Self::ExtraLarge => "EXTRA LARGE",
        }
    }
}

/// Effective native UI density combining physical panel [`DisplayScale`] and user [`TextScale`]
/// so the compositor renders directly in full native physical pixels with crisp 1 px hairlines,
/// native anti-aliased SDF vector icons, smooth HiDPI typography, and touch-friendly targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UiScale {
    factor: u32,
}

impl UiScale {
    /// Maximum supported effective native UI scale factor (`6×`).
    pub const MAX_FACTOR: u32 = 6;

    /// Code-free primary constructor clamping `factor` into `1..=6`.
    #[must_use]
    pub const fn new(factor: u32) -> Self {
        let clamped = if factor < 1 {
            1
        } else if factor > Self::MAX_FACTOR {
            Self::MAX_FACTOR
        } else {
            factor
        };
        Self { factor: clamped }
    }

    /// Standard `1×` native density.
    #[must_use]
    pub const fn standard() -> Self {
        Self::new(1)
    }

    /// Combines physical [`DisplayScale`] and semantic user [`TextScale`] additively
    /// (`display + text - 1`: `1×` panel -> `1/2/3`, `2×` HiDPI tablet -> `2/3/4`, `3×` 4K -> `3/4/5`).
    #[must_use]
    pub const fn from_scales(display: DisplayScale, text: TextScale) -> Self {
        Self::new(
            display
                .factor()
                .saturating_add(text.factor())
                .saturating_sub(1),
        )
    }

    /// Secondary constructor for a `1×` display at `text`.
    #[must_use]
    pub const fn from_text(text: TextScale) -> Self {
        Self::from_scales(DisplayScale::native(), text)
    }

    /// Integer effective scale factor (`1..=6`).
    #[must_use]
    pub const fn factor(self) -> u32 {
        self.factor
    }

    /// Steps above `1×` (`0..=5`) for linear metric growth that stays bit-exact at `1×`.
    #[must_use]
    pub const fn extra(self) -> u32 {
        self.factor.saturating_sub(1)
    }

    /// Scales a base pixel length proportionally by [`Self::factor`].
    #[must_use]
    pub const fn scale(self, base: u32) -> u32 {
        base.saturating_mul(self.factor)
    }

    /// Smooth anti-aliased body [`SystemFont`] at this native UI scale.
    #[must_use]
    pub const fn body_font(self) -> SystemFont {
        SystemFont::scaled(self.factor)
    }

    /// Smooth anti-aliased heading [`SystemFont`] one step larger than body text.
    #[must_use]
    pub const fn heading_font(self) -> SystemFont {
        SystemFont::scaled(self.factor.saturating_add(1))
    }

    /// Smooth anti-aliased chrome [`SystemFont`] across bars, pill, search, rail, and modals.
    #[must_use]
    pub const fn chrome_font(self) -> SystemFont {
        SystemFont::scaled(self.factor)
    }

    /// Focus-ring stroke thickness in native pixels (`1..=4`).
    #[must_use]
    pub const fn focus_ring_width(self) -> u32 {
        if self.factor > 4 {
            4
        } else {
            self.factor
        }
    }

    /// Workspace card header height (`30, 44, 58, 72, ...`).
    #[must_use]
    pub const fn card_header_height(self) -> u32 {
        30u32.saturating_add(self.extra().saturating_mul(14))
    }

    /// Bottom-right resize grip triangle size (`14, 22, 30, 38, ...`).
    #[must_use]
    pub const fn resize_grip_size(self) -> u32 {
        14u32.saturating_add(self.extra().saturating_mul(8))
    }

    /// Top-left status pill height (`30, 48, 66, 84, ...`).
    #[must_use]
    pub const fn pill_height(self) -> u32 {
        30u32.saturating_add(self.extra().saturating_mul(18))
    }

    /// Stacked persistent search bar height (`26, 42, 58, 74, ...`).
    #[must_use]
    pub const fn search_height(self) -> u32 {
        26u32.saturating_add(self.extra().saturating_mul(16))
    }

    /// Minimum viewport height required to host the persistent bottom shortcuts bar.
    pub const MIN_COMMAND_BAR_VIEWPORT_HEIGHT: u32 = 160;

    /// Bottom command bar height (`28, 52, 76, 100, ...`) — sized with extra touch height on
    /// standard and HiDPI displays for the virtual-keyboard toggle button.
    #[must_use]
    pub const fn command_bar_height(self) -> u32 {
        28u32.saturating_add(self.extra().saturating_mul(24))
    }

    /// Single-Source-of-Truth pixel rectangle of the persistent full-width bottom shortcuts bar
    /// inside `screen` (shared across Desktop, Fullscreen, Sign-In, First-Boot, and the
    /// virtual-keyboard toggle button).
    #[must_use]
    pub const fn command_bar_rect(self, screen: Rect) -> Option<Rect> {
        if screen.height() < Self::MIN_COMMAND_BAR_VIEWPORT_HEIGHT {
            return None;
        }
        let h = self.command_bar_height();
        if h == 0 || h >= screen.height() {
            return None;
        }
        Some(Rect::new(
            screen.x(),
            screen.bottom().saturating_sub(h),
            screen.width(),
            h,
        ))
    }

    /// Width of the bottom-right virtual-keyboard collapse/expand toggle button inside the
    /// bottom shortcuts bar (`52, 88, 124, 160, ...`).
    #[must_use]
    pub const fn keyboard_toggle_width(self) -> u32 {
        52u32.saturating_add(self.extra().saturating_mul(36))
    }

    /// Proposal row height inside the Intent Search dropdown (`24, 38, 52, 66, ...`).
    #[must_use]
    pub const fn intent_row_height(self) -> u32 {
        24u32.saturating_add(self.extra().saturating_mul(14))
    }

    /// Height of one task tile inside the Active Tasks rail (`56, 78, 100, 122, ...`).
    #[must_use]
    pub const fn rail_tile_height(self) -> u32 {
        56u32.saturating_add(self.extra().saturating_mul(22))
    }

    /// Vertical offset of the `"ACTIVE TASKS"` heading inside the rail (`14, 19, 24, ...`).
    #[must_use]
    pub const fn rail_heading_y_offset(self) -> u32 {
        14u32.saturating_add(self.extra().saturating_mul(5))
    }

    /// Vertical offset where the first Active Tasks rail tile begins (`32, 46, 60, ...`).
    #[must_use]
    pub const fn rail_tiles_top_offset(self) -> u32 {
        self.rail_heading_y_offset()
            .saturating_add(9u32.saturating_mul(self.factor))
            .saturating_add(9)
    }

    /// Card body outer padding (`12, 18, 24, 30, ...`).
    #[must_use]
    pub const fn body_padding(self) -> u32 {
        12u32.saturating_add(self.extra().saturating_mul(6))
    }

    /// Vertical gap between stacked declarative UI nodes (`6, 9, 12, 15, ...`).
    #[must_use]
    pub const fn row_gap(self) -> u32 {
        6u32.saturating_add(self.extra().saturating_mul(3))
    }

    /// Horizontal indentation per nesting depth in declarative UI lists (`12, 18, 24, ...`).
    #[must_use]
    pub const fn indent(self) -> u32 {
        12u32.saturating_add(self.extra().saturating_mul(6))
    }
}

impl Default for UiScale {
    fn default() -> Self {
        Self::standard()
    }
}

/// Immutable user visual & accessibility preferences pairing [`ThemeMode`], [`TextScale`], and
/// physical panel [`DisplayScale`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VisualPreferences {
    theme: ThemeMode,
    text_scale: TextScale,
    display_scale: DisplayScale,
}

impl VisualPreferences {
    /// Code-free primary constructor pairing `theme`, `text_scale`, and physical `display_scale`.
    #[must_use]
    pub const fn with_scales(
        theme: ThemeMode,
        text_scale: TextScale,
        display_scale: DisplayScale,
    ) -> Self {
        Self {
            theme,
            text_scale,
            display_scale,
        }
    }

    /// Secondary constructor defaulting physical panel scaling to `1×` ([`DisplayScale::native`]).
    #[must_use]
    pub const fn new(theme: ThemeMode, text_scale: TextScale) -> Self {
        Self::with_scales(theme, text_scale, DisplayScale::native())
    }

    /// Default Calm Light & Standard readability preferences at `1×` display scale.
    #[must_use]
    pub const fn standard() -> Self {
        Self::new(ThemeMode::Light, TextScale::Standard)
    }

    /// High-visibility accessibility preset (`HighContrast` + `Large`).
    #[must_use]
    pub const fn accessible() -> Self {
        Self::new(ThemeMode::HighContrast, TextScale::Large)
    }

    /// Active color theme mode.
    #[must_use]
    pub const fn theme(self) -> ThemeMode {
        self.theme
    }

    /// Active semantic text & focus-ring readability preset.
    #[must_use]
    pub const fn text_scale(self) -> TextScale {
        self.text_scale
    }

    /// Active physical panel [`DisplayScale`].
    #[must_use]
    pub const fn display_scale(self) -> DisplayScale {
        self.display_scale
    }

    /// Effective native [`UiScale`] combining [`Self::display_scale`] and [`Self::text_scale`].
    #[must_use]
    pub const fn ui_scale(self) -> UiScale {
        UiScale::from_scales(self.display_scale, self.text_scale)
    }

    /// Returns a copy with `theme` while preserving `text_scale` and `display_scale`.
    #[must_use]
    pub const fn with_theme(self, theme: ThemeMode) -> Self {
        Self::with_scales(theme, self.text_scale, self.display_scale)
    }

    /// Returns a copy with `text_scale` while preserving `theme` and `display_scale`.
    #[must_use]
    pub const fn with_text_scale(self, text_scale: TextScale) -> Self {
        Self::with_scales(self.theme, text_scale, self.display_scale)
    }

    /// Returns a copy with `display_scale` while preserving `theme` and `text_scale`.
    #[must_use]
    pub const fn with_display_scale(self, display_scale: DisplayScale) -> Self {
        Self::with_scales(self.theme, self.text_scale, display_scale)
    }

    /// Returns a copy advancing [`ThemeMode`] to its next preset.
    #[must_use]
    pub const fn cycle_theme(self) -> Self {
        Self::with_scales(self.theme.next(), self.text_scale, self.display_scale)
    }

    /// Returns a copy advancing [`TextScale`] to its next readability preset.
    #[must_use]
    pub const fn cycle_text_scale(self) -> Self {
        Self::with_scales(self.theme, self.text_scale.next(), self.display_scale)
    }

    /// Resolves these preferences into a complete [`DesktopTheme`].
    #[must_use]
    pub const fn resolved_theme(self) -> DesktopTheme {
        DesktopTheme::from_preferences(self)
    }
}

impl Default for VisualPreferences {
    fn default() -> Self {
        Self::standard()
    }
}

/// Immutable color token table for rendering every Badger OS desktop layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopTheme {
    /// Top-left gradient stop of the desktop canvas.
    pub canvas_start: Color,
    /// Center gradient stop of the desktop canvas.
    pub canvas_mid: Color,
    /// Bottom-right gradient stop of the desktop canvas.
    pub canvas_end: Color,
    /// Primary foreground ink.
    pub text: Color,
    /// Secondary muted foreground ink.
    pub text_soft: Color,
    /// Subtle metadata / hint ink.
    pub text_muted: Color,
    /// Accent blue (focus rings, NAV badges, active dots).
    pub accent: Color,
    /// Translucent accent fill for highlighted rows.
    pub accent_soft: Color,
    /// Frosted top-left status pill background.
    pub pill_bg: Color,
    /// Frosted status pill border.
    pub pill_border: Color,
    /// Right-side Live Task Status Rail background.
    pub rail_bg: Color,
    /// Right-side rail 1px divider / border.
    pub rail_border: Color,
    /// Primary focused workspace card background.
    pub card_bg: Color,
    /// Workspace card header bar background.
    pub card_chrome_bg: Color,
    /// Subtle inset surface inside cards.
    pub card_subtle_bg: Color,
    /// Crisp card outline.
    pub card_border: Color,
    /// Soft interior hairline divider.
    pub border_soft: Color,
    /// Done status accent ink.
    pub ok: Color,
    /// Done status tile tint.
    pub ok_bg: Color,
    /// Done status border.
    pub ok_border: Color,
    /// PendingInput / warning accent ink.
    pub warn: Color,
    /// PendingInput tile tint.
    pub warn_bg: Color,
    /// PendingInput border.
    pub warn_border: Color,
    /// Error accent ink.
    pub err: Color,
    /// Error tile tint.
    pub err_bg: Color,
    /// Error border.
    pub err_border: Color,
    /// Unfilled progress dot color.
    pub dot_empty: Color,
    /// Semantic readability scale selected by the user.
    pub text_scale: TextScale,
    /// Physical panel HiDPI display scale (`1×`, `2×`, or `3×`).
    pub display_scale: DisplayScale,
}

impl DesktopTheme {
    /// Returns the palette for `mode` at [`TextScale::Standard`] and `1×` display scale.
    #[must_use]
    pub const fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::calm_light(),
            ThemeMode::Dark => Self::calm_dark(),
            ThemeMode::HighContrast => Self::high_contrast(),
            ThemeMode::Commodore64 => Self::commodore_64(),
        }
    }

    /// Resolves `prefs` into a complete [`DesktopTheme`] with color palette, [`TextScale`], and
    /// physical [`DisplayScale`].
    #[must_use]
    pub const fn from_preferences(prefs: VisualPreferences) -> Self {
        Self::for_mode(prefs.theme())
            .with_text_scale(prefs.text_scale())
            .with_display_scale(prefs.display_scale())
    }

    /// Returns a copy of this theme with `text_scale`.
    #[must_use]
    pub const fn with_text_scale(mut self, text_scale: TextScale) -> Self {
        self.text_scale = text_scale;
        self
    }

    /// Returns a copy of this theme with physical panel `display_scale`.
    #[must_use]
    pub const fn with_display_scale(mut self, display_scale: DisplayScale) -> Self {
        self.display_scale = display_scale;
        self
    }

    /// Effective native [`UiScale`] combining [`Self::display_scale`] and [`Self::text_scale`].
    #[must_use]
    pub const fn ui_scale(self) -> UiScale {
        UiScale::from_scales(self.display_scale, self.text_scale)
    }

    /// Composed body [`SystemFont`] for document/card content under this theme's [`UiScale`].
    #[must_use]
    pub const fn body_font(self) -> SystemFont {
        self.ui_scale().body_font()
    }

    /// Composed heading [`SystemFont`] for section/card headings under this theme's [`UiScale`].
    #[must_use]
    pub const fn heading_font(self) -> SystemFont {
        self.ui_scale().heading_font()
    }

    /// Composed chrome [`SystemFont`] for top/bottom bars, rail tiles, and modals.
    #[must_use]
    pub const fn chrome_font(self) -> SystemFont {
        self.ui_scale().chrome_font()
    }

    /// Default Calm Light theme matching `gui_ui.html` (`data-theme="light"`).
    #[must_use]
    pub const fn calm_light() -> Self {
        Self {
            canvas_start: Color::rgb(0xcb, 0xd1, 0xdb),
            canvas_mid: Color::rgb(0xdc, 0xdd, 0xe2),
            canvas_end: Color::rgb(0xee, 0xe5, 0xd6),
            text: Color::rgb(0x1c, 0x22, 0x30),
            text_soft: Color::rgb(0x5c, 0x64, 0x75),
            text_muted: Color::rgb(0x8a, 0x92, 0xa3),
            accent: Color::rgb(0x3b, 0x82, 0xf6),
            accent_soft: Color::argb(28, 0x3b, 0x82, 0xf6),
            pill_bg: Color::argb(184, 0xff, 0xff, 0xff),
            pill_border: Color::argb(217, 0xff, 0xff, 0xff),
            rail_bg: Color::argb(230, 0xf8, 0xf6, 0xf1),
            rail_border: Color::argb(22, 0x1c, 0x22, 0x30),
            card_bg: Color::rgb(0xff, 0xff, 0xff),
            card_chrome_bg: Color::rgb(0xff, 0xff, 0xff),
            card_subtle_bg: Color::rgb(0xf7, 0xf8, 0xfa),
            card_border: Color::argb(235, 0xff, 0xff, 0xff),
            border_soft: Color::argb(22, 0x1c, 0x22, 0x30),
            ok: Color::rgb(0x1f, 0x9d, 0x68),
            ok_bg: Color::rgb(0xee, 0xf7, 0xf0),
            ok_border: Color::rgb(0xcd, 0xe6, 0xd3),
            warn: Color::rgb(0xb7, 0x79, 0x1f),
            warn_bg: Color::rgb(0xfd, 0xf6, 0xdf),
            warn_border: Color::rgb(0xef, 0xd7, 0x94),
            err: Color::rgb(0xcf, 0x3c, 0x3c),
            err_bg: Color::rgb(0xfd, 0xee, 0xee),
            err_border: Color::rgb(0xf2, 0xc0, 0xc0),
            dot_empty: Color::rgb(0xc8, 0xcf, 0xd9),
            text_scale: TextScale::Standard,
            display_scale: DisplayScale::native(),
        }
    }

    /// Calm Dark theme matching `gui_ui.html` (`data-theme="dark"`).
    #[must_use]
    pub const fn calm_dark() -> Self {
        Self {
            canvas_start: Color::rgb(0x14, 0x18, 0x21),
            canvas_mid: Color::rgb(0x1b, 0x20, 0x2c),
            canvas_end: Color::rgb(0x24, 0x21, 0x26),
            text: Color::rgb(0xee, 0xf1, 0xf7),
            text_soft: Color::rgb(0x9a, 0xa3, 0xb5),
            text_muted: Color::rgb(0x6f, 0x78, 0x8a),
            accent: Color::rgb(0x60, 0xa5, 0xfa),
            accent_soft: Color::argb(36, 0x60, 0xa5, 0xfa),
            pill_bg: Color::argb(200, 0x1e, 0x23, 0x30),
            pill_border: Color::argb(26, 0xff, 0xff, 0xff),
            rail_bg: Color::argb(230, 0x18, 0x1c, 0x26),
            rail_border: Color::argb(20, 0xff, 0xff, 0xff),
            card_bg: Color::rgb(0x1e, 0x23, 0x30),
            card_chrome_bg: Color::rgb(0x1b, 0x20, 0x2c),
            card_subtle_bg: Color::rgb(0x25, 0x2b, 0x3b),
            card_border: Color::argb(24, 0xff, 0xff, 0xff),
            border_soft: Color::argb(22, 0xff, 0xff, 0xff),
            ok: Color::rgb(0x34, 0xd3, 0x99),
            ok_bg: Color::argb(28, 0x34, 0xd3, 0x99),
            ok_border: Color::argb(61, 0x34, 0xd3, 0x99),
            warn: Color::rgb(0xfb, 0xbf, 0x24),
            warn_bg: Color::argb(28, 0xfb, 0xbf, 0x24),
            warn_border: Color::argb(66, 0xfb, 0xbf, 0x24),
            err: Color::rgb(0xf8, 0x71, 0x71),
            err_bg: Color::argb(28, 0xf8, 0x71, 0x71),
            err_border: Color::argb(66, 0xf8, 0x71, 0x71),
            dot_empty: Color::rgb(0x47, 0x50, 0x66),
            text_scale: TextScale::Standard,
            display_scale: DisplayScale::native(),
        }
    }

    /// High-Contrast accessibility theme (pure black surfaces, pure white primary ink, vivid
    /// yellow focus accents, solid white outlines — zero subtle translucency).
    #[must_use]
    pub const fn high_contrast() -> Self {
        Self {
            canvas_start: Color::rgb(0x00, 0x00, 0x00),
            canvas_mid: Color::rgb(0x00, 0x00, 0x00),
            canvas_end: Color::rgb(0x08, 0x08, 0x08),
            text: Color::rgb(0xff, 0xff, 0xff),
            text_soft: Color::rgb(0xf2, 0xf2, 0xf2),
            text_muted: Color::rgb(0xd4, 0xd4, 0xd4),
            accent: Color::rgb(0xff, 0xee, 0x00),
            accent_soft: Color::rgb(0x28, 0x24, 0x00),
            pill_bg: Color::rgb(0x00, 0x00, 0x00),
            pill_border: Color::rgb(0xff, 0xff, 0xff),
            rail_bg: Color::rgb(0x00, 0x00, 0x00),
            rail_border: Color::rgb(0xff, 0xff, 0xff),
            card_bg: Color::rgb(0x00, 0x00, 0x00),
            card_chrome_bg: Color::rgb(0x00, 0x00, 0x00),
            card_subtle_bg: Color::rgb(0x14, 0x14, 0x14),
            card_border: Color::rgb(0xff, 0xff, 0xff),
            border_soft: Color::rgb(0xc8, 0xc8, 0xc8),
            ok: Color::rgb(0x00, 0xff, 0x66),
            ok_bg: Color::rgb(0x00, 0x26, 0x0e),
            ok_border: Color::rgb(0x00, 0xff, 0x66),
            warn: Color::rgb(0xff, 0xcc, 0x00),
            warn_bg: Color::rgb(0x2e, 0x22, 0x00),
            warn_border: Color::rgb(0xff, 0xcc, 0x00),
            err: Color::rgb(0xff, 0x4d, 0x4d),
            err_bg: Color::rgb(0x33, 0x00, 0x00),
            err_border: Color::rgb(0xff, 0x4d, 0x4d),
            dot_empty: Color::rgb(0x70, 0x70, 0x70),
            text_scale: TextScale::Standard,
            display_scale: DisplayScale::native(),
        }
    }

    /// Retro Commodore 64 (VIC-II) theme: iconic light-blue outer screen border (`#6C5EB5` /
    /// `#7869C4`), deep C64 blue screen surfaces (`#352879`), crisp light-blue primary text, cyan
    /// focus rings, and authentic VIC-II light-green / yellow / light-red status accents.
    #[must_use]
    pub const fn commodore_64() -> Self {
        const BORDER_BLUE: Color = Color::rgb(0x6c, 0x5e, 0xb5);
        const CHROME_BG: Color = Color::rgb(0x2a, 0x1f, 0x63);
        const FRAME_BORDER: Color = Color::rgb(0x88, 0x7e, 0xcb);

        Self {
            canvas_start: BORDER_BLUE,
            canvas_mid: Color::rgb(0x78, 0x69, 0xc4),
            canvas_end: BORDER_BLUE,
            text: Color::rgb(0xb0, 0xa8, 0xff),
            text_soft: Color::rgb(0x9a, 0x92, 0xe0),
            text_muted: Color::rgb(0x82, 0x79, 0xcc),
            accent: Color::rgb(0x78, 0xdc, 0xe0),
            accent_soft: Color::rgb(0x28, 0x42, 0x7d),
            pill_bg: Color::rgb(0x2e, 0x22, 0x6b),
            pill_border: FRAME_BORDER,
            rail_bg: CHROME_BG,
            rail_border: FRAME_BORDER,
            card_bg: Color::rgb(0x35, 0x28, 0x79),
            card_chrome_bg: CHROME_BG,
            card_subtle_bg: Color::rgb(0x40, 0x31, 0x8d),
            card_border: FRAME_BORDER,
            border_soft: Color::rgb(0x5b, 0x4e, 0xa8),
            ok: Color::rgb(0x9a, 0xd2, 0x84),
            ok_bg: Color::rgb(0x24, 0x42, 0x46),
            ok_border: Color::rgb(0x58, 0x8d, 0x43),
            warn: Color::rgb(0xee, 0xee, 0x77),
            warn_bg: Color::rgb(0x47, 0x3b, 0x30),
            warn_border: Color::rgb(0xb8, 0xc7, 0x6f),
            err: Color::rgb(0xe8, 0x78, 0x6e),
            err_bg: Color::rgb(0x52, 0x26, 0x3a),
            err_border: Color::rgb(0x9f, 0x4e, 0x44),
            dot_empty: Color::rgb(0x58, 0x4c, 0xa3),
            text_scale: TextScale::Standard,
            display_scale: DisplayScale::native(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::Font;

    #[test]
    fn theme_mode_and_text_scale_cycle_deterministically() {
        assert_eq!(ThemeMode::Light.next(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.next(), ThemeMode::HighContrast);
        assert_eq!(ThemeMode::HighContrast.next(), ThemeMode::Commodore64);
        assert_eq!(ThemeMode::Commodore64.next(), ThemeMode::Light);
        assert_eq!(ThemeMode::Commodore64.label(), "COMMODORE 64");

        assert_eq!(TextScale::Standard.next(), TextScale::Large);
        assert_eq!(TextScale::Large.next(), TextScale::ExtraLarge);
        assert_eq!(TextScale::ExtraLarge.next(), TextScale::Standard);

        let base_h = TextScale::Standard.body_font().line_height();
        assert_eq!(TextScale::Large.body_font().line_height(), base_h * 2);
        assert_eq!(TextScale::ExtraLarge.body_font().line_height(), base_h * 3);
        assert_eq!(TextScale::Standard.chrome_font().line_height(), base_h);
        assert_eq!(TextScale::Large.chrome_font().line_height(), base_h * 2);
        assert_eq!(
            TextScale::ExtraLarge.chrome_font().line_height(),
            base_h * 3
        );
        assert_eq!(TextScale::Standard.heading_font().line_height(), base_h * 2);
        assert_eq!(TextScale::ExtraLarge.focus_ring_width(), 3);
        assert_eq!(TextScale::Standard.card_header_height(), 30);
        assert_eq!(TextScale::Large.card_header_height(), 44);
        assert_eq!(TextScale::ExtraLarge.card_header_height(), 58);
        assert_eq!(TextScale::Standard.resize_grip_size(), 14);
        assert_eq!(TextScale::Large.resize_grip_size(), 22);
        assert_eq!(TextScale::ExtraLarge.resize_grip_size(), 30);

        let hidpi = DisplayScale::for_dimensions(2160, 1440);
        assert_eq!(UiScale::from_scales(hidpi, TextScale::Standard).factor(), 2);
        assert_eq!(UiScale::from_scales(hidpi, TextScale::Large).factor(), 3);
        assert_eq!(
            UiScale::from_scales(hidpi, TextScale::ExtraLarge).factor(),
            4
        );
        let prefs = VisualPreferences::standard()
            .with_display_scale(hidpi)
            .cycle_text_scale();
        assert_eq!(prefs.display_scale(), hidpi);
        assert_eq!(prefs.ui_scale().factor(), 3);
    }

    #[test]
    fn visual_preferences_resolve_high_contrast_and_large_scale() {
        let prefs = VisualPreferences::accessible();
        assert_eq!(prefs.theme(), ThemeMode::HighContrast);
        assert_eq!(prefs.text_scale(), TextScale::Large);

        let theme = prefs.resolved_theme();
        assert_eq!(theme.card_bg, Color::rgb(0x00, 0x00, 0x00));
        assert_eq!(theme.text, Color::rgb(0xff, 0xff, 0xff));
        assert_eq!(theme.accent, Color::rgb(0xff, 0xee, 0x00));
        assert_eq!(theme.text_scale, TextScale::Large);
    }

    #[test]
    fn visual_preferences_resolve_commodore_64_palette() {
        let prefs = VisualPreferences::new(ThemeMode::Commodore64, TextScale::Large);
        let theme = prefs.resolved_theme();
        assert_eq!(
            theme,
            DesktopTheme::commodore_64().with_text_scale(TextScale::Large)
        );
        assert_ne!(theme.canvas_start, theme.card_bg);
        assert_ne!(theme.text, theme.card_bg);
        assert_ne!(theme.accent, theme.card_bg);
    }
}
