//! Dual-mode (`Write` / `Navigate`), selection-first, semantic-zoom UTF-8 plain-text editor
//! for Badger OS in Elegant Objects style:
//! - Immutable value objects: [`TextPos`], [`Selection`], [`ZoomLevel`], [`Diagnostic`],
//!   [`DiagnosticList`], [`EditRecord`], [`HudState`].
//! - Small polymorphic contracts: [`StructureLens`], [`FormatRule`], [`DiagnosticSource`],
//!   [`DiagnosticLog`], [`EditorHints`], and [`badger_compositor::UiTreeSource`].
//! - Concrete implementations & fakes: [`ProseLens`], [`CodeLens`], [`FakeStructureLens`],
//!   [`WrapToggle`], [`HeadingCycleRule`], [`ListToggleRule`], [`MarkdownFormat`],
//!   [`NullDiagnostics`], [`BracketDiagnostics`], [`FakeDiagnostics`], [`RingDiagnosticLog`],
//!   [`ModeHints`], [`TextViewportUi`].
//! - Composable decorators: [`ClampedLens`], [`BoundedLens`], [`ProseOnlyFormat`],
//!   [`BoundedDiagnostics`], [`SeverityFilteredDiagnostics`], [`AuditedDiagnostics`],
//!   [`ClipboardHints`], [`SelectionHints`], [`ModeHudUi`].
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![no_std]
#![forbid(unsafe_code)]

mod buffer;
mod commands;
mod diagnostics;
mod format;
mod host;
mod keymap;
mod mode;
mod session;
mod storage;
mod structure;
mod ui;

pub use badger_storage::{ContentHash, ObjectId, VersionHistory, VersionKind};
pub use buffer::{
    EditRecord, RingHistory, Selection, TextBuffer, TextFault, TextPos, DEFAULT_DOC_BYTES,
    DEFAULT_HISTORY_CAP, MAX_PATCH_BYTES,
};
pub use commands::{EditorCommands, CMD_PREVIOUS_VERSION, CMD_SAVE};
pub use diagnostics::{
    AuditedDiagnostics, BoundedDiagnostics, BracketDiagnostics, Diagnostic, DiagnosticAuditEvent,
    DiagnosticList, DiagnosticLog, DiagnosticSource, FakeDiagnostics, NullDiagnostics,
    RingDiagnosticLog, Severity, SeverityFilteredDiagnostics, DEFAULT_DIAG_LOG_CAP,
    MAX_DIAGNOSTICS, MAX_DIAG_MSG_BYTES,
};
pub use format::{
    FormatRule, HeadingCycleRule, ListToggleRule, MarkdownFormat, ProseOnlyFormat, RecordedFormat,
    WrapToggle,
};
pub use host::{
    FakeTextHost, NoteSnapshot, PersistedNotesHost, SaveChromeHost, SaveStatusHost,
    TextDocumentHost, DEFAULT_HOSTED_NOTES,
};
pub use keymap::{DualModeKeymap, FakeKeymap, Keymap, ReadOnlyKeymap, TextKey};
pub use mode::{
    ClipboardHints, Direction, DocumentKind, EditorAction, EditorHints, EditorMode, EditorStrings,
    InlineFormat, JumpTarget, ModeHints, SaveHints, SelectionHints, StaticHints, ZoomLevel,
};
pub use session::{Clipboard, EditorSession, ViewState, MAX_CLIPBOARD_BYTES};
pub use storage::{
    AuditedDocumentStore, AuditedNoteArchive, CommittedVault, DocumentAuditEvent, DocumentAuditLog,
    DocumentAuditOp, DocumentFaultKind, DocumentStore, DocumentStoreFault, FakeDocumentStore,
    FakeNoteArchive, GuardedNoteArchive, IndexedNoteStore, MaxBytesDocumentStore,
    MaxBytesNoteArchive, NoteArchive, NoteTarget, NoteTitle, PortalFileStore,
    ReadOnlyDocumentStore, ReadOnlyNoteArchive, RingDocumentLog, SaveStatus, SavedNote,
    VaultNoteStore, VersionedNoteArchive, DEFAULT_DOC_AUDIT_CAP, DEFAULT_NOTE_AUTOSAVE_RETENTION,
};
pub use structure::{
    BoundedLens, ClampedLens, CodeLens, FakeStructureLens, ProseLens, StructureLens,
    DEFAULT_LENS_WINDOW,
};
pub use ui::{
    AppliedModeHud, AppliedSaveHud, DocumentStats, HudState, ModeHudUi, SavedHudUi, TextUi,
    TextViewportUi, DEFAULT_VIEWPORT_LINES,
};

#[cfg(test)]
mod tests {
    use badger_compositor::{SurfaceGrant, UiLimits, UiTreeSource, ValidatedUiTree};

    use super::*;

    #[test]
    fn utf8_editing_and_undo_redo_round_trip() {
        let buf = TextBuffer::<256>::parse("Grüß Gott").unwrap();
        let mut session = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ClampedLens::new(ProseLens::new()),
            NullDiagnostics::new(),
        );
        // Move past "Grüß" (6 UTF-8 bytes) and insert "!"
        for _ in 0..4 {
            session.apply(EditorAction::Move(Direction::Right)).unwrap();
        }
        session.apply(EditorAction::InsertChar('!')).unwrap();
        assert_eq!(session.text(), "Grüß! Gott");
        assert_eq!(session.undo_depth(), 1);

        session.apply(EditorAction::Undo).unwrap();
        assert_eq!(session.text(), "Grüß Gott");
        assert_eq!(session.redo_depth(), 1);

        session.apply(EditorAction::Redo).unwrap();
        assert_eq!(session.text(), "Grüß! Gott");
    }

    #[test]
    fn prose_selection_first_expansion_and_shrinking() {
        let doc = "# Intro\nHallo Welt. Zweiter Satz.\n\nNeuer Absatz.\n# Ende\nText.";
        let buf = TextBuffer::<256>::parse(doc).unwrap();
        let lens = ClampedLens::new(BoundedLens::new(ProseLens::new(), DEFAULT_LENS_WINDOW));
        let mut session =
            EditorSession::open(buf, DocumentKind::Prose, lens, NullDiagnostics::new());

        // Move onto "Hallo"
        session.apply(EditorAction::Move(Direction::Down)).unwrap();
        session.apply(EditorAction::ToggleMode).unwrap();
        assert_eq!(session.mode(), EditorMode::Navigate);
        assert_eq!(session.selection().slice_in(session.text()), "H");

        // Expand: char -> word -> sentence -> paragraph -> section
        session.apply(EditorAction::ExpandSelection).unwrap();
        assert_eq!(session.selection().slice_in(session.text()), "Hallo");

        session.apply(EditorAction::ExpandSelection).unwrap();
        assert_eq!(session.selection().slice_in(session.text()), "Hallo Welt.");

        session.apply(EditorAction::ExpandSelection).unwrap();
        assert_eq!(
            session.selection().slice_in(session.text()),
            "# Intro\nHallo Welt. Zweiter Satz."
        );

        session.apply(EditorAction::ExpandSelection).unwrap();
        assert_eq!(
            session.selection().slice_in(session.text()),
            "# Intro\nHallo Welt. Zweiter Satz.\n\nNeuer Absatz."
        );

        // Shrink back one step -> paragraph
        session.apply(EditorAction::ShrinkSelection).unwrap();
        assert_eq!(
            session.selection().slice_in(session.text()),
            "# Intro\nHallo Welt. Zweiter Satz."
        );
    }

    #[test]
    fn code_selection_expansion_and_semantic_zoom() {
        let code = "fn alpha() {\n    let x = compute(a, b);\n}\nfn beta() {\n    return;\n}";
        let buf = TextBuffer::<256>::parse(code).unwrap();
        let lens = ClampedLens::new(CodeLens::new(4));
        let mut session =
            EditorSession::open(buf, DocumentKind::Code, lens, BracketDiagnostics::new());

        // Zoom out to OUTLINE (indent 0 only: `fn alpha() {`, `}`, `fn beta() {`, `}`)
        session.apply(EditorAction::ToggleMode).unwrap();
        session.apply(EditorAction::ZoomOut).unwrap();
        session.apply(EditorAction::ZoomOut).unwrap();
        assert_eq!(session.zoom(), ZoomLevel::OUTLINE);

        // Moving down skips the indented body line `    let x = ...`
        session.apply(EditorAction::Move(Direction::Down)).unwrap();
        assert_eq!(session.buffer().line_col(session.selection().start()).0, 2);
        session.apply(EditorAction::Move(Direction::Down)).unwrap();
        assert_eq!(session.buffer().line_col(session.selection().start()).0, 3);

        // Pressing ToggleMode drills back into DETAIL mode at `fn beta() {` without shifting cursor
        session.apply(EditorAction::ToggleMode).unwrap();
        assert_eq!(session.mode(), EditorMode::Write);
        assert_eq!(session.zoom(), ZoomLevel::DETAIL);
        assert_eq!(
            session.buffer().line_col(session.selection().start()),
            (3, 0)
        );
    }

    #[test]
    fn markdown_format_toggles_and_prose_only_guard() {
        let buf = TextBuffer::<256>::parse("Hello world").unwrap();
        let mut prose = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );
        prose.apply(EditorAction::ToggleMode).unwrap();
        prose.apply(EditorAction::ExpandSelection).unwrap(); // "Hello"
        prose
            .apply(EditorAction::Format(InlineFormat::Bold))
            .unwrap();
        assert_eq!(prose.text(), "**Hello** world");
        // RecordedFormat decorator makes Markdown toggles undoable
        prose.apply(EditorAction::Undo).unwrap();
        assert_eq!(prose.text(), "Hello world");
        prose.apply(EditorAction::Redo).unwrap();
        assert_eq!(prose.text(), "**Hello** world");
        // Toggle off
        prose
            .apply(EditorAction::Format(InlineFormat::Bold))
            .unwrap();
        assert_eq!(prose.text(), "Hello world");

        // Heading cycle & list toggle
        prose
            .apply(EditorAction::Format(InlineFormat::HeadingCycle))
            .unwrap();
        assert_eq!(prose.text(), "# Hello world");
        prose
            .apply(EditorAction::Format(InlineFormat::HeadingCycle))
            .unwrap();
        assert_eq!(prose.text(), "## Hello world");
        prose
            .apply(EditorAction::Format(InlineFormat::ListToggle))
            .unwrap();
        assert_eq!(prose.text(), "- ## Hello world");

        // Code document ignores Markdown formatting via ProseOnlyFormat decorator
        let mut code = EditorSession::open(
            buf,
            DocumentKind::Code,
            CodeLens::default(),
            NullDiagnostics::new(),
        );
        code.apply(EditorAction::ToggleMode).unwrap();
        code.apply(EditorAction::ExpandSelection).unwrap();
        code.apply(EditorAction::Format(InlineFormat::Bold))
            .unwrap();
        assert_eq!(code.text(), "Hello world");
    }

    #[test]
    fn diagnostics_decorators_and_jump_to_error() {
        let code = "fn broken(a, b {\n    let x = [1, 2;\n}";
        let buf = TextBuffer::<256>::parse(code).unwrap();
        let mut filtered =
            SeverityFilteredDiagnostics::new(BracketDiagnostics::new(), Severity::Warning);
        let mut bounded = BoundedDiagnostics::new(&mut filtered as &mut dyn DiagnosticSource, 4);
        let diag = AuditedDiagnostics::new(
            &mut bounded as &mut dyn DiagnosticSource,
            RingDiagnosticLog::<8>::empty(),
        );
        let mut session = EditorSession::open(buf, DocumentKind::Code, CodeLens::default(), diag);

        assert!(!session.diagnostics().is_empty());
        assert_eq!(session.diag_source().log().len(), 1);

        session.apply(EditorAction::JumpToNextDiagnostic).unwrap();
        let at_cursor = session.diagnostics().at(session.selection().start());
        assert!(at_cursor.is_some());
    }

    #[test]
    fn fake_lens_and_fake_diagnostics_compose_with_decorators() {
        let fake_lens = ClampedLens::new(FakeStructureLens::new(
            Selection::span(0, 999),
            Selection::span(0, 1),
            ZoomLevel::new(0),
        ));
        let fake_diags = BoundedDiagnostics::new(
            FakeDiagnostics::new(
                DiagnosticList::empty()
                    .with(Diagnostic::from_message(
                        Selection::span(0, 3),
                        Severity::Hint,
                        "style hint",
                    ))
                    .with(Diagnostic::from_message(
                        Selection::span(4, 7),
                        Severity::Error,
                        "typo",
                    )),
            ),
            1,
        );
        let buf = TextBuffer::<64>::parse("abc def").unwrap();
        let mut session = EditorSession::open(buf, DocumentKind::Prose, fake_lens, fake_diags);
        assert_eq!(session.diagnostics().len(), 1);
        session.apply(EditorAction::ExpandSelection).unwrap();
        // ClampedLens guarantees 999 is clamped to doc length 7
        assert_eq!(session.selection(), Selection::span(0, 7));
    }

    #[test]
    fn declarative_ui_viewport_and_mode_hud_decorator_pass_adr001_pipeline() {
        let doc = "# Title\n- item one\nBody line";
        let buf = TextBuffer::<256>::parse(doc).unwrap();
        let fake_diags = FakeDiagnostics::new(DiagnosticList::empty().with(
            Diagnostic::from_message(Selection::span(0, 7), Severity::Warning, "check title"),
        ));
        let session = EditorSession::open(buf, DocumentKind::Prose, ProseLens::new(), fake_diags);

        let viewport = TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES);
        let hud = session.hud();
        let with_hud = ModeHudUi::new(viewport, hud);
        let mut pipeline =
            ValidatedUiTree::new(with_hud, UiLimits::default(), SurfaceGrant::DeclarativeOnly);
        let tree = pipeline.ui_tree().unwrap();
        // 3 document lines + HeaderMeta (lines/words/err) + StatusBar (active diagnostic only)
        assert_eq!(tree.len(), 5);
        assert!(matches!(
            tree.get(0).unwrap().node(),
            badger_compositor::UiNode::EditableLine {
                style: badger_compositor::TextLineStyle::Heading,
                cursor_start: 0,
                cursor_end: 0,
                ..
            }
        ));
        assert_eq!(tree.get(0).unwrap().node().text_str(), "Title");
        assert_eq!(tree.get(1).unwrap().node().text_str(), "item one");
        assert_eq!(tree.get(2).unwrap().node().text_str(), "Body line");
        assert!(matches!(
            tree.get(3).unwrap().node(),
            badger_compositor::UiNode::HeaderMeta(_)
        ));
        assert_eq!(
            tree.get(3).unwrap().node().text_str(),
            "3 lines | 7 words | 1 err"
        );
        assert!(matches!(
            tree.get(4).unwrap().node(),
            badger_compositor::UiNode::StatusBar(_)
        ));
        assert_eq!(tree.get(4).unwrap().node().text_str(), "! check title");
        assert_eq!(
            hud.command_hints()[0],
            badger_compositor::KeyHint::new("ESC", "NAVIGATE")
        );
        assert_eq!(
            EditorMode::Navigate.command_hints()[0],
            badger_compositor::KeyHint::new("WASD", "MOVE")
        );
    }

    #[test]
    fn inline_caret_and_navigate_selection_are_visible_at_exact_column_and_windowed() {
        let doc = "Hello world\n\n0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMN";
        let buf = TextBuffer::<256>::parse(doc).unwrap();
        let mut session = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );

        // Move right 5 columns in Write mode -> unmodified text with compositor caret at col 5
        for _ in 0..5 {
            session.apply(EditorAction::Move(Direction::Right)).unwrap();
        }
        let tree = TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES)
            .ui_tree()
            .unwrap();
        assert_eq!(tree.get(0).unwrap().node().text_str(), "Hello world");
        assert!(matches!(
            tree.get(0).unwrap().node(),
            badger_compositor::UiNode::EditableLine {
                style: badger_compositor::TextLineStyle::Body,
                cursor_start: 5,
                cursor_end: 5,
                ..
            }
        ));

        // Move down to empty line -> caret at col 0 with empty unmodified text
        session.apply(EditorAction::Move(Direction::Down)).unwrap();
        let tree = TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES)
            .ui_tree()
            .unwrap();
        assert_eq!(tree.get(1).unwrap().node().text_str(), "");
        assert!(matches!(
            tree.get(1).unwrap().node(),
            badger_compositor::UiNode::EditableLine {
                cursor_start: 0,
                cursor_end: 0,
                ..
            }
        ));

        // Move down to long line (> 40 bytes) and advance to column 45 -> horizontal window keeps caret inside slice
        session.apply(EditorAction::Move(Direction::Down)).unwrap();
        for _ in 0..45 {
            session.apply(EditorAction::Move(Direction::Right)).unwrap();
        }
        let tree = TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES)
            .ui_tree()
            .unwrap();
        let long_node = tree.get(2).unwrap().node();
        let badger_compositor::UiNode::EditableLine {
            text,
            cursor_start,
            cursor_end,
            ..
        } = long_node
        else {
            panic!("expected EditableLine");
        };
        assert_eq!(cursor_start, cursor_end);
        assert!(usize::from(cursor_start) <= text.as_str().chars().count());
        assert_eq!(
            text.as_str().chars().nth(usize::from(cursor_start)),
            Some('J')
        );

        // Switch to Navigate mode on first line -> 1-cell block highlight [0..1) without altering text
        session.apply(EditorAction::Move(Direction::Up)).unwrap();
        session.apply(EditorAction::Move(Direction::Up)).unwrap();
        session.apply(EditorAction::ToggleMode).unwrap();
        let tree = TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES)
            .ui_tree()
            .unwrap();
        assert_eq!(tree.get(0).unwrap().node().text_str(), "Hello world");
        assert!(matches!(
            tree.get(0).unwrap().node(),
            badger_compositor::UiNode::EditableLine {
                cursor_start: 0,
                cursor_end: 1,
                ..
            }
        ));

        // Expand selection to the word "Hello" -> highlight span [0..5) with unmodified text
        session.apply(EditorAction::ExpandSelection).unwrap();
        let tree = TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES)
            .ui_tree()
            .unwrap();
        assert_eq!(tree.get(0).unwrap().node().text_str(), "Hello world");
        assert!(matches!(
            tree.get(0).unwrap().node(),
            badger_compositor::UiNode::EditableLine {
                cursor_start: 0,
                cursor_end: 5,
                ..
            }
        ));

        // Progressive-disclosure OS command bar hints adapt to selection state.
        assert_eq!(
            session.command_hints()[0],
            badger_compositor::KeyHint::new("E/Q", "EXPAND/SHRINK")
        );
        assert_eq!(
            session.command_hints()[1],
            badger_compositor::KeyHint::new("B/K/H/L", "BOLD/ITALIC/HEAD/LIST")
        );
        // Moving in Navigate mode collapses selection back to idle Navigate hints.
        session.apply(EditorAction::Move(Direction::Right)).unwrap();
        assert_eq!(
            session.command_hints()[0],
            badger_compositor::KeyHint::new("WASD", "MOVE")
        );
        assert_eq!(
            session.command_hints()[1],
            badger_compositor::KeyHint::new("E", "SELECT")
        );
    }

    #[test]
    fn move_lines_up_and_down_and_clipboard_cut_paste() {
        let buf = TextBuffer::<128>::parse("first\nsecond\nthird").unwrap();
        let mut session = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );
        // Move to "second" and shift it up
        session.apply(EditorAction::Move(Direction::Down)).unwrap();
        session.apply(EditorAction::MoveSelectionUp).unwrap();
        assert_eq!(session.text(), "second\nfirst\nthird");

        // Cut "second" and paste at end
        session.apply(EditorAction::ToggleMode).unwrap();
        session.apply(EditorAction::ExpandSelection).unwrap();
        session.apply(EditorAction::Cut).unwrap();
        assert_eq!(session.text(), "\nfirst\nthird");
        session.apply(EditorAction::Paste).unwrap();
        assert_eq!(session.text(), "second\nfirst\nthird");
    }

    #[test]
    fn navigate_hints_surface_paste_when_clipboard_is_non_empty() {
        let buf = TextBuffer::<128>::parse("alpha beta").unwrap();
        let mut session = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );
        session.apply(EditorAction::ToggleMode).unwrap();
        // Idle Navigate mode with empty clipboard hides Paste.
        assert!(!session
            .command_hints()
            .contains(&badger_compositor::KeyHint::new("V", "PASTE")));

        // Select "alpha", copy it, then navigate away with WASD / arrows.
        session.apply(EditorAction::ExpandSelection).unwrap();
        session.apply(EditorAction::Copy).unwrap();
        session.apply(EditorAction::Move(Direction::Right)).unwrap();

        assert!(session.command_hints().len() >= 4);
        assert_eq!(
            session.command_hints()[2],
            badger_compositor::KeyHint::new("V", "PASTE")
        );
        assert_eq!(
            session.hud().command_hints()[2],
            badger_compositor::KeyHint::new("V", "PASTE")
        );

        // Decorator precedence: SelectionHints overrides ClipboardHints in Navigate mode,
        // and Write mode ignores both decorators.
        let nav_selected = SelectionHints::new(
            ClipboardHints::new(
                ModeHints::new(EditorMode::Navigate),
                EditorMode::Navigate,
                true,
            ),
            EditorMode::Navigate,
            true,
        );
        assert_eq!(
            nav_selected.hints()[0],
            badger_compositor::KeyHint::new("E/Q", "EXPAND/SHRINK")
        );
        let write_with_clip = SelectionHints::new(
            ClipboardHints::new(ModeHints::new(EditorMode::Write), EditorMode::Write, true),
            EditorMode::Write,
            true,
        );
        assert_eq!(
            write_with_clip.hints()[0],
            badger_compositor::KeyHint::new("ESC", "NAVIGATE")
        );
    }

    #[test]
    fn dual_mode_keymap_and_read_only_decorator_filter_mutations() {
        let map = DualModeKeymap::new();
        assert_eq!(
            map.translate(EditorMode::Write, TextKey::Escape),
            Some(EditorAction::ToggleMode)
        );
        assert_eq!(
            map.translate(EditorMode::Write, TextKey::Char('b')),
            Some(EditorAction::InsertChar('b'))
        );
        assert_eq!(
            map.translate(EditorMode::Navigate, TextKey::Char('b')),
            Some(EditorAction::Format(InlineFormat::Bold))
        );
        assert_eq!(
            map.translate(EditorMode::Navigate, TextKey::Char('e')),
            Some(EditorAction::ExpandSelection)
        );
        assert_eq!(
            map.translate(EditorMode::Navigate, TextKey::Char('Q')),
            Some(EditorAction::Jump(JumpTarget::PrevWord))
        );
        assert_eq!(
            map.translate(EditorMode::Navigate, TextKey::Char('E')),
            Some(EditorAction::Jump(JumpTarget::NextWord))
        );
        assert_eq!(
            map.translate(EditorMode::Navigate, TextKey::Char('A')),
            Some(EditorAction::Jump(JumpTarget::LineStart))
        );
        assert_eq!(
            map.translate(EditorMode::Navigate, TextKey::Char('D')),
            Some(EditorAction::Jump(JumpTarget::LineEnd))
        );
        assert_eq!(
            map.translate(EditorMode::Navigate, TextKey::Char('g')),
            Some(EditorAction::Jump(JumpTarget::DocStart))
        );
        assert_eq!(
            map.translate(EditorMode::Navigate, TextKey::Char('G')),
            Some(EditorAction::Jump(JumpTarget::DocEnd))
        );
        assert_eq!(
            map.translate(EditorMode::Navigate, TextKey::Char('i')),
            None
        );
        assert_eq!(map.translate(EditorMode::Navigate, TextKey::Enter), None);

        let ro = ReadOnlyKeymap::new(map);
        assert_eq!(ro.translate(EditorMode::Navigate, TextKey::Char('b')), None);
        assert_eq!(
            ro.translate(EditorMode::Navigate, TextKey::Char('e')),
            Some(EditorAction::ExpandSelection)
        );
        assert_eq!(
            ro.translate(EditorMode::Navigate, TextKey::Char('D')),
            Some(EditorAction::Jump(JumpTarget::LineEnd))
        );
        assert_eq!(
            ro.translate(EditorMode::Navigate, TextKey::Char('-')),
            Some(EditorAction::ZoomOut)
        );

        let fake = FakeKeymap::new(Some(EditorAction::ZoomIn));
        assert_eq!(
            fake.translate(EditorMode::Write, TextKey::Enter),
            Some(EditorAction::ZoomIn)
        );
    }

    #[test]
    fn toggle_mode_keeps_cursor_in_place_and_nav_jumps_to_boundaries() {
        let buf = TextBuffer::<128>::parse("Alpha\nBeta\nGamma").unwrap();
        let mut session = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );

        // Move to offset 2 ("Al|pha") and toggle Write -> Navigate -> Write: cursor must not drift.
        session.apply(EditorAction::Move(Direction::Right)).unwrap();
        session.apply(EditorAction::Move(Direction::Right)).unwrap();
        assert_eq!(session.selection(), Selection::caret(TextPos::new(2)));

        session.apply(EditorAction::ToggleMode).unwrap();
        assert_eq!(session.mode(), EditorMode::Navigate);
        assert_eq!(session.selection().start(), TextPos::new(2));

        session.apply(EditorAction::ToggleMode).unwrap();
        assert_eq!(session.mode(), EditorMode::Write);
        assert_eq!(session.selection(), Selection::caret(TextPos::new(2)));

        // In Navigate mode: jump to line end, switch to Write, and append at end of line 0.
        session.apply(EditorAction::ToggleMode).unwrap();
        session
            .apply(EditorAction::Jump(JumpTarget::LineEnd))
            .unwrap();
        assert_eq!(session.selection().start(), TextPos::new(5));
        session.apply(EditorAction::ToggleMode).unwrap();
        session.apply(EditorAction::InsertChar('!')).unwrap();
        assert_eq!(session.text(), "Alpha!\nBeta\nGamma");

        // Jump to line start, doc end, and doc start in Navigate mode.
        session.apply(EditorAction::ToggleMode).unwrap();
        session
            .apply(EditorAction::Jump(JumpTarget::LineStart))
            .unwrap();
        assert_eq!(session.selection().start(), TextPos::new(0));

        session
            .apply(EditorAction::Jump(JumpTarget::DocEnd))
            .unwrap();
        assert_eq!(
            session.selection().start(),
            TextPos::new(session.text().len())
        );
        session.apply(EditorAction::ToggleMode).unwrap();
        session.apply(EditorAction::InsertChar('.')).unwrap();
        assert_eq!(session.text(), "Alpha!\nBeta\nGamma.");

        session.apply(EditorAction::ToggleMode).unwrap();
        session
            .apply(EditorAction::Jump(JumpTarget::DocStart))
            .unwrap();
        assert_eq!(session.selection().start(), TextPos::new(0));
        // Idle Navigate hints must expose only a single WRITE shortcut (ESC).
        let write_hints = session
            .command_hints()
            .iter()
            .filter(|h| h.action() == "WRITE")
            .count();
        assert_eq!(write_hints, 1);
    }

    #[test]
    fn nav_word_jumps_handle_utf8_punctuation_and_lines() {
        let buf = TextBuffer::<128>::parse("Grüß Gott, Welt!\nEnde").unwrap();
        let mut session = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );
        session.apply(EditorAction::ToggleMode).unwrap();

        // Forward across UTF-8 word, punctuation, and newline
        session
            .apply(EditorAction::Jump(JumpTarget::NextWord))
            .unwrap();
        assert_eq!(session.selection().slice_in(session.text()), "G");
        assert_eq!(session.selection().start(), TextPos::new(7)); // "Gott"

        session
            .apply(EditorAction::Jump(JumpTarget::NextWord))
            .unwrap();
        assert_eq!(session.selection().slice_in(session.text()), "W"); // "Welt"

        session
            .apply(EditorAction::Jump(JumpTarget::NextWord))
            .unwrap();
        assert_eq!(session.selection().slice_in(session.text()), "E"); // "Ende"

        session
            .apply(EditorAction::Jump(JumpTarget::NextWord))
            .unwrap();
        assert_eq!(
            session.selection().start(),
            TextPos::new(session.text().len())
        );

        // Backward from EOF -> "Ende" -> "Welt" -> "Gott" -> "Grüß"
        session
            .apply(EditorAction::Jump(JumpTarget::PrevWord))
            .unwrap();
        assert_eq!(session.selection().slice_in(session.text()), "E");

        session
            .apply(EditorAction::Jump(JumpTarget::PrevWord))
            .unwrap();
        assert_eq!(session.selection().slice_in(session.text()), "W");

        session
            .apply(EditorAction::Jump(JumpTarget::PrevWord))
            .unwrap();
        assert_eq!(session.selection().slice_in(session.text()), "G");
        assert_eq!(session.selection().start(), TextPos::new(7));

        session
            .apply(EditorAction::Jump(JumpTarget::PrevWord))
            .unwrap();
        assert_eq!(session.selection().start(), TextPos::new(0));
    }

    #[test]
    fn shortcut_sheet_adapts_to_mode_and_document_kind() {
        let buf = TextBuffer::<64>::parse("hello").unwrap();
        let mut prose = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );
        assert_eq!(prose.shortcut_sheet().title(), "TEXT · WRITE");
        assert!(prose
            .shortcut_sheet()
            .entries()
            .iter()
            .any(|h| h.key() == "ESC"));

        prose.apply(EditorAction::ToggleMode).unwrap();
        assert_eq!(prose.shortcut_sheet().title(), "TEXT · NAVI");
        assert!(prose
            .shortcut_sheet()
            .entries()
            .iter()
            .any(|h| h.key() == "B / K"));

        let mut code = EditorSession::open(
            buf,
            DocumentKind::Code,
            CodeLens::default(),
            BracketDiagnostics::new(),
        );
        code.apply(EditorAction::ToggleMode).unwrap();
        assert_eq!(code.shortcut_sheet().title(), "CODE · NAVI");
        assert!(code
            .shortcut_sheet()
            .entries()
            .iter()
            .any(|h| h.key() == "N"));
        assert!(!code
            .shortcut_sheet()
            .entries()
            .iter()
            .any(|h| h.key() == "B / K"));
    }

    #[test]
    fn editor_commands_catalog_and_dispatch_stay_in_sync_for_prose_and_code() {
        let prose_cmds = EditorCommands::new(DocumentKind::Prose);
        for &spec in prose_cmds.specs() {
            assert!(
                prose_cmds.action_for(spec.action_id()).is_some(),
                "every prose command spec must map to an EditorAction"
            );
        }
        assert_eq!(prose_cmds.action_for(21), None);

        let code_cmds = EditorCommands::new(DocumentKind::Code);
        for &spec in code_cmds.specs() {
            assert!(
                code_cmds.action_for(spec.action_id()).is_some(),
                "every code command spec must map to an EditorAction"
            );
        }
        assert_eq!(code_cmds.action_for(17), None);

        // Dispatch Bold (17) and Undo (1) via opaque action IDs on a live session.
        let buf = TextBuffer::<64>::parse("Hello world").unwrap();
        let mut session = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );
        session.apply(EditorAction::ToggleMode).unwrap();
        session.apply(EditorAction::ExpandSelection).unwrap();
        assert!(prose_cmds.dispatch(&mut session, 17));
        assert_eq!(session.text(), "**Hello** world");
        assert!(prose_cmds.dispatch(&mut session, 1));
        assert_eq!(session.text(), "Hello world");
        assert!(!prose_cmds.dispatch(&mut session, 999));
    }

    #[test]
    fn stateless_text_ui_projects_prose_and_code_through_adr001_pipeline() {
        let mut prose = ValidatedUiTree::new(
            TextUi::prose("# Notes\n- First item"),
            UiLimits::default(),
            SurfaceGrant::DeclarativeOnly,
        );
        let prose_tree = prose.ui_tree().unwrap();
        assert_eq!(prose_tree.len(), 3); // EditableLine (Heading) + List + HeaderMeta (no footer!)
        assert!(matches!(
            prose_tree.get(2).unwrap().node(),
            badger_compositor::UiNode::HeaderMeta(_)
        ));
        assert_eq!(
            prose_tree.get(2).unwrap().node().text_str(),
            "2 lines | 5 words"
        );

        let mut code = ValidatedUiTree::new(
            TextUi::code("fn broken(a {\n}"),
            UiLimits::default(),
            SurfaceGrant::DeclarativeOnly,
        );
        let code_tree = code.ui_tree().unwrap();
        // 2 code lines + HeaderMeta reporting line & error count (caret not on error -> no footer)
        assert_eq!(code_tree.len(), 3);
        assert!(matches!(
            code_tree.get(2).unwrap().node(),
            badger_compositor::UiNode::HeaderMeta(_)
        ));
        assert!(code_tree.get(2).unwrap().node().text_str().contains("err"));
    }

    #[test]
    fn adr002_vault_note_store_and_portal_file_store_round_trip_with_decorators() {
        use badger_storage::{
            ContentHash, FakeContentVault, ProjectId, ScopedPath, VaultProjectPortal,
        };

        // 1. Folder-free prose note saved into ContentVault via VaultNoteStore + Audited + MaxBytes
        let mut vault_note = VaultNoteStore::new(FakeContentVault::<16, 1024>::new(64), None);
        let mut bounded_note =
            MaxBytesDocumentStore::new(&mut vault_note as &mut dyn DocumentStore, 64);
        let mut note_store = AuditedDocumentStore::new(
            &mut bounded_note as &mut dyn DocumentStore,
            RingDocumentLog::<8>::empty(),
        );
        let mut note = EditorSession::<_, _, 256>::load_from(
            &mut note_store,
            ClampedLens::new(ProseLens::new()),
            NullDiagnostics::new(),
        )
        .unwrap();
        assert_eq!(note.doc_kind(), DocumentKind::Prose);
        for ch in "# Note\nHello".chars() {
            note.apply(EditorAction::InsertChar(ch)).unwrap();
        }
        let saved_hash = note.save_to(&mut note_store).unwrap();
        assert!(!saved_hash.is_zero());
        assert_eq!(note_store.log().len(), 2); // 1 Load + 1 Save

        // Reload from the exact same store verifies content-addressed persistence
        let reloaded = EditorSession::<_, _, 256>::load_from(
            &mut note_store,
            ClampedLens::new(ProseLens::new()),
            NullDiagnostics::new(),
        )
        .unwrap();
        assert_eq!(reloaded.text(), "# Note\nHello");

        // 2. Git-compatible code file via ProjectTreePortal + PortalFileStore
        let vault = FakeContentVault::<16, 1024>::new(64);
        let portal = VaultProjectPortal::create_empty(vault, ProjectId::new(1).unwrap()).unwrap();
        let path = ScopedPath::parse("src/main.rs").unwrap();
        let mut code_store = PortalFileStore::new(portal, path);
        assert_eq!(code_store.doc_kind(), DocumentKind::Code);

        let code = EditorSession::open(
            TextBuffer::<256>::parse("fn main() {\n    let x = 1;\n}").unwrap(),
            code_store.doc_kind(),
            ClampedLens::new(CodeLens::new(4)),
            BracketDiagnostics::new(),
        );
        let root_hash = code.save_to(&mut code_store).unwrap();
        assert!(!root_hash.is_zero());

        let reloaded_code = EditorSession::<_, _, 256>::load_from(
            &mut code_store,
            ClampedLens::new(CodeLens::new(4)),
            BracketDiagnostics::new(),
        )
        .unwrap();
        assert_eq!(reloaded_code.text(), "fn main() {\n    let x = 1;\n}");
        assert!(reloaded_code.diagnostics().is_empty());

        // 3. ReadOnlyDocumentStore & MaxBytesDocumentStore decorators reject disallowed saves
        let fake = FakeDocumentStore::<64>::new(
            TextBuffer::parse("seed").unwrap(),
            DocumentKind::Prose,
            ContentHash::of(b"seed"),
        );
        let mut ro = ReadOnlyDocumentStore::new(fake.clone());
        assert_eq!(
            code.save_to(&mut ro).unwrap_err(),
            DocumentStoreFault::ReadOnly
        );
        let mut capped = MaxBytesDocumentStore::new(fake, 4);
        assert_eq!(
            code.save_to(&mut capped).unwrap_err(),
            DocumentStoreFault::LimitExceeded {
                bytes: code.text().len(),
                limit: 4,
            }
        );
    }

    #[test]
    fn editor_hints_shortcut_sheet_hud_and_standard_verbs_switch_live_between_languages() {
        use badger_compositor::{CommandText, KeyHint, LanguageTag, StandardVerb};

        // Every EditorCommands spec binds to an OS StandardVerb (zero mixed keyword strings).
        for &spec in EditorCommands::new(DocumentKind::Prose).specs() {
            assert!(matches!(spec.text(), CommandText::Verb(_)));
        }
        assert_eq!(
            EditorCommands::new(DocumentKind::Prose).specs()[0].text(),
            CommandText::Verb(StandardVerb::Undo)
        );

        let buf = TextBuffer::<128>::parse("Hello world\nSecond line").unwrap();
        let mut session = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );

        // English default
        assert_eq!(session.language(), LanguageTag::EN);
        assert_eq!(session.command_hints()[0], KeyHint::new("ESC", "NAVIGATE"));
        assert_eq!(session.shortcut_sheet().title(), "TEXT · WRITE");

        // Switch live to German via regional tag (de-DE -> DE fallback)
        session.set_language(LanguageTag::DE_DE);
        assert_eq!(session.language(), LanguageTag::DE);
        assert_eq!(
            session.command_hints()[0],
            KeyHint::new("ESC", "NAVIGIEREN")
        );
        assert_eq!(session.shortcut_sheet().title(), "TEXT · SCHREIBEN");

        let hud = session.hud();
        let tree = ModeHudUi::new(TextViewportUi::new(&session, DEFAULT_VIEWPORT_LINES), hud)
            .ui_tree()
            .unwrap();
        assert_eq!(
            tree.get(tree.len() - 1).unwrap().node().text_str(),
            "2 Zeilen | 4 Wörter"
        );

        // Unsupported language ("fr") falls back deterministically to English
        session.set_language(LanguageTag::FR);
        assert_eq!(session.language(), LanguageTag::EN);
        assert_eq!(session.command_hints()[0], KeyHint::new("ESC", "NAVIGATE"));
    }

    #[test]
    fn delete_home_and_end_keys_work_in_write_and_navigate_modes() {
        let km = DualModeKeymap::new();
        let buf = TextBuffer::<64>::parse("hello\nworld").unwrap();
        let mut session = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );

        // Write mode: End jumps to line end, Home to line start, Delete removes 'h'.
        session
            .apply(km.translate(session.mode(), TextKey::End).unwrap())
            .unwrap();
        assert_eq!(session.view().selection().start().offset(), 5);
        session
            .apply(km.translate(session.mode(), TextKey::Home).unwrap())
            .unwrap();
        assert_eq!(session.view().selection().start().offset(), 0);
        session
            .apply(km.translate(session.mode(), TextKey::Delete).unwrap())
            .unwrap();
        assert_eq!(session.text(), "ello\nworld");

        // Navigate mode: Home/End jump line boundaries and Delete removes selected char.
        session.apply(EditorAction::ToggleMode).unwrap();
        session
            .apply(km.translate(session.mode(), TextKey::End).unwrap())
            .unwrap();
        assert_eq!(session.view().selection().start().offset(), 4);
        session
            .apply(km.translate(session.mode(), TextKey::Home).unwrap())
            .unwrap();
        assert_eq!(session.view().selection().start().offset(), 0);
        session
            .apply(km.translate(session.mode(), TextKey::Delete).unwrap())
            .unwrap();
        assert_eq!(session.text(), "llo\nworld");
    }

    #[test]
    fn committed_indexed_note_archive_and_persisted_notes_host_compose_decorators() {
        use badger_compositor::{
            AppHost, AppInput, AutoSaveHost, KeyHint, LanguageTag, StandardVerb, TaskId, TaskKind,
            VerifiedAppHost,
        };
        use badger_storage::{
            FakeContentIndex, FakeVersionedObjects, RetainedVersionStore, VersionedObjects,
        };

        // 1. Compose storage + host layers flat via named envelopes and `&mut dyn Trait` (`R15`):
        let clock = badger_compositor::SharedClock::new(0);
        let mut fake_versions = FakeVersionedObjects::<16, 256>::new();
        {
            let mut version_store =
                RetainedVersionStore::new(&mut fake_versions as &mut dyn VersionedObjects, 2);
            let mut versioned_archive = VersionedNoteArchive::new(
                &mut version_store as &mut dyn VersionedObjects,
                FakeContentIndex::new(),
            );
            let mut archive = GuardedNoteArchive::new(
                &mut versioned_archive as &mut dyn NoteArchive,
                128,
                RingDocumentLog::<16>::empty(),
            );
            {
                let mut raw_host = FakeTextHost::<4, 256>::new();
                let id_1 = TaskId::new(1);
                raw_host.spawn(id_1, TaskKind::Note, "");
                // Pure in-memory host does NOT advertise StandardVerb::Save.
                assert!(!raw_host.commands(id_1).iter().any(|spec| {
                    spec.text() == badger_compositor::CommandText::Verb(StandardVerb::Save)
                }));
                raw_host.despawn(id_1);

                let mut persisted = PersistedNotesHost::<_, _, _, 4>::with_clock(
                    &mut raw_host as &mut dyn TextDocumentHost,
                    &mut archive as &mut dyn NoteArchive,
                    &clock,
                );
                let (save_action_id, prev_version_action_id) = {
                    let mut chromed =
                        SaveChromeHost::new(&mut persisted as &mut dyn SaveStatusHost);
                    let mut auto_saved =
                        AutoSaveHost::<_, _, 4>::new(&mut chromed as &mut dyn AppHost, &clock);
                    {
                        let mut host = VerifiedAppHost::declarative_default(
                            &mut auto_saved as &mut dyn AppHost,
                        );
                        host.spawn(id_1, TaskKind::Note, "");
                        // Unsaved Navigate mode surfaces F SAVE via SaveChromeHost -> SaveHints; Write mode stays minimal.
                        assert!(!host
                            .command_hints(id_1)
                            .contains(&KeyHint::new("F", "SAVE")));
                        assert!(host.deliver(id_1, AppInput::Escape));
                        assert_eq!(host.command_hints(id_1)[2], KeyHint::new("F", "SAVE"));
                        assert!(host.deliver(id_1, AppInput::Escape));

                        // Type a Markdown note with a heading -> AutoSaveHost schedules idle save!
                        for ch in "# Einkaufsliste\n- Milch".chars() {
                            assert!(host.deliver(id_1, AppInput::Char(ch)));
                        }
                        let unsaved_tree = host.ui_tree(id_1).unwrap().unwrap();
                        let unsaved_node = unsaved_tree
                            .elements()
                            .find(|el| {
                                matches!(el.node(), badger_compositor::UiNode::HeaderMeta(_))
                            })
                            .unwrap()
                            .node();
                        assert!(
                            unsaved_node.text_str().ends_with("| unsaved"),
                            "got: {}",
                            unsaved_node.text_str()
                        );

                        let save_spec = host
                            .commands(id_1)
                            .iter()
                            .find(|spec| {
                                spec.text()
                                    == badger_compositor::CommandText::Verb(StandardVerb::Save)
                            })
                            .expect("PersistedNotesHost must publish StandardVerb::Save");
                        assert_eq!(save_spec.shortcut(), "F");
                        let save_id = save_spec.action_id();
                        let prev_id = host
                            .commands(id_1)
                            .iter()
                            .find(|spec| {
                                spec.text()
                                    == badger_compositor::CommandText::Verb(
                                        StandardVerb::PreviousVersion,
                                    )
                            })
                            .expect("PersistedNotesHost must publish StandardVerb::PreviousVersion")
                            .action_id();
                        (save_id, prev_id)
                    }
                };
                assert_eq!(persisted.save_status(id_1), Some(SaveStatus::Unsaved));

                // Re-run edit + advance clock 3000 ms -> AutoSaveHost persists rev 1 as rolling AutoSave!
                {
                    let mut chromed =
                        SaveChromeHost::new(&mut persisted as &mut dyn SaveStatusHost);
                    let mut auto_saved =
                        AutoSaveHost::<_, _, 4>::new(&mut chromed as &mut dyn AppHost, &clock);
                    {
                        let mut host = VerifiedAppHost::declarative_default(
                            &mut auto_saved as &mut dyn AppHost,
                        );
                        assert!(host.deliver(id_1, AppInput::Char('!')));
                        assert!(host.deliver(id_1, AppInput::Backspace));
                    }
                    assert!(auto_saved.has_pending(id_1));
                    clock.advance(3_000);
                    assert!(auto_saved.tick());
                }

                let Some(SaveStatus::Saved {
                    hash: hash_1,
                    revision: 1,
                }) = persisted.save_status(id_1)
                else {
                    panic!("expected revision 1 auto-saved status");
                };
                assert_eq!(
                    persisted.history(id_1).head().unwrap().kind(),
                    VersionKind::AutoSave
                );
                assert_eq!(persisted.catalog().len(), 1);
                assert_eq!(
                    persisted.catalog().get(hash_1).unwrap().title().as_str(),
                    "Einkaufsliste"
                );

                // Once saved, SaveHints recedes and HeaderMeta shows "saved"; Navigate `f` promotes to Checkpoint.
                {
                    let mut chromed =
                        SaveChromeHost::new(&mut persisted as &mut dyn SaveStatusHost);
                    let mut host =
                        VerifiedAppHost::declarative_default(&mut chromed as &mut dyn AppHost);
                    assert!(host.deliver(id_1, AppInput::Escape));
                    assert_ne!(host.command_hints(id_1)[2], KeyHint::new("F", "SAVE"));
                    let saved_tree = host.ui_tree(id_1).unwrap().unwrap();
                    let saved_node = saved_tree
                        .elements()
                        .find(|el| matches!(el.node(), badger_compositor::UiNode::HeaderMeta(_)))
                        .unwrap()
                        .node();
                    assert!(
                        saved_node.text_str().ends_with("| saved"),
                        "got: {}",
                        saved_node.text_str()
                    );
                    assert!(host.deliver(id_1, AppInput::Char('f')));
                    assert!(host.deliver(id_1, AppInput::Escape));
                }
                assert_eq!(
                    persisted.history(id_1).head().unwrap().kind(),
                    VersionKind::Checkpoint
                );
                assert_eq!(persisted.history(id_1).len(), 1);

                // Switch live to German -> HeaderMeta and SaveHints localize cleanly; edit marks unsaved.
                {
                    let mut chromed =
                        SaveChromeHost::new(&mut persisted as &mut dyn SaveStatusHost);
                    let mut host =
                        VerifiedAppHost::declarative_default(&mut chromed as &mut dyn AppHost);
                    host.set_language(LanguageTag::DE);
                    let saved_de_tree = host.ui_tree(id_1).unwrap().unwrap();
                    let saved_de_node = saved_de_tree
                        .elements()
                        .find(|el| matches!(el.node(), badger_compositor::UiNode::HeaderMeta(_)))
                        .unwrap()
                        .node();
                    assert!(
                        saved_de_node.text_str().ends_with("| gespeichert"),
                        "got: {}",
                        saved_de_node.text_str()
                    );
                    assert!(host.deliver(id_1, AppInput::Char('!')));
                }
                assert_eq!(persisted.save_status(id_1), Some(SaveStatus::Unsaved));

                // DE Navigate hint shows F SPEICHERN; undoing back to exact saved text restores Saved.
                {
                    let mut chromed =
                        SaveChromeHost::new(&mut persisted as &mut dyn SaveStatusHost);
                    let mut host =
                        VerifiedAppHost::declarative_default(&mut chromed as &mut dyn AppHost);
                    assert!(host.deliver(id_1, AppInput::Escape));
                    assert_eq!(host.command_hints(id_1)[2], KeyHint::new("F", "SPEICHERN"));
                    assert!(host.deliver(id_1, AppInput::Escape));
                    assert!(host.deliver(id_1, AppInput::Action(1))); // CMD_UNDO
                }
                assert_eq!(
                    persisted.save_status(id_1),
                    Some(SaveStatus::Saved {
                        hash: hash_1,
                        revision: 1,
                    })
                );

                // Edit and save via Intent Search AppInput::Action(CMD_SAVE) -> revision 2 replaces old catalog entry.
                {
                    let mut chromed =
                        SaveChromeHost::new(&mut persisted as &mut dyn SaveStatusHost);
                    let mut host =
                        VerifiedAppHost::declarative_default(&mut chromed as &mut dyn AppHost);
                    assert!(host.deliver(id_1, AppInput::Char('\n')));
                    for ch in "- Brot".chars() {
                        assert!(host.deliver(id_1, AppInput::Char(ch)));
                    }
                    assert!(host.deliver(id_1, AppInput::Action(EditorCommands::SAVE_ACTION_ID)));
                }
                let Some(SaveStatus::Saved {
                    hash: hash_2,
                    revision: 2,
                }) = persisted.save_status(id_1)
                else {
                    panic!("expected revision 2 saved status");
                };
                assert_ne!(hash_1, hash_2);
                assert_eq!(persisted.catalog().len(), 1);
                assert!(persisted.catalog().get(hash_1).is_none());
                assert_eq!(persisted.catalog().get(hash_2).unwrap().revision(), 2);

                // Non-destructive time-travel via StandardVerb::PreviousVersion restores rev 1 as rev 3!
                assert!(persisted.deliver(id_1, AppInput::Action(prev_version_action_id)));
                assert_eq!(
                    persisted
                        .inner()
                        .note_snapshot(id_1)
                        .map(NoteSnapshot::text),
                    Some("# Einkaufsliste\n- Milch")
                );
                assert_eq!(
                    persisted.save_status(id_1),
                    Some(SaveStatus::Saved {
                        hash: hash_1,
                        revision: 3,
                    })
                );
                // Triggering PreviousVersion again restores rev 2 ("- Brot") as rev 4 (nothing lost!).
                assert!(persisted.deliver(id_1, AppInput::Action(prev_version_action_id)));
                assert_eq!(
                    persisted
                        .inner()
                        .note_snapshot(id_1)
                        .map(NoteSnapshot::text),
                    Some("# Einkaufsliste\n- Milch\n- Brot")
                );
                assert_eq!(
                    persisted.save_status(id_1),
                    Some(SaveStatus::Saved {
                        hash: hash_2,
                        revision: 4,
                    })
                );

                // Edit without explicit save and close -> AutoSaveHost saves on despawn!
                {
                    let mut chromed =
                        SaveChromeHost::new(&mut persisted as &mut dyn SaveStatusHost);
                    let mut auto_saved =
                        AutoSaveHost::<_, _, 4>::new(&mut chromed as &mut dyn AppHost, &clock);
                    let mut host =
                        VerifiedAppHost::declarative_default(&mut auto_saved as &mut dyn AppHost);
                    assert!(host.deliver(id_1, AppInput::Action(9))); // CMD_DOC_END
                    assert!(host.deliver(id_1, AppInput::Char('\n')));
                    for ch in "- Eier".chars() {
                        assert!(host.deliver(id_1, AppInput::Char(ch)));
                    }
                    host.despawn(id_1);
                }
                let head_after_close = persisted
                    .catalog()
                    .records()
                    .next()
                    .expect("catalog record after close-autosave")
                    .hash();

                // Reopen into task #2 -> exact text, stable ObjectId, & full history preserved!
                let id_2 = TaskId::new(2);
                persisted.spawn(id_2, TaskKind::Note, "");
                persisted
                    .open_saved_note::<256>(id_2, head_after_close)
                    .unwrap();
                assert_eq!(
                    persisted
                        .inner()
                        .note_snapshot(id_2)
                        .map(NoteSnapshot::text),
                    Some("# Einkaufsliste\n- Milch\n- Brot\n- Eier")
                );
                assert_eq!(
                    persisted.save_status(id_2),
                    Some(SaveStatus::Saved {
                        hash: head_after_close,
                        revision: 5,
                    })
                );
                assert!(persisted.history(id_2).len() >= 3);

                // 2. Blank note uses localized fallback title ("Notiz" in DE, "Note" in EN).
                let id_blank = TaskId::new(3);
                persisted.spawn(id_blank, TaskKind::Note, "");
                assert!(persisted.deliver(id_blank, AppInput::Action(save_action_id)));
                let Some(SaveStatus::Saved {
                    hash: blank_hash, ..
                }) = persisted.save_status(id_blank)
                else {
                    panic!("expected blank note saved");
                };
                assert_eq!(
                    persisted
                        .catalog()
                        .get(blank_hash)
                        .unwrap()
                        .title()
                        .as_str(),
                    "Notiz"
                );
            }
            assert!(archive.log().len() >= 5);
        }
        assert!(fake_versions.commits() >= 5);

        // 3. ReadOnlyNoteArchive surfaces failure cleanly in SaveChromeHost -> AppliedSaveHud StatusBar.
        let mut ro_archive = ReadOnlyNoteArchive::new(FakeNoteArchive::<4, 128>::new());
        let mut ro_raw = FakeTextHost::<2, 128>::new();
        let mut ro_persisted = PersistedNotesHost::<_, _, _, 2>::new(
            &mut ro_raw as &mut dyn TextDocumentHost,
            &mut ro_archive as &mut dyn NoteArchive,
        );
        let ro_id = TaskId::new(9);
        let ro_tree = {
            let mut ro_chromed = SaveChromeHost::new(&mut ro_persisted as &mut dyn SaveStatusHost);
            let mut ro_host =
                VerifiedAppHost::declarative_default(&mut ro_chromed as &mut dyn AppHost);
            ro_host.spawn(ro_id, TaskKind::Note, "Locked");
            assert!(ro_host.deliver(ro_id, AppInput::Action(EditorCommands::SAVE_ACTION_ID)));
            ro_host.ui_tree(ro_id).unwrap().unwrap()
        };
        assert_eq!(
            ro_persisted.save_status(ro_id),
            Some(SaveStatus::Failed(DocumentStoreFault::ReadOnly))
        );
        let ro_bar = ro_tree
            .elements()
            .find(|el| matches!(el.node(), badger_compositor::UiNode::StatusBar(_)))
            .unwrap()
            .node();
        assert_eq!(ro_bar.text_str(), "! read-only");
    }

    #[test]
    fn navigate_f_maps_to_save_while_write_f_inserts_text_and_save_hints_compose_cleanly() {
        use badger_compositor::KeyHint;

        let keymap = DualModeKeymap::new();
        assert_eq!(
            keymap.translate(EditorMode::Write, TextKey::Char('f')),
            Some(EditorAction::InsertChar('f'))
        );
        assert_eq!(
            keymap.translate(EditorMode::Navigate, TextKey::Char('f')),
            Some(EditorAction::Save)
        );
        assert_eq!(
            ReadOnlyKeymap::new(keymap).translate(EditorMode::Navigate, TextKey::Char('f')),
            None
        );

        // SaveHints surfaces F SAVE for idle and clipboard Navigate states, preserves selection hints,
        // and leaves Write hints uncluttered.
        let idle_unsaved = SaveHints::new(
            ModeHints::new(EditorMode::Navigate),
            EditorMode::Navigate,
            true,
        );
        assert!(idle_unsaved.hints().contains(&KeyHint::new("F", "SAVE")));

        let clip_unsaved = SaveHints::new(
            ClipboardHints::new(
                ModeHints::new(EditorMode::Navigate),
                EditorMode::Navigate,
                true,
            ),
            EditorMode::Navigate,
            true,
        );
        assert!(clip_unsaved.hints().contains(&KeyHint::new("V", "PASTE")));
        assert!(clip_unsaved.hints().contains(&KeyHint::new("F", "SAVE")));

        let sel_unsaved = SaveHints::new(
            SelectionHints::new(
                ModeHints::new(EditorMode::Navigate),
                EditorMode::Navigate,
                true,
            ),
            EditorMode::Navigate,
            true,
        );
        assert_eq!(sel_unsaved.hints()[0], KeyHint::new("E/Q", "EXPAND/SHRINK"));

        let write_unsaved =
            SaveHints::new(ModeHints::new(EditorMode::Write), EditorMode::Write, true);
        assert!(!write_unsaved.hints().contains(&KeyHint::new("F", "SAVE")));
    }

    #[test]
    fn object_id_bound_user_tags_survive_edits_and_time_travel_without_redundant_note_tag() {
        use badger_storage::{ContentTag, ContentTagStore};

        let mut archive = FakeNoteArchive::<8, 256>::new();
        let rev1 = archive
            .save_note(
                NoteTarget::New,
                VersionKind::Checkpoint,
                100,
                "Notiz",
                "# Projektplan\n- Schritt 1",
            )
            .unwrap();
        let rec1 = archive
            .catalog()
            .get_by_object_id(rev1.object_id())
            .unwrap();
        // Zero redundant `"note"` tag consuming a user tag slot!
        assert_eq!(rec1.tag_count(), 0);

        let arbeit = ContentTag::parse("arbeit").unwrap();
        let wichtig = ContentTag::parse("wichtig").unwrap();
        archive.add_tag(rev1.hash(), arbeit).unwrap();
        archive.add_tag(rev1.hash(), wichtig).unwrap();

        // Save rev 2 with different content -> different ContentHash, same ObjectId, tags intact!
        let rev2 = archive
            .save_note(
                NoteTarget::Existing(rev1.object_id()),
                VersionKind::Checkpoint,
                200,
                "Notiz",
                "# Projektplan 2026\n- Schritt 1\n- Schritt 2",
            )
            .unwrap();
        assert_ne!(rev2.hash(), rev1.hash());
        let rec2 = archive
            .catalog()
            .get_by_object_id(rev1.object_id())
            .unwrap();
        assert_eq!(rec2.hash(), rev2.hash());
        assert!(rec2.has_tag(arbeit));
        assert!(rec2.has_tag(wichtig));
        assert_eq!(archive.catalog().len(), 1);

        // Non-destructive time-travel also preserves tags!
        let rev3 = archive
            .restore_previous(rev1.object_id(), 300, "Notiz")
            .unwrap();
        let rec3 = archive
            .catalog()
            .get_by_object_id(rev1.object_id())
            .unwrap();
        assert_eq!(rec3.hash(), rev3.hash());
        assert!(rec3.has_tag(arbeit));
        assert!(rec3.has_tag(wichtig));

        // Removing a tag updates catalog without touching content hash.
        assert!(archive.remove_tag(rev3.hash(), wichtig).unwrap());
        let rec_after = archive
            .catalog()
            .get_by_object_id(rev1.object_id())
            .unwrap();
        assert!(rec_after.has_tag(arbeit));
        assert!(!rec_after.has_tag(wichtig));
    }

    #[test]
    fn pinned_title_and_replaced_tags_survive_later_saves_and_autosaves() {
        use badger_storage::{
            ContentTag, ContentTagStore, ContentTitle, ContentTitleStore, TitleBinding,
        };

        let mut archive = FakeNoteArchive::<8, 256>::new();
        let rev1 = archive
            .save_note(
                NoteTarget::New,
                VersionKind::Checkpoint,
                100,
                "Notiz",
                "# Erster Entwurf\nText",
            )
            .unwrap();
        assert_eq!(rev1.title().as_str(), "Erster Entwurf");

        let urlaub = ContentTag::parse("urlaub").unwrap();
        let arbeit = ContentTag::parse("arbeit").unwrap();
        let buero = ContentTag::parse("buero").unwrap();
        archive.add_tag(rev1.hash(), urlaub).unwrap();
        archive.add_tag(rev1.hash(), arbeit).unwrap();
        archive.replace_tag(rev1.hash(), arbeit, buero).unwrap();

        let custom = ContentTitle::parse("Jahresplanung 2026").unwrap();
        archive.rename(rev1.hash(), custom).unwrap();

        // Subsequent AutoSave editing line 1 must keep the pinned title and replaced tag order!
        let rev2 = archive
            .save_note(
                NoteTarget::Existing(rev1.object_id()),
                VersionKind::AutoSave,
                200,
                "Notiz",
                "# Andere erste Zeile\nMehr Text",
            )
            .unwrap();
        assert_eq!(rev2.title().as_str(), "Jahresplanung 2026");
        let rec = archive
            .catalog()
            .get_by_object_id(rev1.object_id())
            .unwrap();
        assert_eq!(rec.title().as_str(), "Jahresplanung 2026");
        assert_eq!(rec.title_binding(), TitleBinding::Pinned);
        assert_eq!(rec.tag_at(0), Some(urlaub));
        assert_eq!(rec.tag_at(1), Some(buero));
    }

    #[test]
    fn document_fault_kind_projects_specific_storage_errors_for_en_and_de_status_chrome() {
        use badger_storage::{CatalogFault, DeviceFault, StorageFault, StoreFault, VersionFault};

        let en = EditorStrings::english();
        let de = EditorStrings::german();

        let timeout = DocumentStoreFault::Version(VersionFault::Store(StoreFault::Device(
            DeviceFault::Timeout,
        )));
        assert_eq!(timeout.kind(), DocumentFaultKind::DiskTimeout);
        assert_eq!(SaveStatus::Failed(timeout).label_in(en), "disk timeout");
        assert_eq!(SaveStatus::Failed(timeout).label_in(de), "Laufwerk-Timeout");

        let full = DocumentStoreFault::Catalog(CatalogFault::Storage(StorageFault::Store(
            StoreFault::ReserveExhausted,
        )));
        assert_eq!(full.kind(), DocumentFaultKind::StorageFull);
        assert_eq!(SaveStatus::Failed(full).label_in(en), "storage full");
        assert_eq!(SaveStatus::Failed(full).label_in(de), "Speicher voll");

        let reg_full = DocumentStoreFault::Version(VersionFault::RegistryFull);
        assert_eq!(reg_full.kind(), DocumentFaultKind::RegistryFull);
        assert_eq!(SaveStatus::Failed(reg_full).label_in(en), "catalog full");
        assert_eq!(SaveStatus::Failed(reg_full).label_in(de), "Katalog voll");

        let io = DocumentStoreFault::Version(VersionFault::Store(StoreFault::Device(
            DeviceFault::IoError,
        )));
        assert_eq!(io.kind(), DocumentFaultKind::IoError);
        assert_eq!(SaveStatus::Failed(io).label_in(en), "disk I/O error");
        assert_eq!(SaveStatus::Failed(io).label_in(de), "Laufwerksfehler");
    }
}
