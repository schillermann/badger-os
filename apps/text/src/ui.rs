//! ADR-001 declarative [`UiTreeSource`] projection for [`EditorSession`] plus the composable
//! [`ModeHudUi`] decorator.

use core::fmt::{self, Write as _};

use badger_compositor::{UiFault, UiNode, UiTree, UiTreeSource, MAX_UI_TEXT_BYTES};

use crate::buffer::TextBuffer;
use crate::diagnostics::{BracketDiagnostics, Diagnostic, DiagnosticSource, NullDiagnostics};
use crate::mode::{DocumentKind, EditorMode, ZoomLevel};
use crate::session::EditorSession;
use crate::structure::{ClampedLens, CodeLens, ProseLens, StructureLens};

/// Default maximum visible document lines emitted by [`TextViewportUi`].
pub const DEFAULT_VIEWPORT_LINES: usize = 10;

/// Concrete ADR-001 [`UiTreeSource`] projecting the zoomed viewport window of an
/// [`EditorSession`] into semantic compositor nodes (`Heading`, `List`, `Text`).
#[derive(Debug)]
pub struct TextViewportUi<'a, L, D, const DOC_CAP: usize, const HIST_CAP: usize> {
    session: &'a EditorSession<L, D, DOC_CAP, HIST_CAP>,
    max_lines: usize,
}

impl<'a, L, D, const DOC_CAP: usize, const HIST_CAP: usize>
    TextViewportUi<'a, L, D, DOC_CAP, HIST_CAP>
{
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        session: &'a EditorSession<L, D, DOC_CAP, HIST_CAP>,
        max_lines: usize,
    ) -> Self {
        Self { session, max_lines }
    }
}

impl<L: StructureLens, D: DiagnosticSource, const DOC_CAP: usize, const HIST_CAP: usize>
    UiTreeSource for TextViewportUi<'_, L, D, DOC_CAP, HIST_CAP>
{
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let buf = self.session.buffer();
        let total = buf.line_count();
        let (cursor_line, _) = buf.line_col(self.session.selection().start());
        let kind = self.session.doc_kind();
        let mode = self.session.mode();

        let half = self.max_lines / 2;
        let start_line = cursor_line.saturating_sub(half);
        let mut tree = UiTree::empty();
        let mut emitted = 0usize;

        let mut idx = start_line;
        while idx < total && emitted < self.max_lines {
            if self.session.is_line_visible(idx) {
                if let Some((s, e)) = buf.line_range(idx) {
                    let line = &buf.as_str()[s..e];
                    let node = project_line(line, kind, mode, idx == cursor_line)?;
                    tree = tree.with(0, node)?;
                    emitted += 1;
                }
            }
            idx += 1;
        }

        if emitted == 0 {
            tree = tree.with(0, UiNode::text("(empty)")?)?;
        }
        Ok(tree)
    }
}

/// Immutable HUD metadata rendered by the [`ModeHudUi`] decorator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudState {
    mode: EditorMode,
    zoom: ZoomLevel,
    line: usize,
    col: usize,
    diag_count: usize,
    active_diag: Option<Diagnostic>,
}

impl HudState {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        mode: EditorMode,
        zoom: ZoomLevel,
        line: usize,
        col: usize,
        diag_count: usize,
        active_diag: Option<Diagnostic>,
    ) -> Self {
        Self {
            mode,
            zoom,
            line,
            col,
            diag_count,
            active_diag,
        }
    }

    /// Structured context-aware shortcut hints for the desktop bottom command bar.
    #[must_use]
    pub const fn command_hints(self) -> &'static [badger_compositor::KeyHint] {
        self.mode.command_hints()
    }
}

/// Decorator appending a bottom-pinned [`UiNode::StatusBar`] status/diagnostic strip to any
/// [`UiTreeSource`], visually separated from document text by the compositor.
///
/// When the caret rests on a [`Diagnostic`], the HUD surfaces its message directly in place
/// without intrusive popups.
#[derive(Debug)]
pub struct ModeHudUi<U> {
    origin: U,
    hud: HudState,
}

impl<U> ModeHudUi<U> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: U, hud: HudState) -> Self {
        Self { origin, hud }
    }
}

impl<U: UiTreeSource> UiTreeSource for ModeHudUi<U> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let tree = self.origin.ui_tree()?;
        let mut line = BoundedLine::empty();
        if let Some(diag) = self.hud.active_diag {
            let _ = write!(line, "! {}", diag.message());
        } else if self.hud.diag_count > 0 {
            let _ = write!(
                line,
                "{} | Z{} | Ln {}, Col {} | {} err",
                self.hud.mode.label(),
                self.hud.zoom.level(),
                self.hud.line,
                self.hud.col,
                self.hud.diag_count,
            );
        } else {
            let _ = write!(
                line,
                "{} | Z{} | Ln {}, Col {}",
                self.hud.mode.label(),
                self.hud.zoom.level(),
                self.hud.line,
                self.hud.col,
            );
        }
        tree.with(0, UiNode::status_bar(line.as_str())?)
    }
}

/// Decorator appending a compact, mode-aware shortcut reference [`UiNode::StatusBar`] row to any
/// [`UiTreeSource`].
#[derive(Debug)]
pub struct ShortcutHudUi<U> {
    origin: U,
    mode: EditorMode,
}

impl<U> ShortcutHudUi<U> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: U, mode: EditorMode) -> Self {
        Self { origin, mode }
    }
}

impl<U: UiTreeSource> UiTreeSource for ShortcutHudUi<U> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let tree = self.origin.ui_tree()?;
        tree.with(0, UiNode::status_bar(self.mode.card_shortcut_hint())?)
    }
}

/// Stateless ADR-001 [`UiTreeSource`] projecting a seed text snippet through [`TextViewportUi`]
/// decorated with [`ModeHudUi`] (mirroring `CalculatorUi` in `badger-calc`).
#[derive(Clone, Copy, Debug)]
pub struct TextUi<'a> {
    seed: &'a str,
    doc_kind: DocumentKind,
}

impl<'a> TextUi<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(seed: &'a str, doc_kind: DocumentKind) -> Self {
        Self { seed, doc_kind }
    }

    /// Secondary constructor for a Markdown prose document.
    #[must_use]
    pub const fn prose(seed: &'a str) -> Self {
        Self::new(seed, DocumentKind::Prose)
    }

    /// Secondary constructor for a plain-text source-code document.
    #[must_use]
    pub const fn code(seed: &'a str) -> Self {
        Self::new(seed, DocumentKind::Code)
    }
}

impl UiTreeSource for TextUi<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        const SEED_CAP: usize = 512;
        let clipped = clip_utf8(self.seed, SEED_CAP);
        let buf = TextBuffer::<SEED_CAP>::parse(clipped).unwrap_or_else(|_| TextBuffer::empty());
        match self.doc_kind {
            DocumentKind::Prose => {
                let session = EditorSession::open(
                    buf,
                    DocumentKind::Prose,
                    ClampedLens::new(ProseLens::new()),
                    NullDiagnostics::new(),
                );
                let hud = session.hud();
                ShortcutHudUi::new(
                    ModeHudUi::new(TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES), hud),
                    session.mode(),
                )
                .ui_tree()
            }
            DocumentKind::Code => {
                let session = EditorSession::open(
                    buf,
                    DocumentKind::Code,
                    ClampedLens::new(CodeLens::default()),
                    BracketDiagnostics::new(),
                );
                let hud = session.hud();
                ShortcutHudUi::new(
                    ModeHudUi::new(TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES), hud),
                    session.mode(),
                )
                .ui_tree()
            }
        }
    }
}

fn clip_utf8(text: &str, max_bytes: usize) -> &str {
    let mut end = text.len().min(max_bytes);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn project_line(
    line: &str,
    kind: DocumentKind,
    mode: EditorMode,
    active: bool,
) -> Result<UiNode, UiFault> {
    let prefix = if !active {
        ""
    } else if mode == EditorMode::Navigate {
        "> "
    } else {
        "| "
    };

    if kind == DocumentKind::Prose {
        let trimmed = line.trim_start();
        if let Some(rest) = strip_heading_prefix(trimmed) {
            let mut out = BoundedLine::empty();
            let _ = write!(out, "{prefix}{rest}");
            return UiNode::heading(non_empty(out.as_str()));
        }
        if let Some(rest) = trimmed.strip_prefix("- ") {
            let mut out = BoundedLine::empty();
            let _ = write!(out, "{prefix}{rest}");
            return UiNode::list(non_empty(out.as_str()));
        }
    }

    let mut out = BoundedLine::empty();
    let _ = write!(out, "{prefix}{line}");
    UiNode::text(non_empty(out.as_str()))
}

fn strip_heading_prefix(trimmed: &str) -> Option<&str> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 3 {
        return None;
    }
    trimmed[hashes..].strip_prefix(' ')
}

fn non_empty(text: &str) -> &str {
    if text.is_empty() {
        " "
    } else {
        text
    }
}

struct BoundedLine {
    bytes: [u8; MAX_UI_TEXT_BYTES],
    len: usize,
}

impl BoundedLine {
    const fn empty() -> Self {
        Self {
            bytes: [0u8; MAX_UI_TEXT_BYTES],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl fmt::Write for BoundedLine {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            let need = ch.len_utf8();
            if self.len + need > MAX_UI_TEXT_BYTES {
                break;
            }
            ch.encode_utf8(&mut self.bytes[self.len..self.len + need]);
            self.len += need;
        }
        Ok(())
    }
}
