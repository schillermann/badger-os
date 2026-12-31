//! In-place Central Intent Search surface ([`IntentSurface`], [`IntentBar`], [`SearchOrigin`],
//! [`ProposalExecution`], and [`StorageErrorNotice`]).

use badger_abi::{LanguageTag, TaskStatus};
use badger_calc::BudgetedCalcAnswer;
use badger_compositor::{
    AppHost, AppInput, CardTags, ClampedListNav, CyclicListNav, ErrorNoticeKind, HeaderItem,
    IntentOverlay, SearchVisibility, VerticalDirection, VerticalStep,
};
use badger_intent::{
    AppCommandLookup, ContentSearchLookup, DesktopCommands, FixedStr, InlineAnswerLookup,
    IntentCommandLookup, IntentKind, IntentLookup, IntentPrompt, Intents, LanguagePack,
    OpenTaskLookup, OpenTaskRef, PromptCommandKind, ProposalList, QuickAction, QuickActionLookup,
    RenameContentLookup, ResolvedAction, StickyIntentLookup, SystemLanguagePack, TagContentLookup,
    TagEdit, MAX_PROPOSAL_TITLE_BYTES,
};
use badger_storage::{CatalogFault, ContentHash, ContentKind, ContentTag, StorageFault};
use badger_store::{DeviceFault, StoreFault};
use badger_text::{DocumentFaultKind, DocumentStoreFault, SaveStatus};
use badger_workspace::{TaskId, TaskKind, Workspace, MAX_WORKSPACE_TASKS};

use crate::apps::HostedApps;
use crate::settings::SharedSettings;

/// Encapsulated in-place Intent Search bar state (query buffer & selected proposal index).
pub(crate) struct IntentBar {
    selected: usize,
    query: [u8; 64],
    len: usize,
}

impl IntentBar {
    pub(crate) const fn empty() -> Self {
        Self {
            selected: 0,
            query: [0; 64],
            len: 0,
        }
    }

    pub(crate) const fn selected(&self) -> usize {
        self.selected
    }

    pub(crate) fn select(&mut self, idx: usize) {
        self.selected = idx;
    }

    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.query[..self.len]).unwrap_or("")
    }

    pub(crate) fn clear(&mut self) {
        self.len = 0;
        self.selected = 0;
    }

    pub(crate) fn set_str(&mut self, text: &str) {
        self.clear();
        for ch in text.chars() {
            if !self.push_char(ch) {
                break;
            }
        }
    }

    pub(crate) fn step_selection(&mut self, direction: VerticalDirection, count: usize) -> bool {
        let nav = CyclicListNav::new(ClampedListNav::new());
        let Some(next) = nav.step(self.selected, direction, count) else {
            return false;
        };
        if next == self.selected {
            return false;
        }
        self.selected = next;
        true
    }

    pub(crate) fn push_char(&mut self, ch: char) -> bool {
        if ch.is_control() {
            return false;
        }
        let mut encoded = [0u8; 4];
        let bytes = ch.encode_utf8(&mut encoded).as_bytes();
        if self.len + bytes.len() > self.query.len() {
            return false;
        }
        self.query[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        self.selected = 0;
        true
    }

    pub(crate) fn pop(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        let mut next = self.len - 1;
        while next > 0 && (self.query[next] & 0xC0) == 0x80 {
            next -= 1;
        }
        self.len = next;
        true
    }
}

/// Immutable mapping from a semantic [`IntentKind`] to its workspace [`TaskKind`].
#[derive(Clone, Copy)]
struct IntentTaskKind {
    intent: IntentKind,
}

impl IntentTaskKind {
    const fn new(intent: IntentKind) -> Self {
        Self { intent }
    }

    const fn as_task_kind(self) -> TaskKind {
        match self.intent {
            IntentKind::SpreadsheetCreate => TaskKind::Spreadsheet,
            IntentKind::NoteCreate => TaskKind::Note,
            IntentKind::CalculatorOpen => TaskKind::Calculator,
            IntentKind::SystemSettings => TaskKind::Settings,
            IntentKind::ContentLibrary => TaskKind::Library,
            IntentKind::OperatorConsole => TaskKind::OperatorConsole,
            IntentKind::BadgerMazeOpen => TaskKind::BadgerMaze,
            IntentKind::BomberBadgerOpen => TaskKind::BomberBadger,
            IntentKind::BadgerKartOpen => TaskKind::BadgerKart,
            IntentKind::WebSearch => TaskKind::WebResults,
        }
    }
}

/// Derived search-bar visibility: an empty workspace is always ready for intent typing,
/// eliminating dead empty-screen states without a duplicate `auto_opened: bool` flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EffectiveSearchVisibility {
    explicit: SearchVisibility,
    workspace_empty: bool,
}

impl EffectiveSearchVisibility {
    pub(crate) const fn new(explicit: SearchVisibility, workspace_empty: bool) -> Self {
        Self {
            explicit,
            workspace_empty,
        }
    }

    pub(crate) const fn resolved(self) -> SearchVisibility {
        if self.workspace_empty || matches!(self.explicit, SearchVisibility::Open) {
            SearchVisibility::Open
        } else {
            SearchVisibility::Closed
        }
    }

    pub(crate) const fn is_open(self) -> bool {
        matches!(self.resolved(), SearchVisibility::Open)
    }
}

/// Algebraic origin describing how Intent Search was opened (eliminating loose `Option` context
/// flags and keeping prefill text + tag-replacement semantics self-contained).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SearchOrigin {
    /// Opened directly via `Alt+Space` or clicking the search bar.
    #[default]
    Fresh,
    /// Opened by activating `+ Tag` / `+` in a saved card header (prefills `"tag "`).
    AddingTag,
    /// Opened by activating an existing `#tag` chip (prefills `"tag <name>"` and enables atomic
    /// `#old -> #new` replacement).
    EditingTag(ContentTag),
    /// Opened by activating the saved card's title (prefills `"titel <title>"` / `"title <title>"`).
    RenamingTitle,
}

impl SearchOrigin {
    pub(crate) const fn for_header_item(item: HeaderItem, tags: CardTags) -> Self {
        match item {
            HeaderItem::Title => Self::RenamingTitle,
            HeaderItem::Tag(idx) => match tags.get(idx) {
                Some(tag) => Self::EditingTag(tag),
                None => Self::AddingTag,
            },
            HeaderItem::AddTag => Self::AddingTag,
        }
    }

    const fn replacing_tag(self) -> Option<ContentTag> {
        match self {
            Self::EditingTag(tag) => Some(tag),
            Self::Fresh | Self::AddingTag | Self::RenamingTitle => None,
        }
    }

    fn prefill(self, title: &str, pack: SystemLanguagePack, bar: &mut IntentBar) {
        bar.clear();
        match self {
            Self::Fresh => {}
            Self::AddingTag => bar.set_str("tag "),
            Self::EditingTag(tag) => {
                bar.set_str("tag ");
                for ch in tag.as_str().chars() {
                    let _ = bar.push_char(ch);
                }
            }
            Self::RenamingTitle => {
                let cmd = pack.proposal_prefixes().rename_command();
                bar.set_str(cmd);
                let _ = bar.push_char(' ');
                for ch in title.chars() {
                    let _ = bar.push_char(ch);
                }
            }
        }
    }
}

/// Algebraic outcome emitted by executing a confirmed Intent Search proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProposalOutcome {
    Done,
    Spawned(TaskId),
    OpenedContent(TaskId, ContentHash),
    PrefillSearch(FixedStr<MAX_PROPOSAL_TITLE_BYTES>),
    Failed(ErrorNoticeKind),
}

/// Immutable value object translating storage & catalog faults into a typed compositor
/// [`ErrorNoticeKind`] without free utility functions (`R14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StorageErrorNotice {
    kind: ErrorNoticeKind,
}

impl StorageErrorNotice {
    const fn new(kind: ErrorNoticeKind) -> Self {
        Self { kind }
    }

    pub(crate) const fn from_catalog(fault: CatalogFault, fallback: ErrorNoticeKind) -> Self {
        let kind = match fault {
            CatalogFault::CatalogFull => ErrorNoticeKind::RegistryFull,
            CatalogFault::Storage(StorageFault::Store(StoreFault::ReserveExhausted)) => {
                ErrorNoticeKind::StorageFull
            }
            CatalogFault::Storage(StorageFault::Store(store)) => match store.device_fault() {
                Some(DeviceFault::Timeout) => ErrorNoticeKind::DiskTimeout,
                Some(
                    DeviceFault::IoError
                    | DeviceFault::PowerLoss
                    | DeviceFault::OutOfBounds { .. }
                    | DeviceFault::CacheFull,
                ) => ErrorNoticeKind::DiskIoError,
                _ => fallback,
            },
            _ => fallback,
        };
        Self::new(kind)
    }

    pub(crate) const fn from_document(
        fault: DocumentStoreFault,
        fallback: ErrorNoticeKind,
    ) -> Self {
        let kind = match fault.kind() {
            DocumentFaultKind::RegistryFull => ErrorNoticeKind::RegistryFull,
            DocumentFaultKind::StorageFull => ErrorNoticeKind::StorageFull,
            DocumentFaultKind::DiskTimeout => ErrorNoticeKind::DiskTimeout,
            DocumentFaultKind::IoError => ErrorNoticeKind::DiskIoError,
            _ => fallback,
        };
        Self::new(kind)
    }

    pub(crate) const fn kind(self) -> ErrorNoticeKind {
        self.kind
    }
}

/// Immutable command object executing a resolved Intent Search proposal against a [`Workspace`].
struct ProposalExecution<'a> {
    action: ResolvedAction,
    query: &'a str,
}

impl<'a> ProposalExecution<'a> {
    const fn new(action: ResolvedAction, query: &'a str) -> Self {
        Self { action, query }
    }

    fn apply(
        &self,
        workspace: &mut Workspace,
        settings: &SharedSettings,
        apps: &mut HostedApps<'_>,
    ) -> ProposalOutcome {
        match self.action {
            ResolvedAction::SwitchTask { task_id, .. } => {
                let _ = workspace.focus_task(TaskId::new(task_id));
                ProposalOutcome::Done
            }
            ResolvedAction::AppCommand {
                task_id, action_id, ..
            } => {
                let id = TaskId::new(task_id);
                let _ = workspace.focus_task(id);
                let _ = apps.deliver(id, AppInput::Action(action_id));
                if let Some(SaveStatus::Failed(fault)) = apps.save_status(id) {
                    return ProposalOutcome::Failed(
                        StorageErrorNotice::from_document(fault, ErrorNoticeKind::SaveFailed)
                            .kind(),
                    );
                }
                ProposalOutcome::Done
            }
            ResolvedAction::TagContent { target, edit } => {
                let hash = match apps.resolve_target_hash(target, ErrorNoticeKind::TagFailed) {
                    Ok(h) => h,
                    Err(kind) => return ProposalOutcome::Failed(kind),
                };
                let res = match edit {
                    TagEdit::Attach(tag) => apps.add_tag(hash, tag),
                    TagEdit::Detach(tag) => apps.remove_tag(hash, tag).map(|_| ()),
                    TagEdit::Replace { from, to } => apps.replace_tag(hash, from, to),
                };
                match res {
                    Ok(()) => ProposalOutcome::Done,
                    Err(err) => ProposalOutcome::Failed(
                        StorageErrorNotice::from_catalog(err, ErrorNoticeKind::TagFailed).kind(),
                    ),
                }
            }
            ResolvedAction::RenameContent { target, title } => {
                let hash = match apps.resolve_target_hash(target, ErrorNoticeKind::RenameFailed) {
                    Ok(h) => h,
                    Err(kind) => return ProposalOutcome::Failed(kind),
                };
                match apps.rename(hash, title) {
                    Ok(()) => {
                        if let Some(id) = workspace
                            .focused_id()
                            .filter(|&id| apps.content_hash(id) == Some(hash))
                        {
                            workspace.rename_task(id, title.as_str());
                        }
                        ProposalOutcome::Done
                    }
                    Err(err) => ProposalOutcome::Failed(
                        StorageErrorNotice::from_catalog(err, ErrorNoticeKind::RenameFailed).kind(),
                    ),
                }
            }
            ResolvedAction::InlineAnswer(answer) => {
                let task_kind = IntentTaskKind::new(answer.intent()).as_task_kind();
                match workspace.open_task(
                    task_kind,
                    task_kind.label(),
                    answer.payload(),
                    TaskStatus::Idle,
                    true,
                ) {
                    Ok(id) => ProposalOutcome::Spawned(id),
                    Err(_) => ProposalOutcome::Done,
                }
            }
            ResolvedAction::BuiltIn(kind) => {
                let task_kind = IntentTaskKind::new(kind).as_task_kind();
                if matches!(
                    task_kind,
                    TaskKind::Library | TaskKind::Settings | TaskKind::OperatorConsole
                ) {
                    let existing = workspace
                        .tasks()
                        .find(|task| task.kind() == task_kind)
                        .map(|task| task.id());
                    if let Some(existing) = existing {
                        let _ = workspace.focus_task(existing);
                        return ProposalOutcome::Done;
                    }
                }
                let detail = match kind {
                    IntentKind::WebSearch => self.query,
                    _ => "",
                };
                match workspace.open_task(
                    task_kind,
                    task_kind.label(),
                    detail,
                    TaskStatus::Idle,
                    true,
                ) {
                    Ok(id) => ProposalOutcome::Spawned(id),
                    Err(_) => ProposalOutcome::Done,
                }
            }
            ResolvedAction::LaunchApp { intent, label, .. } => {
                match workspace.open_task(
                    IntentTaskKind::new(intent).as_task_kind(),
                    label.as_str(),
                    "",
                    TaskStatus::Idle,
                    true,
                ) {
                    Ok(id) => ProposalOutcome::Spawned(id),
                    Err(_) => ProposalOutcome::Done,
                }
            }
            ResolvedAction::OpenContent { hash, kind, title } => {
                if let Some(existing) = apps.open_task_for_hash(workspace, hash) {
                    let _ = workspace.focus_task(existing);
                    return ProposalOutcome::Done;
                }
                let task_kind = match kind {
                    ContentKind::Spreadsheet => TaskKind::Spreadsheet,
                    _ => TaskKind::Note,
                };
                match workspace.open_task(task_kind, title.as_str(), "", TaskStatus::Idle, true) {
                    Ok(id) if task_kind == TaskKind::Note => {
                        ProposalOutcome::OpenedContent(id, hash)
                    }
                    Ok(id) => ProposalOutcome::Spawned(id),
                    Err(_) => ProposalOutcome::Done,
                }
            }
            ResolvedAction::WebQuery(query) => {
                let detail = if query.as_str().is_empty() {
                    self.query
                } else {
                    query.as_str()
                };
                match workspace.open_task(
                    TaskKind::WebResults,
                    TaskKind::WebResults.label(),
                    detail,
                    TaskStatus::Idle,
                    true,
                ) {
                    Ok(id) => ProposalOutcome::Spawned(id),
                    Err(_) => ProposalOutcome::Done,
                }
            }
            ResolvedAction::SearchFiles(query) => ProposalOutcome::PrefillSearch(query),
            ResolvedAction::QuickSystem(QuickAction::ToggleDarkMode) => {
                settings.set(settings.get().cycle_theme());
                ProposalOutcome::Done
            }
            ResolvedAction::QuickSystem(QuickAction::VolumeUp) => {
                let _ = settings.volume_up();
                ProposalOutcome::Done
            }
            ResolvedAction::QuickSystem(QuickAction::VolumeDown) => {
                let _ = settings.volume_down();
                ProposalOutcome::Done
            }
            ResolvedAction::QuickSystem(QuickAction::ToggleMute) => {
                let _ = settings.toggle_mute();
                ProposalOutcome::Done
            }
            ResolvedAction::QuickSystem(_) => ProposalOutcome::Done,
        }
    }
}

/// Memoized desktop intent lookup stacking [`StickyIntentLookup`] over [`InlineAnswerLookup`]
/// (isolated `badger-calc` previews via [`BudgetedCalcAnswer`]) over [`Intents`].
pub(crate) type DesktopIntentEngine =
    StickyIntentLookup<InlineAnswerLookup<Intents, BudgetedCalcAnswer>>;

/// Encapsulated Central Intent Surface pairing [`DesktopIntentEngine`], `IntentBar`, and
/// [`SearchOrigin`] so repeated navigation/render frames avoid redundant scoring while
/// preserving interactive tag-chip replacement context.
pub(crate) struct IntentSurface {
    engine: DesktopIntentEngine,
    bar: IntentBar,
    origin: SearchOrigin,
}

impl IntentSurface {
    pub(crate) const fn new(engine: DesktopIntentEngine, bar: IntentBar) -> Self {
        Self {
            engine,
            bar,
            origin: SearchOrigin::Fresh,
        }
    }

    pub(crate) fn query(&self) -> &str {
        self.bar.as_str()
    }

    fn language_pack(&self) -> SystemLanguagePack {
        *self.engine.inner().origin().language_pack()
    }

    pub(crate) fn set_language(&mut self, language: LanguageTag) {
        self.engine.inner_mut().origin_mut().set_language(language);
        self.engine.invalidate();
    }

    pub(crate) fn clear(&mut self) {
        self.bar.clear();
        self.origin = SearchOrigin::Fresh;
    }

    pub(crate) fn open_with(&mut self, origin: SearchOrigin, title: &str) {
        self.origin = origin;
        let pack = self.language_pack();
        origin.prefill(title, pack, &mut self.bar);
    }

    pub(crate) fn push_char(&mut self, ch: char) -> bool {
        self.bar.push_char(ch)
    }

    pub(crate) fn pop(&mut self) -> bool {
        self.bar.pop()
    }

    pub(crate) fn select(&mut self, idx: usize) {
        self.bar.select(idx);
    }

    pub(crate) fn step_selection(
        &mut self,
        workspace: &Workspace,
        apps: &HostedApps<'_>,
        direction: VerticalDirection,
    ) -> bool {
        let count = self.resolve(workspace, apps).len();
        self.bar.step_selection(direction, count)
    }

    pub(crate) fn resolve(&self, workspace: &Workspace, apps: &HostedApps<'_>) -> ProposalList {
        let mut open_tasks = OpenTaskLookup::<_, 8>::new(&self.engine as &dyn IntentLookup);
        let mut open_hashes = [ContentHash::ZERO; MAX_WORKSPACE_TASKS];
        let mut open_hash_len = 0usize;
        for task in workspace.tasks() {
            open_tasks.add_task(OpenTaskRef::new(
                task.id().raw(),
                task.title(),
                task.status().needs_attention(),
            ));
            if let Some(hash) = apps.content_hash(task.id()) {
                if open_hash_len < open_hashes.len() {
                    open_hashes[open_hash_len] = hash;
                    open_hash_len += 1;
                }
            }
        }
        let with_content = ContentSearchLookup::with_open_hashes(
            &open_tasks as &dyn IntentLookup,
            apps.catalog(),
            &open_hashes[..open_hash_len],
        );
        let focused_target = workspace
            .focused_id()
            .and_then(|id| apps.content_target(id));
        let with_tags = match self.origin.replacing_tag() {
            Some(from) => TagContentLookup::replacing(
                &with_content as &dyn IntentLookup,
                focused_target,
                from,
                apps.catalog(),
            ),
            None => TagContentLookup::new(
                &with_content as &dyn IntentLookup,
                focused_target,
                apps.catalog(),
            ),
        };
        let pack = self.language_pack();
        let with_rename = RenameContentLookup::for_language(
            &with_tags as &dyn IntentLookup,
            focused_target,
            apps.catalog(),
            &pack,
        );
        let (task_id, commands) = workspace
            .focused_id()
            .map_or((0, &[][..]), |id| (id.raw(), apps.commands(id)));
        let with_app_cmds = AppCommandLookup::for_language(
            &with_rename as &dyn IntentLookup,
            task_id,
            commands,
            pack,
        );
        let with_quick = QuickActionLookup::for_language(&with_app_cmds as &dyn IntentLookup, pack);
        IntentCommandLookup::for_language(
            &with_quick as &dyn IntentLookup,
            apps.catalog(),
            apps.body_search(),
            &pack,
        )
        .resolve(self.bar.as_str())
    }

    pub(crate) fn confirm(
        &mut self,
        workspace: &mut Workspace,
        settings: &SharedSettings,
        apps: &mut HostedApps<'_>,
    ) -> ProposalOutcome {
        let proposals = self.resolve(workspace, apps);
        let outcome = proposals
            .get(self.bar.selected())
            .or_else(|| proposals.get(0))
            .map_or(ProposalOutcome::Done, |proposal| {
                ProposalExecution::new(proposal.action(), self.bar.as_str())
                    .apply(workspace, settings, apps)
            });
        if let ProposalOutcome::PrefillSearch(query) = outcome {
            let cmd = self
                .language_pack()
                .command_vocabulary()
                .display_token(PromptCommandKind::Search);
            self.bar.clear();
            self.origin = SearchOrigin::Fresh;
            for ch in cmd.chars() {
                let _ = self.bar.push_char(ch);
            }
            let _ = self.bar.push_char(' ');
            for ch in query.as_str().chars() {
                let _ = self.bar.push_char(ch);
            }
            return outcome;
        }
        self.clear();
        outcome
    }

    pub(crate) fn overlay_state(
        &self,
        workspace: &Workspace,
        apps: &HostedApps<'_>,
        visibility: SearchVisibility,
    ) -> IntentOverlay<'_> {
        let proposals = if matches!(visibility, SearchVisibility::Open) {
            self.resolve(workspace, apps)
        } else {
            ProposalList::empty()
        };
        let has_content_target = workspace
            .focused_id()
            .and_then(|id| apps.content_target(id))
            .is_some();
        let pack = self.language_pack();
        let desktop_commands = if has_content_target {
            DesktopCommands::with_content(&pack)
        } else {
            DesktopCommands::global_only(&pack)
        };
        let prompt = IntentPrompt::recognize(self.bar.as_str(), &desktop_commands);
        IntentOverlay::with_prompt(proposals, prompt, visibility, self.bar.selected())
    }
}
