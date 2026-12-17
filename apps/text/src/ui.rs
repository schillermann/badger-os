//! ADR-001 declarative [`UiTreeSource`] projection for [`EditorSession`] plus the composable
//! [`ModeHudUi`] decorator.

use core::fmt::{self, Write as _};

use badger_compositor::{UiFault, UiNode, UiTree, UiTreeSource, MAX_UI_TEXT_BYTES};

use crate::diagnostics::{Diagnostic, DiagnosticSource};
use crate::mode::{DocumentKind, EditorMode, ZoomLevel};
use crate::session::EditorSession;
use crate::structure::StructureLens;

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
}

/// Decorator appending a calm one-line status/diagnostic HUD to any [`UiTreeSource`].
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
                "{} Z{} L{}:{} | {} err",
                self.hud.mode.label(),
                self.hud.zoom.level(),
                self.hud.line,
                self.hud.col,
                self.hud.diag_count,
            );
        } else {
            let _ = write!(
                line,
                "{} Z{} L{}:{}",
                self.hud.mode.label(),
                self.hud.zoom.level(),
                self.hud.line,
                self.hud.col,
            );
        }
        tree.with(0, UiNode::text(line.as_str())?)
    }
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
