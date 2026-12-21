//! ADR-001 declarative [`UiTreeSource`] projection for [`EditorSession`] plus the composable
//! [`ModeHudUi`] decorator.

use core::fmt::{self, Write as _};

use badger_compositor::{TextLineStyle, UiFault, UiNode, UiTree, UiTreeSource, MAX_UI_TEXT_BYTES};

use crate::buffer::{Selection, TextBuffer};
use crate::diagnostics::{BracketDiagnostics, Diagnostic, DiagnosticSource, NullDiagnostics};
use crate::mode::{DocumentKind, EditorMode, EditorStrings, ZoomLevel};
use crate::session::EditorSession;
use crate::storage::SaveStatus;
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
        let selection = self.session.selection().clamped_in(buf.as_str());
        let (cursor_line, _) = buf.line_col(selection.start());
        let kind = self.session.doc_kind();
        let mode = self.session.mode();

        let half = self.max_lines / 2;
        let start_line = cursor_line.saturating_sub(half);
        let mut tree = UiTree::empty();
        let mut emitted = 0usize;

        let context = LineContext::new(kind, mode, selection);
        let mut idx = start_line;
        while idx < total && emitted < self.max_lines {
            if self.session.is_line_visible(idx) {
                if let Some((s, e)) = buf.line_range(idx) {
                    let source = SourceLine::new(&buf.as_str()[s..e], s, e);
                    let node =
                        ProjectedLine::new(source, context, idx == cursor_line).to_ui_node()?;
                    tree = tree.with(0, node)?;
                    emitted += 1;
                }
            }
            idx += 1;
        }

        if emitted == 0 {
            tree = tree.with(0, UiNode::text(self.session.strings().empty_placeholder())?)?;
        }
        Ok(tree)
    }
}

/// Immutable data-centric document metrics rendered inside the card header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentStats {
    doc_kind: DocumentKind,
    line_count: usize,
    word_count: usize,
    diag_count: usize,
}

impl DocumentStats {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        doc_kind: DocumentKind,
        line_count: usize,
        word_count: usize,
        diag_count: usize,
    ) -> Self {
        Self {
            doc_kind,
            line_count,
            word_count,
            diag_count,
        }
    }

    /// Formats localized data-centric header metadata directly into `out` (tell, don't ask).
    pub fn write_header_meta_in(
        self,
        zoom: ZoomLevel,
        strings: EditorStrings,
        out: &mut impl fmt::Write,
    ) {
        let line_unit = strings.line_unit(self.line_count);
        match self.doc_kind {
            DocumentKind::Prose => {
                let word_unit = strings.word_unit(self.word_count);
                let _ = write!(
                    out,
                    "{} {} | {} {}",
                    self.line_count, line_unit, self.word_count, word_unit,
                );
            }
            DocumentKind::Code => {
                let _ = write!(out, "{} {}", self.line_count, line_unit);
            }
        }
        if self.diag_count > 0 {
            let _ = write!(out, " | {} {}", self.diag_count, strings.err_label());
        }
        if let Some(zoom_label) = zoom.label_in(strings) {
            let _ = write!(out, " | {zoom_label}");
        }
    }

    /// Formats data-centric header metadata directly into `out` (English default).
    pub fn write_header_meta(self, zoom: ZoomLevel, out: &mut impl fmt::Write) {
        self.write_header_meta_in(zoom, EditorStrings::english(), out);
    }
}

/// Immutable HUD metadata rendered by the [`ModeHudUi`] decorator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudState {
    zoom: ZoomLevel,
    stats: DocumentStats,
    hints: &'static [badger_compositor::KeyHint],
    active_diag: Option<Diagnostic>,
    strings: EditorStrings,
}

impl HudState {
    /// Code-free primary constructor binding localized `strings`.
    #[must_use]
    pub const fn with_strings(
        zoom: ZoomLevel,
        stats: DocumentStats,
        hints: &'static [badger_compositor::KeyHint],
        active_diag: Option<Diagnostic>,
        strings: EditorStrings,
    ) -> Self {
        Self {
            zoom,
            stats,
            hints,
            active_diag,
            strings,
        }
    }

    /// Secondary constructor using the English default strings.
    #[must_use]
    pub const fn new(
        zoom: ZoomLevel,
        stats: DocumentStats,
        hints: &'static [badger_compositor::KeyHint],
        active_diag: Option<Diagnostic>,
    ) -> Self {
        Self::with_strings(zoom, stats, hints, active_diag, EditorStrings::english())
    }

    /// Progressive-disclosure shortcut hints for the desktop bottom command bar.
    #[must_use]
    pub const fn command_hints(self) -> &'static [badger_compositor::KeyHint] {
        self.hints
    }
}

/// Decorator publishing data-centric document metadata into the card header via
/// [`UiNode::HeaderMeta`] and appending a bottom [`UiNode::StatusBar`] *only* when the caret
/// rests on an active [`Diagnostic`].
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

/// Non-generic value object applying [`HudState`] header/diagnostic chrome to a [`UiTree`]
/// (compiled once in `badger-text` to keep bare-metal stack frames minimal).
#[derive(Clone, Copy, Debug)]
pub struct AppliedModeHud {
    hud: HudState,
}

impl AppliedModeHud {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(hud: HudState) -> Self {
        Self { hud }
    }

    /// Appends [`HudState`] metadata and active diagnostic bar onto `tree`.
    #[inline(never)]
    pub fn apply(self, mut tree: UiTree) -> Result<UiTree, UiFault> {
        let mut meta = BoundedLine::empty();
        self.hud
            .stats
            .write_header_meta_in(self.hud.zoom, self.hud.strings, &mut meta);
        tree = tree.with(0, UiNode::header_meta(meta.as_str())?)?;

        if let Some(diag) = self.hud.active_diag {
            let mut diag_line = BoundedLine::empty();
            let _ = write!(diag_line, "! {}", diag.message());
            tree = tree.with(0, UiNode::status_bar(diag_line.as_str())?)?;
        }
        Ok(tree)
    }
}

impl<U: UiTreeSource> UiTreeSource for ModeHudUi<U> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let tree = self.origin.ui_tree()?;
        AppliedModeHud::new(self.hud).apply(tree)
    }
}

/// [`UiTreeSource`] decorator enriching `origin`'s [`UiNode::HeaderMeta`] with the localized
/// [`SaveStatus`] (`"saved"` / `"gespeichert"`, `"unsaved"` / `"ungespeichert"`) and appending a
/// bottom [`UiNode::StatusBar`] notice whenever the most recent save failed.
#[derive(Debug)]
pub struct SavedHudUi<U> {
    origin: U,
    status: SaveStatus,
    strings: EditorStrings,
}

impl<U> SavedHudUi<U> {
    /// Code-free primary constructor wrapping `origin` with `status` and localized `strings`.
    #[must_use]
    pub const fn with_strings(origin: U, status: SaveStatus, strings: EditorStrings) -> Self {
        Self {
            origin,
            status,
            strings,
        }
    }

    /// Secondary constructor wrapping `origin` using English default strings.
    #[must_use]
    pub const fn new(origin: U, status: SaveStatus) -> Self {
        Self::with_strings(origin, status, EditorStrings::english())
    }
}

/// Non-generic value object applying localized [`SaveStatus`] chrome to an existing [`UiTree`]
/// (compiled once in `badger-text` to keep bare-metal stack frames tiny).
#[derive(Clone, Copy, Debug)]
pub struct AppliedSaveHud {
    status: SaveStatus,
    strings: EditorStrings,
}

impl AppliedSaveHud {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(status: SaveStatus, strings: EditorStrings) -> Self {
        Self { status, strings }
    }

    /// Enriches `source` with localized save-status header metadata and failure notice.
    #[inline(never)]
    pub fn apply(self, source: UiTree) -> Result<UiTree, UiFault> {
        let badge = self.status.label_in(self.strings);
        let mut enriched = UiTree::empty();
        let mut had_header = false;
        let mut had_status_bar = false;

        for element in source.elements() {
            let depth = element.depth();
            let node = match element.node() {
                UiNode::HeaderMeta(_) => {
                    had_header = true;
                    let mut line = BoundedLine::empty();
                    let _ = write!(line, "{} | {}", element.node().text_str(), badge);
                    UiNode::header_meta(line.as_str())?
                }
                UiNode::StatusBar(_) => {
                    had_status_bar = true;
                    element.node()
                }
                other => other,
            };
            enriched = enriched.with(depth, node)?;
        }

        if !had_header {
            enriched = enriched.with(0, UiNode::header_meta(badge)?)?;
        }

        if let Some(err_label) = self.status.failure_label_in(self.strings) {
            if !had_status_bar {
                let mut err_line = BoundedLine::empty();
                let _ = write!(err_line, "! {err_label}");
                enriched = enriched.with(0, UiNode::status_bar(err_line.as_str())?)?;
            }
        }
        Ok(enriched)
    }
}

impl<U: UiTreeSource> UiTreeSource for SavedHudUi<U> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let source = self.origin.ui_tree()?;
        AppliedSaveHud::new(self.status, self.strings).apply(source)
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
        let clipped = ProjectedLine::utf8_prefix(self.seed, SEED_CAP);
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
                ModeHudUi::new(TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES), hud).ui_tree()
            }
            DocumentKind::Code => {
                let session = EditorSession::open(
                    buf,
                    DocumentKind::Code,
                    ClampedLens::new(CodeLens::default()),
                    BracketDiagnostics::new(),
                );
                let hud = session.hud();
                ModeHudUi::new(TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES), hud).ui_tree()
            }
        }
    }
}

/// Immutable document line slice with its byte range `[start..end)` inside the buffer.
#[derive(Clone, Copy)]
struct SourceLine<'a> {
    text: &'a str,
    start: usize,
    end: usize,
}

impl<'a> SourceLine<'a> {
    const fn new(text: &'a str, start: usize, end: usize) -> Self {
        Self { text, start, end }
    }
}

/// Immutable editor projection context shared across all visible lines in a frame.
#[derive(Clone, Copy)]
struct LineContext {
    kind: DocumentKind,
    mode: EditorMode,
    selection: Selection,
}

impl LineContext {
    const fn new(kind: DocumentKind, mode: EditorMode, selection: Selection) -> Self {
        Self {
            kind,
            mode,
            selection,
        }
    }
}

/// Immutable value object projecting one logical document line (up to [`MAX_UI_TEXT_BYTES`])
/// into its semantic [`UiNode`], leaving soft-wrapping to the compositor's [`SoftWrappedLayout`].
#[derive(Clone, Copy)]
struct ProjectedLine<'a> {
    source: SourceLine<'a>,
    context: LineContext,
    is_cursor_line: bool,
}

impl<'a> ProjectedLine<'a> {
    const fn new(source: SourceLine<'a>, context: LineContext, is_cursor_line: bool) -> Self {
        Self {
            source,
            context,
            is_cursor_line,
        }
    }

    fn classify(&self) -> (TextLineStyle, &'a str) {
        if self.context.kind == DocumentKind::Prose {
            let trimmed = self.source.text.trim_start();
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=3).contains(&hashes) {
                if let Some(rest) = trimmed[hashes..].strip_prefix(' ') {
                    return (TextLineStyle::Heading, rest);
                }
            }
            if let Some(rest) = trimmed.strip_prefix("- ") {
                return (TextLineStyle::List, rest);
            }
        }
        (TextLineStyle::Body, self.source.text)
    }

    fn utf8_prefix(text: &'a str, max_bytes: usize) -> &'a str {
        let mut end = text.len().min(max_bytes);
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        &text[..end]
    }

    fn char_col(slice: &str, byte_offset: usize) -> u16 {
        let mut clamped = byte_offset.min(slice.len());
        while clamped > 0 && !slice.is_char_boundary(clamped) {
            clamped -= 1;
        }
        slice[..clamped].chars().count() as u16
    }

    fn to_ui_node(self) -> Result<UiNode, UiFault> {
        let (style, display) = self.classify();
        let prefix_len = self.source.text.len().saturating_sub(display.len());
        let display_start = self.source.start.saturating_add(prefix_len);
        let bounded = Self::utf8_prefix(display, MAX_UI_TEXT_BYTES);

        let sel_start = self.context.selection.start().offset();
        let sel_end = self.context.selection.end().offset();

        if sel_start < sel_end && sel_start < self.source.end && sel_end > self.source.start {
            let start_col = Self::char_col(bounded, sel_start.saturating_sub(display_start));
            let end_col = Self::char_col(bounded, sel_end.saturating_sub(display_start));
            if start_col < end_col {
                return UiNode::editable_line(bounded, style, start_col, end_col);
            }
        }

        if self.is_cursor_line {
            let col = Self::char_col(bounded, sel_start.saturating_sub(display_start));
            return match self.context.mode {
                EditorMode::Write => UiNode::editable_line(bounded, style, col, col),
                EditorMode::Navigate => {
                    UiNode::editable_line(bounded, style, col, col.saturating_add(1))
                }
            };
        }

        let visible = if bounded.is_empty() { " " } else { bounded };
        match style {
            TextLineStyle::Heading => UiNode::heading(visible),
            TextLineStyle::List => UiNode::list(visible),
            TextLineStyle::Body => UiNode::text(visible),
        }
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
