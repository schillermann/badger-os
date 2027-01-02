//! Hardware-blind input value objects ([`KeyCap`], [`Modifiers`], [`KeyCode`], [`KeyStroke`],
//! [`InputEvent`]), semantic desktop commands, and composable [`DesktopControls`] decorators
//! (no `-er` naming, no legacy CapsLock baggage, no layout-character hacks; strict Trusted-Path
//! focus locks for centered modals).

use badger_workspace::APP_RESIZE_STEP_PERCENT;

use super::metrics::{DesktopLayoutMetrics, HeaderLayout, HitRegion};
use super::nav::{
    ErrorModalState, HeaderItem, NavDirection, NavFocus, PowerAction, PowerModalState,
    SearchVisibility, StatusPillAction, VerticalDirection,
};

/// Immutable pair of base and shifted symbols printed on one physical keycap under the active
/// keyboard layout (e.g. `('/', '?')` on US-QWERTY, `('ß', '?')` on DE-QWERTZ).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyCap {
    base: char,
    shifted: char,
}

impl KeyCap {
    /// Code-free primary constructor pairing the unshifted (`base`) and shifted (`shifted`) faces.
    #[must_use]
    pub const fn new(base: char, shifted: char) -> Self {
        Self { base, shifted }
    }

    /// Secondary constructor for a key whose unshifted and shifted faces carry the same character.
    #[must_use]
    pub const fn uniform(ch: char) -> Self {
        Self::new(ch, ch)
    }

    /// Secondary constructor for an ASCII alphabetic key (`'a'` -> `('a', 'A')`).
    #[must_use]
    pub const fn ascii_letter(letter: char) -> Self {
        Self::new(letter.to_ascii_lowercase(), letter.to_ascii_uppercase())
    }

    /// Secondary constructor building a keycap for `ch` (ASCII letters pair lower/upper; other
    /// characters use a uniform keycap).
    #[must_use]
    pub const fn for_char(ch: char) -> Self {
        if ch.is_ascii_alphabetic() {
            Self::ascii_letter(ch)
        } else {
            Self::uniform(ch)
        }
    }

    /// Unshifted character printed on this keycap.
    #[must_use]
    pub const fn base(self) -> char {
        self.base
    }

    /// Shifted character printed on this keycap.
    #[must_use]
    pub const fn shifted(self) -> char {
        self.shifted
    }

    /// Resolves the character for this keycap given `shifted` state.
    #[must_use]
    pub const fn resolve(self, shifted: bool) -> char {
        if shifted {
            self.shifted
        } else {
            self.base
        }
    }

    /// Returns `true` if this keycap is a genuine lowercase/uppercase letter pair (e.g. `('a', 'A')`
    /// or `('ä', 'Ä')`, but NOT `('ß', '?')` or `('1', '!')`), so `CapsLock` applies cleanly across
    /// all Unicode alphabets without layout-specific hacks.
    #[must_use]
    pub fn is_case_pair(self) -> bool {
        self.base.is_alphabetic() && self.shifted.is_alphabetic() && self.base != self.shifted
    }

    /// Resolves the typed character for this keycap honoring both `Shift` and `CapsLock`
    /// (`CapsLock` inverts `Shift` strictly for [`Self::is_case_pair`] keys).
    #[must_use]
    pub fn resolve_with_caps(self, shifted: bool, caps_lock: bool) -> char {
        let effective_shift = if self.is_case_pair() {
            shifted ^ caps_lock
        } else {
            shifted
        };
        self.resolve(effective_shift)
    }

    /// Returns `true` if `symbol` appears on either face of this keycap (case-insensitively for
    /// ASCII letters), enabling layout-independent shortcut matching (`Alt+?` matches `Alt+/` on
    /// US-QWERTY and `Alt+ß` on DE-QWERTZ without leaking layout tables into controls).
    #[must_use]
    pub const fn matches_symbol(self, symbol: char) -> bool {
        self.base.eq_ignore_ascii_case(&symbol) || self.shifted.eq_ignore_ascii_case(&symbol)
    }

    /// Returns the `0..9` task index if this keycap's base face is an ASCII digit `'1'..='9'`.
    #[must_use]
    pub const fn digit_index(self) -> Option<usize> {
        match self.base {
            '1'..='9' => Some((self.base as u8 - b'1') as usize),
            _ => None,
        }
    }
}

/// Immutable modifier state carried by every [`KeyStroke`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    shift: bool,
    ctrl: bool,
    alt: bool,
    alt_gr: bool,
}

impl Modifiers {
    /// No modifiers active.
    pub const NONE: Self = Self::new(false, false, false, false);
    /// Only `Shift` active.
    pub const SHIFT: Self = Self::new(true, false, false, false);
    /// Only `Ctrl` active.
    pub const CTRL: Self = Self::new(false, true, false, false);
    /// Only `Alt` active (desktop shortcut layer).
    pub const ALT: Self = Self::new(false, false, true, false);
    /// Only `AltGr` active (third-level character composition).
    pub const ALT_GR: Self = Self::new(false, false, false, true);

    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(shift: bool, ctrl: bool, alt: bool, alt_gr: bool) -> Self {
        Self {
            shift,
            ctrl,
            alt,
            alt_gr,
        }
    }

    /// Returns a copy with `shift` updated.
    #[must_use]
    pub const fn with_shift(self, shift: bool) -> Self {
        Self::new(shift, self.ctrl, self.alt, self.alt_gr)
    }

    /// Returns a copy with `ctrl` updated.
    #[must_use]
    pub const fn with_ctrl(self, ctrl: bool) -> Self {
        Self::new(self.shift, ctrl, self.alt, self.alt_gr)
    }

    /// Returns a copy with `alt` updated.
    #[must_use]
    pub const fn with_alt(self, alt: bool) -> Self {
        Self::new(self.shift, self.ctrl, alt, self.alt_gr)
    }

    /// Returns a copy with `alt_gr` updated.
    #[must_use]
    pub const fn with_alt_gr(self, alt_gr: bool) -> Self {
        Self::new(self.shift, self.ctrl, self.alt, alt_gr)
    }

    /// Whether `Shift` was held.
    #[must_use]
    pub const fn shift(self) -> bool {
        self.shift
    }

    /// Whether `Ctrl` was held.
    #[must_use]
    pub const fn ctrl(self) -> bool {
        self.ctrl
    }

    /// Whether `Alt` (shortcut modifier) was held.
    #[must_use]
    pub const fn alt(self) -> bool {
        self.alt
    }

    /// Whether `AltGr` (third-level character layer) produced this keystroke.
    #[must_use]
    pub const fn alt_gr(self) -> bool {
        self.alt_gr
    }

    /// Returns `true` when no shortcut modifier (`Ctrl` or `Alt`) is held (`Shift` and `AltGr`
    /// are text-composition layers, not desktop shortcut modifiers).
    #[must_use]
    pub const fn is_plain(self) -> bool {
        !self.ctrl && !self.alt
    }

    /// Returns `true` when this keystroke targets the `Alt+...` desktop shortcut layer (`Shift`
    /// may or may not be held).
    #[must_use]
    pub const fn is_alt_shortcut(self) -> bool {
        self.alt && !self.ctrl && !self.alt_gr
    }

    /// Returns `true` when this keystroke targets the `Ctrl+...` shortcut layer (`Shift` may or
    /// may not be held, preserving `Ctrl+Shift+0` for `=` on DE-QWERTZ).
    #[must_use]
    pub const fn is_ctrl_shortcut(self) -> bool {
        self.ctrl && !self.alt && !self.alt_gr
    }
}

/// Hardware-independent semantic key identity (zero function keys, zero OS scancodes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCode {
    /// Printable key carrying its layout-resolved [`KeyCap`].
    Char(KeyCap),
    /// Enter / Return (main or numpad).
    Enter,
    /// Escape.
    Escape,
    /// Backspace (delete backward).
    Backspace,
    /// Delete (delete forward).
    Delete,
    /// Tab.
    Tab,
    /// Home (jump to line start).
    Home,
    /// End (jump to line end).
    End,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// Up arrow.
    ArrowUp,
    /// Down arrow.
    ArrowDown,
    /// Left arrow.
    ArrowLeft,
    /// Right arrow.
    ArrowRight,
    /// Hardware / media volume up key.
    VolumeUp,
    /// Hardware / media volume down key.
    VolumeDown,
    /// Hardware / media volume mute toggle key.
    VolumeMute,
}

/// Immutable semantic keyboard press pairing [`KeyCode`], active [`Modifiers`], and the decoded
/// printable character (`Some(ch)` only when the press produces text, never for `Ctrl`/`Alt`
/// shortcuts).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyStroke {
    code: KeyCode,
    modifiers: Modifiers,
    text: Option<char>,
}

impl KeyStroke {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(code: KeyCode, modifiers: Modifiers, text: Option<char>) -> Self {
        Self {
            code,
            modifiers,
            text,
        }
    }

    /// Secondary constructor for a plain non-character key (e.g. [`KeyCode::Enter`]).
    #[must_use]
    pub const fn plain(code: KeyCode) -> Self {
        Self::new(code, Modifiers::NONE, None)
    }

    /// Secondary constructor for a typed printable character with no shortcut modifiers.
    #[must_use]
    pub const fn typed(ch: char) -> Self {
        let modifiers = if ch.is_ascii_uppercase() {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        };
        Self::new(KeyCode::Char(KeyCap::for_char(ch)), modifiers, Some(ch))
    }

    /// Secondary constructor for an `Alt` shortcut carrying a keycap for `ch`.
    #[must_use]
    pub const fn alt(ch: char) -> Self {
        Self::alt_keycap(KeyCap::for_char(ch), false)
    }

    /// Secondary constructor for an `Alt` chord on a non-character key (e.g. `Alt+Tab`).
    #[must_use]
    pub const fn alt_code(code: KeyCode) -> Self {
        Self::new(code, Modifiers::ALT, None)
    }

    /// Secondary constructor for an `Alt` shortcut carrying an explicit layout [`KeyCap`].
    #[must_use]
    pub const fn alt_keycap(cap: KeyCap, shifted: bool) -> Self {
        Self::new(KeyCode::Char(cap), Modifiers::ALT.with_shift(shifted), None)
    }

    /// Secondary constructor for a `Ctrl` shortcut carrying a keycap for `ch`.
    #[must_use]
    pub const fn ctrl(ch: char) -> Self {
        Self::ctrl_keycap(KeyCap::for_char(ch), false)
    }

    /// Secondary constructor for a `Ctrl` chord on a non-character key (e.g. `Ctrl+Enter`).
    #[must_use]
    pub const fn ctrl_code(code: KeyCode) -> Self {
        Self::new(code, Modifiers::CTRL, None)
    }

    /// Secondary constructor for a `Ctrl` shortcut carrying an explicit layout [`KeyCap`].
    #[must_use]
    pub const fn ctrl_keycap(cap: KeyCap, shifted: bool) -> Self {
        Self::new(
            KeyCode::Char(cap),
            Modifiers::CTRL.with_shift(shifted),
            None,
        )
    }

    /// Semantic [`KeyCode`] of this press.
    #[must_use]
    pub const fn code(self) -> KeyCode {
        self.code
    }

    /// Active [`Modifiers`] during this press.
    #[must_use]
    pub const fn modifiers(self) -> Modifiers {
        self.modifiers
    }

    /// Printable text produced by this press (`None` for navigation keys and `Ctrl`/`Alt` chords).
    #[must_use]
    pub const fn text(self) -> Option<char> {
        self.text
    }

    /// Character resolved on this key's [`KeyCap`] for the active `Shift` state, even when `Ctrl`
    /// or `Alt` suppressed text insertion.
    #[must_use]
    pub const fn resolved_char(self) -> Option<char> {
        match self.code {
            KeyCode::Char(cap) => Some(cap.resolve(self.modifiers.shift())),
            _ => None,
        }
    }

    /// Returns `true` if this press is `code` with no `Ctrl`/`Alt` shortcut modifiers.
    #[must_use]
    pub fn is_plain_code(self, code: KeyCode) -> bool {
        self.modifiers.is_plain() && self.code == code
    }

    /// Decodes `Tab` (`Right`) / `Shift+Tab` (`Left`) when no `Ctrl`/`Alt` modifier is held.
    #[must_use]
    pub fn tab_horizontal(self) -> Option<NavDirection> {
        self.is_plain_code(KeyCode::Tab)
            .then_some(if self.modifiers.shift() {
                NavDirection::Left
            } else {
                NavDirection::Right
            })
    }

    /// Decodes `Tab` (`Down`) / `Shift+Tab` (`Up`) when no `Ctrl`/`Alt` modifier is held.
    #[must_use]
    pub fn tab_vertical(self) -> Option<VerticalDirection> {
        self.is_plain_code(KeyCode::Tab)
            .then_some(if self.modifiers.shift() {
                VerticalDirection::Up
            } else {
                VerticalDirection::Down
            })
    }

    /// Returns `true` if this press is a `Ctrl` chord on non-character `code` (e.g. `Ctrl+Enter`).
    #[must_use]
    pub fn is_ctrl_code(self, code: KeyCode) -> bool {
        self.modifiers.is_ctrl_shortcut() && !self.modifiers.shift() && self.code == code
    }

    /// Returns `true` if this press is an `Alt` chord on non-character `code` (e.g. `Alt+Tab`).
    #[must_use]
    pub fn is_alt_code(self, code: KeyCode) -> bool {
        self.modifiers.is_alt_shortcut() && !self.modifiers.shift() && self.code == code
    }

    /// Returns `true` if this plain keystroke typed `ch` (ASCII case-insensitive).
    #[must_use]
    pub const fn is_plain_ascii(self, ch: char) -> bool {
        match self.text {
            Some(typed) if self.modifiers.is_plain() => typed.eq_ignore_ascii_case(&ch),
            _ => false,
        }
    }

    /// Returns `true` if this keystroke is an `Alt` chord whose physical keycap carries `symbol`
    /// on either its base or shifted face.
    #[must_use]
    pub const fn is_alt_symbol(self, symbol: char) -> bool {
        match self.code {
            KeyCode::Char(cap) if self.modifiers.is_alt_shortcut() => cap.matches_symbol(symbol),
            _ => false,
        }
    }

    /// Returns `Some(0..9)` if this keystroke is an unshifted `Alt+1`..`Alt+9` task-jump chord.
    #[must_use]
    pub const fn alt_digit_index(self) -> Option<usize> {
        match self.code {
            KeyCode::Char(cap) if self.modifiers.is_alt_shortcut() && !self.modifiers.shift() => {
                cap.digit_index()
            }
            _ => None,
        }
    }

    /// Returns `true` if this keystroke is a `Ctrl` chord whose physical keycap carries `symbol`
    /// on either its base or shifted face.
    #[must_use]
    pub const fn is_ctrl_symbol(self, symbol: char) -> bool {
        match self.code {
            KeyCode::Char(cap) if self.modifiers.is_ctrl_shortcut() => cap.matches_symbol(symbol),
            _ => false,
        }
    }

    /// Returns `true` if this keystroke is a `Ctrl` chord whose resolved character for the active
    /// `Shift` state equals `symbol` (e.g. `Ctrl+Shift+0` -> `'='` on DE-QWERTZ without matching
    /// unshifted `Ctrl+0`).
    #[must_use]
    pub const fn is_ctrl_resolved(self, symbol: char) -> bool {
        match self.code {
            KeyCode::Char(cap) if self.modifiers.is_ctrl_shortcut() => {
                cap.resolve(self.modifiers.shift()) == symbol
            }
            _ => false,
        }
    }
}

/// Maximum simultaneously tracked gamepads across Badger OS (`pad_id` in `0..MAX_GAMEPADS`).
pub const MAX_GAMEPADS: usize = 4;

/// Immutable, hardware-blind digital snapshot of one connected USB or virtual gamepad.
///
/// Direction bitmask (`dirs`, `right_dirs`):
/// - bit `0` (`DIR_UP`), bit `1` (`DIR_DOWN`), bit `2` (`DIR_LEFT`), bit `3` (`DIR_RIGHT`)
///
/// Button bitmask (`buttons`):
/// - bits `0..16` map 1:1 to 1-indexed HID buttons `1..=16` (e.g. bit `0` = Button 1, bit `8` =
///   Button 9 / Select, bit `9` = Button 10 / Start).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GamepadState {
    pad_id: u8,
    dirs: u8,
    right_dirs: u8,
    buttons: u16,
}

impl GamepadState {
    /// Direction bitmask bit for Up.
    pub const DIR_UP: u8 = 1 << 0;
    /// Direction bitmask bit for Down.
    pub const DIR_DOWN: u8 = 1 << 1;
    /// Direction bitmask bit for Left.
    pub const DIR_LEFT: u8 = 1 << 2;
    /// Direction bitmask bit for Right.
    pub const DIR_RIGHT: u8 = 1 << 3;

    /// Code-free primary constructor including right analog stick direction bits.
    #[must_use]
    pub const fn with_right_stick(pad_id: u8, dirs: u8, right_dirs: u8, buttons: u16) -> Self {
        Self {
            pad_id,
            dirs,
            right_dirs,
            buttons,
        }
    }

    /// Secondary constructor for primary D-Pad / Left Stick directions and buttons (right stick neutral).
    #[must_use]
    pub const fn new(pad_id: u8, dirs: u8, buttons: u16) -> Self {
        Self::with_right_stick(pad_id, dirs, 0, buttons)
    }

    /// Zero-based controller index (`0..4`).
    #[must_use]
    pub const fn pad_id(self) -> u8 {
        self.pad_id
    }

    /// Raw 4-bit primary directional bitmask (`DIR_UP | DIR_DOWN | DIR_LEFT | DIR_RIGHT`).
    #[must_use]
    pub const fn dirs(self) -> u8 {
        self.dirs
    }

    /// Raw directional bitmask for the right analog stick (`DIR_LEFT | DIR_RIGHT`).
    #[must_use]
    pub const fn right_dirs(self) -> u8 {
        self.right_dirs
    }

    /// Raw 16-bit button bitmask (`bit 0` = HID Button 1).
    #[must_use]
    pub const fn buttons(self) -> u16 {
        self.buttons
    }

    /// Returns a copy with all right analog stick direction bits cleared.
    #[must_use]
    pub const fn without_right_stick(self) -> Self {
        Self::new(self.pad_id, self.dirs, self.buttons)
    }

    /// Returns `true` when Up is currently held.
    #[must_use]
    pub const fn up(self) -> bool {
        (self.dirs & Self::DIR_UP) != 0
    }

    /// Returns `true` when Down is currently held.
    #[must_use]
    pub const fn down(self) -> bool {
        (self.dirs & Self::DIR_DOWN) != 0
    }

    /// Returns `true` when Left is currently held.
    #[must_use]
    pub const fn left(self) -> bool {
        (self.dirs & Self::DIR_LEFT) != 0
    }

    /// Returns `true` when Right is currently held.
    #[must_use]
    pub const fn right(self) -> bool {
        (self.dirs & Self::DIR_RIGHT) != 0
    }

    /// Returns `true` when the right analog stick is held Left.
    #[must_use]
    pub const fn right_stick_left(self) -> bool {
        (self.right_dirs & Self::DIR_LEFT) != 0
    }

    /// Returns `true` when the right analog stick is held Right.
    #[must_use]
    pub const fn right_stick_right(self) -> bool {
        (self.right_dirs & Self::DIR_RIGHT) != 0
    }

    /// Returns `true` when the 1-indexed HID button (`1..=16`) is currently pressed.
    #[must_use]
    pub const fn button(self, one_based: u8) -> bool {
        if one_based == 0 || one_based > 16 {
            false
        } else {
            (self.buttons & (1u16 << (one_based - 1))) != 0
        }
    }
}

/// Hardware-blind input events consumed by the desktop compositor & shell.
///
/// Identical across host simulation, QEMU `virtio-input`, and USB/PS2/touch hardware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// Semantic keyboard press carrying [`KeyCode`], [`Modifiers`], and optional decoded text.
    Key(KeyStroke),
    /// Pointer or touch tap at framebuffer coordinates `(x, y)`.
    PointerClick { x: u32, y: u32 },
    /// Digital state transition from one connected USB or virtual gamepad.
    Gamepad(GamepadState),
}

impl InputEvent {
    /// Wraps a [`KeyStroke`] in [`Self::Key`].
    #[must_use]
    pub const fn key(stroke: KeyStroke) -> Self {
        Self::Key(stroke)
    }

    /// Wraps a [`GamepadState`] in [`Self::Gamepad`].
    #[must_use]
    pub const fn gamepad(state: GamepadState) -> Self {
        Self::Gamepad(state)
    }

    /// Secondary constructor for a plain non-character key (e.g. [`KeyCode::Enter`]).
    #[must_use]
    pub const fn plain(code: KeyCode) -> Self {
        Self::Key(KeyStroke::plain(code))
    }

    /// Secondary constructor for a typed printable character.
    #[must_use]
    pub const fn typed(ch: char) -> Self {
        Self::Key(KeyStroke::typed(ch))
    }

    /// Secondary constructor for an `Alt` chord on a uniform keycap.
    #[must_use]
    pub const fn alt(ch: char) -> Self {
        Self::Key(KeyStroke::alt(ch))
    }

    /// Secondary constructor for an `Alt` chord on a non-character key (e.g. `Alt+Tab`).
    #[must_use]
    pub const fn alt_code(code: KeyCode) -> Self {
        Self::Key(KeyStroke::alt_code(code))
    }

    /// Secondary constructor for an `Alt` chord on an explicit layout [`KeyCap`].
    #[must_use]
    pub const fn alt_keycap(cap: KeyCap, shifted: bool) -> Self {
        Self::Key(KeyStroke::alt_keycap(cap, shifted))
    }

    /// Secondary constructor for a `Ctrl` chord on a uniform keycap.
    #[must_use]
    pub const fn ctrl(ch: char) -> Self {
        Self::Key(KeyStroke::ctrl(ch))
    }

    /// Secondary constructor for a `Ctrl` chord on a non-character key (e.g. `Ctrl+Enter`).
    #[must_use]
    pub const fn ctrl_code(code: KeyCode) -> Self {
        Self::Key(KeyStroke::ctrl_code(code))
    }

    /// Secondary constructor for a `Ctrl` chord on an explicit layout [`KeyCap`].
    #[must_use]
    pub const fn ctrl_keycap(cap: KeyCap, shifted: bool) -> Self {
        Self::Key(KeyStroke::ctrl_keycap(cap, shifted))
    }

    /// Secondary constructor for a pointer click at `(x, y)`.
    #[must_use]
    pub const fn click(x: u32, y: u32) -> Self {
        Self::PointerClick { x, y }
    }

    /// Extracts the inner [`KeyStroke`] if this event came from the keyboard.
    #[must_use]
    pub const fn as_key(self) -> Option<KeyStroke> {
        match self {
            Self::Key(stroke) => Some(stroke),
            Self::PointerClick { .. } | Self::Gamepad(_) => None,
        }
    }
}

/// Semantic desktop command decoded from a raw [`InputEvent`] under the active [`NavFocus`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopCommand {
    /// Step vertically inside the Active Tasks rail (`W`/`S` or `ArrowUp`/`ArrowDown`),
    /// live-previewing the picked task on the active stage/split slot without leaving `NavTasks`.
    StepTaskRail(VerticalDirection),
    /// Focus the currently previewed task card in `NavApp` (`Enter` in `NavTasks`).
    OpenPickedTask,
    /// Revert any live rail preview back to the pre-browse task and exit `NavTasks` (`Escape`).
    CancelTaskRailPreview,
    /// Close the currently highlighted task in the Active Tasks rail (`Q` in `NavTasks`).
    ClosePickedTask,
    /// Close the currently focused task in the active app stage (`Q` in `NavApp` / `Alt+Q`).
    CloseFocusedTask,
    /// Step vertically inside Intent Search proposals (`W`/`S` or `ArrowUp`/`ArrowDown`).
    StepProposal(VerticalDirection),
    /// Open the Central Intent Search surface (`Alt+Space`).
    OpenSearch,
    /// Append a typed character to the Intent Search query.
    TypeSearchChar(char),
    /// Remove the last character from the Intent Search query (`Backspace`).
    BackspaceSearch,
    /// Confirm / execute the highlighted Intent Search proposal (`Enter`).
    ConfirmSearch,
    /// Directly execute Intent Search proposal `index` (e.g. direct touch/pointer tap on a row).
    SelectIntentProposal(usize),
    /// Dismiss search overlay or exit fullscreen (`Escape`).
    Dismiss,
    /// Toggle Fullscreen mode (`Alt+F`).
    ToggleFullscreen,
    /// Toggle 2-Slot Split mode (`Alt+T`).
    ToggleSplit,
    /// Cycle the Active Tasks rail mode (`R` in nav mode).
    CycleRailMode,
    /// Jump to the next task needing attention (`Alt+E`).
    JumpAttention,
    /// Jump directly to task slot `0..9` (`Alt+1`–`9`).
    JumpTaskIndex(usize),
    /// Jump focus directly to the Active Tasks rail (`Alt+R`).
    FocusTaskRail,
    /// Focus the active app card (`Alt+A`).
    FocusApp,
    /// Switch focus to the opposite half of an active 2-Slot Split (`Alt+Tab` when focused in an
    /// active split app).
    ToggleSplitFocus,
    /// Focus the top-left Status Pill directly (`Alt+S`).
    FocusStatusPill,
    /// Open or focus the replaceable System Settings app (`TaskKind::Settings`).
    OpenSettings,
    /// Open or focus the Trusted-Path Operator Console app (`TaskKind::OperatorConsole`, `Alt+O`).
    OpenOperatorConsole,
    /// Cycle the visual color theme ([`crate::ThemeMode`]).
    CycleTheme,
    /// Cycle the semantic readability text & focus-ring scale (`Standard -> Large -> Extra Large`).
    CycleTextScale,
    /// Toggle the active physical keyboard layout (`US <-> DE`) directly from the top-left Status Pill.
    CycleKeyboard,
    /// Step horizontally between triggers inside the Status Pill (`A`/`D` or `ArrowLeft`/`ArrowRight`).
    StepStatusPill(NavDirection),
    /// Activate the currently highlighted trigger inside the Status Pill (`Enter`).
    ConfirmStatusPill,
    /// Open the centered, focus-locked Trusted-Path Power modal.
    OpenPowerModal,
    /// Step vertically inside the centered Trusted-Path Power modal (`W`/`S` or arrows).
    StepPowerModal(VerticalDirection),
    /// Confirm the currently highlighted entry inside the Trusted-Path Power modal (`Enter`).
    ConfirmPowerModal,
    /// Dismiss the Trusted-Path Power modal without changing power/session state (`Escape`).
    DismissPowerModal,
    /// Execute a specific [`PowerAction`] directly (e.g. pointer click on a modal option).
    SelectPowerAction(PowerAction),
    /// Open the centered `Alt+?` shortcut reference popup for the active desktop or app mode.
    OpenShortcutPopup,
    /// Dismiss the centered `Alt+?` shortcut reference popup (`Escape` or `Alt+?`).
    DismissShortcutPopup,
    /// Dismiss the centered compositor Error modal (`Enter`, `Escape`, or pointer click).
    DismissErrorModal,
    /// Focus the active saved card's interactive title/tag header (`Alt+I`).
    FocusCardHeader,
    /// Step horizontally across `[Title, #tag..., + Tag]` inside the card header (`A`/`D` or arrows).
    StepCardHeader(NavDirection),
    /// Activate the currently highlighted header item in Intent Search (`Enter`).
    ConfirmCardHeader,
    /// Directly activate one interactive [`HeaderItem`] (e.g. pointer/touch click on a chip).
    ActivateHeaderItem(HeaderItem),
    /// Adjust the focused app card's width/height percentage (`Ctrl + W/A/S/D`).
    ResizeFocused {
        /// Width percentage delta (`-` narrower, `+` wider).
        dw: i8,
        /// Height percentage delta (`-` shorter, `+` taller).
        dh: i8,
    },
    /// Increase master audio output volume by one step.
    VolumeUp,
    /// Decrease master audio output volume by one step.
    VolumeDown,
    /// Toggle master audio output mute state.
    ToggleMute,
}

impl StatusPillAction {
    /// Resolves this trigger into the semantic [`DesktopCommand`] executed on confirmation.
    #[must_use]
    pub const fn command(self) -> DesktopCommand {
        match self {
            Self::Keyboard => DesktopCommand::CycleKeyboard,
            Self::Settings => DesktopCommand::OpenSettings,
            Self::Power => DesktopCommand::OpenPowerModal,
        }
    }
}

/// Minimal 1-method contract translating a raw [`InputEvent`] to a semantic [`DesktopCommand`].
pub trait DesktopControls {
    /// Decodes `event` under `focus`, returning `Some(DesktopCommand)` when handled.
    #[must_use]
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand>;
}

impl<C: DesktopControls + ?Sized> DesktopControls for &C {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        (**self).command(focus, event)
    }
}

/// Immutable `#![no_std]` zero-heap [`DesktopControls`] composition querying an ordered slice of
/// trait objects and returning the first matched [`DesktopCommand`] without generic nesting (`R15`).
#[derive(Clone, Copy)]
pub struct ControlsChain<'a> {
    controls: &'a [&'a dyn DesktopControls],
}

impl<'a> ControlsChain<'a> {
    /// Code-free primary constructor binding the priority-ordered control slices.
    #[must_use]
    pub const fn new(controls: &'a [&'a dyn DesktopControls]) -> Self {
        Self { controls }
    }
}

impl DesktopControls for ControlsChain<'_> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        for control in self.controls {
            if let Some(cmd) = control.command(focus, event) {
                return Some(cmd);
            }
        }
        None
    }
}

/// Terminal [`DesktopControls`] returning `None` for every event.
#[derive(Clone, Copy, Debug, Default)]
pub struct AbsentControls;

impl AbsentControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl DesktopControls for AbsentControls {
    fn command(&self, _focus: NavFocus, _event: InputEvent) -> Option<DesktopCommand> {
        None
    }
}

/// [`DesktopControls`] decorator mapping the 3 direct desktop-region shortcuts from any
/// [`NavFocus`] with zero back-and-forth stepping:
/// - `Alt+S` -> Status Pill ([`DesktopCommand::FocusStatusPill`])
/// - `Alt+A` -> Active App ([`DesktopCommand::FocusApp`])
/// - `Alt+R` -> Active Tasks Rail ([`DesktopCommand::FocusTaskRail`])
#[derive(Clone, Copy, Debug)]
pub struct DirectRegionControls<C> {
    origin: C,
}

impl<C> DirectRegionControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for DirectRegionControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if let Some(stroke) = event.as_key() {
            if stroke.is_alt_symbol('s') {
                return Some(DesktopCommand::FocusStatusPill);
            }
            if stroke.is_alt_symbol('a') {
                return Some(DesktopCommand::FocusApp);
            }
            if stroke.is_alt_symbol('r') {
                return Some(DesktopCommand::FocusTaskRail);
            }
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator decoding modeless `Alt+...` desktop shortcuts (`Alt+Space`,
/// `Alt+T`, `Alt+F`, `Alt+Q`, `Alt+E`, `Alt+1`–`9`, `Alt+,`, `Alt+H`, `Alt++`, `Alt+P`) from any
/// [`NavFocus`] using layout-aware [`KeyCap`] matching.
#[derive(Clone, Copy, Debug)]
pub struct AltShortcutControls<C> {
    origin: C,
}

impl<C> AltShortcutControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for AltShortcutControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if let Some(stroke) = event.as_key() {
            if stroke.is_alt_symbol(' ') {
                return Some(DesktopCommand::OpenSearch);
            }
            if stroke.is_alt_symbol('f') {
                return Some(DesktopCommand::ToggleFullscreen);
            }
            if stroke.is_alt_symbol('t') {
                return Some(DesktopCommand::ToggleSplit);
            }
            if stroke.is_alt_symbol('q') {
                return Some(DesktopCommand::CloseFocusedTask);
            }
            if stroke.is_alt_symbol('e') {
                return Some(DesktopCommand::JumpAttention);
            }
            if stroke.is_alt_symbol(',') {
                return Some(DesktopCommand::OpenSettings);
            }
            if stroke.is_alt_symbol('o') {
                return Some(DesktopCommand::OpenOperatorConsole);
            }
            if stroke.is_alt_symbol('h') {
                return Some(DesktopCommand::CycleTheme);
            }
            if stroke.is_alt_symbol('+') {
                return Some(DesktopCommand::CycleTextScale);
            }
            if stroke.is_alt_symbol('p') {
                return Some(DesktopCommand::OpenPowerModal);
            }
            if let Some(idx) = stroke.alt_digit_index() {
                return Some(DesktopCommand::JumpTaskIndex(idx));
            }
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator decoding global `Escape`, `Ctrl+,/H/+/=` shortcuts, and
/// explicitly region-scoped single-key actions (`NavStatus` / `NavTasks`).
#[derive(Clone, Copy, Debug)]
pub struct GlobalNavControls<C> {
    origin: C,
}

impl<C> GlobalNavControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for GlobalNavControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        let Some(stroke) = event.as_key() else {
            return self.origin.command(focus, event);
        };
        match stroke.code() {
            KeyCode::VolumeUp => return Some(DesktopCommand::VolumeUp),
            KeyCode::VolumeDown => return Some(DesktopCommand::VolumeDown),
            KeyCode::VolumeMute => return Some(DesktopCommand::ToggleMute),
            _ => {}
        }
        if stroke.is_plain_code(KeyCode::Escape) {
            return Some(DesktopCommand::Dismiss);
        }
        if stroke.is_ctrl_symbol(',') {
            return Some(DesktopCommand::OpenSettings);
        }
        if stroke.is_ctrl_symbol('h') {
            return Some(DesktopCommand::CycleTheme);
        }
        if stroke.is_ctrl_symbol('+') || stroke.is_ctrl_resolved('=') {
            return Some(DesktopCommand::CycleTextScale);
        }
        if stroke.modifiers().is_plain() {
            if let Some(ch) = stroke.text() {
                let lower = ch.to_ascii_lowercase();
                return match focus {
                    NavFocus::NavStatus => match lower {
                        ',' => Some(DesktopCommand::OpenSettings),
                        'h' => Some(DesktopCommand::CycleTheme),
                        'l' => Some(DesktopCommand::CycleKeyboard),
                        '+' | '=' => Some(DesktopCommand::CycleTextScale),
                        'p' => Some(DesktopCommand::OpenPowerModal),
                        _ => self.origin.command(focus, event),
                    },
                    NavFocus::NavTasks => match lower {
                        'e' => Some(DesktopCommand::JumpAttention),
                        '1'..='9' => {
                            Some(DesktopCommand::JumpTaskIndex((ch as u8 - b'1') as usize))
                        }
                        _ => self.origin.command(focus, event),
                    },
                    NavFocus::Typing | NavFocus::NavHeader => self.origin.command(focus, event),
                };
            }
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator decoding Central Intent Search bindings (`ArrowUp`/`ArrowDown`,
/// `Enter`, `Backspace`, and direct character typing whenever [`SearchVisibility::Open`]).
///
/// Opening Search is handled modelessly via `Alt+Space` so bare `Space` never leaks out of focused
/// apps, and while Search is open all plain printable characters route unconditionally to
/// [`DesktopCommand::TypeSearchChar`] without falling through to background navigation controls.
#[derive(Clone, Copy, Debug)]
pub struct SearchControls<C> {
    origin: C,
    visibility: SearchVisibility,
}

impl<C> SearchControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, visibility: SearchVisibility) -> Self {
        Self { origin, visibility }
    }
}

impl<C: DesktopControls> DesktopControls for SearchControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.visibility != SearchVisibility::Open {
            return self.origin.command(focus, event);
        }
        let Some(stroke) = event.as_key() else {
            return self.origin.command(focus, event);
        };
        if stroke.is_plain_code(KeyCode::ArrowUp) {
            return Some(DesktopCommand::StepProposal(VerticalDirection::Up));
        }
        if stroke.is_plain_code(KeyCode::ArrowDown) {
            return Some(DesktopCommand::StepProposal(VerticalDirection::Down));
        }
        if let Some(dir) = stroke.tab_vertical() {
            return Some(DesktopCommand::StepProposal(dir));
        }
        if stroke.is_plain_code(KeyCode::Enter) {
            return Some(DesktopCommand::ConfirmSearch);
        }
        if stroke.is_plain_code(KeyCode::Backspace) {
            return Some(DesktopCommand::BackspaceSearch);
        }
        if stroke.is_plain_code(KeyCode::Escape) {
            return Some(DesktopCommand::Dismiss);
        }
        if stroke.modifiers().is_plain() {
            if let Some(ch) = stroke.text() {
                return Some(DesktopCommand::TypeSearchChar(ch));
            }
            return None;
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator decoding Active Tasks rail bindings (`W`/`S`, arrows, `Enter`,
/// `Q`, `Tab`) when [`NavFocus::NavTasks`] is active.
#[derive(Clone, Copy, Debug)]
pub struct TaskRailControls<C> {
    origin: C,
}

impl<C> TaskRailControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for TaskRailControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if focus != NavFocus::NavTasks {
            return self.origin.command(focus, event);
        }
        let Some(stroke) = event.as_key() else {
            return self.origin.command(focus, event);
        };
        if stroke.is_plain_ascii('w') || stroke.is_plain_code(KeyCode::ArrowUp) {
            return Some(DesktopCommand::StepTaskRail(VerticalDirection::Up));
        }
        if stroke.is_plain_ascii('s') || stroke.is_plain_code(KeyCode::ArrowDown) {
            return Some(DesktopCommand::StepTaskRail(VerticalDirection::Down));
        }
        if stroke.is_plain_code(KeyCode::Enter) {
            return Some(DesktopCommand::OpenPickedTask);
        }
        if stroke.is_plain_code(KeyCode::Escape) {
            return Some(DesktopCommand::CancelTaskRailPreview);
        }
        if stroke.is_plain_ascii('q') {
            return Some(DesktopCommand::ClosePickedTask);
        }
        if let Some(dir) = stroke.tab_vertical() {
            return Some(DesktopCommand::StepTaskRail(dir));
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator routing `Alt+Tab` to [`DesktopCommand::ToggleSplitFocus`]
/// whenever `active` is `true` (a 2-Slot Split is active with Intent Search closed) and an app
/// stage is already focused ([`NavFocus::Typing`]), while delegating all other events to `origin`.
#[derive(Clone, Copy, Debug)]
pub struct SplitFocusControls<C> {
    origin: C,
    active: bool,
}

impl<C> SplitFocusControls<C> {
    /// Code-free primary constructor enabling split-half toggling when `active` is `true`.
    #[must_use]
    pub const fn new(origin: C, active: bool) -> Self {
        Self { origin, active }
    }
}

impl<C: DesktopControls> DesktopControls for SplitFocusControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.active
            && focus == NavFocus::Typing
            && event.as_key().is_some_and(|s| s.is_alt_code(KeyCode::Tab))
        {
            return Some(DesktopCommand::ToggleSplitFocus);
        }
        self.origin.command(focus, event)
    }
}

/// Shared keyboard navigation action inside any focused Badger OS Status Pill (Desktop and
/// Installer), serving as the single source of truth for `A`/`D`, arrows, `Tab`/`Shift+Tab`,
/// and `Enter`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusPillKeyAction {
    /// Step horizontally between Status Pill action triggers (`A`/`D`, arrows, `Tab`/`Shift+Tab`).
    Step(NavDirection),
    /// Activate the currently highlighted Status Pill trigger (`Enter`).
    Confirm,
}

impl StatusPillKeyAction {
    /// Secondary constructor decoding a single [`KeyStroke`] inside a focused Status Pill.
    #[must_use]
    pub fn from_stroke(stroke: KeyStroke) -> Option<Self> {
        if stroke.is_plain_ascii('a') || stroke.is_plain_code(KeyCode::ArrowLeft) {
            Some(Self::Step(NavDirection::Left))
        } else if stroke.is_plain_ascii('d') || stroke.is_plain_code(KeyCode::ArrowRight) {
            Some(Self::Step(NavDirection::Right))
        } else if let Some(dir) = stroke.tab_horizontal() {
            Some(Self::Step(dir))
        } else if stroke.is_plain_code(KeyCode::Enter) {
            Some(Self::Confirm)
        } else {
            None
        }
    }
}

/// [`DesktopControls`] decorator decoding Status Pill bindings via [`StatusPillKeyAction`] when
/// [`NavFocus::NavStatus`] is active.
#[derive(Clone, Copy, Debug)]
pub struct StatusPillControls<C> {
    origin: C,
}

impl<C> StatusPillControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for StatusPillControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if focus != NavFocus::NavStatus {
            return self.origin.command(focus, event);
        }
        let Some(stroke) = event.as_key() else {
            return self.origin.command(focus, event);
        };
        if let Some(action) = StatusPillKeyAction::from_stroke(stroke) {
            return Some(match action {
                StatusPillKeyAction::Step(dir) => DesktopCommand::StepStatusPill(dir),
                StatusPillKeyAction::Confirm => DesktopCommand::ConfirmStatusPill,
            });
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator enforcing exclusive Trusted-Path keyboard & click lock while the
/// centered Power modal is open: only `W`/`S`/arrows, `Enter`, and `Escape` are accepted (pair
/// with [`PowerModalPointerControls`] to allow direct clicks on modal options).
#[derive(Clone, Copy, Debug)]
pub struct PowerModalControls<C> {
    origin: C,
    modal: PowerModalState,
}

impl<C> PowerModalControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, modal: PowerModalState) -> Self {
        Self { origin, modal }
    }
}

impl<C: DesktopControls> DesktopControls for PowerModalControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if !self.modal.is_open() {
            return self.origin.command(focus, event);
        }
        let stroke = event.as_key()?;
        if stroke.is_plain_ascii('w') || stroke.is_plain_code(KeyCode::ArrowUp) {
            Some(DesktopCommand::StepPowerModal(VerticalDirection::Up))
        } else if stroke.is_plain_ascii('s') || stroke.is_plain_code(KeyCode::ArrowDown) {
            Some(DesktopCommand::StepPowerModal(VerticalDirection::Down))
        } else if let Some(dir) = stroke.tab_vertical() {
            Some(DesktopCommand::StepPowerModal(dir))
        } else if stroke.is_plain_code(KeyCode::Enter) {
            Some(DesktopCommand::ConfirmPowerModal)
        } else if stroke.is_plain_code(KeyCode::Escape) {
            Some(DesktopCommand::DismissPowerModal)
        } else {
            None
        }
    }
}

/// [`DesktopControls`] decorator mapping [`InputEvent::PointerClick`] coordinates onto options
/// inside an open Trusted-Path Power modal via [`DesktopLayoutMetrics`] (zero nullable fields;
/// wrap around [`PowerModalControls`] so background clicks remain strictly locked).
#[derive(Clone, Copy, Debug)]
pub struct PowerModalPointerControls<C> {
    origin: C,
    modal: PowerModalState,
    metrics: DesktopLayoutMetrics,
}

impl<C> PowerModalPointerControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, modal: PowerModalState, metrics: DesktopLayoutMetrics) -> Self {
        Self {
            origin,
            modal,
            metrics,
        }
    }
}

impl<C: DesktopControls> DesktopControls for PowerModalPointerControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.modal.is_open() {
            if let InputEvent::PointerClick { x, y } = event {
                return self
                    .metrics
                    .power_modal_action_at(x, y)
                    .map(DesktopCommand::SelectPowerAction);
            }
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator locking keyboard and pointer input while the centered
/// [`ErrorModalState`] is open so only `Enter`, `Escape`, or a click dismisses it (must be
/// wrapped inside [`PowerModalControls`] so Trusted-Path Power always retains top priority).
#[derive(Clone, Copy, Debug)]
pub struct ErrorModalControls<C> {
    origin: C,
    modal: ErrorModalState,
}

impl<C> ErrorModalControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, modal: ErrorModalState) -> Self {
        Self { origin, modal }
    }
}

impl<C: DesktopControls> DesktopControls for ErrorModalControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.modal.is_open() {
            return match event {
                InputEvent::PointerClick { .. } => Some(DesktopCommand::DismissErrorModal),
                InputEvent::Key(stroke)
                    if stroke.is_plain_code(KeyCode::Escape)
                        || stroke.is_plain_code(KeyCode::Enter) =>
                {
                    Some(DesktopCommand::DismissErrorModal)
                }
                _ => None,
            };
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator handling the centered `Alt+?` shortcut reference popup:
/// - When open (`popup_open == true`): locks BOTH keyboard and pointer focus so only `Escape` or
///   `Alt+?` dismisses it.
/// - When closed: maps `Alt+?` (layout-independently via [`KeyCap::matches_symbol`]) to
///   [`DesktopCommand::OpenShortcutPopup`] from any mode.
#[derive(Clone, Copy, Debug)]
pub struct ShortcutPopupControls<C> {
    origin: C,
    popup_open: bool,
}

impl<C> ShortcutPopupControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, popup_open: bool) -> Self {
        Self { origin, popup_open }
    }
}

impl<C: DesktopControls> DesktopControls for ShortcutPopupControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.popup_open {
            return match event.as_key() {
                Some(stroke)
                    if stroke.is_plain_code(KeyCode::Escape) || stroke.is_alt_symbol('?') =>
                {
                    Some(DesktopCommand::DismissShortcutPopup)
                }
                _ => None,
            };
        }
        if event.as_key().is_some_and(|s| s.is_alt_symbol('?')) {
            return Some(DesktopCommand::OpenShortcutPopup);
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator mapping non-modal [`InputEvent::PointerClick`] coordinates via
/// [`DesktopLayoutMetrics`] onto desktop chrome triggers (`⚙` Settings, `⏻` Power, Intent Search)
/// while delegating all other events to `origin`.
///
/// Must be wrapped inside [`PowerModalControls`] and [`ShortcutPopupControls`] so modal locks
/// govern clicks without duplicating modal state here.
#[derive(Clone, Copy, Debug)]
pub struct PointerControls<C> {
    origin: C,
    metrics: DesktopLayoutMetrics,
    intent_open: bool,
}

impl<C> PointerControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, metrics: DesktopLayoutMetrics, intent_open: bool) -> Self {
        Self {
            origin,
            metrics,
            intent_open,
        }
    }
}

impl<C: DesktopControls> DesktopControls for PointerControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        let InputEvent::PointerClick { x, y } = event else {
            return self.origin.command(focus, event);
        };
        match self.metrics.hit_region(x, y, self.intent_open) {
            HitRegion::KeyboardButton => Some(DesktopCommand::CycleKeyboard),
            HitRegion::SettingsButton => Some(DesktopCommand::OpenSettings),
            HitRegion::PowerButton => Some(DesktopCommand::OpenPowerModal),
            HitRegion::SearchBar => Some(DesktopCommand::OpenSearch),
            _ => self.origin.command(focus, event),
        }
    }
}

/// [`DesktopControls`] decorator decoding `Ctrl + W/A/S/D` app-size adjustments only when an
/// app stage is focused ([`NavFocus::Typing`]) with Intent Search closed (`A`/`D` = width,
/// `W`/`S` = height).
#[derive(Clone, Copy, Debug)]
pub struct ResizeControls<C> {
    origin: C,
    visibility: SearchVisibility,
}

impl<C> ResizeControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, visibility: SearchVisibility) -> Self {
        Self { origin, visibility }
    }
}

impl<C: DesktopControls> DesktopControls for ResizeControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.visibility != SearchVisibility::Closed || focus != NavFocus::Typing {
            return self.origin.command(focus, event);
        }
        let Some(stroke) = event.as_key() else {
            return self.origin.command(focus, event);
        };
        let step = APP_RESIZE_STEP_PERCENT;
        if stroke.is_ctrl_symbol('a') {
            return Some(DesktopCommand::ResizeFocused { dw: -step, dh: 0 });
        }
        if stroke.is_ctrl_symbol('d') {
            return Some(DesktopCommand::ResizeFocused { dw: step, dh: 0 });
        }
        if stroke.is_ctrl_symbol('w') {
            return Some(DesktopCommand::ResizeFocused { dw: 0, dh: -step });
        }
        if stroke.is_ctrl_symbol('s') {
            return Some(DesktopCommand::ResizeFocused { dw: 0, dh: step });
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator decoding keyboard navigation inside a saved card's interactive
/// title/tag header (`Alt+I` to enter, `A`/`D` or `ArrowLeft`/`ArrowRight` to pick, `Enter` to
/// edit via Intent Search).
#[derive(Clone, Copy, Debug)]
pub struct CardHeaderControls<C> {
    origin: C,
}

impl<C> CardHeaderControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for CardHeaderControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        let Some(stroke) = event.as_key() else {
            return self.origin.command(focus, event);
        };
        if stroke.is_alt_symbol('i') {
            return Some(DesktopCommand::FocusCardHeader);
        }
        if focus != NavFocus::NavHeader {
            return self.origin.command(focus, event);
        }
        if stroke.is_plain_ascii('a') || stroke.is_plain_code(KeyCode::ArrowLeft) {
            return Some(DesktopCommand::StepCardHeader(NavDirection::Left));
        }
        if stroke.is_plain_ascii('d') || stroke.is_plain_code(KeyCode::ArrowRight) {
            return Some(DesktopCommand::StepCardHeader(NavDirection::Right));
        }
        if let Some(dir) = stroke.tab_horizontal() {
            return Some(DesktopCommand::StepCardHeader(dir));
        }
        if stroke.is_plain_code(KeyCode::Enter) {
            return Some(DesktopCommand::ConfirmCardHeader);
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator mapping non-modal [`InputEvent::PointerClick`] coordinates onto
/// interactive card-header slots (`Title`, `#tag`, `+ Tag`) via [`HeaderLayout`] — zero pixel
/// arithmetic in desktop session code.
#[derive(Clone, Copy, Debug)]
pub struct CardHeaderPointerControls<C> {
    origin: C,
    layout: HeaderLayout,
    intent_open: bool,
}

impl<C> CardHeaderPointerControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, layout: HeaderLayout, intent_open: bool) -> Self {
        Self {
            origin,
            layout,
            intent_open,
        }
    }
}

impl<C: DesktopControls> DesktopControls for CardHeaderPointerControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if !self.intent_open {
            if let InputEvent::PointerClick { x, y } = event {
                if let Some(item) = self.layout.item_at(x, y) {
                    return Some(DesktopCommand::ActivateHeaderItem(item));
                }
            }
        }
        self.origin.command(focus, event)
    }
}

/// Typed pointer-interaction policy for the Intent Search surface (zero naked `bool` flags).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntentPointerMode {
    /// Intent Search is hidden; delegate all clicks.
    Closed,
    /// Intent Search is pinned open (e.g. Home screen): tapping a proposal executes it, while
    /// tapping outside does not dismiss.
    Pinned,
    /// Intent Search is an open overlay: tapping a proposal executes it, and tapping outside the
    /// search panel and top-left chrome triggers dismisses it.
    Dismissible,
}

/// [`DesktopControls`] decorator mapping [`InputEvent::PointerClick`] coordinates onto open
/// Intent Search proposal rows (and outside-panel dismissal when [`IntentPointerMode::Dismissible`])
/// via [`DesktopLayoutMetrics`].
#[derive(Clone, Copy, Debug)]
pub struct IntentPointerControls<C> {
    origin: C,
    metrics: DesktopLayoutMetrics,
    mode: IntentPointerMode,
    proposal_count: usize,
}

impl<C> IntentPointerControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        origin: C,
        metrics: DesktopLayoutMetrics,
        mode: IntentPointerMode,
        proposal_count: usize,
    ) -> Self {
        Self {
            origin,
            metrics,
            mode,
            proposal_count,
        }
    }
}

impl<C: DesktopControls> DesktopControls for IntentPointerControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.mode == IntentPointerMode::Closed {
            return self.origin.command(focus, event);
        }
        let InputEvent::PointerClick { x, y } = event else {
            return self.origin.command(focus, event);
        };
        if let Some(index) = self
            .metrics
            .intent_proposal_index_at(x, y, self.proposal_count)
        {
            return Some(DesktopCommand::SelectIntentProposal(index));
        }
        if self.mode == IntentPointerMode::Dismissible {
            match self.metrics.hit_region(x, y, true) {
                HitRegion::KeyboardButton
                | HitRegion::SettingsButton
                | HitRegion::PowerButton
                | HitRegion::SearchBar
                | HitRegion::IntentPanel => {}
                _ => return Some(DesktopCommand::Dismiss),
            }
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator mapping [`InputEvent::PointerClick`] coordinates inside the
/// expanded Active Tasks rail directly onto [`DesktopCommand::JumpTaskIndex`] via
/// [`DesktopLayoutMetrics`].
#[derive(Clone, Copy, Debug)]
pub struct RailPointerControls<C> {
    origin: C,
    metrics: DesktopLayoutMetrics,
    search: SearchVisibility,
    task_count: usize,
}

impl<C> RailPointerControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        origin: C,
        metrics: DesktopLayoutMetrics,
        search: SearchVisibility,
        task_count: usize,
    ) -> Self {
        Self {
            origin,
            metrics,
            search,
            task_count,
        }
    }
}

impl<C: DesktopControls> DesktopControls for RailPointerControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.search == SearchVisibility::Closed {
            if let InputEvent::PointerClick { x, y } = event {
                if self.metrics.hit_region(x, y, false) == HitRegion::Rail {
                    if let Some(index) = self.metrics.rail_task_index_at(x, y, self.task_count) {
                        return Some(DesktopCommand::JumpTaskIndex(index));
                    }
                }
            }
        }
        self.origin.command(focus, event)
    }
}

/// Immutable facade composing the default Badger OS [`DesktopControls`] priority chain over a
/// flat `#![no_std]` [`ControlsChain`] (zero generic nesting, `R15`):
/// `ResizeControls -> SearchControls -> CardHeaderControls -> StatusPillControls -> TaskRailControls -> DirectRegionControls -> AltShortcutControls -> GlobalNavControls`.
#[derive(Clone, Copy, Debug)]
pub struct DesktopKeyControls {
    visibility: SearchVisibility,
}

impl DesktopKeyControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(visibility: SearchVisibility) -> Self {
        Self { visibility }
    }
}

impl DesktopControls for DesktopKeyControls {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        let absent = AbsentControls::new();
        let search = SearchControls::new(absent, self.visibility);
        let direct_region = DirectRegionControls::new(absent);
        let alt_shortcut = AltShortcutControls::new(absent);
        let global_nav = GlobalNavControls::new(absent);
        if self.visibility == SearchVisibility::Open {
            let chain: [&dyn DesktopControls; 4] =
                [&search, &direct_region, &alt_shortcut, &global_nav];
            return ControlsChain::new(&chain).command(NavFocus::Typing, event);
        }
        let resize = ResizeControls::new(absent, self.visibility);
        let card_header = CardHeaderControls::new(absent);
        let status_pill = StatusPillControls::new(absent);
        let task_rail = TaskRailControls::new(absent);
        let chain: [&dyn DesktopControls; 7] = [
            &resize,
            &card_header,
            &status_pill,
            &task_rail,
            &direct_region,
            &alt_shortcut,
            &global_nav,
        ];
        ControlsChain::new(&chain).command(focus, event)
    }
}
