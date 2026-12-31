//! ADR-005 Stateless Intent Surface & App-Owned Intent Output / Follow-Up Dispatch.
//!
//! Architecture:
//! - The trusted Central Intent Surface ([`StatelessIntentSurface`]) stays minimal and stateless:
//!   it resolves a query via [`IntentLookup`] and immediately dispatches the chosen
//!   [`IntentRequest`] to an [`IntentRoute`]. It holds zero app state, zero output buffers,
//!   and zero credentials.
//! - Any intent producing readable output or requiring follow-up input opens or focuses its
//!   dedicated, least-privilege target app ([`TargetAppKind`]), signaling deferred follow-ups
//!   via [`FollowUpState::PendingInput`] in the Status Rail.
//! - Trivial one-shot system actions ([`QuickAction`]) execute via [`FocusPreservedRoute`]
//!   without stealing focus from the active task, returning only a brief non-intrusive
//!   confirmation ([`FocusDisposition::PreserveFocus`]).
//! - Catch-all cross-domain "intent output apps" are rejected at dispatch time by
//!   [`DomainIsolatedRoute`].

use core::fmt;

use badger_storage::ContentKind;

use crate::resolver::{IntentLookup, ProposalList, QuickAction, ResolvedAction};
use crate::web::FixedStr;
use crate::IntentKind;

/// Maximum UTF-8 byte length of a brief non-intrusive quick-action confirmation.
pub const MAX_CONFIRMATION_BYTES: usize = 64;

/// Default maximum app-to-domain bindings tracked by [`DomainIsolatedRoute`].
pub const DEFAULT_MAX_ISOLATED_APPS: usize = 16;

/// Default ring buffer capacity for [`RingDispatchLog`].
pub const DEFAULT_DISPATCH_AUDIT_CAP: usize = 32;

/// Dedicated least-privilege application domain owning output & follow-up UI for an intent
/// (ADR-005 rejects routing outputs into a shared catch-all app).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetAppKind {
    /// Dedicated Spreadsheet application.
    Spreadsheet,
    /// Dedicated Note / Document editor.
    Note,
    /// Dedicated Calculator application.
    Calculator,
    /// Dedicated System Settings broker.
    Settings,
    /// OS-wide Content Library & Tag Browser (`content.library`).
    ContentLibrary,
    /// Trusted-Path System Operator Console (`system.operator`).
    OperatorConsole,
    /// Built-in arcade Badger Maze game (`game.badger_maze`).
    BadgerMaze,
    BomberBadger,
    /// Built-in Mode-7 4-player Badger Kart racer (`game.badger_kart`).
    BadgerKart,
    /// Isolated `Internet-Only` Web Search results viewer.
    WebSearch,
    /// Dedicated Content-Addressed item / project viewer.
    ContentViewer,
}

impl TargetAppKind {
    /// Maps a built-in [`IntentKind`] to its dedicated least-privilege domain.
    #[must_use]
    pub const fn for_intent(intent: IntentKind) -> Self {
        match intent {
            IntentKind::SpreadsheetCreate => Self::Spreadsheet,
            IntentKind::NoteCreate => Self::Note,
            IntentKind::CalculatorOpen => Self::Calculator,
            IntentKind::SystemSettings => Self::Settings,
            IntentKind::ContentLibrary => Self::ContentLibrary,
            IntentKind::OperatorConsole => Self::OperatorConsole,
            IntentKind::BadgerMazeOpen => Self::BadgerMaze,
            IntentKind::BomberBadgerOpen => Self::BomberBadger,
            IntentKind::BadgerKartOpen => Self::BadgerKart,
            IntentKind::WebSearch => Self::WebSearch,
        }
    }

    /// Maps a content-addressed [`ContentKind`] to its dedicated viewer domain.
    #[must_use]
    pub const fn for_content(kind: ContentKind) -> Self {
        match kind {
            ContentKind::Spreadsheet => Self::Spreadsheet,
            ContentKind::Note | ContentKind::Document => Self::Note,
            ContentKind::Photo | ContentKind::Project => Self::ContentViewer,
        }
    }

    /// Human-readable domain name.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Spreadsheet => "Spreadsheet",
            Self::Note => "Note",
            Self::Calculator => "Calculator",
            Self::Settings => "System Settings",
            Self::ContentLibrary => "Files & Tags",
            Self::OperatorConsole => "Operator Console",
            Self::BadgerMaze => "Badger Maze",
            Self::BomberBadger => "Bomber Badger",
            Self::BadgerKart => "Badger Kart",
            Self::WebSearch => "Web Search",
            Self::ContentViewer => "Content Viewer",
        }
    }
}

/// Whether the dispatched target app awaits follow-up user input in the Status Rail (ADR-005).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FollowUpState {
    /// Output is complete or ready for normal interaction without blocking attention.
    Settled,
    /// Target app requires follow-up user input (signaled as `TaskStatus::PendingInput`).
    PendingInput,
}

/// Whether a dispatched intent steals workspace focus or preserves the currently active task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusDisposition {
    /// Opened or focused the dedicated target application task.
    FocusApp,
    /// Executed a one-shot quick system action without stealing focus from the active task.
    PreserveFocus,
}

/// Immutable request handed from the stateless Intent Surface to an [`IntentRoute`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntentRequest<'a> {
    action: ResolvedAction,
    query: &'a str,
}

impl<'a> IntentRequest<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(action: ResolvedAction, query: &'a str) -> Self {
        Self { action, query }
    }

    /// Resolved action to execute.
    #[must_use]
    pub const fn action(self) -> ResolvedAction {
        self.action
    }

    /// Original user query string passed to the target app (e.g. expression or search term).
    #[must_use]
    pub const fn query(self) -> &'a str {
        self.query
    }
}

/// Structured result of stateless intent dispatch (ADR-005).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// Dedicated least-privilege app task opened/focused, owning its declarative `UiTree` output.
    AppTaskOpened {
        /// Opaque workspace task identifier (`TaskId::raw()`).
        task_id: u16,
        /// Dedicated least-privilege application domain.
        target: TargetAppKind,
        /// Whether the app signals a follow-up prompt via `PendingInput`.
        follow_up: FollowUpState,
    },
    /// Already-open workspace task focused without spawning a duplicate.
    ExistingTaskFocused {
        /// Opaque workspace task identifier (`TaskId::raw()`).
        task_id: u16,
    },
    /// Trivial one-shot system action executed without stealing focus from the active task.
    QuickActionConfirmed {
        /// Executed one-shot quick action.
        action: QuickAction,
        /// Brief non-intrusive confirmation notice.
        confirmation: FixedStr<MAX_CONFIRMATION_BYTES>,
    },
}

impl DispatchOutcome {
    /// Reports whether this outcome stole focus to an app or preserved the active task's focus.
    #[must_use]
    pub const fn focus_disposition(&self) -> FocusDisposition {
        match self {
            Self::AppTaskOpened { .. } | Self::ExistingTaskFocused { .. } => {
                FocusDisposition::FocusApp
            }
            Self::QuickActionConfirmed { .. } => FocusDisposition::PreserveFocus,
        }
    }
}

/// Typed faults returned when an [`IntentRoute`] or policy decorator rejects a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchFault {
    /// No proposal existed at the selected index.
    EmptySelection,
    /// Blocked by air-gapped / offline policy (e.g. `WebSearch` disabled).
    OfflinePolicyBlocked,
    /// Rejected because `app_id` attempted to handle intents across multiple unrelated domains
    /// (violates ADR-005 zero-trust ban on catch-all intent-output apps).
    CrossDomainCatchAllForbidden {
        /// Violating application identifier.
        app_id: u32,
    },
    /// Domain-isolation table reached capacity.
    IsolationTableFull,
    /// Workspace cannot open another task.
    WorkspaceFull,
    /// Target task or application is unavailable.
    TargetUnavailable,
}

impl fmt::Display for DispatchFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySelection => f.write_str("no intent proposal selected"),
            Self::OfflinePolicyBlocked => f.write_str("blocked by offline-only policy"),
            Self::CrossDomainCatchAllForbidden { app_id } => {
                write!(
                    f,
                    "app {app_id} rejected: cross-domain catch-all intent handler forbidden"
                )
            }
            Self::IsolationTableFull => f.write_str("domain isolation table full"),
            Self::WorkspaceFull => f.write_str("workspace task limit reached"),
            Self::TargetUnavailable => f.write_str("target app or task unavailable"),
        }
    }
}

/// Polymorphic contract for dispatching a resolved [`IntentRequest`] to its owning target.
pub trait IntentRoute {
    /// Executes `request` and returns a structured [`DispatchOutcome`].
    fn dispatch(&mut self, request: IntentRequest<'_>) -> Result<DispatchOutcome, DispatchFault>;
}

impl<R: IntentRoute + ?Sized> IntentRoute for &mut R {
    fn dispatch(&mut self, request: IntentRequest<'_>) -> Result<DispatchOutcome, DispatchFault> {
        (**self).dispatch(request)
    }
}

/// Polymorphic contract executing trivial one-shot [`QuickAction`]s without workspace focus change.
pub trait SystemAction {
    /// Applies `action` and returns a brief non-intrusive confirmation string.
    fn execute(&mut self, action: QuickAction) -> FixedStr<MAX_CONFIRMATION_BYTES>;
}

impl<Q: SystemAction + ?Sized> SystemAction for &mut Q {
    fn execute(&mut self, action: QuickAction) -> FixedStr<MAX_CONFIRMATION_BYTES> {
        (**self).execute(action)
    }
}

/// Immutable audit event recorded by [`AuditedRoute`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DispatchAuditEvent {
    action: ResolvedAction,
    result: Result<DispatchOutcome, DispatchFault>,
}

impl DispatchAuditEvent {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        action: ResolvedAction,
        result: Result<DispatchOutcome, DispatchFault>,
    ) -> Self {
        Self { action, result }
    }

    /// Dispatched action.
    #[must_use]
    pub const fn action(self) -> ResolvedAction {
        self.action
    }

    /// Outcome or fault produced by the dispatcher chain.
    pub const fn result(self) -> Result<DispatchOutcome, DispatchFault> {
        self.result
    }
}

/// Polymorphic sink receiving [`DispatchAuditEvent`]s.
pub trait DispatchAuditSink {
    /// Records one dispatch audit event.
    fn record(&mut self, event: DispatchAuditEvent);
}

impl<S: DispatchAuditSink + ?Sized> DispatchAuditSink for &mut S {
    fn record(&mut self, event: DispatchAuditEvent) {
        (**self).record(event);
    }
}

/// Fixed-capacity zero-heap ring buffer storing the most recent [`DispatchAuditEvent`]s.
#[derive(Clone, Copy, Debug)]
pub struct RingDispatchLog<const N: usize = DEFAULT_DISPATCH_AUDIT_CAP> {
    entries: [Option<DispatchAuditEvent>; N],
    head: usize,
    total: usize,
}

impl<const N: usize> RingDispatchLog<N> {
    /// Creates an empty [`RingDispatchLog`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            head: 0,
            total: 0,
        }
    }

    /// Total number of events recorded since creation (including overwritten ones).
    #[must_use]
    pub const fn total(&self) -> usize {
        self.total
    }

    /// Number of retained events currently in the ring.
    #[must_use]
    pub const fn len(&self) -> usize {
        if self.total < N {
            self.total
        } else {
            N
        }
    }

    /// Returns `true` when no events have been recorded.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.total == 0
    }

    /// Returns the most recently recorded event, if any.
    #[must_use]
    pub fn latest(&self) -> Option<DispatchAuditEvent> {
        if N == 0 || self.total == 0 {
            return None;
        }
        let idx = (self.head + N - 1) % N;
        self.entries[idx]
    }
}

impl<const N: usize> Default for RingDispatchLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> DispatchAuditSink for RingDispatchLog<N> {
    fn record(&mut self, event: DispatchAuditEvent) {
        if N == 0 {
            return;
        }
        self.entries[self.head] = Some(event);
        self.head = (self.head + 1) % N;
        self.total = self.total.saturating_add(1);
    }
}

/// [`IntentRoute`] decorator implementing ADR-005's Focus-Preservation Exception:
/// intercepts [`ResolvedAction::QuickSystem`] and delegates exclusively to `Q` without invoking
/// the workspace dispatcher `D` or stealing focus from the active task.
#[derive(Clone, Copy, Debug)]
pub struct FocusPreservedRoute<D, Q> {
    origin: D,
    quick: Q,
}

impl<D, Q> FocusPreservedRoute<D, Q> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: D, quick: Q) -> Self {
        Self { origin, quick }
    }

    /// Read-only access to the wrapped dispatcher.
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.origin
    }

    /// Read-only access to the quick-system executor.
    #[must_use]
    pub const fn quick_executor(&self) -> &Q {
        &self.quick
    }
}

impl<D: IntentRoute, Q: SystemAction> IntentRoute for FocusPreservedRoute<D, Q> {
    fn dispatch(&mut self, request: IntentRequest<'_>) -> Result<DispatchOutcome, DispatchFault> {
        if let ResolvedAction::QuickSystem(action) = request.action() {
            let confirmation = self.quick.execute(action);
            return Ok(DispatchOutcome::QuickActionConfirmed {
                action,
                confirmation,
            });
        }
        self.origin.dispatch(request)
    }
}

/// [`IntentRoute`] policy decorator blocking external `WebSearch` dispatch in air-gapped
/// or offline realms.
#[derive(Clone, Copy, Debug)]
pub struct OfflineOnlyRoute<D> {
    origin: D,
}

impl<D> OfflineOnlyRoute<D> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self { origin }
    }

    /// Read-only access to the wrapped dispatcher.
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.origin
    }
}

impl<D: IntentRoute> IntentRoute for OfflineOnlyRoute<D> {
    fn dispatch(&mut self, request: IntentRequest<'_>) -> Result<DispatchOutcome, DispatchFault> {
        let is_web = matches!(
            request.action(),
            ResolvedAction::BuiltIn(IntentKind::WebSearch)
                | ResolvedAction::WebQuery(_)
                | ResolvedAction::LaunchApp {
                    intent: IntentKind::WebSearch,
                    ..
                }
        ) || matches!(
            request.action(),
            ResolvedAction::InlineAnswer(answer) if answer.intent() == IntentKind::WebSearch
        );
        if is_web {
            return Err(DispatchFault::OfflinePolicyBlocked);
        }
        self.origin.dispatch(request)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AppDomainBinding {
    app_id: u32,
    domain: TargetAppKind,
}

/// [`IntentRoute`] policy decorator enforcing ADR-005's rejection of catch-all
/// cross-domain "intent output apps": each sandboxed `app_id` is pinned to a single
/// [`TargetAppKind`] domain and rejected if it attempts to handle intents from another domain.
#[derive(Clone, Copy, Debug)]
pub struct DomainIsolatedRoute<D, const MAX_APPS: usize = DEFAULT_MAX_ISOLATED_APPS> {
    origin: D,
    bindings: [Option<AppDomainBinding>; MAX_APPS],
    len: usize,
}

impl<D, const MAX_APPS: usize> DomainIsolatedRoute<D, MAX_APPS> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self {
            origin,
            bindings: [None; MAX_APPS],
            len: 0,
        }
    }

    /// Read-only access to the wrapped dispatcher.
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.origin
    }

    /// Number of currently pinned `app_id -> TargetAppKind` bindings.
    #[must_use]
    pub const fn bound_app_count(&self) -> usize {
        self.len
    }

    fn verify_and_pin(&mut self, app_id: u32, domain: TargetAppKind) -> Result<(), DispatchFault> {
        for slot in self.bindings[..self.len].iter().flatten() {
            if slot.app_id == app_id {
                return if slot.domain == domain {
                    Ok(())
                } else {
                    Err(DispatchFault::CrossDomainCatchAllForbidden { app_id })
                };
            }
        }
        if self.len >= MAX_APPS {
            return Err(DispatchFault::IsolationTableFull);
        }
        self.bindings[self.len] = Some(AppDomainBinding { app_id, domain });
        self.len += 1;
        Ok(())
    }
}

impl<D: IntentRoute, const MAX_APPS: usize> IntentRoute for DomainIsolatedRoute<D, MAX_APPS> {
    fn dispatch(&mut self, request: IntentRequest<'_>) -> Result<DispatchOutcome, DispatchFault> {
        if let ResolvedAction::LaunchApp { app_id, intent, .. } = request.action() {
            self.verify_and_pin(app_id, TargetAppKind::for_intent(intent))?;
        }
        self.origin.dispatch(request)
    }
}

/// [`IntentRoute`] decorator recording every dispatch attempt into a [`DispatchAuditSink`].
#[derive(Clone, Copy, Debug)]
pub struct AuditedRoute<D, S> {
    origin: D,
    sink: S,
}

impl<D, S> AuditedRoute<D, S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: D, sink: S) -> Self {
        Self { origin, sink }
    }

    /// Read-only access to the wrapped dispatcher.
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.origin
    }

    /// Read-only access to the audit sink.
    #[must_use]
    pub const fn sink(&self) -> &S {
        &self.sink
    }
}

impl<D: IntentRoute, S: DispatchAuditSink> IntentRoute for AuditedRoute<D, S> {
    fn dispatch(&mut self, request: IntentRequest<'_>) -> Result<DispatchOutcome, DispatchFault> {
        let outcome = self.origin.dispatch(request);
        self.sink
            .record(DispatchAuditEvent::new(request.action(), outcome));
        outcome
    }
}

/// ADR-005 Minimal, Stateless Central Intent Surface:
/// resolves user queries via `R` and immediately dispatches the chosen action to `D`.
/// Holds zero app state, zero output buffers, and zero credentials.
#[derive(Clone, Copy, Debug)]
pub struct StatelessIntentSurface<R, D> {
    resolver: R,
    dispatcher: D,
}

impl<R, D> StatelessIntentSurface<R, D> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(resolver: R, dispatcher: D) -> Self {
        Self {
            resolver,
            dispatcher,
        }
    }

    /// Read-only access to the underlying [`IntentLookup`].
    #[must_use]
    pub const fn resolver(&self) -> &R {
        &self.resolver
    }

    /// Read-only access to the underlying [`IntentRoute`].
    #[must_use]
    pub const fn dispatcher(&self) -> &D {
        &self.dispatcher
    }
}

impl<R: IntentLookup, D: IntentRoute> StatelessIntentSurface<R, D> {
    /// Returns live ranked proposals for `query` without mutating any state.
    #[must_use]
    pub fn propose(&self, query: &str) -> ProposalList {
        self.resolver.resolve(query)
    }

    /// Dispatches a pre-resolved [`IntentRequest`] directly through the encapsulated dispatcher
    /// without exposing mutable access to the dispatcher itself.
    pub fn dispatch_request(
        &mut self,
        request: IntentRequest<'_>,
    ) -> Result<DispatchOutcome, DispatchFault> {
        self.dispatcher.dispatch(request)
    }

    /// Resolves `query`, selects proposal at `index` (falling back to top proposal),
    /// and immediately dispatches it without retaining output or credentials.
    pub fn submit(&mut self, query: &str, index: usize) -> Result<DispatchOutcome, DispatchFault> {
        let proposals = self.resolver.resolve(query);
        let chosen = proposals
            .get(index)
            .or_else(|| proposals.top())
            .ok_or(DispatchFault::EmptySelection)?;
        self.dispatch_request(IntentRequest::new(chosen.action(), query))
    }
}

/// Simulated theme state inside [`FakeSystemAction`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FakeTheme {
    /// Calm Light mode.
    #[default]
    Light,
    /// Calm Dark mode.
    Dark,
}

/// Simulated audio mute state inside [`FakeSystemAction`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FakeAudio {
    /// Audio unmuted.
    #[default]
    Active,
    /// Audio muted.
    Muted,
}

/// Deterministic fake [`SystemAction`] for unit tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeSystemAction {
    theme: FakeTheme,
    volume: u8,
    brightness: u8,
    audio: FakeAudio,
    executed_count: usize,
}

impl FakeSystemAction {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_state(
        theme: FakeTheme,
        volume: u8,
        brightness: u8,
        audio: FakeAudio,
        executed_count: usize,
    ) -> Self {
        Self {
            theme,
            volume,
            brightness,
            audio,
            executed_count,
        }
    }

    /// Secondary constructor with sensible desktop defaults (Light, 70% volume, 80% brightness, Active).
    #[must_use]
    pub const fn new() -> Self {
        Self::from_state(FakeTheme::Light, 70, 80, FakeAudio::Active, 0)
    }

    /// Current simulated theme state.
    #[must_use]
    pub const fn theme(&self) -> FakeTheme {
        self.theme
    }

    /// Current simulated volume (`0..=100`).
    #[must_use]
    pub const fn volume(&self) -> u8 {
        self.volume
    }

    /// Current simulated brightness (`0..=100`).
    #[must_use]
    pub const fn brightness(&self) -> u8 {
        self.brightness
    }

    /// Current simulated audio mute state.
    #[must_use]
    pub const fn audio(&self) -> FakeAudio {
        self.audio
    }

    /// Total quick actions executed.
    #[must_use]
    pub const fn executed_count(&self) -> usize {
        self.executed_count
    }
}

impl SystemAction for FakeSystemAction {
    fn execute(&mut self, action: QuickAction) -> FixedStr<MAX_CONFIRMATION_BYTES> {
        self.executed_count = self.executed_count.saturating_add(1);
        match action {
            QuickAction::ToggleDarkMode => {
                self.theme = match self.theme {
                    FakeTheme::Light => FakeTheme::Dark,
                    FakeTheme::Dark => FakeTheme::Light,
                };
                FixedStr::from_str_truncating(match self.theme {
                    FakeTheme::Dark => "Dark mode enabled",
                    FakeTheme::Light => "Light mode enabled",
                })
            }
            QuickAction::VolumeUp => {
                self.audio = FakeAudio::Active;
                self.volume = self.volume.saturating_add(10).min(100);
                FixedStr::from_str_truncating(action.default_confirmation())
            }
            QuickAction::VolumeDown => {
                self.volume = self.volume.saturating_sub(10);
                FixedStr::from_str_truncating(action.default_confirmation())
            }
            QuickAction::ToggleMute => {
                self.audio = match self.audio {
                    FakeAudio::Active => FakeAudio::Muted,
                    FakeAudio::Muted => FakeAudio::Active,
                };
                FixedStr::from_str_truncating(match self.audio {
                    FakeAudio::Muted => "Audio muted",
                    FakeAudio::Active => "Audio unmuted",
                })
            }
            QuickAction::BrightnessUp => {
                self.brightness = self.brightness.saturating_add(10).min(100);
                FixedStr::from_str_truncating(action.default_confirmation())
            }
            QuickAction::BrightnessDown => {
                self.brightness = self.brightness.saturating_sub(10).max(10);
                FixedStr::from_str_truncating(action.default_confirmation())
            }
        }
    }
}

/// Deterministic fake [`IntentRoute`] for unit tests.
#[derive(Clone, Copy, Debug)]
pub struct FakeIntentRoute {
    next_task_id: u16,
    dispatched_count: usize,
    last_query: FixedStr<64>,
}

impl FakeIntentRoute {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(
        next_task_id: u16,
        dispatched_count: usize,
        last_query: FixedStr<64>,
    ) -> Self {
        Self {
            next_task_id,
            dispatched_count,
            last_query,
        }
    }

    /// Secondary constructor starting task IDs at `1`.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts(1, 0, FixedStr::empty())
    }

    /// Total requests handled by this fake dispatcher.
    #[must_use]
    pub const fn dispatched_count(&self) -> usize {
        self.dispatched_count
    }

    /// Most recently dispatched query string.
    #[must_use]
    pub fn last_query(&self) -> &str {
        self.last_query.as_str()
    }
}

impl Default for FakeIntentRoute {
    fn default() -> Self {
        Self::new()
    }
}

impl IntentRoute for FakeIntentRoute {
    fn dispatch(&mut self, request: IntentRequest<'_>) -> Result<DispatchOutcome, DispatchFault> {
        self.dispatched_count = self.dispatched_count.saturating_add(1);
        self.last_query = FixedStr::from_str_truncating(request.query());
        match request.action() {
            ResolvedAction::SwitchTask { task_id, .. }
            | ResolvedAction::AppCommand { task_id, .. } => {
                Ok(DispatchOutcome::ExistingTaskFocused { task_id })
            }
            ResolvedAction::BuiltIn(intent) | ResolvedAction::LaunchApp { intent, .. } => {
                let task_id = self.next_task_id;
                self.next_task_id = self.next_task_id.saturating_add(1);
                let follow_up = match intent {
                    IntentKind::SystemSettings => FollowUpState::PendingInput,
                    _ => FollowUpState::Settled,
                };
                Ok(DispatchOutcome::AppTaskOpened {
                    task_id,
                    target: TargetAppKind::for_intent(intent),
                    follow_up,
                })
            }
            ResolvedAction::InlineAnswer(answer) => {
                let task_id = self.next_task_id;
                self.next_task_id = self.next_task_id.saturating_add(1);
                Ok(DispatchOutcome::AppTaskOpened {
                    task_id,
                    target: TargetAppKind::for_intent(answer.intent()),
                    follow_up: FollowUpState::Settled,
                })
            }
            ResolvedAction::OpenContent { kind, .. } => {
                let task_id = self.next_task_id;
                self.next_task_id = self.next_task_id.saturating_add(1);
                Ok(DispatchOutcome::AppTaskOpened {
                    task_id,
                    target: TargetAppKind::for_content(kind),
                    follow_up: FollowUpState::Settled,
                })
            }
            ResolvedAction::WebQuery(_) => {
                let task_id = self.next_task_id;
                self.next_task_id = self.next_task_id.saturating_add(1);
                Ok(DispatchOutcome::AppTaskOpened {
                    task_id,
                    target: TargetAppKind::for_intent(IntentKind::WebSearch),
                    follow_up: FollowUpState::Settled,
                })
            }
            ResolvedAction::QuickSystem(_)
            | ResolvedAction::TagContent { .. }
            | ResolvedAction::RenameContent { .. }
            | ResolvedAction::SearchFiles(_) => Err(DispatchFault::TargetUnavailable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolver::QuickActionLookup;
    use crate::Intents;

    #[test]
    fn quick_action_preserves_focus_without_touching_app_dispatcher() {
        let engine = Intents::new();
        let resolver = QuickActionLookup::new(&engine);
        let mut fake_route = FakeIntentRoute::new();
        let mut quick_executor = FakeSystemAction::new();
        let mut audit_log = RingDispatchLog::<8>::new();
        let outcome = {
            let mut focus = FocusPreservedRoute::new(
                &mut fake_route as &mut dyn IntentRoute,
                &mut quick_executor,
            );
            let dispatcher = AuditedRoute::new(&mut focus as &mut dyn IntentRoute, &mut audit_log);
            let mut surface = StatelessIntentSurface::new(resolver, dispatcher);
            surface.submit("dark mode", 0).unwrap()
        };
        assert_eq!(outcome.focus_disposition(), FocusDisposition::PreserveFocus);
        assert!(matches!(
            outcome,
            DispatchOutcome::QuickActionConfirmed {
                action: QuickAction::ToggleDarkMode,
                ..
            }
        ));
        // App dispatcher was never called — active task focus was never stolen!
        assert_eq!(fake_route.dispatched_count(), 0);
        assert_eq!(quick_executor.theme(), FakeTheme::Dark);
        assert_eq!(audit_log.total(), 1);
    }

    #[test]
    fn app_intent_opens_dedicated_app_and_passes_query_to_app() {
        let engine = Intents::new();
        let resolver = QuickActionLookup::new(&engine);
        let dispatcher = FocusPreservedRoute::new(FakeIntentRoute::new(), FakeSystemAction::new());
        let mut surface = StatelessIntentSurface::new(resolver, dispatcher);

        let outcome = surface.submit("42 * 13", 0).unwrap();
        assert_eq!(outcome.focus_disposition(), FocusDisposition::FocusApp);
        assert_eq!(
            outcome,
            DispatchOutcome::AppTaskOpened {
                task_id: 1,
                target: TargetAppKind::Calculator,
                follow_up: FollowUpState::Settled,
            }
        );
        assert_eq!(surface.dispatcher().inner().last_query(), "42 * 13");
    }

    #[test]
    fn offline_only_dispatcher_blocks_web_search() {
        let mut dispatcher = OfflineOnlyRoute::new(FakeIntentRoute::new());
        let err = dispatcher
            .dispatch(IntentRequest::new(
                ResolvedAction::BuiltIn(IntentKind::WebSearch),
                "Rezept Pfannkuchen",
            ))
            .unwrap_err();
        assert_eq!(err, DispatchFault::OfflinePolicyBlocked);
        assert_eq!(dispatcher.inner().dispatched_count(), 0);
    }

    #[test]
    fn domain_isolated_dispatcher_rejects_cross_domain_catch_all_app() {
        let mut dispatcher = DomainIsolatedRoute::<_, 4>::new(FakeIntentRoute::new());

        // App 42 binds to Calculator domain — allowed.
        let ok = dispatcher.dispatch(IntentRequest::new(
            ResolvedAction::LaunchApp {
                app_id: 42,
                intent: IntentKind::CalculatorOpen,
                label: FixedStr::from_str_truncating("Calc"),
            },
            "2 + 2",
        ));
        assert!(ok.is_ok());

        // App 42 tries to also claim SystemSettings (catch-all attempt) — forbidden!
        let err = dispatcher
            .dispatch(IntentRequest::new(
                ResolvedAction::LaunchApp {
                    app_id: 42,
                    intent: IntentKind::SystemSettings,
                    label: FixedStr::from_str_truncating("CatchAll"),
                },
                "wifi",
            ))
            .unwrap_err();
        assert_eq!(
            err,
            DispatchFault::CrossDomainCatchAllForbidden { app_id: 42 }
        );
    }
}
