//! Declarative, resolution-independent [`GameHud`] value objects and native [`GameHudPainter`]
//! shared by both the Desktop compositor (`badger-desktop`) and the TV Console (`badger-console`).
//!
//! Keeps game [`crate::MediaSurfaceSource`] implementations strictly limited to pure playfield
//! pixels while rendering score bars, lives, pause banners, high-score name entry, and Hall-of-Fame
//! tables natively in display resolution using [`SystemFont`] (ADR-001 / `R11`, `R14`, `R15`).

use core::fmt::{self, Write};

use crate::font::{Font, RoundedBox, RoundedOutline, SystemFont};
use crate::surface::{Color, Drawable, Framebuffer, Rect};

/// Maximum UTF-8 byte length of one declarative HUD label or value string.
pub const MAX_HUD_TEXT: usize = 32;
/// Maximum number of metric columns displayed in the top HUD bar.
pub const MAX_HUD_METRICS: usize = 4;
/// Maximum number of name-entry character slots in [`HudNameEntry`].
pub const MAX_HUD_NAME_SLOTS: usize = 6;
/// Maximum number of leaderboard rows in [`HudLeaderboard`].
pub const MAX_HUD_LEADERBOARD_ROWS: usize = 5;
/// Maximum number of live ranking rows in [`HudSidebarBoard`] (e.g. Top-5 saved + live player).
pub const MAX_HUD_SIDEBAR_ROWS: usize = 6;

/// Default dark arcade HUD strip background.
pub const HUD_BG: Color = Color::rgb(6, 8, 18);
/// Default divider line separating the top HUD strip from the playfield.
pub const HUD_BORDER: Color = Color::rgb(34, 72, 168);
/// Default muted label tint for top HUD column headers.
pub const HUD_LABEL: Color = Color::rgb(148, 168, 206);
/// Default bright value tint for active numeric readouts.
pub const HUD_VALUE: Color = Color::rgb(248, 250, 255);

const OVERLAY_BG: Color = Color::rgb(10, 14, 34);
const OVERLAY_SCRIM: Color = Color::argb(152, 4, 6, 16);
const SLOT_BG_IDLE: Color = Color::rgb(14, 18, 40);
const SLOT_BG_ACTIVE: Color = Color::rgb(24, 34, 72);
const SLOT_BORDER_IDLE: Color = Color::rgb(52, 76, 128);
const OVERLAY_DIVIDER: Color = Color::rgb(42, 64, 118);

/// Logical baseline height of the top native HUD strip at `text_scale = 1`.
const BASE_HUD_BAR_HEIGHT: u32 = 24;
/// Logical baseline width at which `text_scale = 1` fits a 4-column HUD comfortably.
const BASE_HUD_WIDTH: u32 = 304;

/// Immutable stack-allocated bounded UTF-8 text carried by declarative HUD nodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudText {
    bytes: [u8; MAX_HUD_TEXT],
    len: u8,
}

impl HudText {
    /// Empty text value.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            bytes: [0; MAX_HUD_TEXT],
            len: 0,
        }
    }

    /// Formats `args` into a bounded [`HudText`], truncating cleanly on a UTF-8 char boundary.
    #[must_use]
    pub fn from_args(args: fmt::Arguments<'_>) -> Self {
        let mut writer = HudTextWriter::new();
        let _ = writer.write_fmt(args);
        writer.finish()
    }

    /// Constructs a [`HudText`] from `src`, truncating cleanly on a UTF-8 char boundary.
    #[must_use]
    pub fn from_str_lossy(src: &str) -> Self {
        let mut writer = HudTextWriter::new();
        let _ = writer.write_str(src);
        writer.finish()
    }

    /// Formats a `u32` as 6 zero-padded ASCII digits (`000000`..`999999`).
    #[must_use]
    pub const fn from_u32_6(val: u32) -> Self {
        let v = if val > 999_999 { 999_999 } else { val };
        let mut bytes = [0u8; MAX_HUD_TEXT];
        bytes[0] = b'0' + ((v / 100_000) % 10) as u8;
        bytes[1] = b'0' + ((v / 10_000) % 10) as u8;
        bytes[2] = b'0' + ((v / 1_000) % 10) as u8;
        bytes[3] = b'0' + ((v / 100) % 10) as u8;
        bytes[4] = b'0' + ((v / 10) % 10) as u8;
        bytes[5] = b'0' + (v % 10) as u8;
        Self { bytes, len: 6 }
    }

    /// Formats a `u16` as 2 zero-padded ASCII digits (`00`..`99`).
    #[must_use]
    pub const fn from_u16_2(val: u16) -> Self {
        let v = if val > 99 { 99 } else { val };
        let mut bytes = [0u8; MAX_HUD_TEXT];
        bytes[0] = b'0' + ((v / 10) % 10) as u8;
        bytes[1] = b'0' + (v % 10) as u8;
        Self { bytes, len: 2 }
    }

    /// Borrowed UTF-8 string view.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("")
    }
}

struct HudTextWriter {
    bytes: [u8; MAX_HUD_TEXT],
    len: usize,
}

impl HudTextWriter {
    const fn new() -> Self {
        Self {
            bytes: [0; MAX_HUD_TEXT],
            len: 0,
        }
    }

    const fn finish(self) -> HudText {
        HudText {
            bytes: self.bytes,
            len: self.len as u8,
        }
    }
}

impl Write for HudTextWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let avail = MAX_HUD_TEXT.saturating_sub(self.len);
        let mut take = s.len().min(avail);
        while take > 0 && !s.is_char_boundary(take) {
            take -= 1;
        }
        self.bytes[self.len..self.len + take].copy_from_slice(&s.as_bytes()[..take]);
        self.len += take;
        Ok(())
    }
}

/// Cohesive geometry for one column slot in the top native HUD bar.
#[derive(Clone, Copy)]
struct HudColumn {
    x: u32,
    right: u32,
    label_y: u32,
    value_y: u32,
    scale: u32,
}

/// Immutable top-bar HUD metric column (label + value + optional trailing tag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudMetric {
    label: HudText,
    value: HudText,
    suffix: HudText,
    label_color: Color,
    value_color: Color,
    dim_leading_zeros: bool,
}

impl HudMetric {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        label: HudText,
        value: HudText,
        label_color: Color,
        value_color: Color,
    ) -> Self {
        Self {
            label,
            value,
            suffix: HudText::empty(),
            label_color,
            value_color,
            dim_leading_zeros: false,
        }
    }

    /// Returns a copy dimming leading `'0'` digits in `value` while keeping significant digits
    /// (and the final `'0'` when zero) bright.
    #[must_use]
    pub const fn with_dim_leading_zeros(mut self) -> Self {
        self.dim_leading_zeros = true;
        self
    }

    /// Returns a copy attaching an optional trailing tag (e.g. top high-score holder name).
    #[must_use]
    pub const fn with_suffix(mut self, suffix: HudText) -> Self {
        self.suffix = suffix;
        self
    }

    /// Borrowed column label.
    #[must_use]
    pub fn label(&self) -> &str {
        self.label.as_str()
    }

    /// Borrowed primary value.
    #[must_use]
    pub fn value(&self) -> &str {
        self.value.as_str()
    }

    /// Borrowed optional trailing tag.
    #[must_use]
    pub fn suffix(&self) -> &str {
        self.suffix.as_str()
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, font: &SystemFont, col: HudColumn) {
        font.paint_text(
            fb,
            col.x,
            col.label_y,
            self.label.as_str(),
            self.label_color,
        );
        let val = self.value.as_str();
        if self.dim_leading_zeros {
            paint_dimmed_leading_zeros(fb, font, col.x, col.value_y, val, self.value_color);
        } else {
            font.paint_text(fb, col.x, col.value_y, val, self.value_color);
        }
        let suffix = self.suffix.as_str();
        if !suffix.is_empty() {
            let suffix_x = col
                .x
                .saturating_add(font.measure_width(val))
                .saturating_add(6 * col.scale);
            if suffix_x < col.right {
                font.paint_text(fb, suffix_x, col.value_y, suffix, self.value_color);
            }
        }
    }
}

/// Visual icon shape drawn for each life in [`HudLives`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifeIcon {
    /// Generic filled circular pip (default for any game).
    Disc,
    /// Classic arcade wedge-mouth icon.
    PacWedge,
    /// Striped Badger head icon (ears, white blaze, dark eye-mask stripes, nose).
    Badger,
}

/// Immutable lives-icon column placed at the right edge of the top HUD bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudLives {
    label: HudText,
    count: u8,
    label_color: Color,
    icon_color: Color,
    icon: LifeIcon,
}

impl HudLives {
    /// Code-free primary constructor (defaults to generic [`LifeIcon::Disc`]).
    #[must_use]
    pub const fn new(label: HudText, count: u8, label_color: Color, icon_color: Color) -> Self {
        Self {
            label,
            count,
            label_color,
            icon_color,
            icon: LifeIcon::Disc,
        }
    }

    /// Returns a copy selecting a specific [`LifeIcon`] style.
    #[must_use]
    pub const fn with_icon(mut self, icon: LifeIcon) -> Self {
        self.icon = icon;
        self
    }

    /// Active lives count.
    #[must_use]
    pub const fn count(&self) -> u8 {
        self.count
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, font: &SystemFont, col: HudColumn) {
        font.paint_text(
            fb,
            col.x,
            col.label_y,
            self.label.as_str(),
            self.label_color,
        );
        let radius = (3 * col.scale).max(2) as i32;
        let step = (11 * col.scale) as i32;
        let cy = col.value_y.saturating_add(3 * col.scale) as i32;
        let base_cx = col.x.saturating_add(3 * col.scale) as i32;
        for i in 0..usize::from(self.count) {
            paint_life_icon(
                fb,
                base_cx + (i as i32) * step,
                cy,
                radius,
                self.icon,
                self.icon_color,
            );
        }
    }
}

/// One immutable leaderboard entry inside [`HudLeaderboard`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudLeaderboardRow {
    rank: u8,
    name: HudText,
    score: u32,
    level: u16,
    highlighted: bool,
}

impl HudLeaderboardRow {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(rank: u8, name: HudText, score: u32, level: u16, highlighted: bool) -> Self {
        Self {
            rank,
            name,
            score,
            level,
            highlighted,
        }
    }

    /// One-based rank position (`1..=6`).
    #[must_use]
    pub const fn rank(&self) -> u8 {
        self.rank
    }

    /// Borrowed player name label.
    #[must_use]
    pub fn name(&self) -> &str {
        self.name.as_str()
    }

    /// Score displayed for this row.
    #[must_use]
    pub const fn score(&self) -> u32 {
        self.score
    }

    /// Level reached for this row.
    #[must_use]
    pub const fn level(&self) -> u16 {
        self.level
    }

    /// Whether this row highlights the active/committed player.
    #[must_use]
    pub const fn is_highlighted(&self) -> bool {
        self.highlighted
    }
}

/// Cohesive value object describing a live right-side high-score ranking panel rendered alongside
/// the playfield so players can track who they have overtaken during gameplay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudSidebarBoard {
    title: HudText,
    rows: [Option<HudLeaderboardRow>; MAX_HUD_SIDEBAR_ROWS],
    accent: Color,
}

impl HudSidebarBoard {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        title: HudText,
        rows: [Option<HudLeaderboardRow>; MAX_HUD_SIDEBAR_ROWS],
        accent: Color,
    ) -> Self {
        Self {
            title,
            rows,
            accent,
        }
    }

    /// Borrowed panel heading (e.g. `"HIGH SCORES"`).
    #[must_use]
    pub fn title(&self) -> &str {
        self.title.as_str()
    }

    /// Ranked rows in descending score order.
    #[must_use]
    pub const fn rows(&self) -> &[Option<HudLeaderboardRow>; MAX_HUD_SIDEBAR_ROWS] {
        &self.rows
    }

    /// Accent color used for the panel heading and highlighted player row.
    #[must_use]
    pub const fn accent(&self) -> Color {
        self.accent
    }
}

/// Cohesive value object describing an interactive 6-character high-score name picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudNameEntry {
    title: HudText,
    score_line: HudText,
    prompt: HudText,
    hint: HudText,
    chars: [u8; MAX_HUD_NAME_SLOTS],
    cursor: u8,
    accent: Color,
}

impl HudNameEntry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        title: HudText,
        score_line: HudText,
        prompt: HudText,
        hint: HudText,
        chars: [u8; MAX_HUD_NAME_SLOTS],
        cursor: u8,
        accent: Color,
    ) -> Self {
        Self {
            title,
            score_line,
            prompt,
            hint,
            chars,
            cursor,
            accent,
        }
    }
}

/// Cohesive value object describing a Game-Over Hall-of-Fame leaderboard modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudLeaderboard {
    title: HudText,
    subtitle: HudText,
    hint: HudText,
    rows: [Option<HudLeaderboardRow>; MAX_HUD_LEADERBOARD_ROWS],
    accent: Color,
    highlight_accent: Color,
}

impl HudLeaderboard {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        title: HudText,
        subtitle: HudText,
        hint: HudText,
        rows: [Option<HudLeaderboardRow>; MAX_HUD_LEADERBOARD_ROWS],
        accent: Color,
        highlight_accent: Color,
    ) -> Self {
        Self {
            title,
            subtitle,
            hint,
            rows,
            accent,
            highlight_accent,
        }
    }

    /// Borrowed modal title.
    #[must_use]
    pub fn title(&self) -> &str {
        self.title.as_str()
    }

    /// Border and title accent color.
    #[must_use]
    pub const fn accent(&self) -> Color {
        self.accent
    }
}

/// Immutable centered native overlay painted over the dimmed playfield.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudOverlay {
    /// Single-title centered banner (e.g. `PAUSED` or `GAME OVER` when leaderboard is empty).
    Banner { title: HudText, accent: Color },
    /// Interactive 6-character arcade high-score name picker.
    NameEntry(HudNameEntry),
    /// Game-over Hall of Fame leaderboard.
    Leaderboard(HudLeaderboard),
}

/// Immutable declarative game HUD specification published alongside a [`crate::MediaSurfaceSource`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameHud {
    metrics: [Option<HudMetric>; MAX_HUD_METRICS],
    lives: Option<HudLives>,
    overlay: Option<HudOverlay>,
    sidebar: Option<HudSidebarBoard>,
}

impl GameHud {
    /// Empty declarative HUD builder.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            metrics: [None; MAX_HUD_METRICS],
            lives: None,
            overlay: None,
            sidebar: None,
        }
    }

    /// Returns a copy appending `metric` into the first free slot (up to [`MAX_HUD_METRICS`]).
    #[must_use]
    pub const fn with_metric(mut self, metric: HudMetric) -> Self {
        let mut i = 0;
        while i < MAX_HUD_METRICS {
            if self.metrics[i].is_none() {
                self.metrics[i] = Some(metric);
                break;
            }
            i += 1;
        }
        self
    }

    /// Returns a copy attaching the right-aligned lives counter.
    #[must_use]
    pub const fn with_lives(mut self, lives: HudLives) -> Self {
        self.lives = Some(lives);
        self
    }

    /// Returns a copy attaching an optional centered modal overlay.
    #[must_use]
    pub const fn with_overlay(mut self, overlay: HudOverlay) -> Self {
        self.overlay = Some(overlay);
        self
    }

    /// Returns a copy attaching an optional live right-side ranking panel.
    #[must_use]
    pub const fn with_sidebar(mut self, sidebar: HudSidebarBoard) -> Self {
        self.sidebar = Some(sidebar);
        self
    }

    /// Borrowed metric column at `index`.
    #[must_use]
    pub fn metric(&self, index: usize) -> Option<&HudMetric> {
        self.metrics.get(index).and_then(Option::as_ref)
    }

    /// Borrowed optional lives indicator column.
    #[must_use]
    pub const fn lives(&self) -> Option<&HudLives> {
        self.lives.as_ref()
    }

    /// Borrowed optional centered overlay.
    #[must_use]
    pub const fn overlay(&self) -> Option<&HudOverlay> {
        self.overlay.as_ref()
    }

    /// Borrowed optional live right-side ranking panel.
    #[must_use]
    pub const fn sidebar(&self) -> Option<&HudSidebarBoard> {
        self.sidebar.as_ref()
    }
}

/// Computed native-resolution geometry splitting an outer viewport `bounds` into a flush top HUD
/// strip (`hud_rect`) and aspect-preserving playfield (`play_rect`), preferring exact integer
/// pixel scaling (`1:1` on `360p`, `2:1` on `720p`, `3:1` on `1080p`) whenever it fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameHudLayout {
    hud_rect: Rect,
    play_rect: Rect,
    frame_rect: Rect,
    text_scale: u32,
}

impl GameHudLayout {
    /// Computes the flush HUD + playfield layout inside `bounds` for a `play_w × play_h` surface.
    #[must_use]
    pub fn compute(bounds: Rect, play_w: u32, play_h: u32) -> Self {
        if bounds.is_empty() || play_w == 0 || play_h == 0 {
            let empty = Rect::new(bounds.x(), bounds.y(), 0, 0);
            return Self {
                hud_rect: empty,
                play_rect: empty,
                frame_rect: empty,
                text_scale: 1,
            };
        }

        let total_ref_h = play_h.saturating_add(BASE_HUD_BAR_HEIGHT);
        let k = (bounds.width() / play_w).min(bounds.height() / total_ref_h);

        // Prefer exact integer scaling (`1:1` at 360p, `2:1` at 720p, `3:1` at 1080p) whenever an
        // integer multiple fills at least 90% of the limiting screen dimension.
        if k >= 1 {
            let int_w = play_w.saturating_mul(k);
            let int_hud_h = BASE_HUD_BAR_HEIGHT.saturating_mul(k);
            let int_play_h = play_h.saturating_mul(k);
            let int_total_h = int_hud_h.saturating_add(int_play_h);
            let fills_w = int_w.saturating_mul(10) >= bounds.width().saturating_mul(9);
            let fills_h = int_total_h.saturating_mul(10) >= bounds.height().saturating_mul(9);
            if fills_w || fills_h {
                return Self::centered(
                    bounds,
                    int_w,
                    int_hud_h,
                    int_play_h,
                    clamp_text_scale(k, int_w, int_hud_h),
                );
            }
        }

        // Single-pass fractional fit: choose crisp integer HUD scale, then fit the playfield into
        // the remaining height so `hud_rect` stays flush with `play_rect`.
        let max_hud_h = (bounds.height() / 5).max(BASE_HUD_BAR_HEIGHT.min(bounds.height()));
        let desired_scale = (bounds.width() / BASE_HUD_WIDTH).max(1);
        let prelim_scale = clamp_text_scale(desired_scale, bounds.width(), max_hud_h);
        let prelim_hud_h = BASE_HUD_BAR_HEIGHT
            .saturating_mul(prelim_scale)
            .min(max_hud_h);
        let (play_dst_w, play_dst_h) = fit_aspect_size(
            bounds.width(),
            bounds.height().saturating_sub(prelim_hud_h),
            play_w,
            play_h,
        );
        let text_scale = clamp_text_scale(prelim_scale, play_dst_w, prelim_hud_h);
        let hud_h = BASE_HUD_BAR_HEIGHT
            .saturating_mul(text_scale)
            .min(prelim_hud_h);
        Self::centered(bounds, play_dst_w, hud_h, play_dst_h, text_scale)
    }

    fn centered(bounds: Rect, width: u32, hud_h: u32, play_h: u32, text_scale: u32) -> Self {
        let total_h = hud_h.saturating_add(play_h);
        let x = bounds
            .x()
            .saturating_add(bounds.width().saturating_sub(width) / 2);
        let y = bounds
            .y()
            .saturating_add(bounds.height().saturating_sub(total_h) / 2);
        Self {
            hud_rect: Rect::new(x, y, width, hud_h),
            play_rect: Rect::new(x, y.saturating_add(hud_h), width, play_h),
            frame_rect: Rect::new(x, y, width, total_h),
            text_scale,
        }
    }

    /// Top native HUD bar rectangle (flush with `play_rect`).
    #[must_use]
    pub const fn hud_rect(self) -> Rect {
        self.hud_rect
    }

    /// Pure game playfield destination rectangle.
    #[must_use]
    pub const fn play_rect(self) -> Rect {
        self.play_rect
    }

    /// Combined HUD + playfield bounding rectangle.
    #[must_use]
    pub const fn frame_rect(self) -> Rect {
        self.frame_rect
    }

    /// Integer [`SystemFont`] scale factor used for the top HUD bar.
    #[must_use]
    pub const fn text_scale(self) -> u32 {
        self.text_scale
    }
}

fn clamp_text_scale(desired: u32, width: u32, height: u32) -> u32 {
    let max_fit = (width / BASE_HUD_WIDTH)
        .min(height / BASE_HUD_BAR_HEIGHT)
        .max(1);
    desired.clamp(1, max_fit)
}

fn fit_aspect_size(max_w: u32, max_h: u32, src_w: u32, src_h: u32) -> (u32, u32) {
    if max_w == 0 || max_h == 0 || src_w == 0 || src_h == 0 {
        return (0, 0);
    }
    let (mw, mh, sw, sh) = (max_w as u64, max_h as u64, src_w as u64, src_h as u64);
    if mw * sh <= mh * sw {
        (mw as u32, ((mw * sh) / sw) as u32)
    } else {
        (((mh * sw) / sh) as u32, mh as u32)
    }
}

/// Private cohesive modal frame used by all centered [`HudOverlay`] variants.
#[derive(Clone, Copy)]
struct OverlayCard {
    rect: Rect,
    scale: u32,
    accent: Color,
}

impl OverlayCard {
    fn centered(play: Rect, width: u32, height: u32, scale: u32, accent: Color) -> Self {
        let w = width.min(play.width());
        let h = height.min(play.height());
        let rect = Rect::new(
            play.x().saturating_add(play.width().saturating_sub(w) / 2),
            play.y().saturating_add(play.height().saturating_sub(h) / 2),
            w,
            h,
        );
        Self {
            rect,
            scale,
            accent,
        }
    }

    fn paint_frame<F: Framebuffer>(&self, fb: &mut F) {
        let radius = 4 * self.scale;
        RoundedBox::new(self.rect, radius, OVERLAY_BG).draw(fb);
        RoundedOutline::new(self.rect, radius, self.accent).draw(fb);
    }

    fn paint_centered<F: Framebuffer>(
        &self,
        fb: &mut F,
        font: &SystemFont,
        y_off: u32,
        text: &str,
        color: Color,
    ) {
        let tw = font.measure_width(text);
        let tx = self
            .rect
            .x()
            .saturating_add(self.rect.width().saturating_sub(tw) / 2);
        font.paint_text(fb, tx, self.rect.y().saturating_add(y_off), text, color);
    }
}

/// Hardware-blind native renderer for [`GameHud`], shared identically by Desktop and TV Console.
#[derive(Clone, Copy)]
pub struct GameHudPainter {
    layout: GameHudLayout,
}

impl GameHudPainter {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(layout: GameHudLayout) -> Self {
        Self { layout }
    }

    /// Paints the native top HUD bar and any active centered overlay for `hud`.
    pub fn paint<F: Framebuffer>(&self, fb: &mut F, hud: &GameHud) {
        self.paint_bar(fb, hud);
        if let Some(overlay) = hud.overlay() {
            self.paint_overlay(fb, overlay);
        }
    }

    /// Paints the optional live right-side ranking panel (`hud.sidebar()`) inside `bounds`
    /// directly onto the surrounding canvas (without an outer box or background fill).
    ///
    /// Gracefully no-ops when `hud` has no sidebar board or `bounds` is too narrow/short to fit
    /// legible native typography.
    pub fn paint_sidebar<F: Framebuffer>(&self, fb: &mut F, bounds: Rect, hud: &GameHud) {
        let Some(board) = hud.sidebar() else {
            return;
        };
        let row_count = board.rows.iter().flatten().count() as u32;
        if row_count == 0 || bounds.width() < 110 || bounds.height() < 48 {
            return;
        }

        let s = self.layout.text_scale().min(bounds.width() / 116).max(1);
        let row_h = 16 * s;
        let header_h = 18 * s;
        let area_w = bounds.width().min(152 * s);
        let area_h = header_h
            .saturating_add(row_count.saturating_mul(row_h))
            .min(bounds.height());
        let area = Rect::new(
            bounds
                .x()
                .saturating_add(bounds.width().saturating_sub(area_w) / 2),
            bounds
                .y()
                .saturating_add(bounds.height().saturating_sub(area_h) / 2),
            area_w,
            area_h,
        );

        let font = SystemFont::scaled(s);
        let title_w = font.measure_width(board.title.as_str());
        let title_x = area
            .x()
            .saturating_add(area.width().saturating_sub(title_w) / 2);
        font.paint_text(fb, title_x, area.y(), board.title.as_str(), board.accent);

        let div_margin = 8 * s;
        fb.fill_rect(
            Rect::new(
                area.x().saturating_add(div_margin),
                area.y().saturating_add(11 * s),
                area.width().saturating_sub(div_margin * 2),
                s,
            ),
            OVERLAY_DIVIDER,
        );

        let pad_x = 8 * s;
        let text_h = 7 * s;
        let mut y = area.y().saturating_add(header_h);
        for (idx, entry) in board.rows.iter().flatten().enumerate() {
            if y.saturating_add(row_h) > area.bottom() {
                break;
            }
            let text_y = y.saturating_add(row_h.saturating_sub(text_h) / 2);
            if entry.highlighted {
                fb.fill_rect(
                    Rect::new(area.x().saturating_add(3 * s), text_y, 2 * s, text_h),
                    board.accent,
                );
            }

            let color = if entry.highlighted {
                board.accent
            } else if idx == 0 {
                HUD_VALUE
            } else {
                HUD_LABEL
            };

            let label = HudText::from_args(format_args!("{}. {}", entry.rank, entry.name.as_str()));
            let digits = HudText::from_u32_6(entry.score);
            let score_w = font.measure_width(digits.as_str());

            font.paint_text(
                fb,
                area.x().saturating_add(pad_x),
                text_y,
                label.as_str(),
                color,
            );
            let score_x = area.right().saturating_sub(pad_x + score_w);
            paint_dimmed_leading_zeros(fb, &font, score_x, text_y, digits.as_str(), color);

            y = y.saturating_add(row_h);
        }
    }

    fn paint_bar<F: Framebuffer>(&self, fb: &mut F, hud: &GameHud) {
        let bar = self.layout.hud_rect();
        if bar.is_empty() {
            return;
        }
        let s = self.layout.text_scale();
        let font = SystemFont::scaled(s);

        fb.fill_rect(bar, HUD_BG);
        let border_h = s.min(bar.height());
        fb.fill_rect(
            Rect::new(
                bar.x(),
                bar.bottom().saturating_sub(border_h),
                bar.width(),
                border_h,
            ),
            HUD_BORDER,
        );

        let label_y = bar.y().saturating_add(2 * s);
        let value_y = bar.y().saturating_add(12 * s);
        let pad_x = 6 * s;
        let inner_w = bar.width().saturating_sub(pad_x * 2);

        // Compute non-colliding horizontal slots weighted by column content (metrics with a
        // trailing suffix claim extra width so e.g. `HIGH SCORE` + holder name never collide).
        let mut weights = [0u32; MAX_HUD_METRICS + 1];
        let mut metric_count = 0usize;
        for metric in hud.metrics.iter().flatten() {
            weights[metric_count] = if metric.suffix().is_empty() { 2 } else { 3 };
            metric_count += 1;
        }
        let has_lives = hud.lives.is_some();
        if has_lives {
            weights[metric_count] = 2;
        }
        let total_weight: u32 = weights[..metric_count + usize::from(has_lives)]
            .iter()
            .sum();
        if total_weight == 0 {
            return;
        }

        let mut acc_weight = 0u32;
        for (i, metric) in hud.metrics.iter().flatten().enumerate() {
            let x = bar
                .x()
                .saturating_add(pad_x)
                .saturating_add((inner_w.saturating_mul(acc_weight)) / total_weight);
            acc_weight += weights[i];
            let right = bar
                .x()
                .saturating_add(pad_x)
                .saturating_add((inner_w.saturating_mul(acc_weight)) / total_weight);
            let col = HudColumn {
                x,
                right,
                label_y,
                value_y,
                scale: s,
            };
            metric.paint(fb, &font, col);
        }

        if let Some(lives) = hud.lives() {
            let x = bar
                .x()
                .saturating_add(pad_x)
                .saturating_add((inner_w.saturating_mul(acc_weight)) / total_weight);
            let col = HudColumn {
                x,
                right: bar.right(),
                label_y,
                value_y,
                scale: s,
            };
            lives.paint(fb, &font, col);
        }
    }

    fn paint_overlay<F: Framebuffer>(&self, fb: &mut F, overlay: &HudOverlay) {
        let play = self.layout.play_rect();
        if play.is_empty() {
            return;
        }
        fb.fill_rect(play, OVERLAY_SCRIM);
        match overlay {
            HudOverlay::Banner { title, accent } => {
                self.paint_banner(fb, title.as_str(), *accent);
            }
            HudOverlay::NameEntry(entry) => self.paint_name_entry(fb, entry),
            HudOverlay::Leaderboard(board) => self.paint_leaderboard(fb, board),
        }
    }

    fn paint_banner<F: Framebuffer>(&self, fb: &mut F, title: &str, accent: Color) {
        if title.is_empty() {
            return;
        }
        let s = self.layout.text_scale();
        let title_scale = s.saturating_mul(2).max(2);
        let font = SystemFont::scaled(title_scale);
        let text_w = font.measure_width(title);
        let text_h = 7 * title_scale;
        let card = OverlayCard::centered(
            self.layout.play_rect(),
            text_w.saturating_add(32 * s),
            text_h.saturating_add(24 * s),
            s,
            accent,
        );
        card.paint_frame(fb);
        let y_off = card.rect.height().saturating_sub(text_h) / 2;
        card.paint_centered(fb, &font, y_off, title, accent);
    }

    fn paint_name_entry<F: Framebuffer>(&self, fb: &mut F, entry: &HudNameEntry) {
        let play = self.layout.play_rect();
        let s = self.layout.text_scale();
        let card = OverlayCard::centered(
            play,
            (248 * s).min(play.width().saturating_sub(8 * s)),
            (156 * s).min(play.height().saturating_sub(8 * s)),
            s,
            entry.accent,
        );
        card.paint_frame(fb);

        let title_font = SystemFont::scaled(s.saturating_mul(2).min(4));
        let body_font = SystemFont::scaled(s);
        card.paint_centered(fb, &title_font, 12 * s, entry.title.as_str(), entry.accent);
        card.paint_centered(fb, &body_font, 36 * s, entry.score_line.as_str(), HUD_VALUE);
        card.paint_centered(fb, &body_font, 50 * s, entry.prompt.as_str(), HUD_LABEL);

        let slot_w = 26 * s;
        let slot_h = 30 * s;
        let slot_gap = 6 * s;
        let total_slots_w =
            (MAX_HUD_NAME_SLOTS as u32) * slot_w + ((MAX_HUD_NAME_SLOTS as u32) - 1) * slot_gap;
        let slots_x0 = card
            .rect
            .x()
            .saturating_add(card.rect.width().saturating_sub(total_slots_w) / 2);
        let slots_y0 = card.rect.y().saturating_add(72 * s);
        let slot_font = SystemFont::scaled(s.saturating_mul(2));
        let active_idx = usize::from(entry.cursor);

        for (i, &ch) in entry.chars.iter().enumerate() {
            let sx = slots_x0.saturating_add((i as u32) * (slot_w + slot_gap));
            let is_active = i == active_idx;
            let slot_rect = Rect::new(sx, slots_y0, slot_w, slot_h);
            if is_active {
                let cx = sx.saturating_add(slot_w / 2);
                paint_arrow_triangle(
                    fb,
                    cx,
                    slots_y0.saturating_sub(7 * s),
                    4 * s,
                    true,
                    entry.accent,
                );
                paint_arrow_triangle(
                    fb,
                    cx,
                    slot_rect.bottom().saturating_add(3 * s),
                    4 * s,
                    false,
                    entry.accent,
                );
            }
            RoundedBox::new(
                slot_rect,
                3 * s,
                if is_active {
                    SLOT_BG_ACTIVE
                } else {
                    SLOT_BG_IDLE
                },
            )
            .draw(fb);
            RoundedOutline::new(
                slot_rect,
                3 * s,
                if is_active {
                    entry.accent
                } else {
                    SLOT_BORDER_IDLE
                },
            )
            .draw(fb);
            if ch != b' ' {
                let buf = [ch];
                if let Ok(ch_str) = core::str::from_utf8(&buf) {
                    let gw = slot_font.measure_width(ch_str);
                    let gh = 7 * s.saturating_mul(2);
                    let gx = slot_rect
                        .x()
                        .saturating_add(slot_rect.width().saturating_sub(gw) / 2);
                    let gy = slot_rect
                        .y()
                        .saturating_add(slot_rect.height().saturating_sub(gh) / 2);
                    slot_font.paint_text(
                        fb,
                        gx,
                        gy,
                        ch_str,
                        if is_active { entry.accent } else { HUD_VALUE },
                    );
                }
            }
        }

        card.paint_centered(fb, &body_font, 132 * s, entry.hint.as_str(), HUD_LABEL);
    }

    fn paint_leaderboard<F: Framebuffer>(&self, fb: &mut F, board: &HudLeaderboard) {
        let play = self.layout.play_rect();
        let s = self.layout.text_scale();
        let card = OverlayCard::centered(
            play,
            (248 * s).min(play.width().saturating_sub(8 * s)),
            (176 * s).min(play.height().saturating_sub(8 * s)),
            s,
            board.accent,
        );
        card.paint_frame(fb);

        let title_font = SystemFont::scaled(s.saturating_mul(2).min(4));
        let body_font = SystemFont::scaled(s);
        card.paint_centered(fb, &title_font, 12 * s, board.title.as_str(), board.accent);
        card.paint_centered(
            fb,
            &body_font,
            36 * s,
            board.subtitle.as_str(),
            board.highlight_accent,
        );

        let div_margin = 16 * s;
        fb.fill_rect(
            Rect::new(
                card.rect.x().saturating_add(div_margin),
                card.rect.y().saturating_add(49 * s),
                card.rect.width().saturating_sub(div_margin * 2),
                s,
            ),
            OVERLAY_DIVIDER,
        );

        for (idx, entry) in board.rows.iter().flatten().enumerate() {
            let digits = HudText::from_u32_6(entry.score);
            let lvl = HudText::from_u16_2(entry.level);
            let row_text = HudText::from_args(format_args!(
                "{}. {:<6}  {}  L{}",
                entry.rank,
                entry.name.as_str(),
                digits.as_str(),
                lvl.as_str()
            ));
            let color = if entry.highlighted {
                board.highlight_accent
            } else if idx == 0 {
                HUD_VALUE
            } else {
                HUD_LABEL
            };
            card.paint_centered(
                fb,
                &body_font,
                58 * s + (idx as u32) * (17 * s),
                row_text.as_str(),
                color,
            );
        }

        card.paint_centered(fb, &body_font, 154 * s, board.hint.as_str(), HUD_LABEL);
    }
}

/// Paints `text` while dimming leading `'0'` characters so significant score digits stand out.
fn paint_dimmed_leading_zeros<F: Framebuffer>(
    fb: &mut F,
    font: &SystemFont,
    x: u32,
    y: u32,
    text: &str,
    bright: Color,
) {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return;
    }
    let first_sig = bytes
        .iter()
        .position(|&b| b != b'0')
        .unwrap_or(bytes.len().saturating_sub(1));
    let dim = Color::rgb(
        ((u16::from(bright.red()) * 105) >> 8) as u8,
        ((u16::from(bright.green()) * 105) >> 8) as u8,
        ((u16::from(bright.blue()) * 105) >> 8) as u8,
    );
    let mut cursor_x = x;
    if first_sig > 0 {
        let prefix = &text[..first_sig];
        font.paint_text(fb, cursor_x, y, prefix, dim);
        for ch in prefix.chars() {
            cursor_x = cursor_x.saturating_add(font.char_advance(ch));
        }
    }
    font.paint_text(fb, cursor_x, y, &text[first_sig..], bright);
}

fn paint_life_icon<F: Framebuffer>(
    fb: &mut F,
    cx: i32,
    cy: i32,
    radius: i32,
    icon: LifeIcon,
    color: Color,
) {
    if matches!(icon, LifeIcon::Badger) {
        paint_badger_life_icon(fb, cx, cy, radius, color);
        return;
    }
    let r_sq = radius * radius + radius;
    for dy in -radius..=radius {
        let py = cy + dy;
        if py < 0 {
            continue;
        }
        for dx in -radius..=radius {
            let px = cx + dx;
            if px < 0 {
                continue;
            }
            let mouth = matches!(icon, LifeIcon::PacWedge) && dx > 0 && dy.abs() * 2 < dx;
            if dx * dx + dy * dy <= r_sq && !mouth {
                fb.put_pixel(px as u32, py as u32, color);
            }
        }
    }
}

fn paint_badger_life_icon<F: Framebuffer>(
    fb: &mut F,
    cx: i32,
    cy: i32,
    radius: i32,
    fur_white: Color,
) {
    let stripe_dark = Color::rgb(34, 40, 54);
    let nose_dark = Color::rgb(18, 20, 28);
    let r = radius.max(3);
    let ear_x = (r * 7) / 10;
    let ear_y = -(r * 7) / 10;
    let ear_r = (r / 3).max(1);
    let ear_r_sq = ear_r * ear_r + ear_r;
    let r_sq = r * r + r;

    for dy in -(r + ear_r)..=r {
        let py = cy + dy;
        if py < 0 {
            continue;
        }
        for dx in -r..=r {
            let px = cx + dx;
            if px < 0 {
                continue;
            }
            let adx = dx.abs();
            let in_ear = (adx - ear_x) * (adx - ear_x) + (dy - ear_y) * (dy - ear_y) <= ear_r_sq;
            let in_head = dx * dx + dy * dy <= r_sq;
            if !in_head && !in_ear {
                continue;
            }
            let in_stripe = in_head
                && adx * 5 >= r
                && adx * 10 <= r * 7
                && dy >= -(r * 6) / 10
                && dy <= (r * 4) / 10;
            let is_nose = in_head && adx <= (r / 4).max(1) && dy >= (r * 5) / 10;
            let pixel = if is_nose {
                nose_dark
            } else if in_stripe {
                stripe_dark
            } else {
                fur_white
            };
            fb.put_pixel(px as u32, py as u32, pixel);
        }
    }
}

fn paint_arrow_triangle<F: Framebuffer>(
    fb: &mut F,
    cx: u32,
    y0: u32,
    height: u32,
    pointing_up: bool,
    color: Color,
) {
    for row in 0..height {
        let half = if pointing_up {
            row
        } else {
            height.saturating_sub(1).saturating_sub(row)
        };
        let x0 = cx.saturating_sub(half);
        let w = half.saturating_mul(2).saturating_add(1);
        fb.fill_rect(Rect::new(x0, y0.saturating_add(row), w, 1), color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::FakeFramebuffer;

    #[test]
    fn game_hud_layout_snaps_to_exact_integer_scaling_on_360p_720p_and_1080p() {
        let l360 = GameHudLayout::compute(Rect::new(0, 0, 640, 360), 304, 336);
        assert_eq!(l360.hud_rect(), Rect::new(168, 0, 304, 24));
        assert_eq!(l360.play_rect(), Rect::new(168, 24, 304, 336));
        assert_eq!(l360.text_scale(), 1);

        let l720 = GameHudLayout::compute(Rect::new(0, 0, 1280, 720), 304, 336);
        assert_eq!(l720.hud_rect(), Rect::new(336, 0, 608, 48));
        assert_eq!(l720.play_rect(), Rect::new(336, 48, 608, 672));
        assert_eq!(l720.text_scale(), 2);

        let l1080 = GameHudLayout::compute(Rect::new(0, 0, 1920, 1080), 304, 336);
        assert_eq!(l1080.hud_rect(), Rect::new(504, 0, 912, 72));
        assert_eq!(l1080.play_rect(), Rect::new(504, 72, 912, 1008));
        assert_eq!(l1080.text_scale(), 3);
    }

    #[test]
    fn game_hud_layout_keeps_hud_flush_with_playfield_on_fractional_desktop_bounds() {
        let l = GameHudLayout::compute(Rect::new(20, 40, 560, 640), 304, 336);
        assert_eq!(l.hud_rect().x(), l.play_rect().x());
        assert_eq!(l.hud_rect().width(), l.play_rect().width());
        assert_eq!(l.hud_rect().bottom(), l.play_rect().y());
        assert!(l.text_scale() >= 1);
    }

    #[test]
    fn game_hud_painter_renders_bar_and_all_overlay_variants_natively() {
        let layout = GameHudLayout::compute(Rect::new(0, 0, 304, 360), 304, 336);
        let painter = GameHudPainter::new(layout);
        let base_hud = GameHud::empty()
            .with_metric(
                HudMetric::new(
                    HudText::from_str_lossy("SCORE"),
                    HudText::from_u32_6(420),
                    HUD_LABEL,
                    HUD_VALUE,
                )
                .with_dim_leading_zeros(),
            )
            .with_lives(
                HudLives::new(
                    HudText::from_str_lossy("LIVES"),
                    3,
                    HUD_LABEL,
                    Color::rgb(255, 218, 10),
                )
                .with_icon(LifeIcon::PacWedge),
            );

        let mut fb = FakeFramebuffer::<{ 304 * 360 }>::new(304, 360).unwrap();
        painter.paint(&mut fb, &base_hud);
        assert_eq!(fb.get_pixel(10, 23), HUD_BORDER);

        let mut fb_banner = FakeFramebuffer::<{ 304 * 360 }>::new(304, 360).unwrap();
        painter.paint(
            &mut fb_banner,
            &base_hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy("PAUSED"),
                accent: Color::rgb(255, 218, 10),
            }),
        );

        let mut fb_entry = FakeFramebuffer::<{ 304 * 360 }>::new(304, 360).unwrap();
        painter.paint(
            &mut fb_entry,
            &base_hud.with_overlay(HudOverlay::NameEntry(HudNameEntry::new(
                HudText::from_str_lossy("NEW HIGH SCORE!"),
                HudText::from_str_lossy("SCORE 001250"),
                HudText::from_str_lossy("ENTER YOUR NAME"),
                HudText::from_str_lossy("OK: START / ENTER"),
                *b"MAX   ",
                2,
                Color::rgb(255, 218, 10),
            ))),
        );

        let mut rows = [None; MAX_HUD_LEADERBOARD_ROWS];
        rows[0] = Some(HudLeaderboardRow::new(
            1,
            HudText::from_str_lossy("MAX"),
            1250,
            2,
            true,
        ));
        let mut fb_hall = FakeFramebuffer::<{ 304 * 360 }>::new(304, 360).unwrap();
        painter.paint(
            &mut fb_hall,
            &base_hud.with_overlay(HudOverlay::Leaderboard(HudLeaderboard::new(
                HudText::from_str_lossy("GAME OVER"),
                HudText::from_str_lossy("HIGH SCORES"),
                HudText::from_str_lossy("START / ENTER"),
                rows,
                Color::rgb(255, 68, 68),
                Color::rgb(255, 218, 10),
            ))),
        );

        assert_ne!(fb.checksum(), fb_banner.checksum());
        assert_ne!(fb_banner.checksum(), fb_entry.checksum());
        assert_ne!(fb_entry.checksum(), fb_hall.checksum());
    }

    #[test]
    fn game_hud_painter_renders_sidebar_ranking_and_updates_when_player_climbs() {
        let layout = GameHudLayout::compute(Rect::new(0, 0, 640, 360), 304, 336);
        let painter = GameHudPainter::new(layout);
        let side_bounds = Rect::new(480, 32, 152, 320);

        let mut rows_before = [None; MAX_HUD_SIDEBAR_ROWS];
        rows_before[0] = Some(HudLeaderboardRow::new(
            1,
            HudText::from_str_lossy("MAX"),
            500,
            2,
            false,
        ));
        rows_before[1] = Some(HudLeaderboardRow::new(
            2,
            HudText::from_str_lossy("YOU"),
            120,
            1,
            true,
        ));
        let hud_before = GameHud::empty().with_sidebar(HudSidebarBoard::new(
            HudText::from_str_lossy("HIGH SCORES"),
            rows_before,
            Color::rgb(255, 218, 10),
        ));

        let mut rows_after = [None; MAX_HUD_SIDEBAR_ROWS];
        rows_after[0] = Some(HudLeaderboardRow::new(
            1,
            HudText::from_str_lossy("YOU"),
            620,
            2,
            true,
        ));
        rows_after[1] = Some(HudLeaderboardRow::new(
            2,
            HudText::from_str_lossy("MAX"),
            500,
            2,
            false,
        ));
        let hud_after = GameHud::empty().with_sidebar(HudSidebarBoard::new(
            HudText::from_str_lossy("HIGH SCORES"),
            rows_after,
            Color::rgb(255, 218, 10),
        ));

        let mut fb_before = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).unwrap();
        painter.paint_sidebar(&mut fb_before, side_bounds, &hud_before);

        let mut fb_after = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).unwrap();
        painter.paint_sidebar(&mut fb_after, side_bounds, &hud_after);

        // Pixels outside `side_bounds` stay untouched, no box/background fill is painted inside
        // `side_bounds`, and the sidebar updates on overtake.
        assert_eq!(fb_before.get_pixel(10, 10), Color::TRANSPARENT);
        for y in side_bounds.y()..side_bounds.bottom() {
            for x in side_bounds.x()..side_bounds.right() {
                let px = fb_before.get_pixel(x, y);
                assert_ne!(
                    px, OVERLAY_BG,
                    "sidebar must not paint an outer background fill"
                );
                assert_ne!(px, HUD_BORDER, "sidebar must not paint an outer border box");
                assert_ne!(
                    px, SLOT_BG_ACTIVE,
                    "highlighted sidebar row must not paint a background box"
                );
            }
        }
        assert_ne!(fb_before.checksum(), fb_after.checksum());
    }
}
