//! Hardware-blind [`DesktopSession`] orchestrating `badger-workspace`, `badger-intent`,
//! `badger-compositor`, and [`HostedApps`] under the closed [`DesktopFocus`] state machine.

use badger_abi::{AudioVolume, LanguageTag, TaskStatus};
use badger_calc::BudgetedCalcAnswer;
use badger_compositor::{
    AbsentControls, AppHost, AppInput, CardBody, CardHeaderPointerControls, CardUiLayout, Chrome,
    ControlsChain, DesktopCommand, DesktopCompositor, DesktopControls, DesktopKeyControls,
    DesktopLayoutMetrics, DesktopScene, DesktopStrings, ErrorModalControls, ErrorModalState,
    ErrorNoticeKind, Font, Framebuffer, HeaderItem, HeaderLayout, HitRegion, InputEvent,
    IntentPointerControls, IntentPointerMode, KeyCode, NavFocus, PointerControls, PowerAction,
    PowerModalControls, PowerModalPointerControls, RailPeek, RailPointerControls, Rect,
    SearchVisibility, ShortcutPopupControls, ShortcutPopupState, SplitFocusControls,
    StatusTelemetry, UiFrame, UiGeometry, UiNode, VerticalDirection, VisualPreferences,
    DEFAULT_RAIL_PEEK_MS,
};
use badger_core::PowerTransition;
use badger_intent::{InlineAnswerLookup, Intents, StickyIntentLookup};
use badger_storage::ContentKind;
use badger_text::SaveStatus;
use badger_workspace::{RailMode, SplitSlot, TaskId, TaskKind, Workspace, WorkspaceLayout};

use crate::apps::HostedApps;
use crate::focus::{DesktopFocus, NavCursor, ReturnFocus};
use crate::intent::{
    EffectiveSearchVisibility, IntentBar, IntentSurface, ProposalOutcome, SearchOrigin,
    StorageErrorNotice,
};
use crate::library::ContentOpenRequest;
use crate::settings::{SettingsState, SharedSettings};
use crate::ScreenSize;

/// Typed outcome emitted by [`DesktopSession`] so the outer [`crate::GatedDesktop`] can handle
/// residue-free session teardown (`LogOut`) and hardware [`badger_core::MachinePower`] transitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopOutcome {
    /// Event had no visible or state effect.
    Unchanged,
    /// Desktop state changed and requires repainting.
    Changed,
    /// User confirmed Log Out from the Trusted-Path Power modal.
    LogOut,
    /// User confirmed Restart or Shut Down from the Trusted-Path Power modal.
    Power(PowerTransition),
}

impl DesktopOutcome {
    const fn from_changed(changed: bool) -> Self {
        if changed {
            Self::Changed
        } else {
            Self::Unchanged
        }
    }
}

/// Hardware-blind desktop session combining unmodified `badger-workspace`, `badger-intent`,
/// and `badger-compositor` under Badger OS's modeless `Alt+...` navigation model (strictly 5
/// cohesive attributes; app host storage lives in caller-owned slots via [`HostedApps`]).
pub struct DesktopSession<'a> {
    pub(crate) workspace: Workspace,
    nav: NavCursor,
    intent: IntentSurface,
    error_modal: ErrorModalState,
    settings: &'a SharedSettings,
}

impl<'a> DesktopSession<'a> {
    /// Code-free primary constructor.
    const fn new(
        workspace: Workspace,
        nav: NavCursor,
        intent: IntentSurface,
        settings: &'a SharedSettings,
    ) -> Self {
        Self {
            workspace,
            nav,
            intent,
            error_modal: ErrorModalState::Closed,
            settings,
        }
    }

    /// Secondary constructor seeding a Calm Light workspace with sample tasks at `focus`.
    #[must_use]
    pub(crate) fn seeded_with_focus(focus: DesktopFocus, settings: &'a SharedSettings) -> Self {
        let mut workspace = Workspace::new();
        let _ = workspace.open_task(
            TaskKind::Spreadsheet,
            "Budget Q4",
            "Monthly expenses & totals",
            TaskStatus::Idle,
            true,
        );
        let _ = workspace.open_task(
            TaskKind::BackgroundJob,
            "Build Badger OS",
            "cargo xtask build",
            TaskStatus::InProgress { done: 4, total: 5 },
            false,
        );
        let _ = workspace.open_task(
            TaskKind::BackgroundJob,
            "Sync Realm",
            "Waiting for confirmation",
            TaskStatus::PendingInput,
            false,
        );
        let rail_peek = RailPeek::seeded(&workspace, DEFAULT_RAIL_PEEK_MS);
        let inline = InlineAnswerLookup::new(Intents::new(), BudgetedCalcAnswer::new(1024));
        Self::new(
            workspace,
            NavCursor::new(focus, 0, rail_peek),
            IntentSurface::new(StickyIntentLookup::new(inline), IntentBar::empty()),
            settings,
        )
    }

    /// Secondary constructor seeding a Calm Light workspace in [`DesktopFocus::App`].
    #[must_use]
    pub fn seeded(settings: &'a SharedSettings) -> Self {
        Self::seeded_with_focus(DesktopFocus::App, settings)
    }

    /// Secondary constructor starting a clean, empty live workspace with Intent Search ready and
    /// zero demo placeholder tasks (`G5`: live multi-user sessions never leak prototype tasks).
    #[must_use]
    pub fn clean(settings: &'a SharedSettings) -> Self {
        let mut workspace = Workspace::new();
        workspace.set_rail_mode(RailMode::Hidden);
        let rail_peek = RailPeek::seeded(&workspace, DEFAULT_RAIL_PEEK_MS);
        let inline = InlineAnswerLookup::new(Intents::new(), BudgetedCalcAnswer::new(1024));
        Self::new(
            workspace,
            NavCursor::new(DesktopFocus::App, 0, rail_peek),
            IntentSurface::new(StickyIntentLookup::new(inline), IntentBar::empty()),
            settings,
        )
    }

    /// Secondary constructor booting into a clean live workspace with a single interactive Note
    /// card spawned inside `apps` (ideal for Classic PC / live USB sessions).
    #[must_use]
    pub fn welcome_note(
        settings: &'a SharedSettings,
        apps: &mut HostedApps<'_>,
        title: &str,
        detail: &str,
        seed_text: &str,
    ) -> Self {
        let mut workspace = Workspace::new();
        if let Ok(note_id) =
            workspace.open_task(TaskKind::Note, title, detail, TaskStatus::Idle, true)
        {
            apps.spawn(note_id, TaskKind::Note, seed_text);
        }
        let rail_peek = RailPeek::seeded(&workspace, DEFAULT_RAIL_PEEK_MS);
        let inline = InlineAnswerLookup::new(Intents::new(), BudgetedCalcAnswer::new(1024));
        Self::new(
            workspace,
            NavCursor::new(DesktopFocus::App, 0, rail_peek),
            IntentSurface::new(StickyIntentLookup::new(inline), IntentBar::empty()),
            settings,
        )
    }

    /// Active compositor error modal state.
    #[must_use]
    pub const fn error_modal(&self) -> ErrorModalState {
        self.error_modal
    }

    /// Active compositor [`NavFocus`].
    #[must_use]
    pub const fn nav_focus(&self) -> NavFocus {
        self.nav.nav_focus()
    }

    /// Effective Intent Search visibility (`Open` when explicitly opened or workspace is empty).
    #[must_use]
    pub fn search_visibility(&self) -> SearchVisibility {
        self.effective_search().resolved()
    }

    /// Current query text inside the Central Intent Search input bar.
    #[must_use]
    pub fn search_query(&self) -> &str {
        self.intent.query()
    }

    /// Currently highlighted index inside the Active Tasks rail.
    #[must_use]
    pub const fn rail_selected(&self) -> usize {
        self.nav.rail_selected()
    }

    /// Active [`WorkspaceLayout`] (`Empty`, `SingleFocus`, `Split`, `Fullscreen`).
    #[must_use]
    pub const fn layout(&self) -> WorkspaceLayout {
        self.workspace.layout()
    }

    /// Immutable reference to the underlying [`Workspace`].
    #[must_use]
    pub const fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Current shared [`SettingsState`] snapshot.
    #[must_use]
    pub fn settings_state(&self) -> SettingsState {
        self.settings.get()
    }

    /// Active visual theme & text scale snapshot.
    #[must_use]
    pub fn visual(&self) -> VisualPreferences {
        self.settings.get().visual()
    }

    /// Active master audio output volume (`0..=100%`).
    #[must_use]
    pub fn audio_volume(&self) -> AudioVolume {
        self.settings.audio().volume()
    }

    /// Returns `true` when master desktop audio output is muted.
    #[must_use]
    pub fn is_audio_muted(&self) -> bool {
        self.settings.audio().is_muted()
    }

    fn show_error(&mut self, kind: ErrorNoticeKind) {
        self.error_modal = ErrorModalState::open(kind);
    }

    fn dismiss_error(&mut self) -> bool {
        if self.error_modal.is_open() {
            self.error_modal = ErrorModalState::Closed;
            true
        } else {
            false
        }
    }

    pub(crate) fn observe_peek(&mut self, now_ms: u64) -> bool {
        self.nav.observe_peek(&self.workspace, now_ms)
    }

    pub(crate) fn unobstructed_focused_task(&self) -> Option<TaskId> {
        let overlay_open = self.effective_search().is_open()
            || self.error_modal.is_open()
            || self.nav.power_modal_state().is_open()
            || self.nav.shortcut_popup_origin().is_some();
        if self.nav.is_app_focused() && !overlay_open {
            self.workspace.focused_id()
        } else {
            None
        }
    }

    fn visible_stage_ids(&self) -> [Option<TaskId>; 2] {
        match self.workspace.layout() {
            WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id) => [Some(id), None],
            WorkspaceLayout::Split { left, right, .. } => [Some(left), Some(right)],
            WorkspaceLayout::Empty => [None, None],
        }
    }

    fn focused_header_layout(
        &self,
        metrics: &DesktopLayoutMetrics,
        apps: &HostedApps<'_>,
    ) -> HeaderLayout {
        let Some(id) = self.workspace.focused_id() else {
            return HeaderLayout::empty();
        };
        let Some(header) = CardBody::header_for_task(&self.workspace, metrics, id) else {
            return HeaderLayout::empty();
        };
        let Some(task) = self.workspace.task(id) else {
            return HeaderLayout::empty();
        };
        let tags = apps.card_tags(id);
        if !tags.is_saved() {
            return HeaderLayout::empty();
        }
        let theme = self.settings.get().visual().resolved_theme();
        let font = theme.body_font();
        let meta_w = apps
            .ui_tree(id)
            .and_then(Result::ok)
            .and_then(|tree| {
                tree.elements().find_map(|el| match el.node() {
                    UiNode::HeaderMeta(meta) => Some(font.measure_width(meta.as_str())),
                    _ => None,
                })
            })
            .unwrap_or(0);
        let strings = DesktopStrings::for_language(self.settings.get().language());
        HeaderLayout::compute(
            header,
            task.title(),
            tags,
            meta_w,
            strings.add_tag_label(),
            font,
        )
    }

    pub(crate) fn sync_focused_title(&mut self, apps: &HostedApps<'_>) {
        if let Some(id) = self.workspace.focused_id() {
            if let Some(saved_title) = apps.saved_title(id) {
                self.workspace.rename_task(id, saved_title);
            }
        }
    }

    fn activate_header_item(&mut self, item: HeaderItem, apps: &HostedApps<'_>) -> bool {
        let Some(id) = self.workspace.focused_id() else {
            return false;
        };
        let tags = apps.card_tags(id);
        if !tags.is_saved() {
            return false;
        }
        let title = self.workspace.task(id).map_or("", |task| task.title());
        let origin = SearchOrigin::for_header_item(item.clamped(tags.len()), tags);
        self.intent.open_with(origin, title);
        self.nav.focus_search();
        true
    }

    fn handle_app_input(
        &mut self,
        event: InputEvent,
        metrics: &DesktopLayoutMetrics,
        apps: &mut HostedApps<'_>,
    ) -> bool {
        if self.effective_search().is_open() {
            return false;
        }
        let app_focused = self.nav.is_app_focused();
        match event {
            InputEvent::PointerClick { x, y } => {
                let mut focused_changed = false;
                if let Some(target_slot) = match metrics.hit_region(x, y, false) {
                    HitRegion::PrimaryCard | HitRegion::PrimaryResizeGrip => Some(SplitSlot::Left),
                    HitRegion::SplitRightCard | HitRegion::SplitRightResizeGrip => {
                        Some(SplitSlot::Right)
                    }
                    _ => None,
                } {
                    if self.workspace.active_split_slot().is_some()
                        && self.workspace.focus_split_slot(target_slot)
                    {
                        self.nav.sync_rail(&self.workspace);
                        focused_changed = true;
                    }
                    // Let CardHeaderPointerControls handle clicks on interactive header slots.
                    if self
                        .focused_header_layout(metrics, apps)
                        .item_at(x, y)
                        .is_some()
                    {
                        return false;
                    }
                    if !self.nav.is_app_focused() {
                        self.nav.focus_app();
                        focused_changed = true;
                    }
                }
                let ui_scale = self.settings.get().visual().ui_scale();
                for task_id in self.visible_stage_ids().into_iter().flatten() {
                    let Some(body) = CardBody::for_task_with_ui_scale(
                        &self.workspace,
                        metrics,
                        ui_scale,
                        task_id,
                    ) else {
                        continue;
                    };
                    if !body.contains(x, y) {
                        continue;
                    }
                    let Some(Ok(tree)) = apps.ui_tree(task_id) else {
                        continue;
                    };
                    let rects = CardUiLayout::with_ui_scale(&tree, body, ui_scale).rects();
                    for (i, element) in tree.elements().enumerate() {
                        match element.node() {
                            UiNode::Action { action, .. }
                                if rects.get(i).is_some_and(|r| r.contains(x, y)) =>
                            {
                                return apps.deliver(task_id, AppInput::Action(action))
                                    || focused_changed;
                            }
                            UiNode::Input { field, .. }
                                if rects.get(i).is_some_and(|r| r.contains(x, y)) =>
                            {
                                return apps.deliver(task_id, AppInput::Action(field))
                                    || focused_changed;
                            }
                            _ => {}
                        }
                    }
                }
                focused_changed
            }
            InputEvent::Key(stroke) if app_focused && stroke.modifiers().is_plain() => {
                let Some(id) = self.workspace.focused_id() else {
                    return false;
                };
                if let Some(ch) = stroke.text() {
                    return apps.deliver(id, AppInput::Char(ch));
                }
                let app_key = match stroke.code() {
                    KeyCode::Backspace => Some(AppInput::Backspace),
                    KeyCode::Delete => Some(AppInput::Delete),
                    KeyCode::Enter => Some(AppInput::Enter),
                    KeyCode::Tab => Some(AppInput::Tab),
                    KeyCode::Escape => Some(AppInput::Escape),
                    KeyCode::Home => Some(AppInput::Home),
                    KeyCode::End => Some(AppInput::End),
                    KeyCode::ArrowUp => Some(AppInput::ArrowUp),
                    KeyCode::ArrowDown => Some(AppInput::ArrowDown),
                    KeyCode::ArrowLeft => Some(AppInput::ArrowLeft),
                    KeyCode::ArrowRight => Some(AppInput::ArrowRight),
                    _ => None,
                };
                app_key.is_some_and(|key| apps.deliver(id, key))
            }
            InputEvent::Gamepad(state) if app_focused => {
                let Some(id) = self.workspace.focused_id() else {
                    return false;
                };
                apps.deliver(id, AppInput::Gamepad(state))
            }
            _ => false,
        }
    }

    fn effective_search(&self) -> EffectiveSearchVisibility {
        EffectiveSearchVisibility::new(
            self.nav.search_visibility(),
            self.workspace.focused_id().is_none(),
        )
    }

    /// Processes one semantic [`InputEvent`] against the desktop state & hosted apps.
    pub fn apply(
        &mut self,
        event: InputEvent,
        screen: ScreenSize,
        apps: &mut HostedApps<'_>,
    ) -> DesktopOutcome {
        let metrics = DesktopLayoutMetrics::compute_with_ui_scale(
            screen.width(),
            screen.height(),
            &self.workspace,
            self.settings.get().visual().ui_scale(),
        );
        let power = self.nav.power_modal_state();
        let error_modal = self.error_modal;
        let popup_open = self.nav.shortcut_popup_origin().is_some();
        let absent = AbsentControls::new();
        if power.is_open() || error_modal.is_open() || popup_open {
            let popup = ShortcutPopupControls::new(absent, popup_open);
            let error = ErrorModalControls::new(&popup as &dyn DesktopControls, error_modal);
            let modal = PowerModalControls::new(&error as &dyn DesktopControls, power);
            let modal_controls =
                PowerModalPointerControls::new(&modal as &dyn DesktopControls, power, metrics);
            let Some(command) = modal_controls.command(self.nav.nav_focus(), event) else {
                return DesktopOutcome::Unchanged;
            };
            return self.execute(command, apps);
        }

        let before_lang = self.settings.get().language();
        if self.handle_app_input(event, &metrics, apps) {
            let after_lang = self.settings.get().language();
            if after_lang != before_lang {
                self.sync_language(after_lang, apps);
            }
            if let Some(SaveStatus::Failed(fault)) = self
                .workspace
                .focused_id()
                .and_then(|id| apps.save_status(id))
            {
                self.show_error(
                    StorageErrorNotice::from_document(fault, ErrorNoticeKind::SaveFailed).kind(),
                );
            }
            self.sync_focused_title(apps);
            if let Some(req) = apps.take_pending_open() {
                self.open_content_request(req, apps);
            }
            return DesktopOutcome::Changed;
        }

        let search = self.effective_search();
        let intent_mode = if !search.is_open() {
            IntentPointerMode::Closed
        } else if self.nav.search_visibility() == SearchVisibility::Open {
            IntentPointerMode::Dismissible
        } else {
            IntentPointerMode::Pinned
        };
        let proposal_count = if search.is_open() {
            self.intent.resolve(&self.workspace, apps).len()
        } else {
            0
        };
        let header_layout = if search.is_open() {
            HeaderLayout::empty()
        } else {
            self.focused_header_layout(&metrics, apps)
        };
        let app_ready = self.nav.is_app_focused() && !search.is_open();
        let popup_trigger = ShortcutPopupControls::new(absent, false);
        let header_ptr = CardHeaderPointerControls::new(absent, header_layout, search.is_open());
        let pointer = PointerControls::new(absent, metrics, search.is_open());
        let intent_ptr = IntentPointerControls::new(absent, metrics, intent_mode, proposal_count);
        let rail_ptr = RailPointerControls::new(
            absent,
            metrics,
            search.resolved(),
            self.workspace.task_count(),
        );
        let split = SplitFocusControls::new(
            absent,
            app_ready && self.workspace.active_split_slot().is_some(),
        );
        let keys = DesktopKeyControls::new(search.resolved());
        let chain: [&dyn DesktopControls; 7] = [
            &popup_trigger,
            &header_ptr,
            &pointer,
            &intent_ptr,
            &rail_ptr,
            &split,
            &keys,
        ];
        let Some(command) = ControlsChain::new(&chain).command(self.nav.nav_focus(), event) else {
            return DesktopOutcome::Unchanged;
        };
        self.execute(command, apps)
    }

    fn open_content_request(&mut self, req: ContentOpenRequest, apps: &mut HostedApps<'_>) {
        if let Some(existing) = apps.open_task_for_hash(&self.workspace, req.hash) {
            let _ = self.workspace.focus_task(existing);
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
            return;
        }
        let task_kind = match req.kind {
            ContentKind::Spreadsheet => TaskKind::Spreadsheet,
            _ => TaskKind::Note,
        };
        if let Ok(id) =
            self.workspace
                .open_task(task_kind, req.title.as_str(), "", TaskStatus::Idle, true)
        {
            apps.spawn(id, task_kind, "");
            if task_kind == TaskKind::Note {
                if let Err(fault) = apps.open_saved_note::<1024>(id, req.hash) {
                    self.show_error(
                        StorageErrorNotice::from_document(fault, ErrorNoticeKind::OpenFailed)
                            .kind(),
                    );
                }
            }
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
        }
    }

    fn sync_language(&mut self, language: LanguageTag, apps: &mut HostedApps<'_>) {
        self.intent.set_language(language);
        apps.set_language(language);
    }

    pub(crate) fn sync_language_from_settings(&mut self, apps: &mut HostedApps<'_>) {
        self.sync_language(self.settings.get().language(), apps);
    }

    fn execute(&mut self, command: DesktopCommand, apps: &mut HostedApps<'_>) -> DesktopOutcome {
        let before_focused = self.workspace.focused_id();
        let outcome = match command {
            DesktopCommand::StepTaskRail(direction) => {
                DesktopOutcome::from_changed(self.step_task_rail(direction))
            }
            DesktopCommand::OpenPickedTask => {
                DesktopOutcome::from_changed(self.focus_task_at(self.nav.rail_selected()))
            }
            DesktopCommand::CancelTaskRailPreview => {
                DesktopOutcome::from_changed(self.cancel_task_rail_preview())
            }
            DesktopCommand::ClosePickedTask => {
                DesktopOutcome::from_changed(self.close_task_at(self.nav.rail_selected(), apps))
            }
            DesktopCommand::CloseFocusedTask => {
                DesktopOutcome::from_changed(self.close_focused_task(apps))
            }
            DesktopCommand::StepProposal(direction) => DesktopOutcome::from_changed(
                self.intent.step_selection(&self.workspace, apps, direction),
            ),
            DesktopCommand::OpenSearch => {
                self.intent.clear();
                self.nav.focus_search();
                DesktopOutcome::Changed
            }
            DesktopCommand::TypeSearchChar(ch) => {
                DesktopOutcome::from_changed(self.intent.push_char(ch))
            }
            DesktopCommand::BackspaceSearch => DesktopOutcome::from_changed(self.intent.pop()),
            DesktopCommand::SelectIntentProposal(idx) => {
                self.intent.select(idx);
                self.execute(DesktopCommand::ConfirmSearch, apps)
            }
            DesktopCommand::ConfirmSearch => {
                let outcome = self
                    .intent
                    .confirm(&mut self.workspace, self.settings, apps);
                let mut keep_search_open = false;
                let spawned = match outcome {
                    ProposalOutcome::Spawned(id) => Some((id, None)),
                    ProposalOutcome::OpenedContent(id, hash) => Some((id, Some(hash))),
                    ProposalOutcome::PrefillSearch(_) => {
                        keep_search_open = true;
                        None
                    }
                    ProposalOutcome::Failed(kind) => {
                        self.show_error(kind);
                        None
                    }
                    ProposalOutcome::Done => None,
                };
                if let Some((spawn_id, opened_content)) = spawned {
                    let task_spawn =
                        self.workspace
                            .tasks()
                            .find(|t| t.id() == spawn_id)
                            .map(|task| {
                                let detail = task.detail();
                                let mut end = detail.len().min(64);
                                while !detail.is_char_boundary(end) {
                                    end -= 1;
                                }
                                let mut seed = [0u8; 64];
                                seed[..end].copy_from_slice(&detail.as_bytes()[..end]);
                                (task.id(), task.kind(), seed, end)
                            });
                    if let Some((id, kind, seed, end)) = task_spawn {
                        let seed_str = core::str::from_utf8(&seed[..end]).unwrap_or("");
                        apps.spawn(id, kind, seed_str);
                        if let Some(hash) = opened_content {
                            if let Err(fault) = apps.open_saved_note::<1024>(id, hash) {
                                self.show_error(
                                    StorageErrorNotice::from_document(
                                        fault,
                                        ErrorNoticeKind::OpenFailed,
                                    )
                                    .kind(),
                                );
                            }
                        }
                    }
                }
                self.sync_focused_title(apps);
                self.nav.sync_rail(&self.workspace);
                if keep_search_open {
                    self.nav.focus_search();
                } else {
                    self.nav.focus_app();
                }
                DesktopOutcome::Changed
            }
            DesktopCommand::Dismiss => {
                DesktopOutcome::from_changed(if self.effective_search().is_open() {
                    self.intent.clear();
                    self.nav.focus_app();
                    true
                } else if self.nav.is_status_pill() || self.nav.is_card_header() {
                    self.nav.focus_app();
                    true
                } else if self.workspace.is_fullscreen() {
                    let _ = self.workspace.toggle_fullscreen();
                    true
                } else {
                    false
                })
            }
            DesktopCommand::ToggleFullscreen => {
                let changed = if self.workspace.toggle_fullscreen().is_ok() {
                    if self.workspace.is_fullscreen() && self.nav.is_status_pill() {
                        self.nav.focus_app();
                    }
                    true
                } else {
                    false
                };
                DesktopOutcome::from_changed(changed)
            }
            DesktopCommand::ToggleSplit => DesktopOutcome::from_changed(self.handle_toggle_split()),
            DesktopCommand::CycleRailMode => {
                let next = self.workspace.toggle_rail();
                if next == RailMode::Hidden && self.nav.is_task_rail() {
                    self.nav.focus_app();
                }
                DesktopOutcome::Changed
            }
            DesktopCommand::JumpAttention => {
                self.nav.clear_rail_session();
                DesktopOutcome::from_changed(self.workspace.jump_next_attention().is_some())
            }
            DesktopCommand::JumpTaskIndex(idx) => {
                DesktopOutcome::from_changed(self.focus_task_at(idx))
            }
            DesktopCommand::FocusTaskRail => {
                if self.workspace.is_fullscreen() {
                    let _ = self.workspace.toggle_fullscreen();
                }
                if self.workspace.rail_mode() == RailMode::Hidden {
                    self.workspace.set_rail_mode(RailMode::Expanded);
                }
                self.nav.focus_task_rail(&self.workspace);
                DesktopOutcome::Changed
            }
            DesktopCommand::FocusApp => {
                if self.nav.is_split_picker_active() {
                    return DesktopOutcome::from_changed(self.commit_split_picker(None));
                }
                self.nav.focus_app();
                DesktopOutcome::Changed
            }
            DesktopCommand::ToggleSplitFocus => {
                DesktopOutcome::from_changed(self.toggle_split_focus())
            }
            DesktopCommand::FocusStatusPill => {
                if self.workspace.is_fullscreen() {
                    let _ = self.workspace.toggle_fullscreen();
                }
                self.nav.focus_status_pill();
                DesktopOutcome::Changed
            }
            DesktopCommand::OpenSettings => {
                DesktopOutcome::from_changed(self.open_settings_app(apps))
            }
            DesktopCommand::OpenOperatorConsole => {
                DesktopOutcome::from_changed(self.open_operator_console_app(apps))
            }
            DesktopCommand::CycleTheme => {
                self.settings.set(self.settings.get().cycle_theme());
                DesktopOutcome::Changed
            }
            DesktopCommand::CycleTextScale => {
                self.settings.set(self.settings.get().cycle_text_scale());
                DesktopOutcome::Changed
            }
            DesktopCommand::CycleKeyboard => {
                self.settings.set(self.settings.get().cycle_keyboard());
                DesktopOutcome::Changed
            }
            DesktopCommand::StepStatusPill(direction) => {
                DesktopOutcome::from_changed(self.nav.step_pill(direction))
            }
            DesktopCommand::ConfirmStatusPill => {
                self.execute(self.nav.pill_action().command(), apps)
            }
            DesktopCommand::OpenPowerModal => {
                DesktopOutcome::from_changed(self.nav.open_power_modal())
            }
            DesktopCommand::StepPowerModal(direction) => {
                DesktopOutcome::from_changed(self.nav.step_power_modal(direction))
            }
            DesktopCommand::ConfirmPowerModal => {
                let Some(action) = self.nav.confirm_power_modal() else {
                    return DesktopOutcome::Unchanged;
                };
                self.resolve_power_action(action, apps)
            }
            DesktopCommand::DismissPowerModal => {
                DesktopOutcome::from_changed(self.nav.dismiss_power_modal())
            }
            DesktopCommand::SelectPowerAction(action) => {
                self.nav.close_power_modal();
                self.resolve_power_action(action, apps)
            }
            DesktopCommand::OpenShortcutPopup => {
                DesktopOutcome::from_changed(self.nav.open_shortcut_popup())
            }
            DesktopCommand::DismissShortcutPopup => {
                DesktopOutcome::from_changed(self.nav.dismiss_shortcut_popup())
            }
            DesktopCommand::DismissErrorModal => DesktopOutcome::from_changed(self.dismiss_error()),
            DesktopCommand::FocusCardHeader => {
                let can_focus = self
                    .workspace
                    .focused_id()
                    .is_some_and(|id| apps.card_tags(id).is_saved());
                if can_focus {
                    self.nav.focus_card_header();
                    DesktopOutcome::Changed
                } else {
                    DesktopOutcome::Unchanged
                }
            }
            DesktopCommand::StepCardHeader(direction) => {
                let tag_count = self
                    .workspace
                    .focused_id()
                    .map_or(0, |id| apps.card_tags(id).len());
                DesktopOutcome::from_changed(self.nav.step_card_header(direction, tag_count))
            }
            DesktopCommand::ConfirmCardHeader => DesktopOutcome::from_changed(
                self.activate_header_item(self.nav.header_item(), apps),
            ),
            DesktopCommand::ActivateHeaderItem(item) => {
                DesktopOutcome::from_changed(self.activate_header_item(item, apps))
            }
            DesktopCommand::ResizeFocused { dw, dh } => {
                DesktopOutcome::from_changed(self.workspace.resize_focused(dw, dh))
            }
            DesktopCommand::VolumeUp => DesktopOutcome::from_changed(self.settings.volume_up()),
            DesktopCommand::VolumeDown => DesktopOutcome::from_changed(self.settings.volume_down()),
            DesktopCommand::ToggleMute => DesktopOutcome::from_changed(self.settings.toggle_mute()),
        };
        if let Some(prev) = before_focused {
            if self.workspace.focused_id() != Some(prev) {
                let _ = apps.flush_task(prev);
            }
        }
        outcome
    }

    fn resolve_power_action(
        &mut self,
        action: PowerAction,
        apps: &mut HostedApps<'_>,
    ) -> DesktopOutcome {
        match action {
            PowerAction::Cancel => DesktopOutcome::Changed,
            PowerAction::LogOut => {
                let _ = apps.flush_all();
                while let Some(closed) = self.workspace.close_focused() {
                    apps.despawn(closed);
                }
                DesktopOutcome::LogOut
            }
            PowerAction::Restart => {
                let _ = apps.flush_all();
                DesktopOutcome::Power(PowerTransition::Restart)
            }
            PowerAction::ShutDown => {
                let _ = apps.flush_all();
                DesktopOutcome::Power(PowerTransition::PowerOff)
            }
        }
    }

    fn open_settings_app(&mut self, apps: &mut HostedApps<'_>) -> bool {
        let existing = self
            .workspace
            .tasks()
            .find(|task| task.kind() == TaskKind::Settings)
            .map(|task| task.id());
        let opened = match existing {
            Some(id) => self.workspace.focus_task(id).is_ok(),
            None => match self.workspace.open_task(
                TaskKind::Settings,
                "System Settings",
                "Protected Settings Broker",
                TaskStatus::Idle,
                true,
            ) {
                Ok(id) => {
                    apps.spawn(id, TaskKind::Settings, "");
                    true
                }
                Err(_) => false,
            },
        };
        if opened {
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
        }
        opened
    }

    fn open_operator_console_app(&mut self, apps: &mut HostedApps<'_>) -> bool {
        let existing = self
            .workspace
            .tasks()
            .find(|task| task.kind() == TaskKind::OperatorConsole)
            .map(|task| task.id());
        let opened = match existing {
            Some(id) => self.workspace.focus_task(id).is_ok(),
            None => match self.workspace.open_task(
                TaskKind::OperatorConsole,
                "Operator Console",
                "Trusted-Path User Administration",
                TaskStatus::Idle,
                true,
            ) {
                Ok(id) => {
                    apps.spawn(id, TaskKind::OperatorConsole, "");
                    true
                }
                Err(_) => false,
            },
        };
        if opened {
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
        }
        opened
    }

    fn toggle_split_focus(&mut self) -> bool {
        let Some(slot) = self.workspace.active_split_slot() else {
            return false;
        };
        let changed = self.workspace.focus_split_slot(slot.opposite());
        if changed {
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
        }
        changed
    }

    fn handle_toggle_split(&mut self) -> bool {
        if self.nav.is_split_picker_active() {
            return self.commit_split_picker(None);
        }
        if self.nav.is_app_focused() {
            if let WorkspaceLayout::SingleFocus(anchor_id)
            | WorkspaceLayout::Fullscreen(anchor_id) = self.workspace.layout()
            {
                return self.start_split_picker(anchor_id);
            }
        }
        self.workspace.toggle_split().is_ok()
    }

    fn start_split_picker(&mut self, anchor_id: TaskId) -> bool {
        let count = self.workspace.tasks().count();
        if count < 2 {
            return false;
        }
        let anchor_idx = self
            .workspace
            .tasks()
            .position(|t| t.id() == anchor_id)
            .unwrap_or(0);
        let partner_idx = (anchor_idx + 1) % count;
        let Some(partner_id) = self.workspace.tasks().nth(partner_idx).map(|t| t.id()) else {
            return false;
        };
        let rail_was_hidden = self.workspace.rail_mode() == RailMode::Hidden;
        if rail_was_hidden {
            self.workspace.set_rail_mode(RailMode::Expanded);
        }
        self.nav.begin_split_picker(anchor_id, rail_was_hidden);
        self.nav.set_rail_selected(partner_idx);
        self.workspace
            .focus_pair(anchor_id, partner_id, SplitSlot::Right)
            .is_ok()
    }

    fn step_split_picker(&mut self, direction: VerticalDirection) -> bool {
        let Some(anchor_id) = self.nav.split_picker_anchor() else {
            return false;
        };
        let count = self.workspace.tasks().count();
        if count < 2 {
            return false;
        }
        for _ in 0..count {
            if !self.nav.step_rail(&self.workspace, direction) {
                return false;
            }
            let cand = self
                .workspace
                .tasks()
                .nth(self.nav.rail_selected())
                .map(|t| t.id());
            if let Some(partner_id) = cand {
                if partner_id != anchor_id {
                    let _ = self
                        .workspace
                        .focus_pair(anchor_id, partner_id, SplitSlot::Right);
                    return true;
                }
            }
        }
        false
    }

    fn commit_split_picker(&mut self, explicit_partner: Option<TaskId>) -> bool {
        let Some(picker) = self.nav.take_split_picker() else {
            return false;
        };
        let partner = explicit_partner.or_else(|| {
            self.workspace
                .tasks()
                .nth(self.nav.rail_selected())
                .map(|t| t.id())
        });
        if let Some(partner_id) = partner.filter(|&id| id != picker.anchor_id) {
            let _ = self
                .workspace
                .focus_pair(picker.anchor_id, partner_id, SplitSlot::Left);
        } else {
            let _ = self.workspace.focus_single(picker.anchor_id);
        }
        if picker.rail_was_hidden {
            self.workspace.set_rail_mode(RailMode::Hidden);
        }
        self.nav.sync_rail(&self.workspace);
        self.nav.focus_app();
        true
    }

    fn step_task_rail(&mut self, direction: VerticalDirection) -> bool {
        if self.nav.is_split_picker_active() {
            return self.step_split_picker(direction);
        }
        self.nav.capture_rail_preview(&self.workspace);
        if !self.nav.step_rail(&self.workspace, direction) {
            return false;
        }
        let target = self
            .workspace
            .tasks()
            .nth(self.nav.rail_selected())
            .map(|t| t.id());
        if let Some(id) = target {
            match self.nav.rail_preview_origin() {
                Some(origin) => origin.preview(&mut self.workspace, id),
                None => {
                    let _ = self.workspace.focus_task(id);
                }
            }
        }
        true
    }

    fn cancel_task_rail_preview(&mut self) -> bool {
        if let Some(picker) = self.nav.take_split_picker() {
            let _ = self.workspace.focus_single(picker.anchor_id);
            if picker.rail_was_hidden {
                self.workspace.set_rail_mode(RailMode::Hidden);
            }
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
            return true;
        }
        if let Some(origin) = self.nav.take_rail_preview() {
            origin.restore(&mut self.workspace);
        }
        self.nav.sync_rail(&self.workspace);
        self.nav.focus_app();
        true
    }

    fn focus_task_at(&mut self, idx: usize) -> bool {
        if self.nav.is_split_picker_active() {
            let picked = self.workspace.tasks().nth(idx).map(|t| t.id());
            if picked.is_some() && picked != self.nav.split_picker_anchor() {
                return self.commit_split_picker(picked);
            }
            return false;
        }
        let target = self.workspace.tasks().nth(idx).map(|t| t.id());
        if let Some(id) = target {
            match self.nav.rail_preview_origin() {
                Some(origin) => origin.preview(&mut self.workspace, id),
                None => {
                    let _ = self.workspace.focus_task(id);
                }
            }
            self.nav.set_rail_selected(idx);
            self.nav.focus_app();
            true
        } else {
            false
        }
    }

    fn close_task_at(&mut self, idx: usize, apps: &mut HostedApps<'_>) -> bool {
        let target = self.workspace.tasks().nth(idx).map(|t| t.id());
        let Some(id) = target else {
            return false;
        };
        if self.workspace.close_task(id).is_err() {
            return false;
        }
        if self
            .nav
            .rail_preview_origin()
            .is_some_and(|origin| origin.contains(id))
            || self.nav.split_picker_anchor() == Some(id)
        {
            self.nav.clear_rail_session();
        }
        apps.despawn(id);
        let remaining = self.workspace.tasks().count();
        if remaining == 0 {
            self.nav.set_rail_selected(0);
            self.nav.focus_app();
        } else {
            self.nav.set_rail_selected(idx.min(remaining - 1));
        }
        true
    }

    fn close_focused_task(&mut self, apps: &mut HostedApps<'_>) -> bool {
        match self.workspace.close_focused() {
            Some(closed) => {
                apps.despawn(closed);
                self.nav.clear_rail_session();
                self.nav.sync_rail(&self.workspace);
                if self.workspace.focused_id().is_none() {
                    self.nav.focus_app();
                }
                true
            }
            None => false,
        }
    }

    /// Renders this desktop session onto any hardware-blind [`Framebuffer`] using live
    /// `telemetry`, returning the minimal compositor dirty rectangle written.
    #[inline(never)]
    pub fn render_into_with_apps(
        &self,
        fb: &mut dyn Framebuffer,
        telemetry: StatusTelemetry<'_>,
        apps: &HostedApps<'_>,
    ) -> Option<Rect> {
        let visible_ids = self.visible_stage_ids();
        let primary_outcome =
            visible_ids[0].and_then(|id| apps.ui_tree(id).map(|outcome| (id, outcome)));
        let secondary_outcome =
            visible_ids[1].and_then(|id| apps.ui_tree(id).map(|outcome| (id, outcome)));
        let primary_frame = primary_outcome
            .as_ref()
            .map(|(task_id, outcome)| build_ui_frame(*task_id, outcome, apps));
        let strings = DesktopStrings::for_language(self.settings.get().language());
        let app_hints = self
            .workspace
            .focused_id()
            .map_or(&[][..], |id| apps.command_hints(id));
        let shortcut_popup = match self.nav.shortcut_popup_origin() {
            None => ShortcutPopupState::Closed,
            Some(ReturnFocus::App) => {
                let sheet = self
                    .workspace
                    .focused_id()
                    .and_then(|id| apps.shortcut_sheet(id))
                    .unwrap_or_else(|| NavFocus::Typing.shortcut_sheet_in(strings));
                ShortcutPopupState::open(sheet)
            }
            Some(ReturnFocus::Search) => ShortcutPopupState::open(strings.search_sheet()),
            Some(ReturnFocus::StatusPill(_)) => {
                ShortcutPopupState::open(NavFocus::NavStatus.shortcut_sheet_in(strings))
            }
            Some(ReturnFocus::CardHeader(_)) => {
                ShortcutPopupState::open(NavFocus::NavHeader.shortcut_sheet_in(strings))
            }
            Some(ReturnFocus::TaskRail) => {
                ShortcutPopupState::open(NavFocus::NavTasks.shortcut_sheet_in(strings))
            }
        };
        let audio = self.settings.audio();
        let telemetry = telemetry.with_audio(audio.volume().percent(), audio.is_muted());
        let mut scene = DesktopScene::new(
            &self.workspace,
            self.intent
                .overlay_state(&self.workspace, apps, self.effective_search().resolved()),
            Chrome::new(
                self.nav.nav_focus(),
                telemetry,
                self.nav.view_state(),
                self.nav.power_modal_state(),
            )
            .with_pill_action(self.nav.pill_action())
            .with_header_item(self.nav.header_item())
            .with_app_hints(app_hints)
            .with_shortcut_popup(shortcut_popup)
            .with_error_modal(self.error_modal)
            .with_strings(strings)
            .with_keyboard_code(self.settings.get().keyboard().code()),
            self.settings.get().visual().resolved_theme(),
            primary_frame,
        );
        if let Some((task_id, outcome)) = secondary_outcome.as_ref() {
            scene = scene.with_secondary_ui(build_ui_frame(*task_id, outcome, apps));
        }
        let mut surface = fb;
        DesktopCompositor::new()
            .render(&scene, &mut surface)
            .dirty()
    }

    /// Fast-path partial render updating strictly the focused unobstructed app's granted
    /// [`UiNode::MediaSurface`] inside an already-rendered framebuffer, returning its clipped
    /// [`Rect`] or `None` when a full viewport repaint is required.
    #[inline(never)]
    pub fn render_media_only(
        &self,
        fb: &mut dyn Framebuffer,
        apps: &HostedApps<'_>,
    ) -> Option<Rect> {
        if self.nav.view_state().peek_percent() > 0 {
            return None;
        }
        let task_id = self.unobstructed_focused_task()?;
        let media = apps.media_surface(task_id)?;
        let tree = apps.ui_tree(task_id)?.ok()?;
        let ui_scale = self.settings.get().visual().ui_scale();
        let mut surface = fb;
        DesktopCompositor::new().render_media_only(
            &self.workspace,
            ui_scale,
            task_id,
            &tree,
            media,
            &mut surface,
        )
    }
}

fn build_ui_frame<'a>(
    task_id: TaskId,
    outcome: &'a Result<badger_compositor::UiTree, badger_compositor::UiFault>,
    apps: &'a HostedApps<'_>,
) -> UiFrame<'a> {
    let frame = UiFrame::from_outcome(task_id, outcome).with_tags(apps.card_tags(task_id));
    match apps.media_surface(task_id) {
        Some(media) => frame.with_media(media),
        None => frame,
    }
}
