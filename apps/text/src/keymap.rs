//! Polymorphic [`Keymap`] contract mapping normalized [`TextKey`] input events into abstract
//! [`EditorAction`]s, with [`DualModeKeymap`], [`FakeKeymap`], and [`ReadOnlyKeymap`] decorator.

use crate::mode::{Direction, EditorAction, EditorMode, InlineFormat, JumpTarget};

/// Normalized, hardware-independent key event consumed by [`Keymap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKey {
    Char(char),
    Backspace,
    Delete,
    Enter,
    Escape,
    Home,
    End,
    Up,
    Down,
    Left,
    Right,
}

/// Small polymorphic contract translating a [`TextKey`] in the active [`EditorMode`] into an
/// optional [`EditorAction`].
pub trait Keymap {
    /// Translates `key` under `mode`, returning `None` when the key has no binding.
    fn translate(&self, mode: EditorMode, key: TextKey) -> Option<EditorAction>;
}

/// Default Badger OS dual-mode keymap (no `CapsLock`; `Esc` toggles `Write <-> Navigate`).
///
/// - `Write` mode: direct typing, arrows, `Enter`, `Backspace`, `Esc` -> `Navigate`.
/// - `Navigate` mode: `W A S D` & arrows move, `Shift+Q/E` (`Q`/`E`) jump previous/next word,
///   `Shift+A/D` (`A`/`D`) jump to line start/end, `g`/`G` jump to document start/end,
///   `Shift+W/S` (`W`/`S`) shift lines, `e`/`q` expand or shrink selection, `b`/`k`/`h`/`l`
///   toggle Markdown format, `-`/`+` semantic zoom, `c`/`x`/`v` clipboard, `u`/`U` undo/redo,
///   `r` replace, `f` save document, `Esc` back to `Write` at the current cursor position, `n`
///   jump to next diagnostic.
#[derive(Clone, Copy, Debug, Default)]
pub struct DualModeKeymap;

impl DualModeKeymap {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Keymap for DualModeKeymap {
    fn translate(&self, mode: EditorMode, key: TextKey) -> Option<EditorAction> {
        match mode {
            EditorMode::Write => match key {
                TextKey::Escape => Some(EditorAction::ToggleMode),
                TextKey::Enter => Some(EditorAction::InsertNewline),
                TextKey::Backspace => Some(EditorAction::Backspace),
                TextKey::Delete => Some(EditorAction::Delete),
                TextKey::Home => Some(EditorAction::Jump(JumpTarget::LineStart)),
                TextKey::End => Some(EditorAction::Jump(JumpTarget::LineEnd)),
                TextKey::Up => Some(EditorAction::Move(Direction::Up)),
                TextKey::Down => Some(EditorAction::Move(Direction::Down)),
                TextKey::Left => Some(EditorAction::Move(Direction::Left)),
                TextKey::Right => Some(EditorAction::Move(Direction::Right)),
                TextKey::Char(ch) => Some(EditorAction::InsertChar(ch)),
            },
            EditorMode::Navigate => match key {
                TextKey::Escape => Some(EditorAction::ToggleMode),
                TextKey::Enter => None,
                TextKey::Backspace | TextKey::Delete => Some(EditorAction::Delete),
                TextKey::Home => Some(EditorAction::Jump(JumpTarget::LineStart)),
                TextKey::End => Some(EditorAction::Jump(JumpTarget::LineEnd)),
                TextKey::Up | TextKey::Char('w') => Some(EditorAction::Move(Direction::Up)),
                TextKey::Down | TextKey::Char('s') => Some(EditorAction::Move(Direction::Down)),
                TextKey::Left | TextKey::Char('a') => Some(EditorAction::Move(Direction::Left)),
                TextKey::Right | TextKey::Char('d') => Some(EditorAction::Move(Direction::Right)),
                TextKey::Char('Q') => Some(EditorAction::Jump(JumpTarget::PrevWord)),
                TextKey::Char('E') => Some(EditorAction::Jump(JumpTarget::NextWord)),
                TextKey::Char('A') => Some(EditorAction::Jump(JumpTarget::LineStart)),
                TextKey::Char('D') => Some(EditorAction::Jump(JumpTarget::LineEnd)),
                TextKey::Char('g') => Some(EditorAction::Jump(JumpTarget::DocStart)),
                TextKey::Char('G') => Some(EditorAction::Jump(JumpTarget::DocEnd)),
                TextKey::Char('W') => Some(EditorAction::MoveSelectionUp),
                TextKey::Char('S') => Some(EditorAction::MoveSelectionDown),
                TextKey::Char('e') => Some(EditorAction::ExpandSelection),
                TextKey::Char('q') => Some(EditorAction::ShrinkSelection),
                TextKey::Char('r') => Some(EditorAction::ReplaceSelection),
                TextKey::Char('c') => Some(EditorAction::Copy),
                TextKey::Char('x') => Some(EditorAction::Cut),
                TextKey::Char('v') => Some(EditorAction::Paste),
                TextKey::Char('u') => Some(EditorAction::Undo),
                TextKey::Char('U') => Some(EditorAction::Redo),
                TextKey::Char('b') => Some(EditorAction::Format(InlineFormat::Bold)),
                TextKey::Char('k') => Some(EditorAction::Format(InlineFormat::Italic)),
                TextKey::Char('h') => Some(EditorAction::Format(InlineFormat::HeadingCycle)),
                TextKey::Char('l') => Some(EditorAction::Format(InlineFormat::ListToggle)),
                TextKey::Char('-') => Some(EditorAction::ZoomOut),
                TextKey::Char('+') | TextKey::Char('=') => Some(EditorAction::ZoomIn),
                TextKey::Char('n') => Some(EditorAction::JumpToNextDiagnostic),
                TextKey::Char('f') => Some(EditorAction::Save),
                TextKey::Char(_) => None,
            },
        }
    }
}

/// Deterministic fake [`Keymap`] for unit tests (Elegant Objects style).
#[derive(Clone, Copy, Debug)]
pub struct FakeKeymap {
    fixed: Option<EditorAction>,
}

impl FakeKeymap {
    /// Code-free primary constructor returning `fixed` for every key.
    #[must_use]
    pub const fn new(fixed: Option<EditorAction>) -> Self {
        Self { fixed }
    }
}

impl Keymap for FakeKeymap {
    fn translate(&self, _mode: EditorMode, _key: TextKey) -> Option<EditorAction> {
        self.fixed
    }
}

/// Decorator filtering out all mutating [`EditorAction`]s for read-only document previews.
#[derive(Clone, Copy, Debug)]
pub struct ReadOnlyKeymap<K> {
    origin: K,
}

impl<K> ReadOnlyKeymap<K> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: K) -> Self {
        Self { origin }
    }
}

impl<K: Keymap> Keymap for ReadOnlyKeymap<K> {
    fn translate(&self, mode: EditorMode, key: TextKey) -> Option<EditorAction> {
        let action = self.origin.translate(mode, key)?;
        match action {
            EditorAction::Move(_)
            | EditorAction::Jump(_)
            | EditorAction::ExpandSelection
            | EditorAction::ShrinkSelection
            | EditorAction::Copy
            | EditorAction::ZoomOut
            | EditorAction::ZoomIn
            | EditorAction::JumpToNextDiagnostic => Some(action),
            _ => None,
        }
    }
}
