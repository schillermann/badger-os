//! Live [`EditorSession`] state machine composing a [`TextBuffer`], immutable [`ViewState`],
//! [`StructureLens`], [`DiagnosticSource`], [`RingHistory`], and value-object [`Clipboard`].

use badger_compositor::LanguageTag;
use badger_storage::ContentHash;

use crate::buffer::{
    EditRecord, RingHistory, Selection, TextBuffer, TextFault, TextPos, DEFAULT_DOC_BYTES,
    DEFAULT_HISTORY_CAP,
};
use crate::diagnostics::{DiagnosticList, DiagnosticSource};
use crate::format::{FormatRule, MarkdownFormat, ProseOnlyFormat, RecordedFormat};
use crate::mode::{
    ClipboardHints, Direction, DocumentKind, EditorAction, EditorHints, EditorMode, EditorStrings,
    JumpTarget, ModeHints, SelectionHints, ZoomLevel,
};
use crate::storage::{DocumentStore, DocumentStoreFault};
use crate::structure::StructureLens;
use crate::ui::{DocumentStats, HudState};

/// Maximum UTF-8 bytes held in a [`Clipboard`] value object.
pub const MAX_CLIPBOARD_BYTES: usize = 256;

/// Immutable zero-heap clipboard value object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clipboard {
    bytes: [u8; MAX_CLIPBOARD_BYTES],
    len: usize,
}

impl Default for Clipboard {
    fn default() -> Self {
        Self::empty()
    }
}

impl Clipboard {
    /// Code-free primary constructor.
    #[must_use]
    const fn new(bytes: [u8; MAX_CLIPBOARD_BYTES], len: usize) -> Self {
        Self { bytes, len }
    }

    /// Secondary constructor creating an empty clipboard.
    #[must_use]
    pub const fn empty() -> Self {
        Self::new([0u8; MAX_CLIPBOARD_BYTES], 0)
    }

    /// Secondary constructor copying UTF-8 `text` into a bounded clipboard value.
    pub fn parse(text: &str) -> Result<Self, TextFault> {
        let src = text.as_bytes();
        if src.len() > MAX_CLIPBOARD_BYTES {
            return Err(TextFault::CapacityExceeded);
        }
        let mut bytes = [0u8; MAX_CLIPBOARD_BYTES];
        bytes[..src.len()].copy_from_slice(src);
        Ok(Self::new(bytes, src.len()))
    }

    /// Stored UTF-8 slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }

    /// Returns `true` when the clipboard holds zero bytes.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Immutable editor view/mode value object encapsulating mode, document kind, selection, and zoom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewState {
    mode: EditorMode,
    doc_kind: DocumentKind,
    selection: Selection,
    zoom: ZoomLevel,
}

impl ViewState {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        mode: EditorMode,
        doc_kind: DocumentKind,
        selection: Selection,
        zoom: ZoomLevel,
    ) -> Self {
        Self {
            mode,
            doc_kind,
            selection,
            zoom,
        }
    }

    /// Secondary constructor starting in `Write` mode at offset `0` and full detail.
    #[must_use]
    pub const fn initial(doc_kind: DocumentKind) -> Self {
        Self::new(
            EditorMode::Write,
            doc_kind,
            Selection::caret(TextPos::new(0)),
            ZoomLevel::DETAIL,
        )
    }

    /// Active [`EditorMode`].
    #[must_use]
    pub const fn mode(self) -> EditorMode {
        self.mode
    }

    /// Active [`DocumentKind`].
    #[must_use]
    pub const fn doc_kind(self) -> DocumentKind {
        self.doc_kind
    }

    /// Active [`Selection`].
    #[must_use]
    pub const fn selection(self) -> Selection {
        self.selection
    }

    /// Active semantic [`ZoomLevel`].
    #[must_use]
    pub const fn zoom(self) -> ZoomLevel {
        self.zoom
    }

    /// Returns a copy with an updated [`Selection`].
    #[must_use]
    pub const fn with_selection(self, selection: Selection) -> Self {
        Self::new(self.mode, self.doc_kind, selection, self.zoom)
    }

    /// Returns a copy with an updated [`ZoomLevel`].
    #[must_use]
    pub const fn with_zoom(self, zoom: ZoomLevel) -> Self {
        Self::new(self.mode, self.doc_kind, self.selection, zoom)
    }

    /// Returns a copy entering `Write` mode at `pos` with full detail zoom.
    #[must_use]
    pub const fn writing_at(self, pos: TextPos) -> Self {
        Self::new(
            EditorMode::Write,
            self.doc_kind,
            Selection::caret(pos),
            ZoomLevel::DETAIL,
        )
    }

    /// Returns a copy entering `Navigate` mode with `selection`.
    #[must_use]
    pub const fn navigating(self, selection: Selection) -> Self {
        Self::new(EditorMode::Navigate, self.doc_kind, selection, self.zoom)
    }
}

/// Interactive editor session parameterized over any [`StructureLens`] and [`DiagnosticSource`]
/// (including arbitrary decorator stacks).
#[derive(Clone, Copy, Debug)]
pub struct EditorSession<
    L,
    D,
    const DOC_CAP: usize = DEFAULT_DOC_BYTES,
    const HIST_CAP: usize = DEFAULT_HISTORY_CAP,
> {
    buffer: TextBuffer<DOC_CAP>,
    view: ViewState,
    lens: L,
    diag_source: D,
    diagnostics: DiagnosticList,
    history: RingHistory<HIST_CAP>,
    clipboard: Clipboard,
    strings: EditorStrings,
}

impl<L, D, const DOC_CAP: usize, const HIST_CAP: usize> EditorSession<L, D, DOC_CAP, HIST_CAP> {
    /// Code-free primary constructor wiring the five core collaborators.
    #[must_use]
    pub const fn new(
        buffer: TextBuffer<DOC_CAP>,
        view: ViewState,
        lens: L,
        diag_source: D,
        diagnostics: DiagnosticList,
    ) -> Self {
        Self {
            buffer,
            view,
            lens,
            diag_source,
            diagnostics,
            history: RingHistory::empty(),
            clipboard: Clipboard::empty(),
            strings: EditorStrings::english(),
        }
    }

    /// Current UTF-8 document text.
    #[must_use]
    pub fn text(&self) -> &str {
        self.buffer.as_str()
    }

    /// Borrowed reference to the underlying [`TextBuffer`].
    #[must_use]
    pub const fn buffer(&self) -> &TextBuffer<DOC_CAP> {
        &self.buffer
    }

    /// Immutable [`ViewState`] snapshot.
    #[must_use]
    pub const fn view(&self) -> ViewState {
        self.view
    }

    /// Active [`EditorMode`] (`Write` or `Navigate`).
    #[must_use]
    pub const fn mode(&self) -> EditorMode {
        self.view.mode()
    }

    /// Active [`DocumentKind`] (`Prose` or `Code`).
    #[must_use]
    pub const fn doc_kind(&self) -> DocumentKind {
        self.view.doc_kind()
    }

    /// Active selection-first [`Selection`].
    #[must_use]
    pub const fn selection(&self) -> Selection {
        self.view.selection()
    }

    /// Active semantic [`ZoomLevel`].
    #[must_use]
    pub const fn zoom(&self) -> ZoomLevel {
        self.view.zoom()
    }

    /// Borrowed [`DiagnosticSource`].
    #[must_use]
    pub const fn diag_source(&self) -> &D {
        &self.diag_source
    }

    /// Most recently computed [`DiagnosticList`].
    #[must_use]
    pub const fn diagnostics(&self) -> &DiagnosticList {
        &self.diagnostics
    }

    /// Number of available undo steps.
    #[must_use]
    pub const fn undo_depth(&self) -> usize {
        self.history.undo_depth()
    }

    /// Number of available redo steps.
    #[must_use]
    pub const fn redo_depth(&self) -> usize {
        self.history.redo_depth()
    }

    /// Snapshot of the session's current [`Clipboard`] value.
    #[must_use]
    pub const fn clipboard(&self) -> Clipboard {
        self.clipboard
    }

    /// Synchronizes the session's [`Clipboard`] with a shared desktop clipboard broker.
    pub fn sync_clipboard(&mut self, clipboard: Clipboard) {
        self.clipboard = clipboard;
    }

    /// Active localized [`EditorStrings`] catalog resolved for this session.
    #[must_use]
    pub const fn strings(&self) -> EditorStrings {
        self.strings
    }

    /// Active canonical [`LanguageTag`] resolved for this session.
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.strings.language()
    }

    /// Switches the editor's active UI language live without disturbing document state.
    pub fn set_language(&mut self, language: LanguageTag) {
        self.strings = EditorStrings::for_language(language);
    }

    /// Progressive-disclosure shortcut hints for the desktop bottom command bar, composed via the
    /// [`ModeHints`] -> [`ClipboardHints`] -> [`SelectionHints`] decorator chain.
    #[must_use]
    pub fn command_hints(&self) -> &'static [badger_compositor::KeyHint] {
        let mode = self.view.mode();
        let has_expanded = self
            .view
            .selection()
            .slice_in(self.buffer.as_str())
            .chars()
            .count()
            > 1;
        SelectionHints::with_strings(
            ClipboardHints::with_strings(
                ModeHints::with_strings(mode, self.strings),
                mode,
                !self.clipboard.is_empty(),
                self.strings,
            ),
            mode,
            has_expanded,
            self.strings,
        )
        .hints()
    }

    /// Complete shortcut reference sheet for the `?` popup matching the active mode, document kind,
    /// and language.
    #[must_use]
    pub const fn shortcut_sheet(&self) -> badger_compositor::ShortcutSheet {
        self.view
            .mode()
            .shortcut_sheet_in(self.view.doc_kind(), self.strings)
    }

    /// Produces an immutable [`HudState`] value object describing live document metadata and
    /// active diagnostics for the card header and optional diagnostic strip.
    #[must_use]
    pub fn hud(&self) -> HudState {
        let pos = self.view.selection().start();
        let stats = DocumentStats::new(
            self.view.doc_kind(),
            self.buffer.line_count(),
            self.buffer.as_str().split_whitespace().count(),
            self.diagnostics.len(),
        );
        HudState::with_strings(
            self.view.zoom(),
            stats,
            self.command_hints(),
            self.diagnostics.at(pos),
            self.strings,
        )
    }
}

impl<L: StructureLens, D: DiagnosticSource, const DOC_CAP: usize>
    EditorSession<L, D, DOC_CAP, DEFAULT_HISTORY_CAP>
{
    /// Secondary constructor starting a fresh session on `buffer` and computing initial diagnostics.
    #[must_use]
    pub fn open(
        buffer: TextBuffer<DOC_CAP>,
        doc_kind: DocumentKind,
        lens: L,
        mut diag_source: D,
    ) -> Self {
        let diagnostics = diag_source.diagnose(buffer.as_str());
        Self::new(
            buffer,
            ViewState::initial(doc_kind),
            lens,
            diag_source,
            diagnostics,
        )
    }

    /// Secondary constructor loading a document directly from any ADR-002 [`DocumentStore`].
    pub fn load_from<S: DocumentStore>(
        store: &mut S,
        lens: L,
        diag_source: D,
    ) -> Result<Self, DocumentStoreFault> {
        let buffer = store.load::<DOC_CAP>()?;
        Ok(Self::open(buffer, store.doc_kind(), lens, diag_source))
    }
}

impl<L: StructureLens, D: DiagnosticSource, const DOC_CAP: usize, const HIST_CAP: usize>
    EditorSession<L, D, DOC_CAP, HIST_CAP>
{
    /// Explicitly saves the current UTF-8 buffer to any ADR-002 [`DocumentStore`] (per ADR-004).
    pub fn save_to<S: DocumentStore>(
        &self,
        store: &mut S,
    ) -> Result<ContentHash, DocumentStoreFault> {
        store.save(self.buffer.as_str())
    }

    /// Re-runs the configured [`DiagnosticSource`] against the current document text.
    pub fn refresh_diagnostics(&mut self) {
        self.diagnostics = self.diag_source.diagnose(self.buffer.as_str());
    }

    /// Returns `true` when zero-based `line_idx` is visible under the current semantic zoom.
    #[must_use]
    pub fn is_line_visible(&self, line_idx: usize) -> bool {
        let Some((s, e)) = self.buffer.line_range(line_idx) else {
            return false;
        };
        let line = &self.buffer.as_str()[s..e];
        let prev_blank = if line_idx == 0 {
            true
        } else if let Some((ps, pe)) = self.buffer.line_range(line_idx - 1) {
            self.buffer.as_str()[ps..pe].trim().is_empty()
        } else {
            true
        };
        let depth = self.lens.line_depth(line, prev_blank);
        self.view.zoom().shows(depth)
    }

    /// Applies one abstract [`EditorAction`] to the session.
    pub fn apply(&mut self, action: EditorAction) -> Result<(), TextFault> {
        match action {
            EditorAction::ToggleMode => {
                if self.view.mode() == EditorMode::Navigate {
                    self.view = self.view.writing_at(self.view.selection().start());
                } else {
                    let sel = if self.view.selection().is_empty() && !self.buffer.is_empty() {
                        let start = TextPos::clamped_in(
                            self.buffer.as_str(),
                            self.view.selection().start().offset(),
                        );
                        Selection::new(start, start.next_char_in(self.buffer.as_str()))
                    } else {
                        self.view.selection()
                    };
                    self.view = self.view.navigating(sel);
                }
                Ok(())
            }
            EditorAction::ReplaceSelection => {
                if !self.view.selection().is_empty() {
                    self.replace_selection_recorded("")?;
                }
                self.view = self.view.writing_at(self.view.selection().start());
                Ok(())
            }
            EditorAction::Move(dir) => {
                self.move_cursor(dir);
                Ok(())
            }
            EditorAction::Jump(target) => {
                self.jump_cursor(target);
                Ok(())
            }
            EditorAction::ExpandSelection => {
                let expanded = self
                    .lens
                    .expand(self.buffer.as_str(), self.view.selection());
                self.view = self.view.with_selection(expanded);
                Ok(())
            }
            EditorAction::ShrinkSelection => {
                let shrunk = self
                    .lens
                    .shrink(self.buffer.as_str(), self.view.selection());
                self.view = self.view.with_selection(shrunk);
                Ok(())
            }
            EditorAction::MoveSelectionUp => {
                let next = self.buffer.move_lines_up(self.view.selection())?;
                self.view = self.view.with_selection(next);
                self.refresh_diagnostics();
                Ok(())
            }
            EditorAction::MoveSelectionDown => {
                let next = self.buffer.move_lines_down(self.view.selection())?;
                self.view = self.view.with_selection(next);
                self.refresh_diagnostics();
                Ok(())
            }
            EditorAction::InsertChar(ch) => {
                let mut enc = [0u8; 4];
                let s = ch.encode_utf8(&mut enc);
                self.replace_selection_recorded(s)
            }
            EditorAction::InsertNewline => self.replace_selection_recorded("\n"),
            EditorAction::Backspace => self.delete_backward(),
            EditorAction::Delete => self.delete_forward(),
            EditorAction::Copy => {
                let slice = self.view.selection().slice_in(self.buffer.as_str());
                if slice.is_empty() {
                    return Err(TextFault::EmptyClipboard);
                }
                self.clipboard = Clipboard::parse(slice)?;
                Ok(())
            }
            EditorAction::Cut => {
                let slice = self.view.selection().slice_in(self.buffer.as_str());
                if slice.is_empty() {
                    return Err(TextFault::EmptyClipboard);
                }
                self.clipboard = Clipboard::parse(slice)?;
                self.replace_selection_recorded("")
            }
            EditorAction::Paste => {
                if self.clipboard.is_empty() {
                    return Err(TextFault::EmptyClipboard);
                }
                let clip = self.clipboard;
                self.replace_selection_recorded(clip.as_str())
            }
            EditorAction::Undo => {
                let rec = self.history.pop_undo()?;
                let restored = rec.undo(&mut self.buffer)?;
                self.view = self.view.with_selection(restored);
                self.refresh_diagnostics();
                Ok(())
            }
            EditorAction::Redo => {
                let rec = self.history.pop_redo()?;
                let restored = rec.redo(&mut self.buffer)?;
                self.view = self.view.with_selection(restored);
                self.refresh_diagnostics();
                Ok(())
            }
            EditorAction::Format(fmt) => {
                let mut rule = RecordedFormat::new(
                    ProseOnlyFormat::new(MarkdownFormat::new(fmt), self.view.doc_kind()),
                    &mut self.history,
                );
                let next = rule.apply(&mut self.buffer, self.view.selection())?;
                self.view = self.view.with_selection(next);
                self.refresh_diagnostics();
                Ok(())
            }
            EditorAction::ZoomOut => {
                self.view = self.view.with_zoom(self.view.zoom().zoomed_out());
                Ok(())
            }
            EditorAction::ZoomIn => {
                self.view = self.view.with_zoom(self.view.zoom().zoomed_in());
                Ok(())
            }
            EditorAction::JumpToNextDiagnostic => {
                if let Some(diag) = self.diagnostics.next_after(self.view.selection().start()) {
                    let target = diag.range().clamped_in(self.buffer.as_str());
                    self.view = self
                        .view
                        .with_selection(target)
                        .with_zoom(ZoomLevel::DETAIL);
                }
                Ok(())
            }
            EditorAction::Save => Ok(()),
        }
    }

    fn replace_selection_recorded(&mut self, replacement: &str) -> Result<(), TextFault> {
        let prev_sel = self.view.selection().clamped_in(self.buffer.as_str());
        let start = prev_sel.start();
        let end = prev_sel.end();
        let record = EditRecord::capture(
            start.offset(),
            &self.buffer.as_str()[start.offset()..end.offset()],
            replacement,
            prev_sel,
            Selection::caret(TextPos::new(start.offset() + replacement.len())),
        );
        let next_pos = self.buffer.replace_range(start, end, replacement)?;
        self.view = self.view.with_selection(Selection::caret(next_pos));
        if let Some(rec) = record {
            self.history.push(rec);
        }
        self.refresh_diagnostics();
        Ok(())
    }

    fn delete_backward(&mut self) -> Result<(), TextFault> {
        if !self.view.selection().is_empty() {
            return self.replace_selection_recorded("");
        }
        let end = TextPos::clamped_in(self.buffer.as_str(), self.view.selection().start().offset());
        let start = end.prev_char_in(self.buffer.as_str());
        if start == end {
            return Ok(());
        }
        let prev_sel = self.view.selection();
        let record = EditRecord::capture(
            start.offset(),
            &self.buffer.as_str()[start.offset()..end.offset()],
            "",
            prev_sel,
            Selection::caret(start),
        );
        let next_pos = self.buffer.delete_range(start, end)?;
        self.view = self.view.with_selection(Selection::caret(next_pos));
        if let Some(rec) = record {
            self.history.push(rec);
        }
        self.refresh_diagnostics();
        Ok(())
    }

    fn delete_forward(&mut self) -> Result<(), TextFault> {
        if !self.view.selection().is_empty() {
            return self.replace_selection_recorded("");
        }
        let start =
            TextPos::clamped_in(self.buffer.as_str(), self.view.selection().start().offset());
        let end = start.next_char_in(self.buffer.as_str());
        if start == end {
            return Ok(());
        }
        let prev_sel = self.view.selection();
        let record = EditRecord::capture(
            start.offset(),
            &self.buffer.as_str()[start.offset()..end.offset()],
            "",
            prev_sel,
            Selection::caret(start),
        );
        let next_pos = self.buffer.delete_range(start, end)?;
        self.view = self.view.with_selection(Selection::caret(next_pos));
        if let Some(rec) = record {
            self.history.push(rec);
        }
        self.refresh_diagnostics();
        Ok(())
    }

    fn move_cursor(&mut self, dir: Direction) {
        let text = self.buffer.as_str();
        let cur = TextPos::clamped_in(text, self.view.selection().start().offset());
        let next = match dir {
            Direction::Left => cur.prev_char_in(text),
            Direction::Right => cur.next_char_in(text),
            Direction::Up => self.next_visible_line_pos(cur, false),
            Direction::Down => self.next_visible_line_pos(cur, true),
        };
        let next_sel = self.selection_at(next);
        self.view = self.view.with_selection(next_sel);
    }

    fn jump_cursor(&mut self, target: JumpTarget) {
        let text = self.buffer.as_str();
        let cur = TextPos::clamped_in(text, self.view.selection().start().offset());
        let (line_idx, _) = self.buffer.line_col(cur);
        let next = match target {
            JumpTarget::PrevWord => Self::prev_word_pos(text, cur),
            JumpTarget::NextWord => Self::next_word_pos(text, cur),
            JumpTarget::LineStart => self
                .buffer
                .line_range(line_idx)
                .map_or(TextPos::new(0), |(start, _)| TextPos::new(start)),
            JumpTarget::LineEnd => self
                .buffer
                .line_range(line_idx)
                .map_or(TextPos::new(text.len()), |(_, end)| TextPos::new(end)),
            JumpTarget::DocStart => TextPos::new(0),
            JumpTarget::DocEnd => TextPos::new(text.len()),
        };
        let next_sel = self.selection_at(next);
        self.view = self.view.with_selection(next_sel);
    }

    fn is_word_char(ch: char) -> bool {
        ch.is_alphanumeric() || ch == '_'
    }

    fn next_word_pos(text: &str, cur: TextPos) -> TextPos {
        let start = TextPos::clamped_in(text, cur.offset()).offset();
        let mut iter = text[start..].char_indices().peekable();
        while let Some(&(_, ch)) = iter.peek() {
            if !Self::is_word_char(ch) {
                break;
            }
            iter.next();
        }
        while let Some(&(rel, ch)) = iter.peek() {
            if Self::is_word_char(ch) {
                return TextPos::new(start + rel);
            }
            iter.next();
        }
        TextPos::new(text.len())
    }

    fn prev_word_pos(text: &str, cur: TextPos) -> TextPos {
        let end = TextPos::clamped_in(text, cur.offset()).offset();
        let mut iter = text[..end].char_indices().rev().peekable();
        while let Some(&(_, ch)) = iter.peek() {
            if Self::is_word_char(ch) {
                break;
            }
            iter.next();
        }
        let mut word_start = 0usize;
        while let Some(&(idx, ch)) = iter.peek() {
            if !Self::is_word_char(ch) {
                return TextPos::new(word_start);
            }
            word_start = idx;
            iter.next();
        }
        TextPos::new(word_start)
    }

    fn selection_at(&self, pos: TextPos) -> Selection {
        let text = self.buffer.as_str();
        let clamped = TextPos::clamped_in(text, pos.offset());
        if self.view.mode() == EditorMode::Navigate && !text.is_empty() {
            Selection::new(clamped, clamped.next_char_in(text))
        } else {
            Selection::caret(clamped)
        }
    }

    fn next_visible_line_pos(&self, cur: TextPos, downward: bool) -> TextPos {
        let (cur_line, cur_col) = self.buffer.line_col(cur);
        let total = self.buffer.line_count();
        let mut candidate = cur_line;
        loop {
            if downward {
                if candidate + 1 >= total {
                    return cur;
                }
                candidate += 1;
            } else {
                if candidate == 0 {
                    return cur;
                }
                candidate -= 1;
            }
            if self.is_line_visible(candidate) {
                return self.buffer.pos_at_line_col(candidate, cur_col);
            }
        }
    }
}
