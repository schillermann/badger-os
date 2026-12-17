//! Dual-mode (`Write` / `Navigate`), selection-first, semantic-zoom UTF-8 plain-text editor
//! for Badger OS in Elegant Objects style:
//! - Immutable value objects: [`TextPos`], [`Selection`], [`ZoomLevel`], [`Diagnostic`],
//!   [`DiagnosticList`], [`EditRecord`], [`HudState`].
//! - Small polymorphic contracts: [`StructureLens`], [`FormatRule`], [`DiagnosticSource`],
//!   [`DiagnosticLog`], and [`badger_compositor::UiTreeSource`].
//! - Concrete implementations & fakes: [`ProseLens`], [`CodeLens`], [`FakeStructureLens`],
//!   [`WrapToggle`], [`HeadingCycleRule`], [`ListToggleRule`], [`MarkdownFormat`],
//!   [`NullDiagnostics`], [`BracketDiagnostics`], [`FakeDiagnostics`], [`RingDiagnosticLog`],
//!   [`TextViewportUi`].
//! - Composable decorators: [`ClampedLens`], [`BoundedLens`], [`ProseOnlyFormat`],
//!   [`BoundedDiagnostics`], [`SeverityFilteredDiagnostics`], [`AuditedDiagnostics`],
//!   [`ModeHudUi`].
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![no_std]
#![forbid(unsafe_code)]

mod buffer;
mod diagnostics;
mod format;
mod keymap;
mod mode;
mod session;
mod structure;
mod ui;

pub use buffer::{
    EditRecord, RingHistory, Selection, TextBuffer, TextFault, TextPos, DEFAULT_DOC_BYTES,
    DEFAULT_HISTORY_CAP, MAX_PATCH_BYTES,
};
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
pub use keymap::{DualModeKeymap, FakeKeymap, Keymap, ReadOnlyKeymap, TextKey};
pub use mode::{Direction, DocumentKind, EditorAction, EditorMode, InlineFormat, ZoomLevel};
pub use session::{Clipboard, EditorSession, ViewState, MAX_CLIPBOARD_BYTES};
pub use structure::{
    BoundedLens, ClampedLens, CodeLens, FakeStructureLens, ProseLens, StructureLens,
    DEFAULT_LENS_WINDOW,
};
pub use ui::{HudState, ModeHudUi, TextUi, TextViewportUi, DEFAULT_VIEWPORT_LINES};

#[cfg(test)]
mod tests {
    use badger_compositor::{
        BoundedUiTree, CapabilityGatedUiTree, FrozenUiTree, SurfaceGrant, UiLimits, UiTreeSource,
    };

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
        let mut session = EditorSession::open(buf, DocumentKind::Prose, lens, NullDiagnostics::new());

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
        let mut session = EditorSession::open(buf, DocumentKind::Code, lens, BracketDiagnostics::new());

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

        // Pressing EnterWriteAfter drills back into DETAIL mode at `fn beta() {`
        session.apply(EditorAction::EnterWriteAfter).unwrap();
        assert_eq!(session.mode(), EditorMode::Write);
        assert_eq!(session.zoom(), ZoomLevel::DETAIL);
    }

    #[test]
    fn markdown_format_toggles_and_prose_only_guard() {
        let buf = TextBuffer::<256>::parse("Hello world").unwrap();
        let mut prose = EditorSession::open(
            buf.clone(),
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
        code.apply(EditorAction::Format(InlineFormat::Bold)).unwrap();
        assert_eq!(code.text(), "Hello world");
    }

    #[test]
    fn diagnostics_decorators_and_jump_to_error() {
        let code = "fn broken(a, b {\n    let x = [1, 2;\n}";
        let buf = TextBuffer::<256>::parse(code).unwrap();
        let diag = AuditedDiagnostics::new(
            BoundedDiagnostics::new(
                SeverityFilteredDiagnostics::new(BracketDiagnostics::new(), Severity::Warning),
                4,
            ),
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
        let with_hud = ModeHudUi::new(viewport, session.hud());
        let mut pipeline = CapabilityGatedUiTree::new(
            BoundedUiTree::new(FrozenUiTree::new(with_hud), UiLimits::default()),
            SurfaceGrant::DeclarativeOnly,
        );
        let tree = pipeline.ui_tree().unwrap();
        // 3 document lines + 1 HUD line showing the active diagnostic at pos 0
        assert_eq!(tree.len(), 4);
        assert_eq!(tree.get(0).unwrap().node().text_str(), "| Title");
        assert_eq!(tree.get(1).unwrap().node().text_str(), "item one");
        assert_eq!(tree.get(2).unwrap().node().text_str(), "Body line");
        assert_eq!(tree.get(3).unwrap().node().text_str(), "! check title");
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

        let ro = ReadOnlyKeymap::new(map);
        assert_eq!(
            ro.translate(EditorMode::Navigate, TextKey::Char('b')),
            None
        );
        assert_eq!(
            ro.translate(EditorMode::Navigate, TextKey::Char('e')),
            Some(EditorAction::ExpandSelection)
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
    fn stateless_text_ui_projects_prose_and_code_through_adr001_pipeline() {
        let mut prose = CapabilityGatedUiTree::new(
            BoundedUiTree::new(
                FrozenUiTree::new(TextUi::prose("# Notes\n- First item")),
                UiLimits::default(),
            ),
            SurfaceGrant::DeclarativeOnly,
        );
        let prose_tree = prose.ui_tree().unwrap();
        assert_eq!(prose_tree.len(), 3); // Heading + List + HUD

        let mut code = CapabilityGatedUiTree::new(
            BoundedUiTree::new(
                FrozenUiTree::new(TextUi::code("fn broken(a {\n}")),
                UiLimits::default(),
            ),
            SurfaceGrant::DeclarativeOnly,
        );
        let code_tree = code.ui_tree().unwrap();
        // 2 code lines + 1 HUD reporting the bracket diagnostic count
        assert_eq!(code_tree.len(), 3);
        assert!(code_tree.get(2).unwrap().node().text_str().contains("err"));
    }
}
