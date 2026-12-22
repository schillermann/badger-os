//! OS-wide, filetype-agnostic Content Library & Category Browser (`TaskKind::Library`) built on
//! ADR-001 declarative [`UiTree`]s and ADR-002 [`ContentCatalog`] / [`ContentTag`] metadata.
//!
//! Works uniformly across every [`ContentKind`] (`Note`, `Spreadsheet`, `Photo`, `Project`,
//! `Document`) without storing tags inside file bytes.

use core::fmt::Write as _;

use badger_abi::{DefaultLocalized, LanguageEntry, LanguageTag};
use badger_compositor::{
    AppInput, ClampedListNav, CyclicListNav, KeyHint, ShortcutSheet, UiFault, UiNode, UiTree,
    UiTreeSource, VerticalDirection, VerticalStep,
};
use badger_storage::{
    CatalogFilter, ContentCatalog, ContentHash, ContentKind, ContentRecord, ContentTag,
    ContentTitle,
};
use badger_workspace::TaskId;

/// Number of file rows displayed simultaneously inside [`ContentLibraryUi`] (scrolls over full
/// [`ContentCatalog`]).
const LIBRARY_PAGE_ROWS: usize = 8;

/// Zero-heap stack text builder implementing [`core::fmt::Write`] for declarative UI labels.
struct StackText<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> StackText<N> {
    const fn empty() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> core::fmt::Write for StackText<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for ch in s.chars() {
            let need = ch.len_utf8();
            if self.len + need > N {
                break;
            }
            ch.encode_utf8(&mut self.bytes[self.len..self.len + need]);
            self.len += need;
        }
        Ok(())
    }
}

/// Localized static strings and shortcut sheet for the OS-wide Content Library (`TaskKind::Library`).
#[derive(Clone, Copy)]
pub(crate) struct LibraryUiStrings {
    heading: &'static str,
    type_prefix: &'static str,
    tag_prefix: &'static str,
    all_label: &'static str,
    all_tags_label: &'static str,
    empty_label: &'static str,
    tag_input_prefix: &'static str,
    default_status: &'static str,
    tag_input_status: &'static str,
    notice_added: &'static str,
    notice_removed: &'static str,
    notice_invalid: &'static str,
    notice_full: &'static str,
    notice_readonly: &'static str,
    pub(crate) sheet: ShortcutSheet,
}

const EN_LIBRARY_SHEET: [KeyHint; 6] = [
    KeyHint::new("W / S", "SELECT FILE"),
    KeyHint::new("A / D", "FILTER TAG"),
    KeyHint::new("K", "FILTER TYPE"),
    KeyHint::new("T", "ADD TAG"),
    KeyHint::new("X", "REMOVE TAG"),
    KeyHint::new("ENTER", "OPEN FILE"),
];

const DE_LIBRARY_SHEET: [KeyHint; 6] = [
    KeyHint::new("W / S", "DATEI WÄHLEN"),
    KeyHint::new("A / D", "TAG-FILTER"),
    KeyHint::new("K", "TYP-FILTER"),
    KeyHint::new("T", "TAG HINZUFÜGEN"),
    KeyHint::new("X", "TAG ENTFERNEN"),
    KeyHint::new("ENTER", "DATEI ÖFFNEN"),
];

impl LibraryUiStrings {
    const EN: Self = Self {
        heading: "FILES & TAGS",
        type_prefix: "TYPE [K]: ",
        tag_prefix: "TAGS [A/D]: ",
        all_label: "ALL",
        all_tags_label: "ALL TAGS",
        empty_label: "NO SAVED FILES MATCH THIS FILTER",
        tag_input_prefix: "ADD TAG: #",
        default_status: "W/S: SELECT | A/D: TAG | K: TYPE | T: +TAG | X: -TAG | ENTER: OPEN",
        tag_input_status: "TYPE TAG NAME | ENTER: SAVE | ESC: CANCEL",
        notice_added: "TAG ADDED",
        notice_removed: "TAG REMOVED",
        notice_invalid: "INVALID TAG (A-Z, 0-9, -, _)",
        notice_full: "MAX TAGS REACHED FOR THIS FILE",
        notice_readonly: "CATALOG IS READ-ONLY",
        sheet: ShortcutSheet::new("FILES & TAGS", &EN_LIBRARY_SHEET),
    };

    const DE: Self = Self {
        heading: "DATEIEN & TAGS",
        type_prefix: "TYP [K]: ",
        tag_prefix: "TAGS [A/D]: ",
        all_label: "ALLE",
        all_tags_label: "ALLE TAGS",
        empty_label: "KEINE GESPEICHERTEN DATEIEN FÜR DIESEN FILTER",
        tag_input_prefix: "TAG HINZUFÜGEN: #",
        default_status: "W/S: WÄHLEN | A/D: TAG | K: TYP | T: +TAG | X: -TAG | ENTER: ÖFFNEN",
        tag_input_status: "TAG EINGEBEN | ENTER: SPEICHERN | ESC: ABBRECHEN",
        notice_added: "TAG GESPEICHERT",
        notice_removed: "TAG ENTFERNT",
        notice_invalid: "UNGÜLTIGER TAG (A-Z, 0-9, -, _)",
        notice_full: "MAXIMALE TAG-ANZAHL ERREICHT",
        notice_readonly: "KATALOG SCHREIBGESCHÜTZT",
        sheet: ShortcutSheet::new("DATEIEN & TAGS", &DE_LIBRARY_SHEET),
    };

    pub(crate) fn for_language(language: LanguageTag) -> Self {
        DefaultLocalized::new(LanguageEntry::new(LanguageTag::DE, Self::DE), Self::EN)
            .resolve(language)
    }

    fn kind_label(kind: ContentKind, language: LanguageTag) -> &'static str {
        let de = language.matches_base(LanguageTag::DE);
        match (kind, de) {
            (ContentKind::Note, true) => "NOTIZ",
            (ContentKind::Spreadsheet, true) => "TABELLE",
            (ContentKind::Photo, true) => "FOTO",
            (ContentKind::Project, true) => "PROJEKT",
            (ContentKind::Document, true) => "DOKUMENT",
            (ContentKind::Note, false) => "NOTE",
            (ContentKind::Spreadsheet, false) => "SHEET",
            (ContentKind::Photo, false) => "PHOTO",
            (ContentKind::Project, false) => "PROJECT",
            (ContentKind::Document, false) => "DOC",
        }
    }
}

/// Concise status feedback shown in the Content Library status bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LibraryNotice {
    None,
    TagAdded,
    TagRemoved,
    TagInvalid,
    TagsFull,
    ReadOnly,
}

/// Fixed-capacity UTF-8 buffer for inline tag creation inside [`LibraryBrowser`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TagInputBuffer {
    bytes: [u8; 24],
    len: usize,
}

impl TagInputBuffer {
    const fn empty() -> Self {
        Self {
            bytes: [0; 24],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }

    fn push(&mut self, ch: char) -> bool {
        if ch.is_control() || ch.is_whitespace() {
            return false;
        }
        let need = ch.len_utf8();
        if self.len + need > self.bytes.len() {
            return false;
        }
        ch.encode_utf8(&mut self.bytes[self.len..self.len + need]);
        self.len += need;
        true
    }

    fn pop(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        let mut next = self.len - 1;
        while next > 0 && !self.as_str().is_char_boundary(next) {
            next -= 1;
        }
        self.len = next;
        true
    }
}

/// Pending file-open request emitted when the user confirms a row inside [`LibraryBrowser`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContentOpenRequest {
    pub(crate) hash: ContentHash,
    pub(crate) kind: ContentKind,
    pub(crate) title: ContentTitle,
}

impl ContentOpenRequest {
    const fn new(hash: ContentHash, kind: ContentKind, title: ContentTitle) -> Self {
        Self { hash, kind, title }
    }
}

/// Pure outcome returned by [`LibraryBrowser::handle_input`] separating read-only catalog
/// navigation from [`badger_storage::ContentTagStore`] mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LibraryAction {
    Unchanged,
    Changed,
    AddTag(ContentHash, ContentTag),
    RemoveTag(ContentHash, ContentTag),
}

/// OS-wide, filetype-agnostic file & category browser state owned by the desktop host.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LibraryBrowser {
    task_id: Option<TaskId>,
    filter: CatalogFilter,
    selected: usize,
    tag_input: Option<TagInputBuffer>,
    pending_open: Option<ContentOpenRequest>,
    notice: LibraryNotice,
}

impl LibraryBrowser {
    pub(crate) const fn empty() -> Self {
        Self {
            task_id: None,
            filter: CatalogFilter::all(),
            selected: 0,
            tag_input: None,
            pending_open: None,
            notice: LibraryNotice::None,
        }
    }

    pub(crate) fn attach(&mut self, task_id: TaskId) {
        self.task_id = Some(task_id);
        self.notice = LibraryNotice::None;
    }

    pub(crate) fn detach(&mut self, task_id: TaskId) {
        if self.task_id == Some(task_id) {
            self.task_id = None;
            self.tag_input = None;
            self.pending_open = None;
        }
    }

    pub(crate) fn owns(&self, task_id: TaskId) -> bool {
        self.task_id == Some(task_id)
    }

    pub(crate) fn set_notice(&mut self, notice: LibraryNotice) {
        self.notice = notice;
    }

    pub(crate) fn take_pending_open(&mut self) -> Option<ContentOpenRequest> {
        self.pending_open.take()
    }

    fn effective_filter(&self, catalog: &ContentCatalog) -> CatalogFilter {
        let Some(tag) = self.filter.tag() else {
            return self.filter;
        };
        let (tags, len) = catalog.distinct_tags::<16>(self.filter.kind());
        if tags[..len].iter().flatten().any(|&t| t == tag) {
            self.filter
        } else {
            self.filter.with_tag(None)
        }
    }

    fn selected_record<'a>(&self, catalog: &'a ContentCatalog) -> Option<&'a ContentRecord> {
        let filter = self.effective_filter(catalog);
        let count = catalog.records_matching(filter).count();
        if count == 0 {
            return None;
        }
        let idx = self.selected.min(count - 1);
        catalog.records_matching(filter).nth(idx)
    }

    fn cycle_kind(&mut self) {
        let next = match self.filter.kind() {
            None => Some(ContentKind::Note),
            Some(ContentKind::Note) => Some(ContentKind::Spreadsheet),
            Some(ContentKind::Spreadsheet) => Some(ContentKind::Photo),
            Some(ContentKind::Photo) => Some(ContentKind::Project),
            Some(ContentKind::Project) => Some(ContentKind::Document),
            Some(ContentKind::Document) => None,
        };
        self.filter = CatalogFilter::new(next, None);
        self.selected = 0;
        self.notice = LibraryNotice::None;
    }

    fn step_tag_filter(&mut self, catalog: &ContentCatalog, forward: bool) -> bool {
        let (tags, len) = catalog.distinct_tags::<16>(self.filter.kind());
        if len == 0 {
            self.filter = self.filter.with_tag(None);
            return false;
        }
        let total = len + 1;
        let current = self
            .filter
            .tag()
            .and_then(|t| tags[..len].iter().flatten().position(|&x| x == t))
            .map_or(0, |pos| pos + 1);
        let next = if forward {
            (current + 1) % total
        } else if current == 0 {
            total - 1
        } else {
            current - 1
        };
        let next_tag = if next == 0 { None } else { tags[next - 1] };
        self.filter = self.filter.with_tag(next_tag);
        self.selected = 0;
        self.notice = LibraryNotice::None;
        true
    }

    fn step_selection(&mut self, catalog: &ContentCatalog, direction: VerticalDirection) -> bool {
        let count = catalog
            .records_matching(self.effective_filter(catalog))
            .count();
        if count == 0 {
            self.selected = 0;
            return false;
        }
        let current = self.selected.min(count - 1);
        let nav = CyclicListNav::new(ClampedListNav::new());
        let next = nav.step(current, direction, count).unwrap_or(current);
        self.selected = next;
        self.notice = LibraryNotice::None;
        true
    }

    pub(crate) fn handle_input(
        &mut self,
        input: AppInput,
        catalog: &ContentCatalog,
    ) -> LibraryAction {
        if let Some(mut buf) = self.tag_input {
            return match input {
                AppInput::Escape => {
                    self.tag_input = None;
                    self.notice = LibraryNotice::None;
                    LibraryAction::Changed
                }
                AppInput::Backspace => {
                    let changed = buf.pop();
                    self.tag_input = Some(buf);
                    if changed {
                        LibraryAction::Changed
                    } else {
                        LibraryAction::Unchanged
                    }
                }
                AppInput::Enter => {
                    self.tag_input = None;
                    let Some(rec) = self.selected_record(catalog) else {
                        return LibraryAction::Changed;
                    };
                    let hash = rec.hash();
                    match ContentTag::parse_normalized(buf.as_str()) {
                        Ok(tag) => LibraryAction::AddTag(hash, tag),
                        Err(_) => {
                            self.notice = LibraryNotice::TagInvalid;
                            LibraryAction::Changed
                        }
                    }
                }
                AppInput::Char(ch) => {
                    let changed = buf.push(ch);
                    self.tag_input = Some(buf);
                    if changed {
                        LibraryAction::Changed
                    } else {
                        LibraryAction::Unchanged
                    }
                }
                _ => LibraryAction::Unchanged,
            };
        }

        match input {
            AppInput::ArrowUp | AppInput::Char('w') | AppInput::Char('W') => {
                if self.step_selection(catalog, VerticalDirection::Up) {
                    LibraryAction::Changed
                } else {
                    LibraryAction::Unchanged
                }
            }
            AppInput::ArrowDown | AppInput::Char('s') | AppInput::Char('S') => {
                if self.step_selection(catalog, VerticalDirection::Down) {
                    LibraryAction::Changed
                } else {
                    LibraryAction::Unchanged
                }
            }
            AppInput::ArrowLeft | AppInput::Char('a') | AppInput::Char('A') => {
                if self.step_tag_filter(catalog, false) {
                    LibraryAction::Changed
                } else {
                    LibraryAction::Unchanged
                }
            }
            AppInput::ArrowRight | AppInput::Char('d') | AppInput::Char('D') => {
                if self.step_tag_filter(catalog, true) {
                    LibraryAction::Changed
                } else {
                    LibraryAction::Unchanged
                }
            }
            AppInput::Char('k') | AppInput::Char('K') => {
                self.cycle_kind();
                LibraryAction::Changed
            }
            AppInput::Char('t') | AppInput::Char('T') => {
                if self.selected_record(catalog).is_some() {
                    self.tag_input = Some(TagInputBuffer::empty());
                    self.notice = LibraryNotice::None;
                    LibraryAction::Changed
                } else {
                    LibraryAction::Unchanged
                }
            }
            AppInput::Char('x') | AppInput::Char('X') | AppInput::Delete => {
                let Some(rec) = self.selected_record(catalog) else {
                    return LibraryAction::Unchanged;
                };
                let hash = rec.hash();
                let target_tag = self
                    .effective_filter(catalog)
                    .tag()
                    .filter(|&t| rec.has_tag(t))
                    .or_else(|| rec.tags().last());
                match target_tag {
                    Some(tag) => LibraryAction::RemoveTag(hash, tag),
                    None => LibraryAction::Unchanged,
                }
            }
            AppInput::Enter => {
                let Some(rec) = self.selected_record(catalog) else {
                    return LibraryAction::Unchanged;
                };
                self.pending_open = Some(ContentOpenRequest::new(
                    rec.hash(),
                    rec.kind(),
                    *rec.title(),
                ));
                LibraryAction::Changed
            }
            AppInput::Action(action_id) if action_id >= 1 => {
                let idx = usize::from(action_id - 1);
                let filter = self.effective_filter(catalog);
                if let Some(rec) = catalog.records_matching(filter).nth(idx) {
                    self.selected = idx;
                    self.pending_open = Some(ContentOpenRequest::new(
                        rec.hash(),
                        rec.kind(),
                        *rec.title(),
                    ));
                    LibraryAction::Changed
                } else {
                    LibraryAction::Unchanged
                }
            }
            AppInput::Escape => {
                if self.filter.kind().is_some() || self.filter.tag().is_some() {
                    self.filter = CatalogFilter::all();
                    self.selected = 0;
                    self.notice = LibraryNotice::None;
                    LibraryAction::Changed
                } else {
                    LibraryAction::Unchanged
                }
            }
            _ => LibraryAction::Unchanged,
        }
    }
}

/// Immutable ADR-001 [`UiTreeSource`] presenting all saved catalog entries across every
/// [`ContentKind`] with live type/tag filtering and inline tag editing.
pub(crate) struct ContentLibraryUi<'a> {
    catalog: &'a ContentCatalog,
    browser: &'a LibraryBrowser,
    language: LanguageTag,
}

impl<'a> ContentLibraryUi<'a> {
    pub(crate) const fn new(
        catalog: &'a ContentCatalog,
        browser: &'a LibraryBrowser,
        language: LanguageTag,
    ) -> Self {
        Self {
            catalog,
            browser,
            language,
        }
    }
}

impl UiTreeSource for ContentLibraryUi<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let strings = LibraryUiStrings::for_language(self.language);
        let filter = self.browser.effective_filter(self.catalog);
        let count = self.catalog.records_matching(filter).count();

        let mut meta = StackText::<64>::empty();
        let kind_text = filter.kind().map_or(strings.all_label, |k| {
            LibraryUiStrings::kind_label(k, self.language)
        });
        if let Some(tag) = filter.tag() {
            let _ = write!(meta, "{kind_text} | #{} ({count})", tag.as_str());
        } else {
            let _ = write!(meta, "{kind_text} | {} ({count})", strings.all_tags_label);
        }

        let mut type_bar = StackText::<96>::empty();
        let _ = type_bar.write_str(strings.type_prefix);
        if filter.kind().is_none() {
            let _ = write!(type_bar, "[{}]", strings.all_label);
        } else {
            let _ = type_bar.write_str(strings.all_label);
        }
        for kind in ContentKind::ALL {
            let label = LibraryUiStrings::kind_label(kind, self.language);
            if filter.kind() == Some(kind) {
                let _ = write!(type_bar, " [{label}]");
            } else {
                let _ = write!(type_bar, " {label}");
            }
        }

        let (all_tags, tag_len) = self.catalog.distinct_tags::<16>(filter.kind());
        let mut tag_bar = StackText::<128>::empty();
        let _ = tag_bar.write_str(strings.tag_prefix);
        if filter.tag().is_none() {
            let _ = write!(tag_bar, "[{}]", strings.all_label);
        } else {
            let _ = tag_bar.write_str(strings.all_label);
        }
        for tag in all_tags[..tag_len].iter().flatten() {
            if filter.tag() == Some(*tag) {
                let _ = write!(tag_bar, " [#{}]", tag.as_str());
            } else {
                let _ = write!(tag_bar, " #{}", tag.as_str());
            }
        }

        let mut tree = UiTree::empty()
            .with(0, UiNode::header_meta(meta.as_str())?)?
            .with(0, UiNode::heading(strings.heading)?)?
            .with(0, UiNode::text(type_bar.as_str())?)?
            .with(0, UiNode::text(tag_bar.as_str())?)?;

        if count == 0 {
            tree = tree.with(0, UiNode::text(strings.empty_label)?)?;
        } else {
            let selected = self.browser.selected.min(count - 1);
            let start = if selected >= LIBRARY_PAGE_ROWS {
                selected + 1 - LIBRARY_PAGE_ROWS
            } else {
                0
            };
            for (idx, rec) in self
                .catalog
                .records_matching(filter)
                .enumerate()
                .skip(start)
                .take(LIBRARY_PAGE_ROWS)
            {
                let mut row = StackText::<128>::empty();
                let klabel = LibraryUiStrings::kind_label(rec.kind(), self.language);
                let _ = write!(row, "[{klabel}] {}", rec.title().as_str());
                for tag in rec.tags() {
                    let _ = write!(row, " #{}", tag.as_str());
                }
                let node = if idx == selected {
                    UiNode::action(row.as_str(), (idx as u16).saturating_add(1))?
                } else {
                    UiNode::text(row.as_str())?
                };
                tree = tree.with(0, node)?;
            }
        }

        if let Some(buf) = self.browser.tag_input {
            let mut input_line = StackText::<64>::empty();
            let _ = write!(input_line, "{}{}", strings.tag_input_prefix, buf.as_str());
            tree = tree.with(0, UiNode::input(input_line.as_str(), 1)?)?;
        }

        let status = if self.browser.tag_input.is_some() {
            strings.tag_input_status
        } else {
            match self.browser.notice {
                LibraryNotice::None => strings.default_status,
                LibraryNotice::TagAdded => strings.notice_added,
                LibraryNotice::TagRemoved => strings.notice_removed,
                LibraryNotice::TagInvalid => strings.notice_invalid,
                LibraryNotice::TagsFull => strings.notice_full,
                LibraryNotice::ReadOnly => strings.notice_readonly,
            }
        };
        tree.with(0, UiNode::status_bar(status)?)
    }
}

/// Pure OS-wide presentation helper surfacing a file's flat [`ContentTag`] set directly inside
/// the trusted card header (`UiNode::HeaderMeta`), identically for every file type.
#[derive(Clone, Copy)]
pub(crate) struct AppliedTagHeader<'a> {
    record: &'a ContentRecord,
}

impl<'a> AppliedTagHeader<'a> {
    pub(crate) const fn new(record: &'a ContentRecord) -> Self {
        Self { record }
    }

    /// Prepends the record's `#tag` list in the user's insertion order (e.g. `#urlaub #deutschland
    /// #berlin`) to `source`'s [`UiNode::HeaderMeta`] (or appends one when absent).
    pub(crate) fn apply(self, source: UiTree) -> Result<UiTree, UiFault> {
        if self.record.tag_count() == 0 {
            return Ok(source);
        }

        let mut tags_text = StackText::<96>::empty();
        for (i, tag) in self.record.tags().enumerate() {
            if i > 0 {
                let _ = tags_text.write_str(" ");
            }
            let _ = write!(tags_text, "#{}", tag.as_str());
        }

        let mut enriched = UiTree::empty();
        let mut had_header = false;
        for element in source.elements() {
            let depth = element.depth();
            let node = match element.node() {
                UiNode::HeaderMeta(_) => {
                    had_header = true;
                    let mut combined = StackText::<160>::empty();
                    let _ = write!(
                        combined,
                        "{} | {}",
                        tags_text.as_str(),
                        element.node().text_str()
                    );
                    UiNode::header_meta(combined.as_str())?
                }
                other => other,
            };
            enriched = enriched.with(depth, node)?;
        }
        if !had_header {
            enriched = enriched.with(0, UiNode::header_meta(tags_text.as_str())?)?;
        }
        Ok(enriched)
    }
}
