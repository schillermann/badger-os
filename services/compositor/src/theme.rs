//! Calm Light and Calm Dark [`DesktopTheme`] palettes matching the finalized Badger OS
//! Classic PC desktop design (`desktop-conzept.jpeg` & `apps/desktop-shell/src/gui_ui.html`).

use crate::surface::Color;

/// Active color theme of the Badger OS desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    /// Calm Light gradient canvas (default).
    Light,
    /// Calm Dark gradient canvas.
    Dark,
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
}

impl DesktopTheme {
    /// Returns the palette for `mode`.
    #[must_use]
    pub const fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::calm_light(),
            ThemeMode::Dark => Self::calm_dark(),
        }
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
        }
    }
}
