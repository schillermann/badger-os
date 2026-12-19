//! Calm Light, Calm Dark, and High Contrast [`DesktopTheme`] palettes plus semantic [`TextScale`]
//! & [`VisualPreferences`] for hardware-blind, native-resolution accessibility.

use crate::font::SystemFont;
use crate::surface::Color;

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
}

impl ThemeMode {
    /// Cycles through the available themes (`Light -> Dark -> HighContrast -> Light`).
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::HighContrast,
            Self::HighContrast => Self::Light,
        }
    }

    /// Human-readable label for Settings and status displays.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Light => "CALM LIGHT",
            Self::Dark => "CALM DARK",
            Self::HighContrast => "HIGH CONTRAST",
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

    /// Composed compact `1×` chrome [`SystemFont`] for top/bottom bars, rail tiles, and modals.
    #[must_use]
    pub const fn chrome_font(self) -> SystemFont {
        SystemFont::new()
    }

    /// Focus-ring stroke thickness in pixels (`1`, `2`, or `3`) for unmistakable keyboard/pointer
    /// focus visibility.
    #[must_use]
    pub const fn focus_ring_width(self) -> u32 {
        self.body_factor()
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

/// Immutable user visual & accessibility preferences pairing [`ThemeMode`] and [`TextScale`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VisualPreferences {
    theme: ThemeMode,
    text_scale: TextScale,
}

impl VisualPreferences {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(theme: ThemeMode, text_scale: TextScale) -> Self {
        Self { theme, text_scale }
    }

    /// Default Calm Light & Standard readability preferences.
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

    /// Returns a copy with `theme`.
    #[must_use]
    pub const fn with_theme(self, theme: ThemeMode) -> Self {
        Self::new(theme, self.text_scale)
    }

    /// Returns a copy with `text_scale`.
    #[must_use]
    pub const fn with_text_scale(self, text_scale: TextScale) -> Self {
        Self::new(self.theme, text_scale)
    }

    /// Returns a copy advancing [`ThemeMode`] to its next preset.
    #[must_use]
    pub const fn cycle_theme(self) -> Self {
        Self::new(self.theme.next(), self.text_scale)
    }

    /// Returns a copy advancing [`TextScale`] to its next readability preset.
    #[must_use]
    pub const fn cycle_text_scale(self) -> Self {
        Self::new(self.theme, self.text_scale.next())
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
    /// Semantic readability scale applied natively by all text and focus-ring layers.
    pub text_scale: TextScale,
}

impl DesktopTheme {
    /// Returns the palette for `mode` at [`TextScale::Standard`].
    #[must_use]
    pub const fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::calm_light(),
            ThemeMode::Dark => Self::calm_dark(),
            ThemeMode::HighContrast => Self::high_contrast(),
        }
    }

    /// Resolves `prefs` into a complete [`DesktopTheme`] with both color palette and [`TextScale`].
    #[must_use]
    pub const fn from_preferences(prefs: VisualPreferences) -> Self {
        Self::for_mode(prefs.theme()).with_text_scale(prefs.text_scale())
    }

    /// Returns a copy of this theme with `text_scale`.
    #[must_use]
    pub const fn with_text_scale(mut self, text_scale: TextScale) -> Self {
        self.text_scale = text_scale;
        self
    }

    /// Composed body [`SystemFont`] for document/card content under this theme's [`TextScale`].
    #[must_use]
    pub const fn body_font(self) -> SystemFont {
        self.text_scale.body_font()
    }

    /// Composed heading [`SystemFont`] for section/card headings under this theme's [`TextScale`].
    #[must_use]
    pub const fn heading_font(self) -> SystemFont {
        self.text_scale.heading_font()
    }

    /// Composed compact chrome [`SystemFont`] for top/bottom bars, rail tiles, and modals.
    #[must_use]
    pub const fn chrome_font(self) -> SystemFont {
        self.text_scale.chrome_font()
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
        assert_eq!(ThemeMode::HighContrast.next(), ThemeMode::Light);

        assert_eq!(TextScale::Standard.next(), TextScale::Large);
        assert_eq!(TextScale::Large.next(), TextScale::ExtraLarge);
        assert_eq!(TextScale::ExtraLarge.next(), TextScale::Standard);

        let base_h = TextScale::Standard.body_font().line_height();
        assert_eq!(TextScale::Large.body_font().line_height(), base_h * 2);
        assert_eq!(TextScale::ExtraLarge.body_font().line_height(), base_h * 3);
        assert_eq!(TextScale::Standard.heading_font().line_height(), base_h * 2);
        assert_eq!(TextScale::ExtraLarge.focus_ring_width(), 3);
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
}
