//! Hardware-blind, pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap docked on-screen
//! virtual keyboard (`VirtualKeyboard`) for touchscreen devices (`R8`, `R10`, `R14`, `R16`).
//!
//! Renders a crisp 5-row keyboard (`US-QWERTY`, `DE-QWERTZ`, and `SYM` special characters) using
//! [`DesktopTheme`] tokens, translates touch coordinates with gap snapping into semantic
//! [`KeyStroke`]s (including sticky `SHIFT` with double-tap Shift-Lock, `CTRL`, and `ALT`), and
//! drives immediate press highlights plus hold-to-repeat on `BKSP`, `DEL`, `SPACE`, and arrows.

use crate::font::{Font, RoundedBox, RoundedOutline, SystemFont};
use crate::scene::{KeyCap, KeyCode, KeyStroke, Modifiers};
use crate::surface::{ClippedFramebuffer, Color, DisplayScale, Drawable, Framebuffer, Rect};
use crate::theme::{DesktopTheme, UiScale};

/// Number of horizontal rows in [`VirtualKeyboard`].
const ROW_COUNT: usize = 5;
/// Uniform horizontal grid weight shared by every row so columns align pixel-for-pixel.
const ROW_WEIGHT: u32 = 156;
/// Outer padding around the key grid inside the keyboard dock.
const PANEL_PAD_X: u32 = 8;
const PANEL_PAD_Y: u32 = 8;
/// Gap between adjacent keys in pixels on standard vs. HiDPI panels.
const KEY_GAP: u32 = 5;
const HIDPI_KEY_GAP: u32 = 8;
/// Minimum and maximum docked panel heights in pixels.
const MIN_PANEL_HEIGHT: u32 = 180;
const MAX_PANEL_HEIGHT: u32 = 560;
/// Panel-height threshold above which HiDPI spacing and larger keycap radii apply.
const HIDPI_PANEL_HEIGHT: u32 = 360;
/// Corner radius for keycap tiles on standard vs. HiDPI displays.
const KEY_RADIUS: u32 = 6;
const HIDPI_KEY_RADIUS: u32 = 8;
/// Row-height thresholds for 2× and 3× bitmap font scaling on larger/HiDPI panels.
const MEDIUM_FONT_ROW_HEIGHT: u32 = 40;
const LARGE_FONT_ROW_HEIGHT: u32 = 88;
/// Duration of the brief visual press highlight after a quick tap (`110 ms`).
const PRESS_FLASH_MS: u64 = 110;
/// Delay before a held repeatable key (`BKSP`, `DEL`, `SPACE`, arrows) starts repeating (`400 ms`).
const REPEAT_DELAY_MS: u64 = 400;
/// Cadence between repeated keystrokes while a repeatable key remains held (`70 ms`).
const REPEAT_INTERVAL_MS: u64 = 70;

/// Honest visibility state of the docked on-screen [`VirtualKeyboard`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyboardVisibility {
    /// Collapsed: the application viewport spans the full display height and the keyboard can be
    /// expanded from the bottom-right toggle button inside the shortcuts bar.
    Collapsed,
    /// Expanded: the display is partitioned into the upper viewport and the docked 5-row
    /// virtual keyboard panel below.
    #[default]
    Expanded,
}

impl KeyboardVisibility {
    /// Returns the opposite visibility state (`Expanded ↔ Collapsed`).
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Collapsed => Self::Expanded,
            Self::Expanded => Self::Collapsed,
        }
    }

    /// Returns `true` when the docked 5-row keyboard panel is currently open.
    #[must_use]
    pub const fn is_expanded(self) -> bool {
        matches!(self, Self::Expanded)
    }
}

/// Immutable screen partition pairing the upper application viewport with the docked bottom
/// keyboard panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardDock {
    viewport: Rect,
    panel: Rect,
}

impl KeyboardDock {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(viewport: Rect, panel: Rect) -> Self {
        Self { viewport, panel }
    }

    /// Partitions a display of `screen_width × screen_height` into upper viewport and bottom dock
    /// (expanded keyboard).
    #[must_use]
    pub const fn for_screen(screen_width: u32, screen_height: u32) -> Self {
        let panel_h = if screen_height < 360 {
            screen_height / 3
        } else {
            let target = screen_height.saturating_mul(38) / 100;
            if target < MIN_PANEL_HEIGHT {
                MIN_PANEL_HEIGHT
            } else if target > MAX_PANEL_HEIGHT {
                MAX_PANEL_HEIGHT
            } else {
                target
            }
        };
        let view_h = screen_height.saturating_sub(panel_h);
        Self::new(
            Rect::new(0, 0, screen_width, view_h),
            Rect::new(
                0,
                view_h,
                screen_width,
                screen_height.saturating_sub(view_h),
            ),
        )
    }

    /// Partitions `screen_width × screen_height` according to `visibility`: full-screen viewport
    /// with a zero-height panel when [`KeyboardVisibility::Collapsed`], or standard split dock
    /// when [`KeyboardVisibility::Expanded`].
    #[must_use]
    pub const fn for_screen_with(
        screen_width: u32,
        screen_height: u32,
        visibility: KeyboardVisibility,
    ) -> Self {
        match visibility {
            KeyboardVisibility::Expanded => Self::for_screen(screen_width, screen_height),
            KeyboardVisibility::Collapsed => Self::new(
                Rect::new(0, 0, screen_width, screen_height),
                Rect::new(0, screen_height, screen_width, 0),
            ),
        }
    }

    /// Upper application viewport [`Rect`] above the docked keyboard.
    #[must_use]
    pub const fn viewport(self) -> Rect {
        self.viewport
    }

    /// Docked bottom keyboard panel [`Rect`].
    #[must_use]
    pub const fn panel(self) -> Rect {
        self.panel
    }

    /// Upper application viewport height in pixels.
    #[must_use]
    pub const fn viewport_height(self) -> u32 {
        self.viewport.height()
    }

    /// Docked bottom keyboard panel height in pixels.
    #[must_use]
    pub const fn panel_height(self) -> u32 {
        self.panel.height()
    }
}

/// Immutable [`Drawable`] painting a crisp miniature keyboard icon (`20*scale × 13*scale` px).
#[derive(Clone, Copy)]
struct MiniKeyboardGlyph {
    x: u32,
    y: u32,
    scale: u32,
    ink: Color,
}

impl MiniKeyboardGlyph {
    const WIDTH_UNITS: u32 = 20;
    const HEIGHT_UNITS: u32 = 13;

    const fn new(x: u32, y: u32, scale: u32, ink: Color) -> Self {
        Self { x, y, scale, ink }
    }
}

impl Drawable for MiniKeyboardGlyph {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let s = self.scale;
        let w = Self::WIDTH_UNITS.saturating_mul(s);
        let h = Self::HEIGHT_UNITS.saturating_mul(s);
        fb.fill_rect(Rect::new(self.x, self.y, w, s), self.ink);
        fb.fill_rect(
            Rect::new(self.x, self.y.saturating_add(h.saturating_sub(s)), w, s),
            self.ink,
        );
        fb.fill_rect(Rect::new(self.x, self.y, s, h), self.ink);
        fb.fill_rect(
            Rect::new(self.x.saturating_add(w.saturating_sub(s)), self.y, s, h),
            self.ink,
        );

        let key_side = 2u32.saturating_mul(s);
        for row_y_units in [3u32, 6u32] {
            let ky = self.y.saturating_add(row_y_units.saturating_mul(s));
            for col in 0u32..4 {
                let kx = self
                    .x
                    .saturating_add((3u32 + col.saturating_mul(4)).saturating_mul(s));
                fb.fill_rect(Rect::new(kx, ky, key_side, key_side), self.ink);
            }
        }
        fb.fill_rect(
            Rect::new(
                self.x.saturating_add(5u32.saturating_mul(s)),
                self.y.saturating_add(9u32.saturating_mul(s)),
                10u32.saturating_mul(s),
                key_side,
            ),
            self.ink,
        );
    }
}

/// Immutable [`Drawable`] painting a crisp symmetric collapse (`∨`) or expand (`∧`) chevron
/// (`9*scale × 5*scale` px) driven directly by [`KeyboardVisibility`].
#[derive(Clone, Copy)]
struct ToggleChevron {
    x: u32,
    y: u32,
    scale: u32,
    visibility: KeyboardVisibility,
    ink: Color,
}

impl ToggleChevron {
    const WIDTH_UNITS: u32 = 9;
    const HEIGHT_UNITS: u32 = 5;

    const fn new(x: u32, y: u32, scale: u32, visibility: KeyboardVisibility, ink: Color) -> Self {
        Self {
            x,
            y,
            scale,
            visibility,
            ink,
        }
    }
}

impl Drawable for ToggleChevron {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let s = self.scale;
        for step in 0u32..5 {
            let row = match self.visibility {
                KeyboardVisibility::Expanded => step,
                KeyboardVisibility::Collapsed => 4 - step,
            };
            let py = self.y.saturating_add(row.saturating_mul(s));
            let left_x = self.x.saturating_add(step.saturating_mul(s));
            let right_x = self.x.saturating_add((8 - step).saturating_mul(s));
            fb.fill_rect(Rect::new(left_x, py, s, s), self.ink);
            if right_x != left_x {
                fb.fill_rect(Rect::new(right_x, py, s, s), self.ink);
            }
        }
    }
}

/// Immutable geometry & renderer for the virtual-keyboard collapse/expand toggle button anchored
/// cleanly in the bottom-right slot of the persistent bottom shortcuts bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardToggleButton {
    bounds: Rect,
    visibility: KeyboardVisibility,
}

impl KeyboardToggleButton {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(bounds: Rect, visibility: KeyboardVisibility) -> Self {
        Self { bounds, visibility }
    }

    /// Computes the bottom-right toggle button bounds inside `viewport` from
    /// [`UiScale::command_bar_rect`] and [`UiScale::keyboard_toggle_width`].
    #[must_use]
    pub const fn for_viewport(
        viewport: Rect,
        ui_scale: UiScale,
        visibility: KeyboardVisibility,
    ) -> Option<Self> {
        let Some(bar) = ui_scale.command_bar_rect(viewport) else {
            return None;
        };
        let btn_w = ui_scale.keyboard_toggle_width();
        if btn_w == 0 || bar.width() < btn_w {
            return None;
        }
        let bounds = Rect::new(
            bar.right().saturating_sub(btn_w),
            bar.y(),
            btn_w,
            bar.height(),
        );
        Some(Self::new(bounds, visibility))
    }

    /// Pixel bounds of this toggle button in physical display coordinates.
    #[must_use]
    pub const fn bounds(self) -> Rect {
        self.bounds
    }

    /// Returns `true` when physical coordinate `(x, y)` hits this toggle button.
    #[must_use]
    pub const fn contains(self, x: u32, y: u32) -> bool {
        self.bounds.contains(x, y)
    }

    /// Center pixel coordinate of this toggle button (convenient for deterministic tests).
    #[must_use]
    pub const fn center(self) -> (u32, u32) {
        (
            self.bounds.x().saturating_add(self.bounds.width() / 2),
            self.bounds.y().saturating_add(self.bounds.height() / 2),
        )
    }

    /// Paints the toggle button (`[ ⌨ ∨ ]` when expanded, `[ ⌨ ∧ ]` when collapsed) into `fb`
    /// without double-blending the translucent bottom shortcuts bar beneath it.
    pub fn draw_into<F: Framebuffer>(&self, fb: &mut F, theme: DesktopTheme) {
        let b = self.bounds;
        if b.is_empty() {
            return;
        }
        let s = theme.ui_scale().factor();
        let inner_y = b.y().saturating_add(1);
        let inner_h = b.height().saturating_sub(1);
        let mut clipped = ClippedFramebuffer::new(fb, b);

        let ink = match self.visibility {
            KeyboardVisibility::Expanded => {
                clipped.fill_rect(
                    Rect::new(b.x(), inner_y, b.width(), inner_h),
                    theme.accent_soft,
                );
                clipped.fill_rect(Rect::new(b.x(), inner_y, 1, inner_h), theme.accent);
                let underline_h = s.saturating_add(1).min(4);
                clipped.fill_rect(
                    Rect::new(
                        b.x(),
                        b.bottom().saturating_sub(underline_h),
                        b.width(),
                        underline_h,
                    ),
                    theme.accent,
                );
                theme.accent
            }
            KeyboardVisibility::Collapsed => {
                clipped.fill_rect(Rect::new(b.x(), inner_y, 1, inner_h), theme.border_soft);
                theme.text_soft
            }
        };

        let kbd_w = MiniKeyboardGlyph::WIDTH_UNITS.saturating_mul(s);
        let kbd_h = MiniKeyboardGlyph::HEIGHT_UNITS.saturating_mul(s);
        let gap = 5u32.saturating_mul(s);
        let chev_w = ToggleChevron::WIDTH_UNITS.saturating_mul(s);
        let chev_h = ToggleChevron::HEIGHT_UNITS.saturating_mul(s);
        let total_w = kbd_w.saturating_add(gap).saturating_add(chev_w);
        let start_x = b.x().saturating_add(b.width().saturating_sub(total_w) / 2);
        let kbd_y = b.y().saturating_add(b.height().saturating_sub(kbd_h) / 2);
        let chev_x = start_x.saturating_add(kbd_w).saturating_add(gap);
        let chev_y = b.y().saturating_add(b.height().saturating_sub(chev_h) / 2);

        MiniKeyboardGlyph::new(start_x, kbd_y, s, ink).draw(&mut clipped);
        ToggleChevron::new(chev_x, chev_y, s, self.visibility, ink).draw(&mut clipped);
    }
}

/// Active symbol layout rendered by [`VirtualKeyboard`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VirtualKeyboardLayout {
    /// Standard US QWERTY layout.
    #[default]
    UsQwerty,
    /// German QWERTZ layout with `Ä`/`Ö`/`Ü`/`ß` and German punctuation.
    DeQwertz,
}

/// Maximum simultaneous pressed/flashing keys tracked independently on [`VirtualKeyboard`].
const MAX_ACTIVE_KEYS: usize = 4;
/// Logical pixel drag threshold before [`TouchSwipe`] emits a cardinal arrow step (`24 px` at `1×`).
const SWIPE_BASE_THRESHOLD_PX: u32 = 24;

/// Immutable hardware-blind multi-touch contact identifier (`R14`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TouchId(u16);

impl TouchId {
    /// Primary single-finger contact identifier for single-touch controllers and tests.
    pub const PRIMARY: Self = Self(0);

    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(raw: u16) -> Self {
        Self(raw)
    }

    /// Raw numeric contact identifier.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwipeState {
    Idle,
    Pending { id: TouchId, x: u32, y: u32 },
    Swiping { id: TouchId, x: u32, y: u32 },
}

/// Minimal 2-field directional touch-swipe gesture emitting cardinal [`KeyCode`] arrows once a
/// viewport drag exceeds `threshold_px`, re-anchoring after each emission for continuous multi-turn
/// swipes without lifting the finger (`R14`).
///
/// Defers plain viewport clicks to [`Self::finish`] so starting a swipe over an interactive
/// control never triggers an accidental tap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TouchSwipe {
    threshold_px: u32,
    state: SwipeState,
}

impl TouchSwipe {
    /// Code-free primary constructor.
    #[must_use]
    const fn from_parts(threshold_px: u32, state: SwipeState) -> Self {
        Self {
            threshold_px,
            state,
        }
    }

    /// Secondary constructor clamping `threshold_px` to `>= 1`.
    #[must_use]
    pub const fn new(threshold_px: u32) -> Self {
        let clamped = if threshold_px == 0 { 1 } else { threshold_px };
        Self::from_parts(clamped, SwipeState::Idle)
    }

    /// Secondary constructor scaling [`SWIPE_BASE_THRESHOLD_PX`] to physical display density.
    #[must_use]
    pub const fn with_scale(display_scale: DisplayScale) -> Self {
        Self::new(SWIPE_BASE_THRESHOLD_PX.saturating_mul(display_scale.factor()))
    }

    /// Starts tracking a viewport contact at `(x, y)` (latest-finger-wins so a dropped hardware
    /// release can never wedge future viewport gestures).
    pub fn begin(&mut self, id: TouchId, x: u32, y: u32) {
        self.state = SwipeState::Pending { id, x, y };
    }

    /// Advances an active swipe for `id`, emitting a cardinal arrow and re-anchoring whenever the
    /// drag exceeds `threshold_px`.
    pub fn advance(&mut self, id: TouchId, x: u32, y: u32) -> Option<KeyCode> {
        let (active_id, ax, ay) = match self.state {
            SwipeState::Idle => return None,
            SwipeState::Pending { id, x, y } | SwipeState::Swiping { id, x, y } => (id, x, y),
        };
        if active_id != id {
            return None;
        }
        let dx = i64::from(x) - i64::from(ax);
        let dy = i64::from(y) - i64::from(ay);
        let adx = dx.unsigned_abs();
        let ady = dy.unsigned_abs();
        if adx.max(ady) < u64::from(self.threshold_px) {
            return None;
        }
        self.state = SwipeState::Swiping { id, x, y };
        Some(if adx >= ady {
            if dx > 0 {
                KeyCode::ArrowRight
            } else {
                KeyCode::ArrowLeft
            }
        } else if dy > 0 {
            KeyCode::ArrowDown
        } else {
            KeyCode::ArrowUp
        })
    }

    /// Cancels tracking for `id` without emitting a tap (e.g. when dragging into the docked
    /// keyboard panel).
    pub fn cancel(&mut self, id: TouchId) {
        let matches = match self.state {
            SwipeState::Idle => false,
            SwipeState::Pending { id: active, .. } | SwipeState::Swiping { id: active, .. } => {
                active == id
            }
        };
        if matches {
            self.state = SwipeState::Idle;
        }
    }

    /// Clears any active contact regardless of finger ID (e.g. when the viewport resizes on
    /// virtual-keyboard collapse/expand so no in-flight touch emits a stale pre-resize tap).
    pub fn reset(&mut self) {
        self.state = SwipeState::Idle;
    }

    /// Finishes tracking when `id` lifts off the glass, returning `Some((x, y))` for a plain
    /// tap if no swipe was emitted, or `None` after a swipe.
    pub fn finish(&mut self, id: TouchId) -> Option<(u32, u32)> {
        match self.state {
            SwipeState::Pending { id: active, x, y } if active == id => {
                self.state = SwipeState::Idle;
                Some((x, y))
            }
            SwipeState::Swiping { id: active, .. } if active == id => {
                self.state = SwipeState::Idle;
                None
            }
            _ => None,
        }
    }
}

/// Semantic input event fed into [`VirtualKeyboard::handle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtualKeyInput {
    /// Touch contact `id` pressed down at `(x, y)` (emits immediately and arms hold-to-repeat).
    Press {
        id: TouchId,
        x: u32,
        y: u32,
        now_ms: u64,
    },
    /// Stateless pointer click at `(x, y)` (emits immediately with a brief flash, no repeat).
    Click { x: u32, y: u32, now_ms: u64 },
    /// Held touch contact `id` moved to `(x, y)` (switches arrows like a D-pad or cancels hold).
    Move {
        id: TouchId,
        x: u32,
        y: u32,
        now_ms: u64,
    },
    /// Touch contact `id` lifted from the display.
    Release { id: TouchId, now_ms: u64 },
    /// Monotonic timer tick advancing flash expiration and hold-to-repeat deadlines.
    Tick { now_ms: u64 },
}

/// Closed outcome returned by [`VirtualKeyboard::handle`] (no impossible states or naked booleans).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtualKeyOutcome {
    /// Nothing emitted and no visual keyboard change.
    Idle,
    /// Keyboard strip visual state changed (modifier toggle or press highlight cleared).
    Repaint,
    /// Emitted a semantic [`KeyStroke`] without changing keyboard pixels (e.g. key repeat).
    Emit(KeyStroke),
    /// Emitted a semantic [`KeyStroke`] and changed keyboard pixels (highlight or modifier reset).
    EmitAndRepaint(KeyStroke),
}

impl VirtualKeyOutcome {
    /// Semantic [`KeyStroke`] emitted by this step, if any.
    #[must_use]
    pub const fn stroke(self) -> Option<KeyStroke> {
        match self {
            Self::Emit(stroke) | Self::EmitAndRepaint(stroke) => Some(stroke),
            Self::Idle | Self::Repaint => None,
        }
    }

    /// Returns `true` when the keyboard panel pixels changed and should repaint.
    #[must_use]
    pub const fn needs_repaint(self) -> bool {
        matches!(self, Self::Repaint | Self::EmitAndRepaint(_))
    }
}

/// Query target for [`VirtualKeyboard::key_center`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtualKeyQuery {
    /// Character, space, or special key matching [`KeyCode`].
    Key(KeyCode),
    /// Sticky `SHIFT` / Shift-Lock keycap.
    Shift,
    /// Sticky `CTRL` keycap.
    Ctrl,
    /// Sticky `ALT` keycap.
    Alt,
    /// Extended special-character (`SYM` / `ABC`) toggle keycap.
    Symbols,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyKind {
    Char(KeyCap),
    Special { code: KeyCode, label: &'static str },
    Space,
    Shift,
    Ctrl,
    Alt,
    Symbols,
}

impl KeyKind {
    const fn is_special(self) -> bool {
        !matches!(self, Self::Char(_) | Self::Space)
    }

    const fn is_arrow(self) -> bool {
        matches!(
            self,
            Self::Special {
                code: KeyCode::ArrowUp
                    | KeyCode::ArrowDown
                    | KeyCode::ArrowLeft
                    | KeyCode::ArrowRight,
                ..
            }
        )
    }

    const fn is_repeatable(self) -> bool {
        matches!(
            self,
            Self::Space
                | Self::Special {
                    code: KeyCode::Backspace
                        | KeyCode::Delete
                        | KeyCode::ArrowUp
                        | KeyCode::ArrowDown
                        | KeyCode::ArrowLeft
                        | KeyCode::ArrowRight,
                    ..
                }
        )
    }

    fn matches(self, query: VirtualKeyQuery) -> bool {
        match (self, query) {
            (Self::Char(cap), VirtualKeyQuery::Key(KeyCode::Char(want))) => cap == want,
            (Self::Space, VirtualKeyQuery::Key(KeyCode::Char(want))) => want.base() == ' ',
            (Self::Special { code, .. }, VirtualKeyQuery::Key(want)) => code == want,
            (Self::Shift, VirtualKeyQuery::Shift)
            | (Self::Ctrl, VirtualKeyQuery::Ctrl)
            | (Self::Alt, VirtualKeyQuery::Alt)
            | (Self::Symbols, VirtualKeyQuery::Symbols) => true,
            _ => false,
        }
    }

    const fn to_stroke(self, mods: Modifiers) -> Option<KeyStroke> {
        let cap = match self {
            Self::Char(cap) => cap,
            Self::Space => KeyCap::uniform(' '),
            Self::Special { code, .. } => return Some(KeyStroke::new(code, mods, None)),
            Self::Shift | Self::Ctrl | Self::Alt | Self::Symbols => return None,
        };
        let text = if mods.is_plain() {
            Some(cap.resolve(mods.shift()))
        } else {
            None
        };
        Some(KeyStroke::new(KeyCode::Char(cap), mods, text))
    }

    fn label(self, shift: ShiftLatch, layer: VirtualKeyLayer, buf: &mut [u8; 4]) -> &str {
        match self {
            Self::Char(cap) => cap.resolve(shift.is_active()).encode_utf8(buf),
            Self::Special { label, .. } => label,
            Self::Space => "SPACE",
            Self::Shift => "SHIFT",
            Self::Ctrl => "CTRL",
            Self::Alt => "ALT",
            Self::Symbols => match layer {
                VirtualKeyLayer::Symbols => "ABC",
                VirtualKeyLayer::Letters => "SYM",
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowSlot {
    kind: Option<KeyKind>,
    weight: u16,
}

impl RowSlot {
    const fn key(kind: KeyKind, weight: u16) -> Self {
        Self {
            kind: Some(kind),
            weight,
        }
    }

    const fn spacer(weight: u16) -> Self {
        Self { kind: None, weight }
    }

    const fn letter(ch: char) -> Self {
        Self::key(KeyKind::Char(KeyCap::ascii_letter(ch)), 10)
    }

    const fn uniform(ch: char, weight: u16) -> Self {
        Self::key(KeyKind::Char(KeyCap::uniform(ch)), weight)
    }

    const fn cap(base: char, shifted: char, weight: u16) -> Self {
        Self::key(KeyKind::Char(KeyCap::new(base, shifted)), weight)
    }

    const fn special(code: KeyCode, label: &'static str, weight: u16) -> Self {
        Self::key(KeyKind::Special { code, label }, weight)
    }
}

#[derive(Clone, Copy, Debug)]
struct KeyRows([&'static [RowSlot]; ROW_COUNT]);

impl KeyRows {
    const fn new(rows: [&'static [RowSlot]; ROW_COUNT]) -> Self {
        let mut row_idx = 0;
        while row_idx < ROW_COUNT {
            let row = rows[row_idx];
            let mut sum = 0u32;
            let mut slot_idx = 0;
            while slot_idx < row.len() {
                sum += row[slot_idx].weight as u32;
                slot_idx += 1;
            }
            assert!(
                sum == ROW_WEIGHT,
                "virtual keyboard row must sum to ROW_WEIGHT"
            );
            row_idx += 1;
        }
        Self(rows)
    }

    const fn rows(&self) -> &[&'static [RowSlot]; ROW_COUNT] {
        &self.0
    }
}

const US_ROW_0: &[RowSlot] = &[
    RowSlot::special(KeyCode::Escape, "ESC", 16),
    RowSlot::cap('1', '!', 10),
    RowSlot::cap('2', '@', 10),
    RowSlot::cap('3', '#', 10),
    RowSlot::cap('4', '$', 10),
    RowSlot::cap('5', '%', 10),
    RowSlot::cap('6', '^', 10),
    RowSlot::cap('7', '&', 10),
    RowSlot::cap('8', '*', 10),
    RowSlot::cap('9', '(', 10),
    RowSlot::cap('0', ')', 10),
    RowSlot::cap('-', '_', 10),
    RowSlot::cap('=', '+', 10),
    RowSlot::special(KeyCode::Backspace, "BKSP", 20),
];

const US_ROW_1: &[RowSlot] = &[
    RowSlot::special(KeyCode::Tab, "TAB", 16),
    RowSlot::letter('q'),
    RowSlot::letter('w'),
    RowSlot::letter('e'),
    RowSlot::letter('r'),
    RowSlot::letter('t'),
    RowSlot::letter('y'),
    RowSlot::letter('u'),
    RowSlot::letter('i'),
    RowSlot::letter('o'),
    RowSlot::letter('p'),
    RowSlot::cap('[', '{', 10),
    RowSlot::cap(']', '}', 10),
    RowSlot::cap('\\', '|', 20),
];

const US_ROW_2: &[RowSlot] = &[
    RowSlot::spacer(16),
    RowSlot::letter('a'),
    RowSlot::letter('s'),
    RowSlot::letter('d'),
    RowSlot::letter('f'),
    RowSlot::letter('g'),
    RowSlot::letter('h'),
    RowSlot::letter('j'),
    RowSlot::letter('k'),
    RowSlot::letter('l'),
    RowSlot::cap(';', ':', 10),
    RowSlot::cap('\'', '"', 10),
    RowSlot::special(KeyCode::Enter, "ENTER", 30),
];

const US_ROW_3: &[RowSlot] = &[
    RowSlot::key(KeyKind::Shift, 22),
    RowSlot::letter('z'),
    RowSlot::letter('x'),
    RowSlot::letter('c'),
    RowSlot::letter('v'),
    RowSlot::letter('b'),
    RowSlot::letter('n'),
    RowSlot::letter('m'),
    RowSlot::cap(',', '<', 10),
    RowSlot::cap('.', '>', 10),
    RowSlot::cap('/', '?', 10),
    RowSlot::special(KeyCode::ArrowUp, "∧", 17),
    RowSlot::special(KeyCode::Delete, "DEL", 17),
];

const DE_ROW_0: &[RowSlot] = &[
    RowSlot::special(KeyCode::Escape, "ESC", 16),
    RowSlot::cap('1', '!', 10),
    RowSlot::cap('2', '"', 10),
    RowSlot::cap('3', '§', 10),
    RowSlot::cap('4', '$', 10),
    RowSlot::cap('5', '%', 10),
    RowSlot::cap('6', '&', 10),
    RowSlot::cap('7', '/', 10),
    RowSlot::cap('8', '(', 10),
    RowSlot::cap('9', ')', 10),
    RowSlot::cap('0', '=', 10),
    RowSlot::cap('ß', '?', 10),
    RowSlot::special(KeyCode::Backspace, "BKSP", 30),
];

const DE_ROW_1: &[RowSlot] = &[
    RowSlot::special(KeyCode::Tab, "TAB", 16),
    RowSlot::letter('q'),
    RowSlot::letter('w'),
    RowSlot::letter('e'),
    RowSlot::letter('r'),
    RowSlot::letter('t'),
    RowSlot::letter('z'),
    RowSlot::letter('u'),
    RowSlot::letter('i'),
    RowSlot::letter('o'),
    RowSlot::letter('p'),
    RowSlot::cap('ü', 'Ü', 10),
    RowSlot::cap('+', '*', 30),
];

const DE_ROW_2: &[RowSlot] = &[
    RowSlot::spacer(16),
    RowSlot::letter('a'),
    RowSlot::letter('s'),
    RowSlot::letter('d'),
    RowSlot::letter('f'),
    RowSlot::letter('g'),
    RowSlot::letter('h'),
    RowSlot::letter('j'),
    RowSlot::letter('k'),
    RowSlot::letter('l'),
    RowSlot::cap('ö', 'Ö', 10),
    RowSlot::cap('ä', 'Ä', 10),
    RowSlot::cap('#', '\'', 10),
    RowSlot::special(KeyCode::Enter, "ENTER", 20),
];

const DE_ROW_3: &[RowSlot] = &[
    RowSlot::key(KeyKind::Shift, 22),
    RowSlot::letter('y'),
    RowSlot::letter('x'),
    RowSlot::letter('c'),
    RowSlot::letter('v'),
    RowSlot::letter('b'),
    RowSlot::letter('n'),
    RowSlot::letter('m'),
    RowSlot::cap(',', ';', 10),
    RowSlot::cap('.', ':', 10),
    RowSlot::cap('-', '_', 10),
    RowSlot::special(KeyCode::ArrowUp, "∧", 17),
    RowSlot::special(KeyCode::Delete, "DEL", 17),
];

const SYM_ROW_1: &[RowSlot] = &[
    RowSlot::special(KeyCode::Tab, "TAB", 16),
    RowSlot::uniform('@', 10),
    RowSlot::uniform('€', 10),
    RowSlot::uniform('<', 10),
    RowSlot::uniform('>', 10),
    RowSlot::uniform('[', 10),
    RowSlot::uniform(']', 10),
    RowSlot::uniform('{', 10),
    RowSlot::uniform('}', 10),
    RowSlot::uniform('\\', 10),
    RowSlot::uniform('|', 10),
    RowSlot::uniform('~', 10),
    RowSlot::uniform('`', 10),
    RowSlot::cap('^', '°', 20),
];

const SYM_ROW_2: &[RowSlot] = &[
    RowSlot::spacer(16),
    RowSlot::uniform('!', 10),
    RowSlot::uniform('"', 10),
    RowSlot::uniform('§', 10),
    RowSlot::uniform('$', 10),
    RowSlot::uniform('%', 10),
    RowSlot::uniform('&', 10),
    RowSlot::uniform('/', 10),
    RowSlot::uniform('(', 10),
    RowSlot::uniform(')', 10),
    RowSlot::uniform('=', 10),
    RowSlot::uniform('?', 10),
    RowSlot::special(KeyCode::Enter, "ENTER", 30),
];

const SYM_ROW_3: &[RowSlot] = &[
    RowSlot::key(KeyKind::Shift, 22),
    RowSlot::uniform('\'', 10),
    RowSlot::uniform('#', 10),
    RowSlot::uniform('+', 10),
    RowSlot::uniform('*', 10),
    RowSlot::uniform('-', 10),
    RowSlot::uniform('_', 10),
    RowSlot::uniform(';', 10),
    RowSlot::uniform(':', 10),
    RowSlot::cap('²', '³', 10),
    RowSlot::cap('µ', '´', 10),
    RowSlot::special(KeyCode::ArrowUp, "∧", 17),
    RowSlot::special(KeyCode::Delete, "DEL", 17),
];

const BOTTOM_ROW: &[RowSlot] = &[
    RowSlot::key(KeyKind::Ctrl, 16),
    RowSlot::key(KeyKind::Alt, 16),
    RowSlot::key(KeyKind::Symbols, 16),
    RowSlot::key(KeyKind::Space, 57),
    RowSlot::special(KeyCode::ArrowLeft, "‹", 17),
    RowSlot::special(KeyCode::ArrowDown, "∨", 17),
    RowSlot::special(KeyCode::ArrowRight, "›", 17),
];

const US_ROWS: KeyRows = KeyRows::new([US_ROW_0, US_ROW_1, US_ROW_2, US_ROW_3, BOTTOM_ROW]);
const DE_ROWS: KeyRows = KeyRows::new([DE_ROW_0, DE_ROW_1, DE_ROW_2, DE_ROW_3, BOTTOM_ROW]);
const SYM_ROWS: KeyRows = KeyRows::new([US_ROW_0, SYM_ROW_1, SYM_ROW_2, SYM_ROW_3, BOTTOM_ROW]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeyTarget {
    row: u8,
    slot: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PlacedKey {
    target: KeyTarget,
    kind: KeyKind,
    rect: Rect,
}

#[derive(Clone, Copy, Debug)]
struct KeyMetrics {
    gap: u32,
    radius: u32,
}

impl KeyMetrics {
    const fn for_panel(panel: Rect) -> Self {
        if panel.height() >= HIDPI_PANEL_HEIGHT {
            Self {
                gap: HIDPI_KEY_GAP,
                radius: HIDPI_KEY_RADIUS,
            }
        } else {
            Self {
                gap: KEY_GAP,
                radius: KEY_RADIUS,
            }
        }
    }
}

/// Immutable 4-field per-panel pixel grid layout eliminating duplicate geometry math across
/// hit-testing and rendering (`R14`).
#[derive(Clone, Copy, Debug)]
struct KeyGrid {
    panel: Rect,
    inner: Rect,
    row_h: u32,
    metrics: KeyMetrics,
}

impl KeyGrid {
    const fn for_panel(panel: Rect) -> Option<Self> {
        let inner_w = panel.width().saturating_sub(PANEL_PAD_X.saturating_mul(2));
        let inner_h = panel.height().saturating_sub(PANEL_PAD_Y.saturating_mul(2));
        if inner_w == 0 || inner_h == 0 {
            return None;
        }
        let metrics = KeyMetrics::for_panel(panel);
        let gaps_y = metrics
            .gap
            .saturating_mul((ROW_COUNT as u32).saturating_sub(1));
        let usable_h = inner_h.saturating_sub(gaps_y);
        let row_h = usable_h / (ROW_COUNT as u32);
        if row_h == 0 {
            return None;
        }
        let extra_y = usable_h.saturating_sub(row_h.saturating_mul(ROW_COUNT as u32));
        let inner = Rect::new(
            panel.x().saturating_add(PANEL_PAD_X),
            panel
                .y()
                .saturating_add(PANEL_PAD_Y)
                .saturating_add(extra_y / 2),
            inner_w.saturating_add(metrics.gap),
            usable_h,
        );
        Some(Self {
            panel,
            inner,
            row_h,
            metrics,
        })
    }

    const fn font(&self) -> SystemFont {
        if self.row_h >= LARGE_FONT_ROW_HEIGHT {
            SystemFont::scaled(3)
        } else if self.row_h >= MEDIUM_FONT_ROW_HEIGHT {
            SystemFont::scaled(2)
        } else {
            SystemFont::new()
        }
    }

    fn for_each(&self, rows: KeyRows, mut visit: impl FnMut(PlacedKey)) {
        let gap = self.metrics.gap;
        for (row_idx, row) in rows.rows().iter().enumerate() {
            let y = self
                .inner
                .y()
                .saturating_add((row_idx as u32).saturating_mul(self.row_h + gap));
            let mut acc_weight = 0u32;
            for (slot_idx, &slot) in row.iter().enumerate() {
                let start_px = self.inner.width().saturating_mul(acc_weight) / ROW_WEIGHT;
                acc_weight = acc_weight.saturating_add(u32::from(slot.weight));
                let end_px = self.inner.width().saturating_mul(acc_weight) / ROW_WEIGHT;
                if let Some(kind) = slot.kind {
                    let x = self.inner.x().saturating_add(start_px);
                    let w = end_px.saturating_sub(start_px).saturating_sub(gap);
                    visit(PlacedKey {
                        target: KeyTarget {
                            row: row_idx as u8,
                            slot: slot_idx as u8,
                        },
                        kind,
                        rect: Rect::new(x, y, w, self.row_h),
                    });
                }
            }
        }
    }

    fn hit_test(&self, rows: KeyRows, x: u32, y: u32) -> Option<PlacedKey> {
        if !self.panel.contains(x, y) {
            return None;
        }
        let max_slop = PANEL_PAD_X
            .max(PANEL_PAD_Y)
            .max(self.metrics.gap)
            .saturating_add(4);
        let mut best: Option<(PlacedKey, u64)> = None;
        self.for_each(rows, |placed| {
            let Some(dist_sq) = Self::snap_distance_sq(placed.rect, x, y, max_slop) else {
                return;
            };
            if best.is_none_or(|(_, best_dist)| dist_sq < best_dist) {
                best = Some((placed, dist_sq));
            }
        });
        best.map(|(placed, _)| placed)
    }

    const fn snap_distance_sq(rect: Rect, x: u32, y: u32, max_slop: u32) -> Option<u64> {
        if rect.is_empty() {
            return None;
        }
        let dx = if x < rect.x() {
            rect.x() - x
        } else if x >= rect.right() {
            x - rect.right() + 1
        } else {
            0
        };
        let dy = if y < rect.y() {
            rect.y() - y
        } else if y >= rect.bottom() {
            y - rect.bottom() + 1
        } else {
            0
        };
        if dx > max_slop || dy > max_slop {
            return None;
        }
        Some((dx as u64) * (dx as u64) + (dy as u64) * (dy as u64))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum VirtualKeyLayer {
    #[default]
    Letters,
    Symbols,
}

impl VirtualKeyLayer {
    const fn toggle(self) -> Self {
        match self {
            Self::Letters => Self::Symbols,
            Self::Symbols => Self::Letters,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ShiftLatch {
    #[default]
    Off,
    OneShot,
    Locked,
}

impl ShiftLatch {
    const fn is_active(self) -> bool {
        !matches!(self, Self::Off)
    }

    const fn is_locked(self) -> bool {
        matches!(self, Self::Locked)
    }

    const fn next_on_tap(self) -> Self {
        match self {
            Self::Off => Self::OneShot,
            Self::OneShot => Self::Locked,
            Self::Locked => Self::Off,
        }
    }

    const fn after_key_stroke(self) -> Self {
        match self {
            Self::Off | Self::OneShot => Self::Off,
            Self::Locked => Self::Locked,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct StickyModifiers {
    shift: ShiftLatch,
    ctrl: bool,
    alt: bool,
}

impl StickyModifiers {
    const NONE: Self = Self {
        shift: ShiftLatch::Off,
        ctrl: false,
        alt: false,
    };

    const fn as_modifiers(self) -> Modifiers {
        Modifiers::new(self.shift.is_active(), self.ctrl, self.alt, false)
    }

    fn toggle_shift(&mut self) {
        self.shift = self.shift.next_on_tap();
    }

    fn toggle_ctrl(&mut self) {
        self.ctrl = !self.ctrl;
    }

    fn toggle_alt(&mut self) {
        self.alt = !self.alt;
    }

    fn clear_one_shot(&mut self) {
        self.shift = self.shift.after_key_stroke();
        self.ctrl = false;
        self.alt = false;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PressMode {
    Hold(TouchId),
    Click,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeyRepeat {
    next_at_ms: u64,
    stroke: KeyStroke,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeySlot {
    Held {
        id: TouchId,
        target: KeyTarget,
        pressed_at_ms: u64,
        repeat: Option<KeyRepeat>,
    },
    Flashing {
        target: KeyTarget,
        until_ms: u64,
    },
}

impl KeySlot {
    const fn target(self) -> KeyTarget {
        match self {
            Self::Held { target, .. } | Self::Flashing { target, .. } => target,
        }
    }

    const fn matches_held(self, id: TouchId) -> bool {
        matches!(self, Self::Held { id: slot_id, .. } if slot_id.raw() == id.raw())
    }

    const fn is_flashing(self) -> bool {
        matches!(self, Self::Flashing { .. })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PressState {
    slots: [Option<KeySlot>; MAX_ACTIVE_KEYS],
}

impl PressState {
    const EMPTY: Self = Self {
        slots: [None; MAX_ACTIVE_KEYS],
    };

    fn held_target(&self, id: TouchId) -> Option<KeyTarget> {
        self.slots.iter().flatten().find_map(|slot| match *slot {
            KeySlot::Held {
                id: slot_id,
                target,
                ..
            } if slot_id == id => Some(target),
            _ => None,
        })
    }

    fn is_highlighted(&self, target: KeyTarget) -> bool {
        self.slots
            .iter()
            .flatten()
            .any(|slot| slot.target() == target)
    }

    fn is_target_held(&self, target: KeyTarget) -> bool {
        self.slots
            .iter()
            .flatten()
            .any(|slot| matches!(*slot, KeySlot::Held { target: held, .. } if held == target))
    }

    fn insert_slot(&mut self, next: KeySlot) {
        if let Some(empty) = self.slots.iter_mut().find(|slot| slot.is_none()) {
            *empty = Some(next);
            return;
        }
        if let Some(flashing) = self
            .slots
            .iter_mut()
            .find(|slot| slot.is_some_and(KeySlot::is_flashing))
        {
            *flashing = Some(next);
            return;
        }
        self.slots.copy_within(1..MAX_ACTIVE_KEYS, 0);
        self.slots[MAX_ACTIVE_KEYS - 1] = Some(next);
    }

    fn on_press(
        &mut self,
        id: TouchId,
        target: KeyTarget,
        repeat_stroke: Option<KeyStroke>,
        now_ms: u64,
    ) {
        for slot in &mut self.slots {
            if slot.is_some_and(|s| s.matches_held(id) || (s.is_flashing() && s.target() == target))
            {
                *slot = None;
            }
        }
        let repeat = repeat_stroke.map(|stroke| KeyRepeat {
            next_at_ms: now_ms.saturating_add(REPEAT_DELAY_MS),
            stroke,
        });
        self.insert_slot(KeySlot::Held {
            id,
            target,
            pressed_at_ms: now_ms,
            repeat,
        });
    }

    fn on_click(&mut self, target: KeyTarget, now_ms: u64) {
        if self.is_target_held(target) {
            return;
        }
        for slot in &mut self.slots {
            if slot.is_some_and(|s| s.is_flashing() && s.target() == target) {
                *slot = None;
            }
        }
        self.insert_slot(KeySlot::Flashing {
            target,
            until_ms: now_ms.saturating_add(PRESS_FLASH_MS),
        });
    }

    fn clear(&mut self) {
        self.slots = [None; MAX_ACTIVE_KEYS];
    }

    fn clear_contact(&mut self, id: TouchId) {
        for slot in &mut self.slots {
            if slot.is_some_and(|s| s.matches_held(id)) {
                *slot = None;
            }
        }
    }

    fn on_release(&mut self, id: TouchId, now_ms: u64) -> VirtualKeyOutcome {
        let mut released: Option<(KeyTarget, u64)> = None;
        for slot in &mut self.slots {
            if let Some(KeySlot::Held {
                id: slot_id,
                target,
                pressed_at_ms,
                ..
            }) = *slot
            {
                if slot_id == id {
                    *slot = None;
                    released = Some((target, pressed_at_ms));
                    break;
                }
            }
        }
        let Some((target, pressed_at_ms)) = released else {
            return VirtualKeyOutcome::Idle;
        };
        if self.is_highlighted(target) {
            return VirtualKeyOutcome::Idle;
        }
        let min_until = pressed_at_ms.saturating_add(PRESS_FLASH_MS);
        if now_ms < min_until {
            self.insert_slot(KeySlot::Flashing {
                target,
                until_ms: min_until,
            });
            VirtualKeyOutcome::Idle
        } else {
            VirtualKeyOutcome::Repaint
        }
    }

    fn tick(&mut self, now_ms: u64) -> VirtualKeyOutcome {
        let mut expired = false;
        let mut emitted: Option<KeyStroke> = None;
        for slot in &mut self.slots {
            match *slot {
                Some(KeySlot::Flashing { until_ms, .. }) if now_ms >= until_ms => {
                    *slot = None;
                    expired = true;
                }
                Some(KeySlot::Held {
                    id,
                    target,
                    pressed_at_ms,
                    repeat: Some(rep),
                }) if emitted.is_none() && now_ms >= rep.next_at_ms => {
                    *slot = Some(KeySlot::Held {
                        id,
                        target,
                        pressed_at_ms,
                        repeat: Some(KeyRepeat {
                            next_at_ms: now_ms.saturating_add(REPEAT_INTERVAL_MS),
                            stroke: rep.stroke,
                        }),
                    });
                    emitted = Some(rep.stroke);
                }
                _ => {}
            }
        }
        match (emitted, expired) {
            (Some(stroke), true) => VirtualKeyOutcome::EmitAndRepaint(stroke),
            (Some(stroke), false) => VirtualKeyOutcome::Emit(stroke),
            (None, true) => VirtualKeyOutcome::Repaint,
            (None, false) => VirtualKeyOutcome::Idle,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum KeyTone {
    Standard,
    Special,
    Active,
    Locked,
}

#[derive(Clone, Copy, Debug)]
struct KeyPalette {
    fill: Color,
    border: Color,
    ink: Color,
}

impl KeyTone {
    const fn palette(self, theme: DesktopTheme) -> KeyPalette {
        match self {
            Self::Locked => KeyPalette {
                fill: theme.accent,
                border: theme.accent,
                ink: theme.card_bg,
            },
            Self::Active => KeyPalette {
                fill: theme.accent_soft,
                border: theme.accent,
                ink: theme.accent,
            },
            Self::Special => KeyPalette {
                fill: theme.card_subtle_bg,
                border: theme.card_border,
                ink: theme.text_soft,
            },
            Self::Standard => KeyPalette {
                fill: theme.card_bg,
                border: theme.border_soft,
                ink: theme.text,
            },
        }
    }
}

struct KeyCapCanvas<'a, F> {
    fb: &'a mut F,
    radius: u32,
    font: SystemFont,
    theme: DesktopTheme,
}

impl<'a, F: Framebuffer> KeyCapCanvas<'a, F> {
    const fn new(fb: &'a mut F, radius: u32, font: SystemFont, theme: DesktopTheme) -> Self {
        Self {
            fb,
            radius,
            font,
            theme,
        }
    }

    fn paint(&mut self, rect: Rect, tone: KeyTone, label: &str) {
        let palette = tone.palette(self.theme);
        RoundedBox::new(rect, self.radius, palette.fill).draw(self.fb);
        RoundedOutline::new(rect, self.radius, palette.border).draw(self.fb);

        let tw = self.font.measure_width(label);
        let th = self.font.line_height();
        let tx = rect.x().saturating_add(rect.width().saturating_sub(tw) / 2);
        let ty = rect
            .y()
            .saturating_add(rect.height().saturating_sub(th) / 2);
        self.font.paint_text(self.fb, tx, ty, label, palette.ink);
    }
}

/// Cohesive 4-field on-screen virtual keyboard (`layout`, `layer`, sticky `SHIFT`/`CTRL`/`ALT`
/// with double-tap Shift-Lock, and immediate press highlight + hold-to-repeat).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtualKeyboard {
    layout: VirtualKeyboardLayout,
    layer: VirtualKeyLayer,
    modifiers: StickyModifiers,
    press: PressState,
}

impl VirtualKeyboard {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(layout: VirtualKeyboardLayout) -> Self {
        Self {
            layout,
            layer: VirtualKeyLayer::Letters,
            modifiers: StickyModifiers::NONE,
            press: PressState::EMPTY,
        }
    }

    /// Switches the active layout, returning `true` when the layout changed.
    pub fn set_layout(&mut self, layout: VirtualKeyboardLayout) -> bool {
        if self.layout == layout {
            return false;
        }
        self.layout = layout;
        self.layer = VirtualKeyLayer::Letters;
        self.press.clear();
        true
    }

    /// Clears all active touch highlights and hold-to-repeat timers (e.g. when collapsing the
    /// docked keyboard so no held key can continue repeating while hidden).
    pub fn clear_active_presses(&mut self) {
        self.press.clear();
    }

    /// Processes a touch/pointer or timer [`VirtualKeyInput`] inside `panel`.
    pub fn handle(&mut self, panel: Rect, input: VirtualKeyInput) -> VirtualKeyOutcome {
        match input {
            VirtualKeyInput::Press { id, x, y, now_ms } => {
                self.activate_at(panel, x, y, now_ms, PressMode::Hold(id))
            }
            VirtualKeyInput::Click { x, y, now_ms } => {
                self.activate_at(panel, x, y, now_ms, PressMode::Click)
            }
            VirtualKeyInput::Move { id, x, y, now_ms } => {
                let Some(held) = self.press.held_target(id) else {
                    return VirtualKeyOutcome::Idle;
                };
                let hit =
                    KeyGrid::for_panel(panel).and_then(|grid| grid.hit_test(self.rows(), x, y));
                if let Some(placed) = hit {
                    if placed.target == held {
                        return VirtualKeyOutcome::Idle;
                    }
                    if placed.kind.is_arrow() && self.kind_at(held).is_some_and(KeyKind::is_arrow) {
                        return self.activate_placed(placed, now_ms, PressMode::Hold(id));
                    }
                }
                self.press.on_release(id, now_ms)
            }
            VirtualKeyInput::Release { id, now_ms } => self.press.on_release(id, now_ms),
            VirtualKeyInput::Tick { now_ms } => self.press.tick(now_ms),
        }
    }

    /// Computes the minimal pixel rectangle inside `panel` that visually changed between `prev`
    /// and `self` (changed keycap union on highlight changes, full `panel` on layout/layer or
    /// sticky-modifier changes, `None` when pixels are identical).
    #[must_use]
    pub fn dirty_region(&self, panel: Rect, prev: Self) -> Option<Rect> {
        if panel.is_empty() {
            return None;
        }
        if self.layout != prev.layout
            || self.layer != prev.layer
            || self.modifiers != prev.modifiers
        {
            return Some(panel);
        }
        if self.press == prev.press {
            return None;
        }
        let grid = KeyGrid::for_panel(panel)?;
        let mut dirty: Option<Rect> = None;
        grid.for_each(self.rows(), |placed| {
            if self.press.is_highlighted(placed.target) != prev.press.is_highlighted(placed.target)
            {
                dirty = Some(match dirty {
                    Some(existing) => existing.union(placed.rect),
                    None => placed.rect,
                });
            }
        });
        dirty
    }

    /// Renders the docked virtual keyboard into `panel` on `fb` using `theme`.
    pub fn draw_into<F: Framebuffer>(&self, fb: &mut F, panel: Rect, theme: DesktopTheme) {
        self.draw_rect_into(fb, panel, panel, theme);
    }

    /// Renders only the subset of `panel` intersecting `dirty` on `fb` using `theme`, producing
    /// pixels bit-for-bit identical to [`Self::draw_into`] inside `dirty`.
    pub fn draw_rect_into<F: Framebuffer>(
        &self,
        fb: &mut F,
        panel: Rect,
        dirty: Rect,
        theme: DesktopTheme,
    ) {
        let clip = panel.intersect(dirty);
        if clip.is_empty() {
            return;
        }
        let mut clipped = ClippedFramebuffer::new(fb, clip);
        clipped.fill_rect(clip, theme.card_chrome_bg);
        if clip.y() == panel.y() {
            clipped.fill_rect(
                Rect::new(clip.x(), panel.y(), clip.width(), 1),
                theme.card_border,
            );
        }
        let Some(grid) = KeyGrid::for_panel(panel) else {
            return;
        };
        let mut canvas = KeyCapCanvas::new(&mut clipped, grid.metrics.radius, grid.font(), theme);
        let shift = self.modifiers.shift;
        let layer = self.layer;
        let mut char_buf = [0u8; 4];

        grid.for_each(self.rows(), |placed| {
            if !placed.rect.intersect(clip).is_empty() {
                let label = placed.kind.label(shift, layer, &mut char_buf);
                canvas.paint(placed.rect, self.key_tone(placed), label);
            }
        });
    }

    /// Returns the pixel center of the first keycap matching `query` inside `panel`.
    #[must_use]
    pub fn key_center(&self, panel: Rect, query: VirtualKeyQuery) -> Option<(u32, u32)> {
        let grid = KeyGrid::for_panel(panel)?;
        let mut found = None;
        grid.for_each(self.rows(), |placed| {
            if found.is_none() && placed.kind.matches(query) {
                found = Some((
                    placed.rect.x() + placed.rect.width() / 2,
                    placed.rect.y() + placed.rect.height() / 2,
                ));
            }
        });
        found
    }

    const fn rows(&self) -> KeyRows {
        match self.layer {
            VirtualKeyLayer::Symbols => SYM_ROWS,
            VirtualKeyLayer::Letters => match self.layout {
                VirtualKeyboardLayout::UsQwerty => US_ROWS,
                VirtualKeyboardLayout::DeQwertz => DE_ROWS,
            },
        }
    }

    fn kind_at(&self, target: KeyTarget) -> Option<KeyKind> {
        self.rows()
            .rows()
            .get(usize::from(target.row))?
            .get(usize::from(target.slot))?
            .kind
    }

    fn activate_at(
        &mut self,
        panel: Rect,
        x: u32,
        y: u32,
        now_ms: u64,
        mode: PressMode,
    ) -> VirtualKeyOutcome {
        let Some(grid) = KeyGrid::for_panel(panel) else {
            return VirtualKeyOutcome::Idle;
        };
        let Some(placed) = grid.hit_test(self.rows(), x, y) else {
            return VirtualKeyOutcome::Idle;
        };
        self.activate_placed(placed, now_ms, mode)
    }

    fn activate_placed(
        &mut self,
        placed: PlacedKey,
        now_ms: u64,
        mode: PressMode,
    ) -> VirtualKeyOutcome {
        match placed.kind {
            KeyKind::Shift | KeyKind::Ctrl | KeyKind::Alt => {
                match placed.kind {
                    KeyKind::Shift => self.modifiers.toggle_shift(),
                    KeyKind::Ctrl => self.modifiers.toggle_ctrl(),
                    KeyKind::Alt => self.modifiers.toggle_alt(),
                    _ => {}
                }
                if let PressMode::Hold(id) = mode {
                    self.press.clear_contact(id);
                }
                VirtualKeyOutcome::Repaint
            }
            KeyKind::Symbols => {
                self.layer = self.layer.toggle();
                self.press.clear();
                VirtualKeyOutcome::Repaint
            }
            KeyKind::Char(_) | KeyKind::Space | KeyKind::Special { .. } => {
                let Some(stroke) = placed.kind.to_stroke(self.modifiers.as_modifiers()) else {
                    return VirtualKeyOutcome::Idle;
                };
                self.modifiers.clear_one_shot();
                match mode {
                    PressMode::Hold(id) => {
                        let repeat = (placed.kind.is_repeatable() && stroke.modifiers().is_plain())
                            .then_some(stroke);
                        self.press.on_press(id, placed.target, repeat, now_ms);
                    }
                    PressMode::Click => self.press.on_click(placed.target, now_ms),
                }
                VirtualKeyOutcome::EmitAndRepaint(stroke)
            }
        }
    }

    fn key_tone(&self, placed: PlacedKey) -> KeyTone {
        if matches!(placed.kind, KeyKind::Shift) && self.modifiers.shift.is_locked() {
            return KeyTone::Locked;
        }
        let toggled = match placed.kind {
            KeyKind::Shift => self.modifiers.shift.is_active(),
            KeyKind::Ctrl => self.modifiers.ctrl,
            KeyKind::Alt => self.modifiers.alt,
            KeyKind::Symbols => matches!(self.layer, VirtualKeyLayer::Symbols),
            KeyKind::Char(_) | KeyKind::Space | KeyKind::Special { .. } => false,
        };
        if toggled || self.press.is_highlighted(placed.target) {
            KeyTone::Active
        } else if placed.kind.is_special() {
            KeyTone::Special
        } else {
            KeyTone::Standard
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::FakeFramebuffer;
    use crate::theme::ThemeMode;

    fn click(kbd: &mut VirtualKeyboard, panel: Rect, x: u32, y: u32) -> VirtualKeyOutcome {
        kbd.handle(panel, VirtualKeyInput::Click { x, y, now_ms: 0 })
    }

    #[test]
    fn dock_partitions_screen_cleanly_across_resolutions() {
        for height in [240u32, 480, 600, 768, 800, 1080, 1440, 2160] {
            let dock = KeyboardDock::for_screen(1280, height);
            assert_eq!(dock.panel_height() + dock.viewport_height(), height);
            assert!(dock.viewport_height() >= height / 2);
            assert!(dock.panel_height() > 0);
        }
        let sp3 = KeyboardDock::for_screen(2160, 1440);
        assert_eq!(sp3.panel_height(), 547);
        assert_eq!(sp3.viewport_height(), 893);
        let uhd = KeyboardDock::for_screen(3840, 2160);
        assert_eq!(uhd.panel_height(), MAX_PANEL_HEIGHT);
        assert_eq!(uhd.viewport_height(), 1600);
    }

    #[test]
    fn click_emits_typed_chars_and_one_shot_sticky_shift_ctrl_and_alt() {
        let panel = KeyboardDock::for_screen(1024, 768).panel();
        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::UsQwerty);

        let (ax, ay) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('a'))),
            )
            .unwrap();
        assert_eq!(
            click(&mut kbd, panel, ax, ay),
            VirtualKeyOutcome::EmitAndRepaint(KeyStroke::new(
                KeyCode::Char(KeyCap::ascii_letter('a')),
                Modifiers::NONE,
                Some('a'),
            ))
        );

        let (sx, sy) = kbd.key_center(panel, VirtualKeyQuery::Shift).unwrap();
        assert_eq!(click(&mut kbd, panel, sx, sy), VirtualKeyOutcome::Repaint);
        assert_eq!(
            click(&mut kbd, panel, ax, ay),
            VirtualKeyOutcome::EmitAndRepaint(KeyStroke::new(
                KeyCode::Char(KeyCap::ascii_letter('a')),
                Modifiers::SHIFT,
                Some('A'),
            ))
        );
        // One-shot SHIFT automatically clears for the following letter.
        assert_eq!(
            click(&mut kbd, panel, ax, ay).stroke().unwrap().text(),
            Some('a')
        );

        let (alt_x, alt_y) = kbd.key_center(panel, VirtualKeyQuery::Alt).unwrap();
        let (sp_x, sp_y) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::uniform(' '))),
            )
            .unwrap();
        assert_eq!(
            click(&mut kbd, panel, alt_x, alt_y),
            VirtualKeyOutcome::Repaint
        );
        let stroke = click(&mut kbd, panel, sp_x, sp_y).stroke().unwrap();
        assert!(stroke.is_alt_symbol(' '));

        // Chaining CTRL + ALT + P emits both modifiers and clears them together.
        let (cx, cy) = kbd.key_center(panel, VirtualKeyQuery::Ctrl).unwrap();
        let (px, py) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('p'))),
            )
            .unwrap();
        assert_eq!(click(&mut kbd, panel, cx, cy), VirtualKeyOutcome::Repaint);
        assert_eq!(
            click(&mut kbd, panel, alt_x, alt_y),
            VirtualKeyOutcome::Repaint
        );
        let power = click(&mut kbd, panel, px, py).stroke().unwrap();
        assert_eq!(power.modifiers(), Modifiers::new(false, true, true, false));
        assert_eq!(power.text(), None);
        assert_eq!(
            click(&mut kbd, panel, px, py).stroke().unwrap().modifiers(),
            Modifiers::NONE
        );
    }

    #[test]
    fn de_qwertz_exposes_umlauts_escape_and_layout_independent_alt_question() {
        let panel = KeyboardDock::for_screen(1280, 800).panel();
        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::DeQwertz);

        let (ux, uy) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::new('ü', 'Ü'))),
            )
            .unwrap();
        assert_eq!(
            click(&mut kbd, panel, ux, uy).stroke(),
            Some(KeyStroke::new(
                KeyCode::Char(KeyCap::new('ü', 'Ü')),
                Modifiers::NONE,
                Some('ü'),
            ))
        );

        let (alt_x, alt_y) = kbd.key_center(panel, VirtualKeyQuery::Alt).unwrap();
        let (sz_x, sz_y) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::new('ß', '?'))),
            )
            .unwrap();
        assert_eq!(
            click(&mut kbd, panel, alt_x, alt_y),
            VirtualKeyOutcome::Repaint
        );
        assert!(click(&mut kbd, panel, sz_x, sz_y)
            .stroke()
            .unwrap()
            .is_alt_symbol('?'));

        let (esc_x, esc_y) = kbd
            .key_center(panel, VirtualKeyQuery::Key(KeyCode::Escape))
            .unwrap();
        assert_eq!(
            click(&mut kbd, panel, esc_x, esc_y).stroke(),
            Some(KeyStroke::plain(KeyCode::Escape))
        );
    }

    #[test]
    fn renders_distinct_deterministic_pixels_across_modifiers_and_layouts() {
        let mut fb1 = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        let mut fb2 = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        let panel = KeyboardDock::for_screen(320, 240).panel();
        let light = DesktopTheme::for_mode(ThemeMode::Light);

        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::UsQwerty);
        kbd.draw_into(&mut fb1, panel, light);
        let base_sum = fb1.checksum();

        let (sx, sy) = kbd.key_center(panel, VirtualKeyQuery::Shift).unwrap();
        let _ = click(&mut kbd, panel, sx, sy);
        kbd.draw_into(&mut fb2, panel, light);
        assert_ne!(base_sum, fb2.checksum());

        let mut fb3 = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        assert!(kbd.set_layout(VirtualKeyboardLayout::DeQwertz));
        kbd.draw_into(&mut fb3, panel, light);
        assert_ne!(fb2.checksum(), fb3.checksum());
    }

    #[test]
    fn letter_columns_align_vertically_with_bottom_left_ctrl_and_home_row_spacer() {
        let us_pairs = [
            ('q', 'a'),
            ('w', 's'),
            ('e', 'd'),
            ('r', 'f'),
            ('t', 'g'),
            ('y', 'h'),
            ('u', 'j'),
            ('i', 'k'),
            ('o', 'l'),
        ];
        let de_pairs = [
            ('q', 'a'),
            ('w', 's'),
            ('e', 'd'),
            ('r', 'f'),
            ('t', 'g'),
            ('z', 'h'),
            ('u', 'j'),
            ('i', 'k'),
            ('o', 'l'),
        ];

        for (w, h) in [(1024u32, 600u32), (1280, 800), (2160, 1440)] {
            let panel = KeyboardDock::for_screen(w, h).panel();
            for (layout, pairs) in [
                (VirtualKeyboardLayout::UsQwerty, us_pairs),
                (VirtualKeyboardLayout::DeQwertz, de_pairs),
            ] {
                let mut kbd = VirtualKeyboard::new(layout);
                for (upper, lower) in pairs {
                    let (ux, uy) = kbd
                        .key_center(
                            panel,
                            VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter(upper))),
                        )
                        .unwrap();
                    let (lx, ly) = kbd
                        .key_center(
                            panel,
                            VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter(lower))),
                        )
                        .unwrap();
                    assert_eq!(ux, lx);
                    assert!(uy < ly);
                }

                // CTRL sits bottom-left next to ALT, below SHIFT; home row left indent is empty.
                let (ctrl_x, ctrl_y) = kbd.key_center(panel, VirtualKeyQuery::Ctrl).unwrap();
                let (alt_x, alt_y) = kbd.key_center(panel, VirtualKeyQuery::Alt).unwrap();
                let (_, shift_y) = kbd.key_center(panel, VirtualKeyQuery::Shift).unwrap();
                let (tab_x, _) = kbd
                    .key_center(panel, VirtualKeyQuery::Key(KeyCode::Tab))
                    .unwrap();
                let (_, a_y) = kbd
                    .key_center(
                        panel,
                        VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('a'))),
                    )
                    .unwrap();
                assert_eq!(ctrl_y, alt_y);
                assert!(ctrl_x < alt_x);
                assert!(shift_y < ctrl_y);
                assert_eq!(click(&mut kbd, panel, tab_x, a_y), VirtualKeyOutcome::Idle);

                let (up_x, up_y) = kbd
                    .key_center(panel, VirtualKeyQuery::Key(KeyCode::ArrowUp))
                    .unwrap();
                let (dn_x, dn_y) = kbd
                    .key_center(panel, VirtualKeyQuery::Key(KeyCode::ArrowDown))
                    .unwrap();
                assert_eq!(up_x, dn_x);
                assert!(up_y < dn_y);
            }
        }
    }

    #[test]
    fn inter_key_gaps_and_outer_padding_snap_to_nearest_key() {
        let panel = KeyboardDock::for_screen(2160, 1440).panel();
        let grid = KeyGrid::for_panel(panel).unwrap();
        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::DeQwertz);

        let mut q_rect = None;
        let mut w_rect = None;
        let mut a_rect = None;
        grid.for_each(kbd.rows(), |placed| match placed.kind {
            KeyKind::Char(cap) if cap == KeyCap::ascii_letter('q') => q_rect = Some(placed.rect),
            KeyKind::Char(cap) if cap == KeyCap::ascii_letter('w') => w_rect = Some(placed.rect),
            KeyKind::Char(cap) if cap == KeyCap::ascii_letter('a') => a_rect = Some(placed.rect),
            _ => {}
        });
        let (q, w, a) = (q_rect.unwrap(), w_rect.unwrap(), a_rect.unwrap());

        assert!(q.right() < w.x());
        let gap_y = q.y() + q.height() / 2;
        assert_eq!(
            click(&mut kbd, panel, q.right(), gap_y)
                .stroke()
                .unwrap()
                .text(),
            Some('q')
        );
        assert_eq!(
            click(&mut kbd, panel, w.x() - 1, gap_y)
                .stroke()
                .unwrap()
                .text(),
            Some('w')
        );

        assert!(q.bottom() < a.y());
        let gap_x = q.x() + q.width() / 2;
        assert_eq!(
            click(&mut kbd, panel, gap_x, q.bottom())
                .stroke()
                .unwrap()
                .text(),
            Some('q')
        );
        assert_eq!(
            click(&mut kbd, panel, gap_x, a.y() - 1)
                .stroke()
                .unwrap()
                .text(),
            Some('a')
        );

        assert_eq!(
            click(&mut kbd, panel, panel.x(), panel.y()).stroke(),
            Some(KeyStroke::plain(KeyCode::Escape))
        );
        assert_eq!(
            click(&mut kbd, panel, panel.right() - 1, panel.bottom() - 1).stroke(),
            Some(KeyStroke::plain(KeyCode::ArrowRight))
        );
    }

    #[test]
    fn press_emits_immediately_highlights_briefly_and_repeats_only_repeatable_keys() {
        let light = DesktopTheme::for_mode(ThemeMode::Light);
        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::DeQwertz);

        // 1. Quick tap on 'a' emits immediately (no Tip Up), highlights, and clears after flash.
        let small = KeyboardDock::for_screen(320, 240).panel();
        let mut fb_idle = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        kbd.draw_into(&mut fb_idle, small, light);
        let idle_sum = fb_idle.checksum();

        let (ax, ay) = kbd
            .key_center(
                small,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('a'))),
            )
            .unwrap();
        assert_eq!(
            kbd.handle(
                small,
                VirtualKeyInput::Press {
                    id: TouchId::PRIMARY,
                    x: ax,
                    y: ay,
                    now_ms: 1000
                }
            ),
            VirtualKeyOutcome::EmitAndRepaint(KeyStroke::new(
                KeyCode::Char(KeyCap::ascii_letter('a')),
                Modifiers::NONE,
                Some('a'),
            ))
        );

        let mut fb_pressed = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        kbd.draw_into(&mut fb_pressed, small, light);
        assert_ne!(idle_sum, fb_pressed.checksum());

        // Letters do not repeat even when held past REPEAT_DELAY_MS.
        assert_eq!(
            kbd.handle(small, VirtualKeyInput::Tick { now_ms: 1500 }),
            VirtualKeyOutcome::Idle
        );
        // Quick lift at +40ms preserves minimum flash until 1000 + PRESS_FLASH_MS.
        assert_eq!(
            kbd.handle(
                small,
                VirtualKeyInput::Release {
                    id: TouchId::PRIMARY,
                    now_ms: 1040
                }
            ),
            VirtualKeyOutcome::Idle
        );
        assert_eq!(
            kbd.handle(small, VirtualKeyInput::Tick { now_ms: 1100 }),
            VirtualKeyOutcome::Idle
        );
        assert_eq!(
            kbd.handle(small, VirtualKeyInput::Tick { now_ms: 1110 }),
            VirtualKeyOutcome::Repaint
        );

        let mut fb_after = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        kbd.draw_into(&mut fb_after, small, light);
        assert_eq!(idle_sum, fb_after.checksum());

        // 2. Holding Backspace repeats after REPEAT_DELAY_MS every REPEAT_INTERVAL_MS until slide/release.
        let panel = KeyboardDock::for_screen(1280, 800).panel();
        let (bx, by) = kbd
            .key_center(panel, VirtualKeyQuery::Key(KeyCode::Backspace))
            .unwrap();
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Press {
                    id: TouchId::PRIMARY,
                    x: bx,
                    y: by,
                    now_ms: 2000
                }
            ),
            VirtualKeyOutcome::EmitAndRepaint(KeyStroke::plain(KeyCode::Backspace))
        );
        assert_eq!(
            kbd.handle(panel, VirtualKeyInput::Tick { now_ms: 2390 }),
            VirtualKeyOutcome::Idle
        );
        assert_eq!(
            kbd.handle(panel, VirtualKeyInput::Tick { now_ms: 2400 }),
            VirtualKeyOutcome::Emit(KeyStroke::plain(KeyCode::Backspace))
        );
        assert_eq!(
            kbd.handle(panel, VirtualKeyInput::Tick { now_ms: 2460 }),
            VirtualKeyOutcome::Idle
        );
        assert_eq!(
            kbd.handle(panel, VirtualKeyInput::Tick { now_ms: 2470 }),
            VirtualKeyOutcome::Emit(KeyStroke::plain(KeyCode::Backspace))
        );
        let (qx, qy) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('q'))),
            )
            .unwrap();
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Move {
                    id: TouchId::PRIMARY,
                    x: qx,
                    y: qy,
                    now_ms: 2500
                }
            ),
            VirtualKeyOutcome::Repaint
        );
        assert_eq!(
            kbd.handle(panel, VirtualKeyInput::Tick { now_ms: 3000 }),
            VirtualKeyOutcome::Idle
        );

        // 3. Holding ArrowLeft repeats cleanly and stops on release.
        let (lx, ly) = kbd
            .key_center(panel, VirtualKeyQuery::Key(KeyCode::ArrowLeft))
            .unwrap();
        let _ = kbd.handle(
            panel,
            VirtualKeyInput::Press {
                id: TouchId::PRIMARY,
                x: lx,
                y: ly,
                now_ms: 4000,
            },
        );
        assert_eq!(
            kbd.handle(panel, VirtualKeyInput::Tick { now_ms: 4400 }),
            VirtualKeyOutcome::Emit(KeyStroke::plain(KeyCode::ArrowLeft))
        );
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Release {
                    id: TouchId::PRIMARY,
                    now_ms: 4450
                }
            ),
            VirtualKeyOutcome::Repaint
        );
        assert_eq!(
            kbd.handle(panel, VirtualKeyInput::Tick { now_ms: 4600 }),
            VirtualKeyOutcome::Idle
        );
    }

    #[test]
    fn double_tap_shift_locks_uppercase_without_capslock_and_sym_exposes_special_chars() {
        let panel = KeyboardDock::for_screen(1280, 800).panel();
        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::DeQwertz);

        let (sx, sy) = kbd.key_center(panel, VirtualKeyQuery::Shift).unwrap();
        let (hx, hy) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('h'))),
            )
            .unwrap();
        let (ix, iy) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('i'))),
            )
            .unwrap();

        // Double-tap SHIFT locks uppercase across multiple letters; 3rd tap unlocks.
        assert_eq!(click(&mut kbd, panel, sx, sy), VirtualKeyOutcome::Repaint);
        assert_eq!(click(&mut kbd, panel, sx, sy), VirtualKeyOutcome::Repaint);
        assert_eq!(
            click(&mut kbd, panel, hx, hy).stroke().unwrap().text(),
            Some('H')
        );
        assert_eq!(
            click(&mut kbd, panel, ix, iy).stroke().unwrap().text(),
            Some('I')
        );
        assert_eq!(click(&mut kbd, panel, sx, sy), VirtualKeyOutcome::Repaint);
        assert_eq!(
            click(&mut kbd, panel, hx, hy).stroke().unwrap().text(),
            Some('h')
        );

        // SYM key exposes extended special characters without AltGr; tapping again restores letters.
        let (sym_x, sym_y) = kbd.key_center(panel, VirtualKeyQuery::Symbols).unwrap();
        assert_eq!(
            click(&mut kbd, panel, sym_x, sym_y),
            VirtualKeyOutcome::Repaint
        );
        for sym in ['@', '€', '<', '>', '[', ']', '{', '}', '\\', '|', '~'] {
            let (tx, ty) = kbd
                .key_center(
                    panel,
                    VirtualKeyQuery::Key(KeyCode::Char(KeyCap::uniform(sym))),
                )
                .unwrap();
            assert_eq!(
                click(&mut kbd, panel, tx, ty).stroke().unwrap().text(),
                Some(sym)
            );
        }
        assert_eq!(
            click(&mut kbd, panel, sym_x, sym_y),
            VirtualKeyOutcome::Repaint
        );
        assert_eq!(
            click(&mut kbd, panel, hx, hy).stroke().unwrap().text(),
            Some('h')
        );
    }

    #[test]
    fn sliding_between_arrow_keys_switches_direction_without_affecting_letter_keys() {
        let panel = KeyboardDock::for_screen(2160, 1440).panel();
        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::DeQwertz);

        let (lx, ly) = kbd
            .key_center(panel, VirtualKeyQuery::Key(KeyCode::ArrowLeft))
            .unwrap();
        let (ux, uy) = kbd
            .key_center(panel, VirtualKeyQuery::Key(KeyCode::ArrowUp))
            .unwrap();
        let (dx, dy) = kbd
            .key_center(panel, VirtualKeyQuery::Key(KeyCode::ArrowDown))
            .unwrap();
        let (sx, sy) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::uniform(' '))),
            )
            .unwrap();

        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Press {
                    id: TouchId::PRIMARY,
                    x: lx,
                    y: ly,
                    now_ms: 100
                }
            ),
            VirtualKeyOutcome::EmitAndRepaint(KeyStroke::plain(KeyCode::ArrowLeft))
        );
        // Sliding from ArrowLeft -> ArrowUp -> ArrowDown emits immediately like a D-pad.
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Move {
                    id: TouchId::PRIMARY,
                    x: ux,
                    y: uy,
                    now_ms: 130
                }
            ),
            VirtualKeyOutcome::EmitAndRepaint(KeyStroke::plain(KeyCode::ArrowUp))
        );
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Move {
                    id: TouchId::PRIMARY,
                    x: dx,
                    y: dy,
                    now_ms: 160
                }
            ),
            VirtualKeyOutcome::EmitAndRepaint(KeyStroke::plain(KeyCode::ArrowDown))
        );
        // Sliding off arrows onto Space cancels instead of typing Space.
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Move {
                    id: TouchId::PRIMARY,
                    x: sx,
                    y: sy,
                    now_ms: 350
                }
            ),
            VirtualKeyOutcome::Repaint
        );

        // Sliding across letter keys ('a' -> 's') must NEVER emit stray letters.
        let (ax, ay) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('a'))),
            )
            .unwrap();
        let (kx, ky) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('s'))),
            )
            .unwrap();
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Press {
                    id: TouchId::PRIMARY,
                    x: ax,
                    y: ay,
                    now_ms: 500
                }
            )
            .stroke()
            .and_then(KeyStroke::text),
            Some('a')
        );
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Move {
                    id: TouchId::PRIMARY,
                    x: kx,
                    y: ky,
                    now_ms: 700
                }
            ),
            VirtualKeyOutcome::Repaint
        );
    }

    #[test]
    fn dirty_region_partial_redraw_matches_full_draw_bit_for_bit() {
        let light = DesktopTheme::for_mode(ThemeMode::Light);
        let panel = KeyboardDock::for_screen(320, 240).panel();
        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::DeQwertz);

        let mut inc_fb = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        let mut full_fb = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        kbd.draw_into(&mut inc_fb, panel, light);

        let (lx, ly) = kbd
            .key_center(panel, VirtualKeyQuery::Key(KeyCode::ArrowLeft))
            .unwrap();
        let (dx, dy) = kbd
            .key_center(panel, VirtualKeyQuery::Key(KeyCode::ArrowDown))
            .unwrap();

        // 1. Press ArrowLeft -> dirty rect is strictly one keycap (much smaller than panel).
        let before = kbd;
        let _ = kbd.handle(
            panel,
            VirtualKeyInput::Press {
                id: TouchId::PRIMARY,
                x: lx,
                y: ly,
                now_ms: 100,
            },
        );
        let dirty1 = kbd.dirty_region(panel, before).expect("single key dirty");
        assert!(dirty1.width() < panel.width() / 4);
        assert!(dirty1.height() < panel.height() / 3);
        kbd.draw_rect_into(&mut inc_fb, panel, dirty1, light);
        kbd.draw_into(&mut full_fb, panel, light);
        assert_eq!(inc_fb.checksum(), full_fb.checksum());

        // 2. Slide ArrowLeft -> ArrowDown -> dirty rect covers both keys and matches full draw.
        let before = kbd;
        let _ = kbd.handle(
            panel,
            VirtualKeyInput::Move {
                id: TouchId::PRIMARY,
                x: dx,
                y: dy,
                now_ms: 140,
            },
        );
        let dirty2 = kbd.dirty_region(panel, before).expect("pair key dirty");
        assert!(dirty2.width() < panel.width() / 2);
        kbd.draw_rect_into(&mut inc_fb, panel, dirty2, light);
        kbd.draw_into(&mut full_fb, panel, light);
        assert_eq!(inc_fb.checksum(), full_fb.checksum());

        // 3. Release after flash window -> dirty rect clears ArrowDown and matches full draw.
        let before = kbd;
        let _ = kbd.handle(
            panel,
            VirtualKeyInput::Release {
                id: TouchId::PRIMARY,
                now_ms: 300,
            },
        );
        let dirty3 = kbd.dirty_region(panel, before).expect("release key dirty");
        kbd.draw_rect_into(&mut inc_fb, panel, dirty3, light);
        kbd.draw_into(&mut full_fb, panel, light);
        assert_eq!(inc_fb.checksum(), full_fb.checksum());
    }

    #[test]
    fn multi_touch_tracks_independent_contacts_without_cross_cancellation() {
        let light = DesktopTheme::for_mode(ThemeMode::Light);
        let panel = KeyboardDock::for_screen(320, 240).panel();
        let mut kbd = VirtualKeyboard::new(VirtualKeyboardLayout::DeQwertz);
        let mut inc_fb = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        let mut full_fb = FakeFramebuffer::<{ 320 * 240 }>::new(320, 240).unwrap();
        kbd.draw_into(&mut inc_fb, panel, light);

        let f1 = TouchId::new(1);
        let f2 = TouchId::new(2);
        let (ax, ay) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('a'))),
            )
            .unwrap();
        let (wx, wy) = kbd
            .key_center(
                panel,
                VirtualKeyQuery::Key(KeyCode::Char(KeyCap::ascii_letter('w'))),
            )
            .unwrap();

        // Finger 1 holds 'a', Finger 2 presses 'w' simultaneously -> both highlight independently.
        let before = kbd;
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Press {
                    id: f1,
                    x: ax,
                    y: ay,
                    now_ms: 100
                }
            )
            .stroke()
            .and_then(KeyStroke::text),
            Some('a')
        );
        if let Some(d) = kbd.dirty_region(panel, before) {
            kbd.draw_rect_into(&mut inc_fb, panel, d, light);
        }

        let before = kbd;
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Press {
                    id: f2,
                    x: wx,
                    y: wy,
                    now_ms: 120
                }
            )
            .stroke()
            .and_then(KeyStroke::text),
            Some('w')
        );
        let d = kbd.dirty_region(panel, before).expect("second key dirty");
        kbd.draw_rect_into(&mut inc_fb, panel, d, light);
        kbd.draw_into(&mut full_fb, panel, light);
        assert_eq!(inc_fb.checksum(), full_fb.checksum());

        // Lifting Finger 1 clears ONLY 'a', keeping Finger 2's 'w' highlighted!
        let before = kbd;
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Release {
                    id: f1,
                    now_ms: 300
                }
            ),
            VirtualKeyOutcome::Repaint
        );
        let d = kbd.dirty_region(panel, before).expect("clear only a");
        kbd.draw_rect_into(&mut inc_fb, panel, d, light);
        kbd.draw_into(&mut full_fb, panel, light);
        assert_eq!(inc_fb.checksum(), full_fb.checksum());
        assert_ne!(kbd.press, PressState::EMPTY);

        // Lifting Finger 2 clears 'w' cleanly.
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Release {
                    id: f2,
                    now_ms: 350
                }
            ),
            VirtualKeyOutcome::Repaint
        );
        assert_eq!(kbd.press, PressState::EMPTY);

        // Two fingers holding the same keycap ('a'): lifting the first emits Idle (no flicker),
        // lifting the second clears the highlight cleanly.
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Press {
                    id: f1,
                    x: ax,
                    y: ay,
                    now_ms: 500
                }
            )
            .stroke()
            .and_then(KeyStroke::text),
            Some('a')
        );
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Press {
                    id: f2,
                    x: ax,
                    y: ay,
                    now_ms: 520
                }
            )
            .stroke()
            .and_then(KeyStroke::text),
            Some('a')
        );
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Release {
                    id: f1,
                    now_ms: 700
                }
            ),
            VirtualKeyOutcome::Idle
        );
        assert_eq!(
            kbd.handle(
                panel,
                VirtualKeyInput::Release {
                    id: f2,
                    now_ms: 750
                }
            ),
            VirtualKeyOutcome::Repaint
        );
        assert_eq!(kbd.press, PressState::EMPTY);
    }

    #[test]
    fn touch_swipe_emits_continuous_cardinal_arrows_and_defers_plain_taps() {
        let mut swipe = TouchSwipe::with_scale(DisplayScale::for_dimensions(2160, 1440));
        let f1 = TouchId::new(1);
        let f2 = TouchId::new(2);

        // Plain tap below threshold (< 48 px at 2x) emits its deferred tap coordinates on finish.
        swipe.begin(f1, 500, 400);
        assert_eq!(swipe.advance(f1, 520, 415), None);
        assert_eq!(swipe.finish(f2), None);
        assert_eq!(swipe.finish(f1), Some((500, 400)));
        assert_eq!(swipe.finish(f1), None);

        // Dragging past threshold emits continuous cardinal arrows and suppresses tap on finish.
        swipe.begin(f1, 500, 400);
        assert_eq!(swipe.advance(f2, 800, 400), None);
        assert_eq!(swipe.advance(f1, 560, 405), Some(KeyCode::ArrowRight));
        assert_eq!(swipe.advance(f1, 580, 405), None);
        assert_eq!(swipe.advance(f1, 565, 340), Some(KeyCode::ArrowUp));
        assert_eq!(swipe.advance(f1, 500, 345), Some(KeyCode::ArrowLeft));
        assert_eq!(swipe.advance(f1, 500, 410), Some(KeyCode::ArrowDown));
        assert_eq!(swipe.finish(f1), None);
        assert_eq!(swipe.advance(f1, 600, 410), None);

        // Cancelling (e.g. dragging into keyboard panel) suppresses both arrows and tap.
        swipe.begin(f1, 500, 400);
        swipe.cancel(f1);
        assert_eq!(swipe.advance(f1, 700, 400), None);
        assert_eq!(swipe.finish(f1), None);
    }

    #[test]
    fn keyboard_dock_and_toggle_button_support_collapsed_and_expanded_states() {
        assert_eq!(
            KeyboardVisibility::Expanded.toggle(),
            KeyboardVisibility::Collapsed
        );
        assert_eq!(
            KeyboardVisibility::Collapsed.toggle(),
            KeyboardVisibility::Expanded
        );

        let expanded = KeyboardDock::for_screen_with(2160, 1440, KeyboardVisibility::Expanded);
        let collapsed = KeyboardDock::for_screen_with(2160, 1440, KeyboardVisibility::Collapsed);
        assert_eq!(expanded, KeyboardDock::for_screen(2160, 1440));
        assert!(expanded.panel_height() > 0);
        assert_eq!(collapsed.viewport(), Rect::new(0, 0, 2160, 1440));
        assert_eq!(collapsed.panel_height(), 0);

        let ui_scale = UiScale::from_scales(
            DisplayScale::for_dimensions(2160, 1440),
            crate::theme::TextScale::Standard,
        );
        let exp_btn = KeyboardToggleButton::for_viewport(
            expanded.viewport(),
            ui_scale,
            KeyboardVisibility::Expanded,
        )
        .expect("toggle button fits expanded viewport");
        let col_btn = KeyboardToggleButton::for_viewport(
            collapsed.viewport(),
            ui_scale,
            KeyboardVisibility::Collapsed,
        )
        .expect("toggle button fits collapsed viewport");

        assert_eq!(exp_btn.bounds().right(), 2160);
        assert_eq!(exp_btn.bounds().bottom(), expanded.viewport().bottom());
        assert_eq!(exp_btn.bounds().height(), ui_scale.command_bar_height());
        assert_eq!(exp_btn.bounds().width(), ui_scale.keyboard_toggle_width());
        assert!(exp_btn.contains(exp_btn.center().0, exp_btn.center().1));
        assert!(!exp_btn.contains(0, 0));
        assert_eq!(col_btn.bounds().bottom(), 1440);

        // Rendering expanded vs collapsed toggle paints distinct pixels inside the button bounds.
        let small_vp = Rect::new(0, 0, 320, 200);
        let std_scale = UiScale::standard();
        let std_theme = DesktopTheme::for_mode(ThemeMode::Light);
        let b_exp =
            KeyboardToggleButton::for_viewport(small_vp, std_scale, KeyboardVisibility::Expanded)
                .unwrap();
        let b_col =
            KeyboardToggleButton::for_viewport(small_vp, std_scale, KeyboardVisibility::Collapsed)
                .unwrap();
        let mut fb_exp = FakeFramebuffer::<{ 320 * 200 }>::new(320, 200).unwrap();
        let mut fb_col = FakeFramebuffer::<{ 320 * 200 }>::new(320, 200).unwrap();
        b_exp.draw_into(&mut fb_exp, std_theme);
        b_col.draw_into(&mut fb_col, std_theme);
        let bounds = b_exp.bounds();
        let differs = (bounds.y()..bounds.bottom()).any(|y| {
            (bounds.x()..bounds.right()).any(|x| fb_exp.get_pixel(x, y) != fb_col.get_pixel(x, y))
        });
        assert!(
            differs,
            "expanded and collapsed toggle buttons must render distinct states"
        );
    }
}
