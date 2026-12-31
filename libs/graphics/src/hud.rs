//! Declarative, resolution-independent [`GameHud`] value objects and native [`GameHudPainter`]
//! shared by both the Desktop compositor (`badger-desktop`) and the TV Console (`badger-console`).
//!
//! Keeps game [`crate::MediaSurfaceSource`] implementations strictly limited to pure playfield
//! pixels while rendering score bars, lives, pause banners, high-score name entry, and Hall-of-Fame
//! tables natively in display resolution using [`SystemFont`] (ADR-001 / `R11`, `R14`, `R15`).

use core::fmt::{self, Write};

use crate::font::{Font, RoundedBox, RoundedOutline, SystemFont};
use crate::modal::{ModalButtonFrame, ModalCard, ModalMetrics, ModalTitle, MODAL_TEXT_PRIMARY};
use crate::surface::{ClippedFramebuffer, Color, Drawable, Framebuffer, Rect};

/// Maximum UTF-8 byte length of one declarative HUD label or value string.
pub const MAX_HUD_TEXT: usize = 32;
/// Maximum number of metric columns displayed in the top HUD bar.
pub const MAX_HUD_METRICS: usize = 4;
/// Maximum number of name-entry character slots in [`HudNameEntry`].
pub const MAX_HUD_NAME_SLOTS: usize = 6;
/// Maximum number of leaderboard rows in [`HudLeaderboard`].
pub const MAX_HUD_LEADERBOARD_ROWS: usize = 10;
/// Maximum number of live ranking rows in [`HudSidebarBoard`] (Top-10).
pub const MAX_HUD_SIDEBAR_ROWS: usize = 10;
/// Maximum number of players shown in [`HudPlayerStandings`].
pub const MAX_HUD_PLAYERS: usize = 4;
const MAX_HUD_STANDINGS_METRICS: usize = 2;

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
/// Logical baseline playfield height at which `text_scale = 1` (`360p` minus [`BASE_HUD_BAR_HEIGHT`]),
/// decoupling HUD/overlay scaling from a game's internal render surface resolution.
const BASE_HUD_PLAY_HEIGHT: u32 = 336;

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

    /// One-based rank position (`1..=10`).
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
/// the playfield so players can track metrics, lives, and who they have overtaken during gameplay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudSidebarBoard {
    title: HudText,
    rows: [Option<HudLeaderboardRow>; MAX_HUD_SIDEBAR_ROWS],
    accent: Color,
    metrics: [Option<HudMetric>; MAX_HUD_METRICS],
    lives: Option<HudLives>,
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
            metrics: [None; MAX_HUD_METRICS],
            lives: None,
        }
    }

    /// Returns a copy appending `metric` into the first free summary slot above the ranking list.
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

    /// Returns a copy attaching a lives indicator below the summary metrics.
    #[must_use]
    pub const fn with_lives(mut self, lives: HudLives) -> Self {
        self.lives = Some(lives);
        self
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

    /// Borrowed summary metric at `index` displayed above the ranking list.
    #[must_use]
    pub fn metric(&self, index: usize) -> Option<&HudMetric> {
        self.metrics.get(index).and_then(Option::as_ref)
    }

    /// Borrowed optional lives indicator displayed above the ranking list.
    #[must_use]
    pub const fn lives(&self) -> Option<&HudLives> {
        self.lives.as_ref()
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

/// One labeled selector option inside [`HudMatchSetup`] (e.g. Level Design or Max Wins).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudSetupOption {
    label: HudText,
    value: HudText,
}

impl HudSetupOption {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(label: HudText, value: HudText) -> Self {
        Self { label, value }
    }

    /// Option label shown on the left.
    #[must_use]
    pub fn label(&self) -> &str {
        self.label.as_str()
    }

    /// Currently selected option value shown in the selector box.
    #[must_use]
    pub fn value(&self) -> &str {
        self.value.as_str()
    }
}

/// Maximum number of centered action buttons below the two selectors in [`HudMatchSetup`].
pub const MAX_HUD_SETUP_ACTIONS: usize = 4;

/// Cohesive value object describing a pre-match setup modal (e.g. track/stage + class/max wins)
/// with up to [`MAX_HUD_SETUP_ACTIONS`] optional action buttons (e.g. `ITEMS`, `CONTROLS`,
/// `START`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudMatchSetup {
    title: HudText,
    options: [HudSetupOption; 2],
    action_buttons: [HudText; MAX_HUD_SETUP_ACTIONS],
    action_count: u8,
    hint: HudText,
    focused_row: u8,
}

impl HudMatchSetup {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        title: HudText,
        options: [HudSetupOption; 2],
        hint: HudText,
        focused_row: u8,
    ) -> Self {
        Self {
            title,
            options,
            action_buttons: [HudText::empty(); MAX_HUD_SETUP_ACTIONS],
            action_count: 0,
            hint,
            focused_row,
        }
    }

    /// Returns a copy appending a centered action button row below the two selectors.
    #[must_use]
    pub const fn with_action_button(mut self, label: HudText) -> Self {
        let idx = self.action_count as usize;
        if idx < MAX_HUD_SETUP_ACTIONS {
            self.action_buttons[idx] = label;
            self.action_count += 1;
        }
        self
    }

    /// Borrowed modal title.
    #[must_use]
    pub fn title(&self) -> &str {
        self.title.as_str()
    }

    /// Selectable option rows (0 = level design / track, 1 = max wins / class).
    #[must_use]
    pub const fn options(&self) -> &[HudSetupOption; 2] {
        &self.options
    }

    /// Centered action buttons appended below the two selector rows (starting at row `2`).
    #[must_use]
    pub fn action_buttons(&self) -> &[HudText] {
        &self.action_buttons[..usize::from(self.action_count)]
    }

    /// Active focused row (`0`, `1`, or `2..2 + action_buttons().len()`).
    #[must_use]
    pub const fn focused_row(&self) -> u8 {
        self.focused_row
    }
}

/// One titled entry with a concise description inside [`HudInfoList`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudInfoEntry {
    name: &'static str,
    description: &'static str,
    accent: Color,
}

impl HudInfoEntry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(name: &'static str, description: &'static str, accent: Color) -> Self {
        Self {
            name,
            description,
            accent,
        }
    }

    /// Entry title (e.g. item name).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Short description of what the entry does.
    #[must_use]
    pub const fn description(&self) -> &'static str {
        self.description
    }

    /// Accent color used for the title and left indicator bar.
    #[must_use]
    pub const fn accent(&self) -> Color {
        self.accent
    }
}

/// Cohesive value object describing a read-only reference modal (e.g. Badger Kart Items guide).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudInfoList {
    title: &'static str,
    close_label: &'static str,
    footer: &'static str,
    entries: &'static [HudInfoEntry],
}

impl HudInfoList {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        title: &'static str,
        close_label: &'static str,
        footer: &'static str,
        entries: &'static [HudInfoEntry],
    ) -> Self {
        Self {
            title,
            close_label,
            footer,
            entries,
        }
    }

    /// Modal title shown at the top-left.
    #[must_use]
    pub const fn title(&self) -> &'static str {
        self.title
    }

    /// Close/back hint shown at the top-right.
    #[must_use]
    pub const fn close_label(&self) -> &'static str {
        self.close_label
    }

    /// Footer hint shown centered at the bottom.
    #[must_use]
    pub const fn footer(&self) -> &'static str {
        self.footer
    }

    /// Ordered reference entries listed in the modal body.
    #[must_use]
    pub const fn entries(&self) -> &'static [HudInfoEntry] {
        self.entries
    }
}

/// Top/bottom celebration banner leaving the center playfield open for an animated champion figure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudChampionBanner {
    title: HudText,
    subtitle: HudText,
    hint: HudText,
    accent: Color,
}

impl HudChampionBanner {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(title: HudText, subtitle: HudText, hint: HudText, accent: Color) -> Self {
        Self {
            title,
            subtitle,
            hint,
            accent,
        }
    }

    /// Borrowed winner title.
    #[must_use]
    pub fn title(&self) -> &str {
        self.title.as_str()
    }

    /// Borrowed subtitle (e.g. win tally).
    #[must_use]
    pub fn subtitle(&self) -> &str {
        self.subtitle.as_str()
    }
}

const BADGER_SPRITE_OUTLINE: Color = Color::rgb(0x14, 0x16, 0x1E);
const BADGER_BUCKLE_GOLD: Color = Color::rgb(0xFF, 0xD8, 0x4A);

/// 15×18 SNES 16-bit Pixel Badger bitmap (`dx ∈ -7..=7`, `dy ∈ -9..=8`):
/// `O` outline/eyes/nose, `W` fur, `S` facial stripe/paws, `B` tunic, `A` accent cuffs/boots,
/// `G` gold belt buckle.
const BADGER_SPRITE: [&[u8; 15]; 18] = [
    b"..OO.......OO..",
    b".OWWO.OOO.OWWO.",
    b".OSSSSWWWSSSSO.",
    b"..OSSSWWWSSSO..",
    b".OWSSSWWWSSSWO.",
    b".OWWSOWWWOSWWO.",
    b".OWWWOWWWOWWWO.",
    b".OWWWWWOWWWWWO.",
    b"..OOWWWWWWWOO..",
    b"...OOOOOOOOO...",
    b"...OBBBBBBBO...",
    b"..OABBBBBBBAO..",
    b".OSOBBBBBBBOSO.",
    b"...OOOGGGOOO...",
    b"...OBBBBBBBO...",
    b"..OAAAO.OAAAO..",
    b"..OAAAO.OAAAO..",
    b"...OOO...OOO...",
];

const fn dim_half(c: Color) -> Color {
    Color::rgb(c.red() >> 1, c.green() >> 1, c.blue() >> 1)
}

/// Immutable four-tone badger palette (`fur`, `stripe`, `body`, `accent`) and 15×18 pixel-art
/// sprite sampler shared by the compositor HUD and arcade apps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudFigureColors {
    fur: Color,
    stripe: Color,
    body: Color,
    accent: Color,
}

impl HudFigureColors {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(fur: Color, stripe: Color, body: Color, accent: Color) -> Self {
        Self {
            fur,
            stripe,
            body,
            accent,
        }
    }

    /// Accent color used for boots, cuffs, and player roster highlights.
    #[must_use]
    pub const fn accent(self) -> Color {
        self.accent
    }

    /// Returns a copy with `accent` replaced (e.g., for curse-aura flicker).
    #[must_use]
    pub const fn with_accent(self, accent: Color) -> Self {
        Self { accent, ..self }
    }

    /// Returns a half-brightness copy for eliminated or inactive players.
    #[must_use]
    pub const fn dimmed(self) -> Self {
        Self {
            fur: dim_half(self.fur),
            stripe: dim_half(self.stripe),
            body: dim_half(self.body),
            accent: dim_half(self.accent),
        }
    }

    /// Samples the 15×18 SNES 16-bit Pixel Badger sprite at `(dx, dy)` relative to `(0, 0)`.
    #[inline]
    #[must_use]
    pub const fn pixel_at(self, dx: i32, dy: i32) -> Option<Color> {
        if dx < -7 || dx > 7 || dy < -9 || dy > 8 {
            return None;
        }
        let token = BADGER_SPRITE[(dy + 9) as usize][(dx + 7) as usize];
        match token {
            b'O' => Some(BADGER_SPRITE_OUTLINE),
            b'W' => Some(self.fur),
            b'S' => Some(self.stripe),
            b'B' => Some(self.body),
            b'A' => Some(self.accent),
            b'G' => Some(BADGER_BUCKLE_GOLD),
            _ => None,
        }
    }

    fn paint<F: Framebuffer>(self, fb: &mut F, cx: i32, cy: i32, scale: i32, alive: bool) {
        let s = scale.max(1);
        let palette = if alive { self } else { self.dimmed() };
        for dy in -9i32..=8 {
            for dx in -7i32..=7 {
                if let Some(c) = palette.pixel_at(dx, dy) {
                    let px = cx + dx * s;
                    let py = cy + dy * s;
                    if px >= 0 && py >= 0 {
                        fb.fill_rect(Rect::new(px as u32, py as u32, s as u32, s as u32), c);
                    }
                }
            }
        }
    }
}

/// One player entry with figure colors and win count in [`HudPlayerStandings`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudPlayerRow {
    label: HudText,
    wins: u8,
    colors: HudFigureColors,
    alive: bool,
    highlighted: bool,
}

impl HudPlayerRow {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        label: HudText,
        wins: u8,
        colors: HudFigureColors,
        alive: bool,
        highlighted: bool,
    ) -> Self {
        Self {
            label,
            wins,
            colors,
            alive,
            highlighted,
        }
    }

    /// Borrowed player label.
    #[must_use]
    pub fn label(&self) -> &str {
        self.label.as_str()
    }

    /// Cumulative match wins for this player.
    #[must_use]
    pub const fn wins(&self) -> u8 {
        self.wins
    }

    /// Whether this player is currently alive in the active round.
    #[must_use]
    pub const fn is_alive(&self) -> bool {
        self.alive
    }
}

/// Right-side live player standings panel showing optional summary metrics above each player's
/// figure and win stars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudPlayerStandings {
    target_wins: u8,
    rows: [Option<HudPlayerRow>; MAX_HUD_PLAYERS],
    accent: Color,
    metrics: [Option<HudMetric>; MAX_HUD_STANDINGS_METRICS],
}

impl HudPlayerStandings {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        target_wins: u8,
        rows: [Option<HudPlayerRow>; MAX_HUD_PLAYERS],
        accent: Color,
    ) -> Self {
        Self {
            target_wins,
            rows,
            accent,
            metrics: [None; MAX_HUD_STANDINGS_METRICS],
        }
    }

    /// Returns a copy appending `metric` into the first free summary slot above the player list.
    #[must_use]
    pub const fn with_metric(mut self, metric: HudMetric) -> Self {
        let mut i = 0;
        while i < MAX_HUD_STANDINGS_METRICS {
            if self.metrics[i].is_none() {
                self.metrics[i] = Some(metric);
                break;
            }
            i += 1;
        }
        self
    }

    /// Wins required to win the match.
    #[must_use]
    pub const fn target_wins(&self) -> u8 {
        self.target_wins
    }

    /// Player standing rows (`0..4`).
    #[must_use]
    pub const fn rows(&self) -> &[Option<HudPlayerRow>; MAX_HUD_PLAYERS] {
        &self.rows
    }

    /// Borrowed summary metric at `index` displayed above the player list.
    #[must_use]
    pub fn metric(&self, index: usize) -> Option<&HudMetric> {
        self.metrics.get(index).and_then(Option::as_ref)
    }
}

/// Mutually exclusive right-side HUD panel rendered alongside the playfield.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudSidebar {
    /// High-score ranking list (e.g. Badger Maze).
    Ranking(HudSidebarBoard),
    /// Per-player match win standings with player figures (e.g. Bomber Badger).
    Standings(HudPlayerStandings),
}

/// Immutable centered native overlay painted over the dimmed playfield.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudOverlay {
    /// Single-title centered banner (e.g. `PAUSED` or `GAME OVER` when leaderboard is empty).
    Banner { title: HudText, accent: Color },
    /// Interactive 6-character arcade high-score name picker.
    NameEntry(HudNameEntry),
    /// Game-over Hall of Fame leaderboard.
    Leaderboard(HudLeaderboard),
    /// Interactive pre-match setup modal (level design + max wins + optional action button).
    MatchSetup(HudMatchSetup),
    /// Read-only reference modal listing titled entries with descriptions (e.g. Items guide).
    InfoList(HudInfoList),
    /// Top & bottom champion banner leaving the center unobstructed for the winner animation.
    Champion(HudChampionBanner),
}

/// Immutable declarative game HUD specification published alongside a [`crate::MediaSurfaceSource`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameHud {
    metrics: [Option<HudMetric>; MAX_HUD_METRICS],
    lives: Option<HudLives>,
    overlay: Option<HudOverlay>,
    sidebar: Option<HudSidebar>,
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
        self.sidebar = Some(HudSidebar::Ranking(sidebar));
        self
    }

    /// Returns a copy attaching an optional live right-side player standings panel with figures.
    #[must_use]
    pub const fn with_player_standings(mut self, standings: HudPlayerStandings) -> Self {
        self.sidebar = Some(HudSidebar::Standings(standings));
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
        match &self.sidebar {
            Some(HudSidebar::Ranking(board)) => Some(board),
            _ => None,
        }
    }

    const fn has_top_bar(&self) -> bool {
        if self.lives.is_some() {
            return true;
        }
        let mut i = 0;
        while i < MAX_HUD_METRICS {
            if self.metrics[i].is_some() {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Borrowed optional live right-side player standings panel.
    #[must_use]
    pub const fn standings(&self) -> Option<&HudPlayerStandings> {
        match &self.sidebar {
            Some(HudSidebar::Standings(standings)) => Some(standings),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum HorizontalAlign {
    Center,
    Left,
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
    /// Computes the layout for `hud`, omitting the top HUD strip when `hud` carries no top-bar
    /// metrics or lives so the playfield can use the full viewport height. When `hud` displays a
    /// right-side [`HudPlayerStandings`] panel, the playfield starts flush at `bounds.x()` so all
    /// remaining horizontal space is available on the right for the standings display.
    #[must_use]
    pub fn compute_for_hud(bounds: Rect, play_w: u32, play_h: u32, hud: &GameHud) -> Self {
        let align = if hud.standings().is_some() {
            HorizontalAlign::Left
        } else {
            HorizontalAlign::Center
        };
        Self::compute_aligned(bounds, play_w, play_h, hud.has_top_bar(), align)
    }

    #[cfg(test)]
    #[must_use]
    fn compute(bounds: Rect, play_w: u32, play_h: u32) -> Self {
        Self::compute_aligned(bounds, play_w, play_h, true, HorizontalAlign::Center)
    }

    fn compute_aligned(
        bounds: Rect,
        play_w: u32,
        play_h: u32,
        has_top_bar: bool,
        align: HorizontalAlign,
    ) -> Self {
        if bounds.is_empty() || play_w == 0 || play_h == 0 {
            let empty = Rect::new(bounds.x(), bounds.y(), 0, 0);
            return Self {
                hud_rect: empty,
                play_rect: empty,
                frame_rect: empty,
                text_scale: 1,
            };
        }

        let base_bar_h = if has_top_bar { BASE_HUD_BAR_HEIGHT } else { 0 };
        let total_ref_h = play_h.saturating_add(base_bar_h);
        let k = (bounds.width() / play_w).min(bounds.height() / total_ref_h);

        // Prefer exact integer scaling (`1:1` at 360p, `2:1` at 720p, `3:1` at 1080p) whenever an
        // integer multiple fills at least 90% of the limiting screen dimension.
        if k >= 1 {
            let int_w = play_w.saturating_mul(k);
            let int_hud_h = base_bar_h.saturating_mul(k);
            let int_play_h = play_h.saturating_mul(k);
            let int_total_h = int_hud_h.saturating_add(int_play_h);
            let fills_w = int_w.saturating_mul(10) >= bounds.width().saturating_mul(9);
            let fills_h = int_total_h.saturating_mul(10) >= bounds.height().saturating_mul(9);
            if fills_w || fills_h {
                let desired = viewport_text_scale(int_w, int_play_h);
                let text_scale = if has_top_bar {
                    clamp_text_scale(desired, int_w, int_hud_h)
                } else {
                    desired
                };
                return Self::placed(bounds, int_w, int_hud_h, int_play_h, text_scale, align);
            }
        }

        if !has_top_bar {
            let (play_dst_w, play_dst_h) =
                fit_aspect_size(bounds.width(), bounds.height(), play_w, play_h);
            let text_scale = viewport_text_scale(play_dst_w, play_dst_h);
            return Self::placed(bounds, play_dst_w, 0, play_dst_h, text_scale, align);
        }

        // Single-pass fractional fit: choose crisp integer HUD scale, then fit the playfield into
        // the remaining height so `hud_rect` stays flush with `play_rect`.
        let max_hud_h = (bounds.height() / 5).max(BASE_HUD_BAR_HEIGHT.min(bounds.height()));
        let desired_scale = viewport_text_scale(bounds.width(), bounds.height());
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
        let text_scale = clamp_text_scale(
            viewport_text_scale(play_dst_w, play_dst_h),
            play_dst_w,
            prelim_hud_h,
        );
        let hud_h = BASE_HUD_BAR_HEIGHT
            .saturating_mul(text_scale)
            .min(prelim_hud_h);
        Self::placed(bounds, play_dst_w, hud_h, play_dst_h, text_scale, align)
    }

    fn placed(
        bounds: Rect,
        width: u32,
        hud_h: u32,
        play_h: u32,
        text_scale: u32,
        align: HorizontalAlign,
    ) -> Self {
        let total_h = hud_h.saturating_add(play_h);
        let x = match align {
            HorizontalAlign::Center => bounds
                .x()
                .saturating_add(bounds.width().saturating_sub(width) / 2),
            HorizontalAlign::Left => bounds.x(),
        };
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

fn viewport_text_scale(play_w: u32, play_h: u32) -> u32 {
    (play_w / BASE_HUD_WIDTH)
        .min(play_h / BASE_HUD_PLAY_HEIGHT)
        .max(1)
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
        if let Some(standings) = hud.standings() {
            self.paint_player_standings(fb, bounds, standings);
            return;
        }
        let Some(board) = hud.sidebar() else {
            return;
        };
        let row_count = board.rows.iter().flatten().count() as u32;
        let metric_count = board.metrics.iter().flatten().count() as u32;
        let summary_count = metric_count.saturating_add(u32::from(board.lives.is_some()));
        if (row_count == 0 && summary_count == 0) || bounds.width() < 110 || bounds.height() < 48 {
            return;
        }

        let s = self.layout.text_scale().min(bounds.width() / 116).max(1);
        let row_h = 16 * s;
        let header_h = 18 * s;
        let raw_summary_h = if summary_count > 0 {
            summary_count
                .saturating_mul(22 * s)
                .saturating_add(if row_count > 0 { 8 * s } else { 0 })
        } else {
            0
        };
        let summary_h = if raw_summary_h > 0
            && (row_count == 0 || bounds.height() >= raw_summary_h.saturating_add(header_h + row_h))
        {
            raw_summary_h
        } else {
            0
        };
        let board_h = if row_count > 0 {
            header_h.saturating_add(row_count.saturating_mul(row_h))
        } else {
            0
        };
        let area_w = bounds.width().min(152 * s);
        let area_h = summary_h.saturating_add(board_h).min(bounds.height());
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
        let pad_x = 8 * s;
        if summary_h > 0 {
            Self::paint_sidebar_summary(
                fb,
                &font,
                area,
                pad_x,
                s,
                &board.metrics,
                board.lives.as_ref(),
                row_count > 0,
            );
        }
        if row_count == 0 {
            return;
        }

        let board_y = area.y().saturating_add(summary_h);
        let title_w = font.measure_width(board.title.as_str());
        let title_x = area
            .x()
            .saturating_add(area.width().saturating_sub(title_w) / 2);
        font.paint_text(fb, title_x, board_y, board.title.as_str(), board.accent);

        let div_margin = 8 * s;
        fb.fill_rect(
            Rect::new(
                area.x().saturating_add(div_margin),
                board_y.saturating_add(11 * s),
                area.width().saturating_sub(div_margin * 2),
                s,
            ),
            OVERLAY_DIVIDER,
        );

        let text_h = 7 * s;
        let mut y = board_y.saturating_add(header_h);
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

            let label =
                HudText::from_args(format_args!("{:>2}. {}", entry.rank, entry.name.as_str()));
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
        if let HudOverlay::Champion(banner) = overlay {
            self.paint_champion(fb, banner);
            return;
        }
        fb.fill_rect(play, OVERLAY_SCRIM);
        match overlay {
            HudOverlay::Banner { title, accent } => {
                self.paint_banner(fb, title.as_str(), *accent);
            }
            HudOverlay::NameEntry(entry) => self.paint_name_entry(fb, entry),
            HudOverlay::Leaderboard(board) => self.paint_leaderboard(fb, board),
            HudOverlay::MatchSetup(setup) => self.paint_match_setup(fb, setup),
            HudOverlay::InfoList(list) => self.paint_info_list(fb, list),
            HudOverlay::Champion(_) => {}
        }
    }

    fn paint_match_setup<F: Framebuffer>(&self, fb: &mut F, setup: &HudMatchSetup) {
        let play = self.layout.play_rect();
        let s = self.layout.text_scale();
        let font = SystemFont::scaled(s);
        let btn_pad_x = 12 * s;

        let mut content_w = font
            .measure_width(setup.title.as_str())
            .max(font.measure_width(setup.hint.as_str()));
        for opt in &setup.options {
            let bracketed = HudText::from_args(format_args!("< {} >", opt.value.as_str()));
            let row_content_w = font.measure_width(opt.label.as_str())
                + 16 * s
                + font.measure_width(bracketed.as_str());
            content_w = content_w.max(row_content_w + btn_pad_x * 2);
        }
        for action in setup.action_buttons() {
            content_w = content_w.max(font.measure_width(action.as_str()) + btn_pad_x * 2);
        }

        let row_count = (setup.options.len() + setup.action_buttons().len()) as u32;
        let metrics = ModalMetrics::for_rows(play, content_w, row_count, s);
        ModalCard::new(
            metrics,
            ModalTitle::Centered(setup.title.as_str()),
            setup.hint.as_str(),
            s,
        )
        .draw(fb);

        for (idx, opt) in setup.options.iter().enumerate() {
            let is_focused = usize::from(setup.focused_row) == idx;
            let row_rect = metrics.row_rect(idx as u32, s);
            let frame = ModalButtonFrame::standard(row_rect, is_focused);
            frame.draw(fb);

            let ty = row_rect.y() + row_rect.height().saturating_sub(font.line_height()) / 2;
            font.paint_text(
                fb,
                row_rect.x() + btn_pad_x,
                ty,
                opt.label.as_str(),
                frame.text_color(),
            );

            let val_text = if is_focused {
                HudText::from_args(format_args!("< {} >", opt.value.as_str()))
            } else {
                opt.value
            };
            let val_w = font.measure_width(val_text.as_str());
            let vx = row_rect.right().saturating_sub(val_w + btn_pad_x);
            font.paint_text(fb, vx, ty, val_text.as_str(), frame.text_color());
        }

        for (action_idx, action) in setup.action_buttons().iter().enumerate() {
            let idx = setup.options.len() + action_idx;
            let is_focused = usize::from(setup.focused_row) == idx;
            let row_rect = metrics.row_rect(idx as u32, s);
            let frame = ModalButtonFrame::standard(row_rect, is_focused);
            frame.draw(fb);

            let label = action.as_str();
            let lw = font.measure_width(label);
            let lx = row_rect.x() + row_rect.width().saturating_sub(lw) / 2;
            let ly = row_rect.y() + row_rect.height().saturating_sub(font.line_height()) / 2;
            font.paint_text(fb, lx, ly, label, frame.text_color());
        }
    }

    fn paint_info_list<F: Framebuffer>(&self, fb: &mut F, list: &HudInfoList) {
        let play = self.layout.play_rect();
        let s = self.layout.text_scale();
        let font = SystemFont::scaled(s);
        let line_h = font.line_height();
        let pad_x = 16 * s;
        let pad_y = 12 * s;
        let header_h = line_h + 10 * s;
        let footer_h = line_h + 10 * s;
        let bar_w = 3 * s;
        let bar_gap = 8 * s;
        let text_indent = bar_w + bar_gap;
        let entry_line_gap = 3 * s;
        let entry_text_h = line_h * 2 + entry_line_gap;
        let entry_gap = 10 * s;

        let header_w =
            font.measure_width(list.title) + 16 * s + font.measure_width(list.close_label);
        let mut content_w = header_w.max(font.measure_width(list.footer));
        for entry in list.entries {
            let row_w = text_indent
                + font
                    .measure_width(entry.name)
                    .max(font.measure_width(entry.description));
            content_w = content_w.max(row_w);
        }

        let count = list.entries.len() as u32;
        let body_h = count * entry_text_h + count.saturating_sub(1) * entry_gap + 16 * s;
        let modal_w = (content_w + pad_x * 2).min(play.width().saturating_sub(16 * s));
        let modal_h =
            (pad_y * 2 + header_h + body_h + footer_h).min(play.height().saturating_sub(16 * s));
        let modal_x = play.x() + play.width().saturating_sub(modal_w) / 2;
        let modal_y = play.y() + play.height().saturating_sub(modal_h) / 2;
        let modal = Rect::new(modal_x, modal_y, modal_w, modal_h);

        let metrics = ModalMetrics::new(
            modal,
            pad_x,
            pad_y,
            modal.y() + pad_y + header_h,
            modal.bottom().saturating_sub(footer_h + pad_y / 2),
        );
        ModalCard::new(
            metrics,
            ModalTitle::LeftWithClose {
                title: list.title,
                close: list.close_label,
            },
            list.footer,
            s,
        )
        .draw(fb);

        let body_clip = Rect::new(
            modal.x() + pad_x,
            metrics.header_div_y() + 1,
            modal.width().saturating_sub(pad_x * 2),
            metrics
                .footer_div_y()
                .saturating_sub(metrics.header_div_y() + 1),
        );
        let mut clipped = ClippedFramebuffer::new(fb, body_clip);
        let mut y = metrics.header_div_y() + 9 * s;
        let x0 = modal.x() + pad_x;
        let text_x = x0 + text_indent;
        for entry in list.entries {
            if y >= metrics.footer_div_y() {
                break;
            }
            clipped.fill_rect(Rect::new(x0, y, bar_w, entry_text_h), entry.accent);
            font.paint_text(&mut clipped, text_x, y, entry.name, entry.accent);
            font.paint_text(
                &mut clipped,
                text_x,
                y + line_h + entry_line_gap,
                entry.description,
                MODAL_TEXT_PRIMARY,
            );
            y = y.saturating_add(entry_text_h + entry_gap);
        }
    }

    fn paint_champion<F: Framebuffer>(&self, fb: &mut F, banner: &HudChampionBanner) {
        let play = self.layout.play_rect();
        let s = self.layout.text_scale();
        let title_font = SystemFont::scaled(s.saturating_mul(2).min(4));
        let body_font = SystemFont::scaled(s);

        // Top celebration strip (leaves center playfield completely open for the giant figure).
        let top_h = (36 * s).min(play.height() / 4);
        let top_rect = Rect::new(
            play.x().saturating_add(6 * s),
            play.y().saturating_add(6 * s),
            play.width().saturating_sub(12 * s),
            top_h,
        );
        RoundedBox::new(top_rect, 4 * s, OVERLAY_BG).draw(fb);
        RoundedOutline::new(top_rect, 4 * s, banner.accent).draw(fb);
        let tw = title_font.measure_width(banner.title.as_str());
        let tx = top_rect
            .x()
            .saturating_add(top_rect.width().saturating_sub(tw) / 2);
        title_font.paint_text(
            fb,
            tx,
            top_rect.y().saturating_add(5 * s),
            banner.title.as_str(),
            banner.accent,
        );
        if !banner.subtitle.as_str().is_empty() {
            let sw = body_font.measure_width(banner.subtitle.as_str());
            let sx = top_rect
                .x()
                .saturating_add(top_rect.width().saturating_sub(sw) / 2);
            body_font.paint_text(
                fb,
                sx,
                top_rect.y().saturating_add(23 * s),
                banner.subtitle.as_str(),
                HUD_VALUE,
            );
        }

        // Bottom restart hint strip.
        if !banner.hint.as_str().is_empty() {
            let bot_h = (18 * s).min(play.height() / 8);
            let bot_rect = Rect::new(
                play.x().saturating_add(16 * s),
                play.bottom().saturating_sub(bot_h.saturating_add(6 * s)),
                play.width().saturating_sub(32 * s),
                bot_h,
            );
            RoundedBox::new(bot_rect, 3 * s, OVERLAY_BG).draw(fb);
            RoundedOutline::new(bot_rect, 3 * s, OVERLAY_DIVIDER).draw(fb);
            let hw = body_font.measure_width(banner.hint.as_str());
            let hx = bot_rect
                .x()
                .saturating_add(bot_rect.width().saturating_sub(hw) / 2);
            let hy = bot_rect
                .y()
                .saturating_add(bot_rect.height().saturating_sub(7 * s) / 2);
            body_font.paint_text(fb, hx, hy, banner.hint.as_str(), HUD_LABEL);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_sidebar_summary<F: Framebuffer>(
        fb: &mut F,
        font: &SystemFont,
        panel: Rect,
        pad_x: u32,
        s: u32,
        metrics: &[Option<HudMetric>],
        lives: Option<&HudLives>,
        draw_divider: bool,
    ) {
        let metric_h = 22 * s;
        let mut clipped = ClippedFramebuffer::new(fb, panel);
        let mut y = panel.y();
        for metric in metrics.iter().flatten() {
            let col = HudColumn {
                x: panel.x().saturating_add(pad_x),
                right: panel.right().saturating_sub(pad_x),
                label_y: y,
                value_y: y.saturating_add(10 * s),
                scale: s,
            };
            metric.paint(&mut clipped, font, col);
            y = y.saturating_add(metric_h);
        }
        if let Some(lives) = lives {
            let col = HudColumn {
                x: panel.x().saturating_add(pad_x),
                right: panel.right().saturating_sub(pad_x),
                label_y: y,
                value_y: y.saturating_add(10 * s),
                scale: s,
            };
            lives.paint(&mut clipped, font, col);
            y = y.saturating_add(metric_h);
        }
        if draw_divider {
            clipped.fill_rect(
                Rect::new(
                    panel.x().saturating_add(pad_x),
                    y.saturating_add(2 * s),
                    panel.width().saturating_sub(pad_x * 2),
                    s,
                ),
                OVERLAY_DIVIDER,
            );
        }
    }

    fn paint_player_standings<F: Framebuffer>(
        &self,
        fb: &mut F,
        bounds: Rect,
        standings: &HudPlayerStandings,
    ) {
        let row_count = standings.rows.iter().flatten().count() as u32;
        if row_count == 0 || bounds.width() < 92 || bounds.height() < 64 {
            return;
        }

        let s = self.layout.text_scale().min(bounds.width() / 116).max(1);
        let row_h = 26 * s;
        let metric_count = standings.metrics.iter().flatten().count() as u32;
        let raw_header_h = if metric_count > 0 {
            metric_count.saturating_mul(22 * s).saturating_add(7 * s)
        } else {
            0
        };
        let header_h = if raw_header_h > 0 && bounds.height() >= raw_header_h.saturating_add(row_h)
        {
            raw_header_h
        } else {
            0
        };
        let panel_w = bounds.width().min(156 * s);
        let panel_h = header_h
            .saturating_add(row_count.saturating_mul(row_h))
            .min(bounds.height());
        let panel_x = bounds
            .x()
            .saturating_add(bounds.width().saturating_sub(panel_w) / 2);
        let panel_y = bounds
            .y()
            .saturating_add(bounds.height().saturating_sub(panel_h) / 2);
        let panel = Rect::new(panel_x, panel_y, panel_w, panel_h);

        let font = SystemFont::scaled(s);
        let pad_x = 6 * s;
        let text_h = 7 * s;
        if header_h > 0 {
            Self::paint_sidebar_summary(fb, &font, panel, pad_x, s, &standings.metrics, None, true);
        }
        let mut y = panel.y().saturating_add(header_h);

        for entry in standings.rows.iter().flatten() {
            if y.saturating_add(row_h) > panel.bottom() {
                break;
            }
            if entry.highlighted {
                fb.fill_rect(
                    Rect::new(
                        panel.x().saturating_add(2 * s),
                        y.saturating_add(2 * s),
                        2 * s,
                        row_h.saturating_sub(6 * s),
                    ),
                    standings.accent,
                );
            }

            let fig_cx = panel.x().saturating_add(pad_x).saturating_add(9 * s) as i32;
            let fig_cy = y.saturating_add(row_h.saturating_sub(2 * s) / 2) as i32;
            entry
                .colors
                .paint(fb, fig_cx, fig_cy, s as i32, entry.alive);

            let color = if entry.highlighted {
                standings.accent
            } else if entry.alive {
                HUD_VALUE
            } else {
                HUD_LABEL
            };

            let text_x = panel.x().saturating_add(pad_x).saturating_add(22 * s);
            let label_y = y.saturating_add(4 * s);
            font.paint_text(fb, text_x, label_y, entry.label.as_str(), color);

            let stars = standings.target_wins.min(9);
            let star_size = WinStar::SIZE * s;
            let star_gap = 2 * s;
            let star_y = label_y.saturating_add(text_h).saturating_add(3 * s);
            for p in 0..stars {
                let px = text_x.saturating_add(u32::from(p) * (star_size + star_gap));
                if px.saturating_add(star_size) > panel.right().saturating_sub(pad_x) {
                    break;
                }
                let star = if p < entry.wins {
                    WinStar::filled(px, star_y, s, standings.accent)
                } else {
                    WinStar::outline(px, star_y, s, SLOT_BORDER_IDLE)
                };
                star.draw(fb);
            }

            y = y.saturating_add(row_h);
        }
    }

    fn paint_banner<F: Framebuffer>(&self, fb: &mut F, title: &str, accent: Color) {
        if title.is_empty() {
            return;
        }
        let play = self.layout.play_rect();
        let s = self.layout.text_scale();
        let mut title_scale = s.saturating_mul(2).min(4);
        let max_text_w = play.width().saturating_sub(48 * s);
        while title_scale > 1 && SystemFont::scaled(title_scale).measure_width(title) > max_text_w {
            title_scale -= 1;
        }
        let font = SystemFont::scaled(title_scale);
        let text_w = font.measure_width(title);
        let text_h = 7 * title_scale;
        let card = OverlayCard::centered(
            play,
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

        let arrow_w = 4 * s;
        let arrow_cy = slots_y0.saturating_add(slot_h / 2);
        let left_color = if active_idx > 0 {
            entry.accent
        } else {
            SLOT_BORDER_IDLE
        };
        let right_color = if active_idx + 1 < MAX_HUD_NAME_SLOTS {
            entry.accent
        } else {
            SLOT_BORDER_IDLE
        };
        ArrowTriangle::new(
            slots_x0.saturating_sub(6 * s + arrow_w),
            arrow_cy,
            arrow_w,
            ArrowDir::Left,
            left_color,
        )
        .draw(fb);
        ArrowTriangle::new(
            slots_x0.saturating_add(total_slots_w).saturating_add(6 * s),
            arrow_cy,
            arrow_w,
            ArrowDir::Right,
            right_color,
        )
        .draw(fb);

        for (i, &ch) in entry.chars.iter().enumerate() {
            let sx = slots_x0.saturating_add((i as u32) * (slot_w + slot_gap));
            let is_active = i == active_idx;
            let slot_rect = Rect::new(sx, slots_y0, slot_w, slot_h);
            if is_active {
                let cx = sx.saturating_add(slot_w / 2);
                ArrowTriangle::new(
                    cx,
                    slots_y0.saturating_sub(7 * s),
                    arrow_w,
                    ArrowDir::Up,
                    entry.accent,
                )
                .draw(fb);
                ArrowTriangle::new(
                    cx,
                    slot_rect.bottom().saturating_add(3 * s),
                    arrow_w,
                    ArrowDir::Down,
                    entry.accent,
                )
                .draw(fb);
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
        let row_count = (board.rows.iter().flatten().count() as u32).max(1);
        let rows_start = 58 * s;
        let row_step = 17 * s;
        let desired_height = rows_start
            .saturating_add(row_count.saturating_mul(row_step))
            .saturating_add(28 * s);
        let card = OverlayCard::centered(
            play,
            (248 * s).min(play.width().saturating_sub(8 * s)),
            desired_height.min(play.height().saturating_sub(8 * s)),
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

        let hint_y = card.rect.height().saturating_sub(20 * s);
        for (idx, entry) in board.rows.iter().flatten().enumerate() {
            let row_y = rows_start.saturating_add((idx as u32).saturating_mul(row_step));
            if row_y.saturating_add(7 * s) >= hint_y {
                break;
            }
            let digits = HudText::from_u32_6(entry.score);
            let lvl = HudText::from_u16_2(entry.level);
            let row_text = HudText::from_args(format_args!(
                "{:>2}. {:<6}  {}  L{}",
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
            card.paint_centered(fb, &body_font, row_y, row_text.as_str(), color);
        }

        card.paint_centered(fb, &body_font, hint_y, board.hint.as_str(), HUD_LABEL);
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

#[derive(Clone, Copy)]
struct WinStar {
    x: u32,
    y: u32,
    scale: u32,
    color: Color,
    bitmap: &'static [u8; Self::SIZE as usize],
}

impl WinStar {
    const SIZE: u32 = 7;

    const FILLED: [u8; Self::SIZE as usize] = [
        0b000_1000, 0b001_1100, 0b111_1111, 0b011_1110, 0b011_1110, 0b011_0110, 0b100_0001,
    ];

    const OUTLINE: [u8; Self::SIZE as usize] = [
        0b000_1000, 0b001_0100, 0b110_0011, 0b010_0010, 0b010_1010, 0b011_0110, 0b100_0001,
    ];

    const fn filled(x: u32, y: u32, scale: u32, color: Color) -> Self {
        Self {
            x,
            y,
            scale,
            color,
            bitmap: &Self::FILLED,
        }
    }

    const fn outline(x: u32, y: u32, scale: u32, color: Color) -> Self {
        Self {
            x,
            y,
            scale,
            color,
            bitmap: &Self::OUTLINE,
        }
    }
}

impl Drawable for WinStar {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let shift_top = Self::SIZE - 1;
        for (row, &bits) in self.bitmap.iter().enumerate() {
            for col in 0..Self::SIZE {
                if (bits >> (shift_top - col)) & 1 != 0 {
                    fb.fill_rect(
                        Rect::new(
                            self.x.saturating_add(col.saturating_mul(self.scale)),
                            self.y
                                .saturating_add((row as u32).saturating_mul(self.scale)),
                            self.scale,
                            self.scale,
                        ),
                        self.color,
                    );
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum ArrowDir {
    Up,
    Down,
    Left,
    Right,
}

struct ArrowTriangle {
    x: u32,
    y: u32,
    size: u32,
    dir: ArrowDir,
    color: Color,
}

impl ArrowTriangle {
    const fn new(x: u32, y: u32, size: u32, dir: ArrowDir, color: Color) -> Self {
        Self {
            x,
            y,
            size,
            dir,
            color,
        }
    }

    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        for step in 0..self.size {
            let half = match self.dir {
                ArrowDir::Up | ArrowDir::Left => step,
                ArrowDir::Down | ArrowDir::Right => {
                    self.size.saturating_sub(1).saturating_sub(step)
                }
            };
            let span = half.saturating_mul(2).saturating_add(1);
            let rect = match self.dir {
                ArrowDir::Up | ArrowDir::Down => Rect::new(
                    self.x.saturating_sub(half),
                    self.y.saturating_add(step),
                    span,
                    1,
                ),
                ArrowDir::Left | ArrowDir::Right => Rect::new(
                    self.x.saturating_add(step),
                    self.y.saturating_sub(half),
                    1,
                    span,
                ),
            };
            fb.fill_rect(rect, self.color);
        }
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

    #[test]
    fn game_hud_painter_renders_match_setup_champion_and_player_standings() {
        let layout = GameHudLayout::compute(Rect::new(0, 0, 640, 360), 300, 260);
        let painter = GameHudPainter::new(layout);
        let side_bounds = Rect::new(476, 32, 156, 320);

        let setup_hud = GameHud::empty().with_overlay(HudOverlay::MatchSetup(HudMatchSetup::new(
            HudText::from_str_lossy("MATCH SETUP"),
            [
                HudSetupOption::new(
                    HudText::from_str_lossy("STAGE"),
                    HudText::from_str_lossy("CLASSIC"),
                ),
                HudSetupOption::new(
                    HudText::from_str_lossy("MAX WINS"),
                    HudText::from_str_lossy("3"),
                ),
            ],
            HudText::from_str_lossy("UP/DN  L/R  ENTER: START"),
            0,
        )));
        let mut fb = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).unwrap();
        let champ_hud =
            GameHud::empty().with_overlay(HudOverlay::Champion(HudChampionBanner::new(
                HudText::from_str_lossy("P1 IS CHAMPION!"),
                HudText::from_str_lossy("3/3"),
                HudText::from_str_lossy("ENTER: NEW MATCH"),
                Color::rgb(255, 218, 10),
            )));
        painter.paint(&mut fb, &champ_hud);
        // Center of playfield must stay untouched (transparent) for the giant winner figure!
        let play = layout.play_rect();
        assert_eq!(
            fb.get_pixel(play.x() + play.width() / 2, play.y() + play.height() / 2),
            Color::TRANSPARENT
        );
        let champ_sum = fb.checksum();
        assert_ne!(champ_sum, 0);

        painter.paint(&mut fb, &setup_hud);
        assert_ne!(fb.checksum(), champ_sum);
        let setup_sum = fb.checksum();

        let rows = [
            Some(HudPlayerRow::new(
                HudText::from_str_lossy("P1 KEY"),
                2,
                HudFigureColors::new(
                    Color::rgb(0xF6, 0xF8, 0xFC),
                    Color::rgb(0x36, 0x3C, 0x4A),
                    Color::rgb(0x32, 0x6C, 0xD8),
                    Color::rgb(0xF0, 0x58, 0x94),
                ),
                true,
                true,
            )),
            Some(HudPlayerRow::new(
                HudText::from_str_lossy("P2 CPU"),
                1,
                HudFigureColors::new(
                    Color::rgb(0xDC, 0xE0, 0xE8),
                    Color::rgb(0x32, 0x36, 0x42),
                    Color::rgb(0x46, 0x4C, 0x5E),
                    Color::rgb(0xF4, 0xC4, 0x28),
                ),
                true,
                false,
            )),
            None,
            None,
        ];
        let standings_hud = GameHud::empty().with_player_standings(HudPlayerStandings::new(
            3,
            rows,
            Color::rgb(255, 218, 10),
        ));
        painter.paint_sidebar(&mut fb, side_bounds, &standings_hud);
        assert_ne!(fb.checksum(), setup_sum);
        for y in side_bounds.y()..side_bounds.bottom() {
            for x in side_bounds.x()..side_bounds.right() {
                assert_ne!(fb.get_pixel(x, y), OVERLAY_BG);
            }
        }
    }

    #[test]
    fn name_entry_paints_left_and_right_arrows_reflecting_cursor_bounds() {
        let layout = GameHudLayout::compute(Rect::new(0, 0, 304, 360), 304, 336);
        let painter = GameHudPainter::new(layout);
        let accent = Color::rgb(255, 218, 10);

        // At scale 1 inside play (0, 24, 304, 336):
        // card = (28, 114, 248, 156); slots_x0 = 28 + 31 = 59; total_slots_w = 186;
        // slots_y0 = 114 + 72 = 186; arrow_cy = 186 + 15 = 201;
        // left arrow tip at x = 59 - 10 = 49; right arrow tip at x = 59 + 186 + 6 + 3 = 254.
        let left_tip = (49, 201);
        let right_tip = (254, 201);

        let paint_at = |cursor: u8| {
            let mut fb = FakeFramebuffer::<{ 304 * 360 }>::new(304, 360).unwrap();
            let hud = GameHud::empty().with_overlay(HudOverlay::NameEntry(HudNameEntry::new(
                HudText::from_str_lossy("NEW HIGH SCORE!"),
                HudText::from_str_lossy("SCORE 000100"),
                HudText::from_str_lossy("ENTER YOUR NAME"),
                HudText::from_str_lossy("B3/ENTER: OK  B2: CANCEL"),
                *b"MAX   ",
                cursor,
                accent,
            )));
            painter.paint(&mut fb, &hud);
            (
                fb.get_pixel(left_tip.0, left_tip.1),
                fb.get_pixel(right_tip.0, right_tip.1),
            )
        };

        assert_eq!(paint_at(0), (SLOT_BORDER_IDLE, accent));
        assert_eq!(paint_at(2), (accent, accent));
        assert_eq!(paint_at(5), (accent, SLOT_BORDER_IDLE));
    }

    #[test]
    fn player_standings_paints_filled_and_hollow_stars_without_header() {
        let layout = GameHudLayout::compute(Rect::new(0, 0, 304, 360), 304, 336);
        let painter = GameHudPainter::new(layout);
        let accent = Color::rgb(255, 218, 10);
        let rows = [
            Some(HudPlayerRow::new(
                HudText::from_str_lossy("P1 KEY"),
                1,
                HudFigureColors::new(
                    Color::rgb(0xF0, 0xF2, 0xFA),
                    Color::rgb(0x36, 0x3C, 0x4A),
                    Color::rgb(0x46, 0x4C, 0x5E),
                    accent,
                ),
                true,
                true,
            )),
            None,
            None,
            None,
        ];
        let hud = GameHud::empty().with_player_standings(HudPlayerStandings::new(3, rows, accent));
        let mut fb = FakeFramebuffer::<{ 156 * 104 }>::new(156, 104).unwrap();
        let bounds = Rect::new(0, 0, 156, 104);
        let bg = fb.get_pixel(0, 0);
        painter.paint_sidebar(&mut fb, bounds, &hud);

        // At scale 1 inside 156x104: panel_y = (104 - 26) / 2 = 39, text_x = 28, star_y = 53.
        // Star 0 origin (28, 53) -> center (31, 56); Star 1 origin (37, 53) -> top (40, 53), center (40, 56).
        for y in 0..39 {
            for x in 0..156 {
                assert_eq!(fb.get_pixel(x, y), bg);
            }
        }
        assert_eq!(fb.get_pixel(31, 56), accent);
        assert_eq!(fb.get_pixel(40, 53), SLOT_BORDER_IDLE);
        assert_eq!(fb.get_pixel(40, 56), bg);
    }

    #[test]
    fn barless_hud_layout_omits_top_bar_and_paints_standings_metrics_above_players() {
        let accent = Color::rgb(255, 218, 10);
        let rows = [
            Some(HudPlayerRow::new(
                HudText::from_str_lossy("P1 KEY"),
                1,
                HudFigureColors::new(
                    Color::rgb(0xF0, 0xF2, 0xFA),
                    Color::rgb(0x36, 0x3C, 0x4A),
                    Color::rgb(0x46, 0x4C, 0x5E),
                    accent,
                ),
                true,
                true,
            )),
            None,
            None,
            None,
        ];
        let standings = HudPlayerStandings::new(3, rows, accent)
            .with_metric(HudMetric::new(
                HudText::from_str_lossy("STAGE"),
                HudText::from_str_lossy("1: NORMAL ZONE"),
                HUD_LABEL,
                HUD_VALUE,
            ))
            .with_metric(HudMetric::new(
                HudText::from_str_lossy("MAX WINS"),
                HudText::from_str_lossy("3"),
                accent,
                accent,
            ));
        let hud = GameHud::empty().with_player_standings(standings);
        assert!(!hud.has_top_bar());

        let l1080 = GameHudLayout::compute_for_hud(Rect::new(0, 0, 1920, 1080), 300, 260, &hud);
        assert_eq!(l1080.hud_rect().height(), 0);
        assert_eq!(l1080.play_rect(), Rect::new(0, 20, 1200, 1040));

        let l360 = GameHudLayout::compute_for_hud(Rect::new(0, 0, 640, 360), 380, 260, &hud);
        assert_eq!(l360.hud_rect().height(), 0);
        assert_eq!(l360.play_rect().x(), 0);
        assert_eq!(l360.play_rect().height(), 360);
        assert!(640 - l360.play_rect().right() >= 114);

        let l720 = GameHudLayout::compute_for_hud(Rect::new(0, 0, 1280, 720), 380, 260, &hud);
        assert_eq!(l720.hud_rect().height(), 0);
        assert_eq!(l720.play_rect().x(), 0);
        assert_eq!(l720.play_rect().height(), 720);
        assert!(1280 - l720.play_rect().right() >= 228);

        let painter = GameHudPainter::new(l360);
        let mut fb = FakeFramebuffer::<{ 96 * 200 }>::new(96, 200).unwrap();
        let bg = fb.get_pixel(0, 0);
        painter.paint_sidebar(&mut fb, Rect::new(0, 0, 96, 200), &hud);

        // At scale 1 inside 96x200: header_h = 51, row_h = 26, panel_h = 77, panel_y = 61.
        // Divider lies at panel_y + 44 + 2 = 107; metrics paint above it and player row below it.
        assert_eq!(fb.get_pixel(6, 107), OVERLAY_DIVIDER);
        let metrics_painted = (61..105).any(|y| (6..90).any(|x| fb.get_pixel(x, y) != bg));
        let player_painted = (112..138).any(|y| (6..90).any(|x| fb.get_pixel(x, y) != bg));
        assert!(metrics_painted);
        assert!(player_painted);
    }

    #[test]
    fn barless_sidebar_board_paints_metrics_and_lives_above_ranking() {
        let accent = Color::rgb(255, 218, 10);
        let mut rows = [None; MAX_HUD_SIDEBAR_ROWS];
        rows[0] = Some(HudLeaderboardRow::new(
            1,
            HudText::from_str_lossy("MAX"),
            1_250,
            3,
            false,
        ));
        rows[1] = Some(HudLeaderboardRow::new(
            2,
            HudText::from_str_lossy("YOU"),
            120,
            1,
            true,
        ));
        let board = HudSidebarBoard::new(HudText::from_str_lossy("HIGH SCORES"), rows, accent)
            .with_metric(
                HudMetric::new(
                    HudText::from_str_lossy("SCORE"),
                    HudText::from_u32_6(120),
                    HUD_LABEL,
                    HUD_VALUE,
                )
                .with_dim_leading_zeros(),
            )
            .with_metric(
                HudMetric::new(
                    HudText::from_str_lossy("HIGH SCORE"),
                    HudText::from_u32_6(1_250),
                    accent,
                    accent,
                )
                .with_dim_leading_zeros()
                .with_suffix(HudText::from_str_lossy("MAX")),
            )
            .with_metric(
                HudMetric::new(
                    HudText::from_str_lossy("LVL"),
                    HudText::from_u16_2(1),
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
                    Color::rgb(246, 248, 252),
                )
                .with_icon(LifeIcon::Badger),
            );
        let hud = GameHud::empty().with_sidebar(board);
        assert!(!hud.has_top_bar());

        let l360 = GameHudLayout::compute_for_hud(Rect::new(0, 0, 640, 360), 304, 336, &hud);
        assert_eq!(l360.hud_rect().height(), 0);
        assert_eq!(l360.play_rect(), Rect::new(168, 12, 304, 336));

        let painter = GameHudPainter::new(l360);
        let mut fb = FakeFramebuffer::<{ 152 * 320 }>::new(152, 320).unwrap();
        let bg = fb.get_pixel(0, 0);
        painter.paint_sidebar(&mut fb, Rect::new(0, 0, 152, 320), &hud);

        // summary_h = 4*22 + 8 = 96, board_h = 18 + 2*16 = 50 -> area_h = 146, area_y = 87.
        // Summary divider sits at area_y + 88 + 2 = 177.
        assert_eq!(fb.get_pixel(8, 177), OVERLAY_DIVIDER);
        let summary_painted = (87..175).any(|y| (8..144).any(|x| fb.get_pixel(x, y) != bg));
        let board_painted = (183..233).any(|y| (8..144).any(|x| fb.get_pixel(x, y) != bg));
        assert!(summary_painted);
        assert!(board_painted);
    }

    #[test]
    fn figure_colors_render_distinct_fur_and_stripe_and_dim_when_eliminated() {
        let fur = Color::rgb(0xDC, 0xE0, 0xE8);
        let stripe = Color::rgb(0x32, 0x36, 0x42);
        let body = Color::rgb(0x46, 0x4C, 0x5E);
        let accent = Color::rgb(0xF4, 0xC4, 0x28);
        let p2 = HudFigureColors::new(fur, stripe, body, accent);

        assert_eq!(p2.pixel_at(0, -6), Some(fur));
        assert_eq!(p2.pixel_at(-3, -6), Some(stripe));
        assert_eq!(p2.pixel_at(0, 2), Some(body));
        assert_eq!(p2.pixel_at(-3, 6), Some(accent));
        assert_eq!(p2.pixel_at(-8, 0), None);
        assert_eq!(p2.pixel_at(0, -10), None);
        assert_eq!(p2.pixel_at(0, 9), None);

        let mut fb = FakeFramebuffer::<{ 32 * 32 }>::new(32, 32).unwrap();
        p2.paint(&mut fb, 16, 16, 1, false);
        assert_eq!(fb.get_pixel(16, 10), dim_half(fur));
        assert_eq!(fb.get_pixel(13, 10), dim_half(stripe));
    }

    #[test]
    fn low_res_widescreen_surface_decouples_text_scale_from_surface_zoom() {
        let hud = GameHud::empty();
        for (w, h, expected_scale) in [
            (640, 360, 1),
            (1280, 720, 2),
            (1366, 768, 2),
            (1920, 1080, 3),
            (2560, 1440, 4),
        ] {
            let screen = Rect::new(0, 0, w, h);
            let layout = GameHudLayout::compute_for_hud(screen, 320, 180, &hud);
            assert_eq!(
                layout.text_scale(),
                expected_scale,
                "320x180 surface on {w}x{h} must use viewport text_scale={expected_scale}"
            );
        }

        // At 640x360 (s = 1), the text-fitted MatchSetup modal stays compact and centered inside
        // the viewport, leaving wide outer scrim margins instead of filling >80% of the screen.
        let layout360 = GameHudLayout::compute_for_hud(Rect::new(0, 0, 640, 360), 320, 180, &hud);
        let setup_hud = GameHud::empty().with_overlay(HudOverlay::MatchSetup(HudMatchSetup::new(
            HudText::from_str_lossy("BADGER KART"),
            [
                HudSetupOption::new(
                    HudText::from_str_lossy("TRACK"),
                    HudText::from_str_lossy("BADGER CIRCUIT"),
                ),
                HudSetupOption::new(
                    HudText::from_str_lossy("CLASS"),
                    HudText::from_str_lossy("100CC"),
                ),
            ],
            HudText::from_str_lossy("ENTER START"),
            0,
        )));
        let mut fb = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).unwrap();
        GameHudPainter::new(layout360).paint(&mut fb, &setup_hud);
        let scrim = fb.get_pixel(0, 0);
        assert_ne!(scrim, OVERLAY_BG);
        assert_eq!(
            fb.get_pixel(80, 40),
            scrim,
            "outer margin must stay scrim-only, not covered by an oversized MatchSetup card"
        );
        assert_ne!(
            fb.get_pixel(320, 180),
            scrim,
            "center of viewport must contain the MatchSetup card"
        );

        // Long banner title on a narrow 304x336 playfield forces title_scale to shrink (2 -> 1)
        // so the banner keeps outer scrim margins instead of slamming into play_rect edges.
        let narrow = GameHudLayout::compute(Rect::new(0, 0, 304, 360), 304, 336);
        let banner_hud = GameHud::empty().with_overlay(HudOverlay::Banner {
            title: HudText::from_str_lossy("P1 GRAND PRIX CHAMPION!"),
            accent: Color::rgb(255, 208, 42),
        });
        let mut fb_banner = FakeFramebuffer::<{ 304 * 360 }>::new(304, 360).unwrap();
        GameHudPainter::new(narrow).paint(&mut fb_banner, &banner_hud);
        let banner_scrim = fb_banner.get_pixel(0, 24);
        assert_eq!(fb_banner.get_pixel(2, 192), banner_scrim);
        assert_eq!(fb_banner.get_pixel(301, 192), banner_scrim);
    }

    #[test]
    fn match_setup_uses_shared_oled_modal_card_and_moves_focus_ring() {
        use crate::modal::{
            MODAL_ACCENT, MODAL_ACCENT_SOFT, MODAL_ACTIVE_RING, MODAL_BG, MODAL_DIVIDER,
        };

        let make_hud = |focused: u8| {
            GameHud::empty().with_overlay(HudOverlay::MatchSetup(HudMatchSetup::new(
                HudText::from_str_lossy("BADGER KART"),
                [
                    HudSetupOption::new(
                        HudText::from_str_lossy("TRACK"),
                        HudText::from_str_lossy("BADGER CIRCUIT"),
                    ),
                    HudSetupOption::new(
                        HudText::from_str_lossy("CLASS"),
                        HudText::from_str_lossy("100CC"),
                    ),
                ],
                HudText::from_str_lossy("ENTER/B3 RACE  ARROWS SELECT"),
                focused,
            )))
        };

        let layout =
            GameHudLayout::compute_for_hud(Rect::new(0, 0, 640, 360), 320, 180, &make_hud(0));
        let mut fb0 = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).unwrap();
        let mut fb1 = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).unwrap();
        GameHudPainter::new(layout).paint(&mut fb0, &make_hud(0));
        GameHudPainter::new(layout).paint(&mut fb1, &make_hud(1));

        // Verify shared OLED modal card chrome (blue outer accent, dark bg, dividers).
        let mut min_x = u32::MAX;
        let mut max_x = 0u32;
        let mut min_y = u32::MAX;
        let mut max_y = 0u32;
        let mut saw_bg = false;
        let mut saw_divider = false;
        for y in 0..360 {
            for x in 0..640 {
                let c = fb0.get_pixel(x, y);
                if c == MODAL_ACCENT {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                } else if c == MODAL_BG {
                    saw_bg = true;
                } else if c == MODAL_DIVIDER {
                    saw_divider = true;
                }
            }
        }
        assert!(
            min_x < max_x && min_y < max_y,
            "modal accent frame must be drawn"
        );
        // Sharp corners (no rounded cutoff) matching GAME MENU ModalFrame.
        assert_eq!(fb0.get_pixel(min_x, min_y), MODAL_ACCENT);
        assert_eq!(fb0.get_pixel(max_x, min_y), MODAL_ACCENT);
        assert_eq!(fb0.get_pixel(min_x, max_y), MODAL_ACCENT);
        assert_eq!(fb0.get_pixel(max_x, max_y), MODAL_ACCENT);
        assert!(saw_bg, "modal card must use shared MODAL_BG fill");
        assert!(
            saw_divider,
            "modal card must draw shared MODAL_DIVIDER lines"
        );

        // Moving focus from row 0 to row 1 must move the blue active button highlight downward.
        let focus_y = |fb: &FakeFramebuffer<{ 640 * 360 }>| {
            let mut sum = 0u64;
            let mut count = 0u64;
            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    let c = fb.get_pixel(x, y);
                    if c == MODAL_ACCENT_SOFT || c == MODAL_ACTIVE_RING {
                        sum += u64::from(y);
                        count += 1;
                    }
                }
            }
            assert!(count > 0, "focused row must draw active button highlight");
            sum / count
        };
        assert!(
            focus_y(&fb1) > focus_y(&fb0),
            "focused_row=1 must highlight lower button row than focused_row=0"
        );
    }

    #[test]
    fn match_setup_with_action_button_and_info_list_render_modal_chrome() {
        use crate::modal::{MODAL_ACCENT, MODAL_ACCENT_SOFT, MODAL_ACTIVE_RING, MODAL_BG};

        let make_setup = |focus| {
            GameHud::empty().with_overlay(HudOverlay::MatchSetup(
                HudMatchSetup::new(
                    HudText::from_str_lossy("BADGER KART"),
                    [
                        HudSetupOption::new(
                            HudText::from_str_lossy("TRACK"),
                            HudText::from_str_lossy("Badger Circuit"),
                        ),
                        HudSetupOption::new(
                            HudText::from_str_lossy("CLASS"),
                            HudText::from_str_lossy("100CC"),
                        ),
                    ],
                    HudText::from_str_lossy("ARROWS SELECT  ENTER/B3 OK"),
                    focus,
                )
                .with_action_button(HudText::from_str_lossy("ITEMS"))
                .with_action_button(HudText::from_str_lossy("CONTROLS"))
                .with_action_button(HudText::from_str_lossy("START")),
            ))
        };

        let layout =
            GameHudLayout::compute_for_hud(Rect::new(0, 0, 640, 360), 320, 180, &make_setup(0));
        let mut fb = FakeFramebuffer::<{ 640 * 360 }>::new(640, 360).unwrap();
        let focus_y = |fb: &FakeFramebuffer<{ 640 * 360 }>| {
            let mut sum = 0u64;
            let mut count = 0u64;
            for y in 0..360 {
                for x in 0..640 {
                    let c = fb.get_pixel(x, y);
                    if c == MODAL_ACCENT_SOFT || c == MODAL_ACTIVE_RING {
                        sum += u64::from(y);
                        count += 1;
                    }
                }
            }
            assert!(count > 0);
            sum / count
        };

        GameHudPainter::new(layout).paint(&mut fb, &make_setup(1));
        let y1 = focus_y(&fb);
        fb.fill_rect(Rect::new(0, 0, 640, 360), Color::rgb(0, 0, 0));
        GameHudPainter::new(layout).paint(&mut fb, &make_setup(2));
        let y2 = focus_y(&fb);
        fb.fill_rect(Rect::new(0, 0, 640, 360), Color::rgb(0, 0, 0));
        GameHudPainter::new(layout).paint(&mut fb, &make_setup(3));
        let y3 = focus_y(&fb);
        fb.fill_rect(Rect::new(0, 0, 640, 360), Color::rgb(0, 0, 0));
        GameHudPainter::new(layout).paint(&mut fb, &make_setup(4));
        let y4 = focus_y(&fb);
        assert!(
            y2 > y1 && y3 > y2 && y4 > y3,
            "action button rows 2, 3, 4 must highlight progressively lower: y1={y1}, y2={y2}, y3={y3}, y4={y4}"
        );

        const ENTRIES: &[HudInfoEntry] = &[
            HudInfoEntry::new(
                "TURBO BERRY",
                "Instant speed boost, ignores off-road",
                Color::rgb(255, 86, 92),
            ),
            HudInfoEntry::new(
                "BANANA",
                "Drop behind to spin out rivals",
                Color::rgb(255, 224, 38),
            ),
        ];
        let info_hud = GameHud::empty().with_overlay(HudOverlay::InfoList(HudInfoList::new(
            "ITEMS",
            "B2: BACK",
            "B2 / ENTER: BACK",
            ENTRIES,
        )));
        fb.fill_rect(Rect::new(0, 0, 640, 360), Color::rgb(0, 0, 0));
        GameHudPainter::new(layout).paint(&mut fb, &info_hud);

        let mut saw_bg = false;
        let mut saw_accent = false;
        let mut saw_berry = false;
        let mut saw_banana = false;
        for y in 0..360 {
            for x in 0..640 {
                let c = fb.get_pixel(x, y);
                saw_bg |= c == MODAL_BG;
                saw_accent |= c == MODAL_ACCENT;
                saw_berry |= c == Color::rgb(255, 86, 92);
                saw_banana |= c == Color::rgb(255, 224, 38);
            }
        }
        assert!(saw_bg && saw_accent, "info list must paint modal card");
        assert!(
            saw_berry && saw_banana,
            "info list must paint each entry's accent bar and title"
        );
    }
}
