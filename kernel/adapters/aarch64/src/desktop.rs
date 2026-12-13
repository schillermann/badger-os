//! Bare-metal AArch64 QEMU graphical bring-up wiring the unmodified `badger-compositor`,
//! `badger-workspace`, and `badger-intent` crates onto live QEMU `virtio-gpu-device` (dirty-rect
//! scanout) and `virtio-keyboard-device` (`1× CapsLock` + `WASD` semantic input) via composable
//! Elegant Objects decorators.

use badger_abi::{CapSlot, ChannelHandle, TaskStatus};
use badger_compositor::{
    ChromeState, ClampedListNav, DesktopCommand, DesktopCompositor, DesktopControls,
    DesktopLayoutMetrics, DesktopScene, DesktopTheme, FullscreenAwareNav, GateChrome, GateControls,
    GateFocus, GateGeometry, GatePointerControls, GatePowerMenuControls, GatePowerMenuState,
    GatePowerOption, InputEvent, IntentOverlayState, NavDirection, NavFocus, NavState, NavStep,
    PixelChecksum, PointerControls, PowerAction, PowerModalControls, PowerModalState, RailAwareNav,
    RailPeek, RailViewState, RealmGateCommand, RealmGateCompositor, RealmGateScene,
    RealmGateStatus, Rect, RegionRingNav, SearchVisibility, SliceFramebuffer, SplitAwareNav,
    StandardControls, StandardGateControls, StatusPillAction, StatusTelemetry, ThemeMode,
    VerticalDirection, VerticalStep, WrappingListNav, DEFAULT_RAIL_PEEK_MS,
};
use badger_core::{
    Console, FkMachinePower, Kernel, LiveKernel, MachinePower, PowerTransition, Scribe,
    TaggedConsole,
};
use badger_dma::CoherentCache;
use badger_intent::{
    IntentEngine, IntentKind, IntentResolver, OpenTaskRef, OpenTaskSwitchResolver, QuickAction,
    ResolvedAction,
};
use badger_privacy::{
    AuditedConsole, AuthFault, LockoutConsole, OperatorConsole, RingAuditLog, SecureAttentionKey,
    SessionAuthority, UserId, UserSession,
};
use badger_storage::{QuotaLimit, RealmId};
use badger_virtio::{LinearOffsetTranslator, VirtioDeviceKind, VirtioMmioTransport};
use badger_virtio_gpu::{
    AuditedDisplay, ClippedDisplay, CountedDisplay, DisplayGeometry, GpuDisplay, GpuFault,
    RingGpuLog, VirtioGpuDriver, VirtioGpuMemory,
};
use badger_virtio_input::{
    evdev, AuditedInputSource, CountedInputSource, EvdevInputSource, FkRawEventSource, InputSource,
    NoRepeatRawSource, PointerBounds, RawInputEvent, RingInputLog, VirtioInputDriver,
    VirtioInputMemory,
};
use badger_workspace::{RailMode, SplitSlot, TaskId, TaskKind, Workspace, WorkspaceLayout};

use crate::fdt::VirtioBusDevice;
use crate::virtio::{Aarch64VirtioBus, FdtVirtioBus, OnceDmaSlot, KERNEL_VA_OFFSET};

const DESKTOP_WIDTH: u32 = 640;
const DESKTOP_HEIGHT: u32 = 480;
const DESKTOP_PIXELS: usize = (DESKTOP_WIDTH as usize) * (DESKTOP_HEIGHT as usize);

/// Page-aligned 640×480 ARGB8888 scanout framebuffer pinned in `.bss` for VirtIO-GPU DMA.
#[repr(C, align(4096))]
struct DesktopFramebuffer {
    pixels: [u32; DESKTOP_PIXELS],
}

impl DesktopFramebuffer {
    const fn new() -> Self {
        Self {
            pixels: [0; DESKTOP_PIXELS],
        }
    }
}

static DESKTOP_FB: OnceDmaSlot<DesktopFramebuffer> = OnceDmaSlot::new(DesktopFramebuffer::new());
static VIRTIO_GPU_MEM: OnceDmaSlot<VirtioGpuMemory> = OnceDmaSlot::new(VirtioGpuMemory::new());
static VIRTIO_INPUT_MEM: OnceDmaSlot<VirtioInputMemory> =
    OnceDmaSlot::new(VirtioInputMemory::new());

type LiveGpu = AuditedDisplay<
    CountedDisplay<
        ClippedDisplay<
            VirtioGpuDriver<'static, Aarch64VirtioBus, CoherentCache, LinearOffsetTranslator>,
        >,
    >,
    RingGpuLog<8>,
>;

type LiveInput = AuditedInputSource<
    CountedInputSource<
        EvdevInputSource<
            NoRepeatRawSource<
                VirtioInputDriver<'static, Aarch64VirtioBus, CoherentCache, LinearOffsetTranslator>,
            >,
        >,
    >,
    RingInputLog<8>,
>;

/// Encapsulated in-place Intent Search bar state (visibility, query buffer, selected proposal).
struct IntentBar {
    visibility: SearchVisibility,
    selected: usize,
    query: [u8; 64],
    len: usize,
}

impl IntentBar {
    const fn closed() -> Self {
        Self {
            visibility: SearchVisibility::Closed,
            selected: 0,
            query: [0; 64],
            len: 0,
        }
    }

    const fn visibility(&self) -> SearchVisibility {
        self.visibility
    }

    const fn is_open(&self) -> bool {
        matches!(self.visibility, SearchVisibility::Open)
    }

    const fn selected(&self) -> usize {
        self.selected
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.query[..self.len]).unwrap_or("")
    }

    fn open_fresh(&mut self) {
        self.visibility = SearchVisibility::Open;
        self.len = 0;
        self.selected = 0;
    }

    fn set_visibility(&mut self, visibility: SearchVisibility) {
        self.visibility = visibility;
    }

    fn close_and_clear(&mut self) {
        self.visibility = SearchVisibility::Closed;
        self.len = 0;
        self.selected = 0;
    }

    fn step_selection(&mut self, direction: VerticalDirection, count: usize) -> bool {
        let nav = WrappingListNav::new(ClampedListNav::new());
        let Some(next) = nav.step(self.selected, direction, count) else {
            return false;
        };
        if next == self.selected {
            return false;
        }
        self.selected = next;
        true
    }

    fn push_ascii(&mut self, ch: char) -> bool {
        if !ch.is_ascii() || self.len >= self.query.len() {
            return false;
        }
        self.query[self.len] = ch as u8;
        self.len += 1;
        self.selected = 0;
        true
    }

    fn pop(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        self.len -= 1;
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
            IntentKind::WebSearch => TaskKind::WebResults,
        }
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

    fn apply(&self, workspace: &mut Workspace, theme: &mut ThemeMode) {
        let detail = if self.query.is_empty() {
            self.action.category()
        } else {
            self.query
        };
        match self.action {
            ResolvedAction::SwitchTask { task_id, .. } => {
                let _ = workspace.focus_task(TaskId::new(task_id));
            }
            ResolvedAction::BuiltIn(kind) => {
                let _ = workspace.open_task(
                    IntentTaskKind::new(kind).as_task_kind(),
                    kind.label(),
                    detail,
                    TaskStatus::Idle,
                    true,
                );
            }
            ResolvedAction::LaunchApp { intent, label, .. } => {
                let _ = workspace.open_task(
                    IntentTaskKind::new(intent).as_task_kind(),
                    label.as_str(),
                    detail,
                    TaskStatus::Idle,
                    true,
                );
            }
            ResolvedAction::OpenContent { title, .. } => {
                let _ = workspace.open_task(
                    TaskKind::Note,
                    title.as_str(),
                    detail,
                    TaskStatus::Idle,
                    true,
                );
            }
            ResolvedAction::QuickSystem(QuickAction::ToggleDarkMode) => {
                *theme = match *theme {
                    ThemeMode::Light => ThemeMode::Dark,
                    ThemeMode::Dark => ThemeMode::Light,
                };
            }
            ResolvedAction::QuickSystem(_) => {}
        }
    }
}

/// Typed outcome emitted by [`DesktopSession`] so the outer [`GatedDesktop`] can handle
/// residue-free session teardown (`LogOut`) and hardware [`MachinePower`] transitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopOutcome {
    Unchanged,
    Changed,
    LogOut,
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

/// Encapsulated Trusted-Path Power & Session modal state machine.
struct PowerModal {
    state: PowerModalState,
}

impl PowerModal {
    const fn from_state(state: PowerModalState) -> Self {
        Self { state }
    }

    const fn closed() -> Self {
        Self::from_state(PowerModalState::Closed)
    }

    const fn state(&self) -> PowerModalState {
        self.state
    }

    fn open(&mut self) -> bool {
        self.state = PowerModalState::open();
        true
    }

    fn step(&mut self, direction: VerticalDirection) -> bool {
        let next = self.state.step(direction);
        let changed = next != self.state;
        self.state = next;
        changed
    }

    fn dismiss(&mut self) -> bool {
        let was_open = self.state.is_open();
        self.state = PowerModalState::Closed;
        was_open
    }

    fn confirm(&mut self) -> Option<PowerAction> {
        let action = self.state.selected_action()?;
        self.state = PowerModalState::Closed;
        Some(action)
    }

    fn close(&mut self) {
        self.state = PowerModalState::Closed;
    }
}

/// Encapsulated fixed-capacity passphrase buffer that zeroizes its memory on clear and [`Drop`].
struct PassphraseBuffer {
    bytes: [u8; 64],
    len: usize,
}

impl PassphraseBuffer {
    const fn empty() -> Self {
        Self {
            bytes: [0; 64],
            len: 0,
        }
    }

    const fn len(&self) -> usize {
        self.len
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    fn push_ascii(&mut self, ch: char) -> bool {
        if ch.is_ascii() && !ch.is_ascii_control() && self.len < self.bytes.len() {
            self.bytes[self.len] = ch as u8;
            self.len += 1;
            true
        } else {
            false
        }
    }

    fn pop(&mut self) -> bool {
        if self.len > 0 {
            self.len -= 1;
            self.bytes[self.len] = 0;
            true
        } else {
            false
        }
    }

    fn zeroize(&mut self) {
        self.bytes.fill(0);
        self.len = 0;
    }
}

impl Drop for PassphraseBuffer {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// Immutable descriptor binding a user account to its display label and session IPC channel.
#[derive(Clone, Copy)]
struct DesktopAccount {
    user_id: UserId,
    label: &'static str,
    channel: ChannelHandle,
}

impl DesktopAccount {
    const fn new(user_id: UserId, label: &'static str, channel: ChannelHandle) -> Self {
        Self {
            user_id,
            label,
            channel,
        }
    }

    fn mario() -> Self {
        Self::new(
            UserId::new(2).expect("mario user id"),
            "MARIO",
            ChannelHandle::new(CapSlot::new(1)),
        )
    }
}

/// Typed outcome produced when applying an [`InputEvent`] to [`RealmGate`].
enum GateOutcome {
    Unchanged,
    Changed,
    Unlocked(UserSession),
    Power(PowerTransition),
}

/// Encapsulated Sign-In / Realm Gate state held while no user session is active: zero
/// workspace, zero applications, and zero ambient capabilities exist in this state (strictly 5
/// cohesive attributes).
struct RealmGate {
    account: DesktopAccount,
    passphrase: PassphraseBuffer,
    status: RealmGateStatus,
    chrome: GateChrome,
    theme: ThemeMode,
}

impl RealmGate {
    const fn from_parts(
        account: DesktopAccount,
        passphrase: PassphraseBuffer,
        status: RealmGateStatus,
        chrome: GateChrome,
        theme: ThemeMode,
    ) -> Self {
        Self {
            account,
            passphrase,
            status,
            chrome,
            theme,
        }
    }

    const fn ready(account: DesktopAccount, theme: ThemeMode) -> Self {
        Self::from_parts(
            account,
            PassphraseBuffer::empty(),
            RealmGateStatus::Ready,
            GateChrome::new(GateFocus::Passphrase, GatePowerMenuState::Closed),
            theme,
        )
    }

    const fn status(&self) -> RealmGateStatus {
        self.status
    }

    fn apply<A: SessionAuthority>(&mut self, event: InputEvent, authority: &mut A) -> GateOutcome {
        let screen = Rect::new(0, 0, DESKTOP_WIDTH, DESKTOP_HEIGHT);
        let menu = self.chrome.power_menu();
        let controls = GatePointerControls::new(
            GatePowerMenuControls::new(StandardGateControls::new(), menu),
            GateGeometry::compute(screen),
            menu,
        );
        let Some(command) = controls.command(self.chrome.focus(), event) else {
            return GateOutcome::Unchanged;
        };
        match command {
            RealmGateCommand::TypeChar(ch) => {
                if self.passphrase.push_ascii(ch) {
                    if self.status == RealmGateStatus::Rejected {
                        self.status = RealmGateStatus::Ready;
                    }
                    GateOutcome::Changed
                } else {
                    GateOutcome::Unchanged
                }
            }
            RealmGateCommand::Backspace => {
                if self.passphrase.pop() {
                    GateOutcome::Changed
                } else {
                    GateOutcome::Unchanged
                }
            }
            RealmGateCommand::Clear => {
                let had_input = self.passphrase.len() > 0;
                self.passphrase.zeroize();
                let reset_status = self.status == RealmGateStatus::Rejected;
                if reset_status {
                    self.status = RealmGateStatus::Ready;
                }
                if had_input || reset_status {
                    GateOutcome::Changed
                } else {
                    GateOutcome::Unchanged
                }
            }
            RealmGateCommand::CycleFocus => self.update_chrome(self.chrome.next_focus()),
            RealmGateCommand::ToggleRegion => self.update_chrome(self.chrome.toggle_region()),
            RealmGateCommand::FocusPassphrase => self.update_chrome(self.chrome.focus_passphrase()),
            RealmGateCommand::OpenPowerMenu => self.update_chrome(self.chrome.open_power_menu()),
            RealmGateCommand::StepPowerMenu(direction) => {
                self.update_chrome(self.chrome.step_power_menu(direction))
            }
            RealmGateCommand::DismissPowerMenu => {
                self.update_chrome(self.chrome.close_power_menu())
            }
            RealmGateCommand::ConfirmPowerMenu => {
                let Some(option) = self.chrome.power_menu().selected_option() else {
                    return GateOutcome::Unchanged;
                };
                self.resolve_power_option(option)
            }
            RealmGateCommand::SelectPowerOption(option) => self.resolve_power_option(option),
            RealmGateCommand::Submit => self.submit(authority),
        }
    }

    fn update_chrome(&mut self, next: GateChrome) -> GateOutcome {
        let changed = next != self.chrome;
        self.chrome = next;
        if changed {
            GateOutcome::Changed
        } else {
            GateOutcome::Unchanged
        }
    }

    fn submit<A: SessionAuthority>(&mut self, authority: &mut A) -> GateOutcome {
        let outcome = authority.login_user(
            self.account.user_id,
            self.passphrase.as_bytes(),
            self.account.channel,
        );
        self.passphrase.zeroize();
        match outcome {
            Ok(session) => GateOutcome::Unlocked(session),
            Err(AuthFault::AuthenticationLocked { .. }) => {
                self.status = RealmGateStatus::LockedOut;
                GateOutcome::Changed
            }
            Err(_) => {
                self.status = RealmGateStatus::Rejected;
                GateOutcome::Changed
            }
        }
    }

    fn resolve_power_option(&mut self, option: GatePowerOption) -> GateOutcome {
        self.chrome = self.chrome.close_power_menu();
        match option {
            GatePowerOption::Cancel => GateOutcome::Changed,
            GatePowerOption::Restart => GateOutcome::Power(PowerTransition::Restart),
            GatePowerOption::ShutDown => GateOutcome::Power(PowerTransition::PowerOff),
        }
    }
}

impl RenderableFrame for RealmGate {
    #[inline(never)]
    fn render_into(&self, fb: &mut DesktopFramebuffer) -> Option<Rect> {
        let scene = RealmGateScene::from_parts(
            self.account.label,
            self.passphrase.len(),
            self.status,
            self.chrome,
            DesktopTheme::for_mode(self.theme),
        );
        let mut surface = SliceFramebuffer::new(&mut fb.pixels, DESKTOP_WIDTH, DESKTOP_HEIGHT)
            .expect("desktop framebuffer dimensions valid");
        RealmGateCompositor::new()
            .render(&scene, &mut surface)
            .dirty()
    }
}

/// Composed Trusted-Path [`SessionAuthority`] decorator stack: lockout protection wrapping
/// audit logging wrapping the `sudo`-free multi-user [`OperatorConsole`].
type LiveSessionAuthority = LockoutConsole<AuditedConsole<OperatorConsole<2, 2>, RingAuditLog<8>>>;

/// Pre-provisioned multi-user desktop [`LiveSessionAuthority`] (Owner + Mario) consuming itself
/// into the composed `LockoutConsole -> AuditedConsole -> OperatorConsole` decorator stack.
struct ProvisionedAuthority {
    authority_seed: u64,
}

impl ProvisionedAuthority {
    const fn new(authority_seed: u64) -> Self {
        Self { authority_seed }
    }

    #[inline(never)]
    fn into_authority(self) -> LiveSessionAuthority {
        let owner_user = UserId::new(1).expect("owner user id");
        let owner_realm = RealmId::new(1).expect("owner realm id");
        let mario_user = UserId::new(2).expect("mario user id");
        let mario_realm = RealmId::new(2).expect("mario realm id");
        let mut op = OperatorConsole::<2, 2>::bootstrap(
            self.authority_seed,
            owner_user,
            owner_realm,
            b"owner-pass",
            QuotaLimit::new(16384, 32),
        )
        .expect("bootstrap operator console");
        let mut sak = SecureAttentionKey::new(self.authority_seed);
        let admin = op
            .enter_operator_console(sak.press(), b"owner-pass")
            .expect("enter operator console");
        op.create_user(
            &admin,
            mario_user,
            mario_realm,
            b"password",
            QuotaLimit::new(16384, 32),
        )
        .expect("create mario");
        op.exit_operator_console(admin)
            .expect("exit operator console");
        LockoutConsole::new(AuditedConsole::new(op, RingAuditLog::<8>::new()), 3)
    }
}

/// Encapsulated navigation cursor combining `NavFocus`, picked rail slot, hidden-rail peek,
/// and highlighted Status Pill trigger.
struct NavCursor {
    focus: NavFocus,
    rail_selected: usize,
    rail_peek: RailPeek,
    pill_action: StatusPillAction,
}

impl NavCursor {
    const fn from_parts(
        focus: NavFocus,
        rail_selected: usize,
        rail_peek: RailPeek,
        pill_action: StatusPillAction,
    ) -> Self {
        Self {
            focus,
            rail_selected,
            rail_peek,
            pill_action,
        }
    }

    const fn new(focus: NavFocus, rail_selected: usize, rail_peek: RailPeek) -> Self {
        Self::from_parts(focus, rail_selected, rail_peek, StatusPillAction::Settings)
    }

    const fn focus(&self) -> NavFocus {
        self.focus
    }

    const fn rail_selected(&self) -> usize {
        self.rail_selected
    }

    const fn pill_action(&self) -> StatusPillAction {
        self.pill_action
    }

    const fn view_state(&self) -> RailViewState {
        RailViewState::with_peek_percent(Some(self.rail_selected), self.rail_peek.peek_percent())
    }

    fn set_focus(&mut self, focus: NavFocus) {
        self.focus = focus;
    }

    fn set_rail_selected(&mut self, idx: usize) {
        self.rail_selected = idx;
    }

    fn reset_pill_action(&mut self) {
        self.pill_action = StatusPillAction::Settings;
    }

    fn step_pill(&mut self, direction: NavDirection) -> bool {
        let next = self.pill_action.step(direction);
        if next == self.pill_action {
            return false;
        }
        self.pill_action = next;
        true
    }

    fn observe_peek(&mut self, workspace: &Workspace, now_ms: u64) -> bool {
        let next = self.rail_peek.next(workspace, now_ms);
        let changed = next.peek_percent() != self.rail_peek.peek_percent();
        self.rail_peek = next;
        changed
    }

    fn sync_rail(&mut self, workspace: &Workspace) {
        let focused = workspace.focused_id();
        self.rail_selected = workspace
            .tasks()
            .position(|task| Some(task.id()) == focused)
            .unwrap_or(0);
    }

    fn step_rail(&mut self, workspace: &Workspace, direction: VerticalDirection) -> bool {
        let count = workspace.tasks().count();
        let nav = WrappingListNav::new(ClampedListNav::new());
        let Some(next) = nav.step(self.rail_selected, direction, count) else {
            return false;
        };
        if next == self.rail_selected {
            return false;
        }
        self.rail_selected = next;
        true
    }
}

/// Encapsulated Central Intent Surface pairing the probabilistic `IntentEngine` with `IntentBar`.
struct IntentSurface {
    engine: IntentEngine,
    bar: IntentBar,
}

impl IntentSurface {
    const fn new(engine: IntentEngine, bar: IntentBar) -> Self {
        Self { engine, bar }
    }

    const fn visibility(&self) -> SearchVisibility {
        self.bar.visibility()
    }

    const fn is_open(&self) -> bool {
        self.bar.is_open()
    }

    fn open_fresh(&mut self) {
        self.bar.open_fresh();
    }

    fn set_visibility(&mut self, visibility: SearchVisibility) {
        self.bar.set_visibility(visibility);
    }

    fn push_ascii(&mut self, ch: char) -> bool {
        self.bar.push_ascii(ch)
    }

    fn pop(&mut self) -> bool {
        self.bar.pop()
    }

    fn step_selection(&mut self, workspace: &Workspace, direction: VerticalDirection) -> bool {
        let count = self.resolve(workspace).len();
        self.bar.step_selection(direction, count)
    }

    fn resolve(&self, workspace: &Workspace) -> badger_intent::ProposalList {
        let mut resolver = OpenTaskSwitchResolver::<_, 8>::new(&self.engine);
        for task in workspace.tasks() {
            resolver.add_task(OpenTaskRef::new(
                task.id().raw(),
                task.title(),
                task.status().needs_attention(),
            ));
        }
        resolver.resolve(self.bar.as_str())
    }

    fn confirm(&mut self, workspace: &mut Workspace, theme: &mut ThemeMode) {
        let proposals = self.resolve(workspace);
        if let Some(proposal) = proposals
            .get(self.bar.selected())
            .or_else(|| proposals.get(0))
        {
            ProposalExecution::new(proposal.action(), self.bar.as_str()).apply(workspace, theme);
        }
        self.bar.close_and_clear();
    }

    fn overlay_state(&self, workspace: &Workspace) -> IntentOverlayState<'_> {
        IntentOverlayState::new(
            self.resolve(workspace),
            self.bar.as_str(),
            self.bar.visibility(),
            self.bar.selected(),
        )
    }
}

/// Hardware-blind desktop session combining unmodified `badger-workspace`, `badger-intent`,
/// and `badger-compositor` under Badger OS's uniform `1× CapsLock` + `WASD` navigation model
/// (strictly 5 cohesive attributes).
struct DesktopSession {
    workspace: Workspace,
    theme: ThemeMode,
    nav: NavCursor,
    intent: IntentSurface,
    power: PowerModal,
}

impl DesktopSession {
    /// Code-free primary constructor.
    const fn new(
        workspace: Workspace,
        theme: ThemeMode,
        nav: NavCursor,
        intent: IntentSurface,
        power: PowerModal,
    ) -> Self {
        Self {
            workspace,
            theme,
            nav,
            intent,
            power,
        }
    }

    /// Secondary constructor seeding a Calm Light workspace with live background tasks at `focus`.
    fn seeded_with_focus(focus: NavFocus) -> Self {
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
        Self::new(
            workspace,
            ThemeMode::Light,
            NavCursor::new(focus, 0, rail_peek),
            IntentSurface::new(IntentEngine::new(), IntentBar::closed()),
            PowerModal::closed(),
        )
    }

    /// Secondary constructor seeding a Calm Light workspace in `Typing` focus for boot self-tests.
    fn seeded() -> Self {
        Self::seeded_with_focus(NavFocus::Typing)
    }

    fn observe_peek(&mut self, now_ms: u64) -> bool {
        self.nav.observe_peek(&self.workspace, now_ms)
    }

    const fn theme(&self) -> ThemeMode {
        self.theme
    }

    const fn nav_focus(&self) -> NavFocus {
        self.nav.focus()
    }

    const fn rail_selected(&self) -> usize {
        self.nav.rail_selected()
    }

    const fn layout(&self) -> WorkspaceLayout {
        self.workspace.layout()
    }

    fn apply(&mut self, event: InputEvent) -> DesktopOutcome {
        let metrics = DesktopLayoutMetrics::compute(DESKTOP_WIDTH, DESKTOP_HEIGHT, &self.workspace);
        let controls = PointerControls::new(
            PowerModalControls::new(
                StandardControls::new(self.intent.visibility()),
                self.power.state(),
            ),
            metrics,
            self.power.state(),
            self.intent.is_open(),
        );
        let Some(command) = controls.command(self.nav.focus(), event) else {
            return DesktopOutcome::Unchanged;
        };
        self.execute(command)
    }

    fn execute(&mut self, command: DesktopCommand) -> DesktopOutcome {
        match command {
            DesktopCommand::ToggleNavMode => {
                let next = if self.nav.focus().is_nav_mode() {
                    NavFocus::Typing
                } else if self.intent.is_open() {
                    NavFocus::NavSearch
                } else {
                    NavFocus::NavApp
                };
                self.nav.set_focus(next);
                DesktopOutcome::Changed
            }
            DesktopCommand::StepRegion(direction) => {
                DesktopOutcome::from_changed(self.step_horizontal(direction))
            }
            DesktopCommand::StepTaskRail(direction) => {
                DesktopOutcome::from_changed(self.nav.step_rail(&self.workspace, direction))
            }
            DesktopCommand::OpenPickedTask => {
                DesktopOutcome::from_changed(self.focus_task_at(self.nav.rail_selected()))
            }
            DesktopCommand::ClosePickedTask => {
                DesktopOutcome::from_changed(self.close_task_at(self.nav.rail_selected()))
            }
            DesktopCommand::CloseFocusedTask => {
                DesktopOutcome::from_changed(self.close_focused_task())
            }
            DesktopCommand::StepProposal(direction) => {
                DesktopOutcome::from_changed(self.intent.step_selection(&self.workspace, direction))
            }
            DesktopCommand::OpenSearch => {
                if self.nav.focus().is_nav_mode() {
                    self.intent.set_visibility(SearchVisibility::Open);
                    self.nav.set_focus(NavFocus::NavSearch);
                } else {
                    self.intent.open_fresh();
                }
                DesktopOutcome::Changed
            }
            DesktopCommand::TypeSearchChar(ch) => {
                DesktopOutcome::from_changed(self.intent.push_ascii(ch))
            }
            DesktopCommand::BackspaceSearch => DesktopOutcome::from_changed(self.intent.pop()),
            DesktopCommand::ConfirmSearch => {
                self.intent.confirm(&mut self.workspace, &mut self.theme);
                self.nav.sync_rail(&self.workspace);
                self.nav.set_focus(NavFocus::NavApp);
                DesktopOutcome::Changed
            }
            DesktopCommand::Dismiss => DesktopOutcome::from_changed(if self.intent.is_open() {
                self.intent.set_visibility(SearchVisibility::Closed);
                self.nav.set_focus(NavFocus::Typing);
                true
            } else if self.workspace.is_fullscreen() {
                let _ = self.workspace.toggle_fullscreen();
                true
            } else {
                false
            }),
            DesktopCommand::ToggleFullscreen => {
                let changed = if self.workspace.toggle_fullscreen().is_ok() {
                    if self.workspace.is_fullscreen() && self.nav.focus() == NavFocus::NavStatus {
                        self.nav.set_focus(NavFocus::NavApp);
                    }
                    true
                } else {
                    false
                };
                DesktopOutcome::from_changed(changed)
            }
            DesktopCommand::ToggleSplit => {
                DesktopOutcome::from_changed(self.workspace.toggle_split().is_ok())
            }
            DesktopCommand::CycleRailMode => {
                let next = self.workspace.toggle_rail();
                if next == RailMode::Hidden && self.nav.focus() == NavFocus::NavTasks {
                    self.nav.set_focus(NavFocus::NavApp);
                }
                DesktopOutcome::Changed
            }
            DesktopCommand::JumpAttention => {
                DesktopOutcome::from_changed(self.workspace.jump_next_attention().is_some())
            }
            DesktopCommand::JumpTaskIndex(idx) => {
                DesktopOutcome::from_changed(self.focus_task_at(idx))
            }
            DesktopCommand::FocusTaskRail => {
                if self.workspace.rail_mode() == RailMode::Hidden {
                    self.workspace.set_rail_mode(RailMode::Expanded);
                }
                self.nav.set_focus(NavFocus::NavTasks);
                self.nav.sync_rail(&self.workspace);
                self.intent.set_visibility(SearchVisibility::Closed);
                DesktopOutcome::Changed
            }
            DesktopCommand::FocusApp => {
                self.nav.set_focus(NavFocus::NavApp);
                self.intent.set_visibility(SearchVisibility::Closed);
                DesktopOutcome::Changed
            }
            DesktopCommand::OpenSettings => DesktopOutcome::from_changed(self.open_settings_app()),
            DesktopCommand::StepStatusPill(direction) => {
                DesktopOutcome::from_changed(self.nav.step_pill(direction))
            }
            DesktopCommand::ConfirmStatusPill => self.execute(self.nav.pill_action().command()),
            DesktopCommand::OpenPowerModal => {
                self.intent.set_visibility(SearchVisibility::Closed);
                DesktopOutcome::from_changed(self.power.open())
            }
            DesktopCommand::StepPowerModal(direction) => {
                DesktopOutcome::from_changed(self.power.step(direction))
            }
            DesktopCommand::ConfirmPowerModal => {
                let Some(action) = self.power.confirm() else {
                    return DesktopOutcome::Unchanged;
                };
                self.resolve_power_action(action)
            }
            DesktopCommand::DismissPowerModal => DesktopOutcome::from_changed(self.power.dismiss()),
            DesktopCommand::SelectPowerAction(action) => {
                self.power.close();
                self.resolve_power_action(action)
            }
            DesktopCommand::ResizeFocused { dw, dh } => {
                DesktopOutcome::from_changed(self.workspace.resize_focused(dw, dh))
            }
        }
    }

    fn resolve_power_action(&mut self, action: PowerAction) -> DesktopOutcome {
        match action {
            PowerAction::Cancel => DesktopOutcome::Changed,
            PowerAction::LogOut => {
                while self.workspace.close_focused().is_some() {}
                DesktopOutcome::LogOut
            }
            PowerAction::Restart => DesktopOutcome::Power(PowerTransition::Restart),
            PowerAction::ShutDown => DesktopOutcome::Power(PowerTransition::PowerOff),
        }
    }

    fn open_settings_app(&mut self) -> bool {
        let existing = self
            .workspace
            .tasks()
            .find(|task| task.kind() == TaskKind::Settings)
            .map(|task| task.id());
        let opened = match existing {
            Some(id) => self.workspace.focus_task(id).is_ok(),
            None => self
                .workspace
                .open_task(
                    TaskKind::Settings,
                    "System Settings",
                    "Protected Settings Broker",
                    TaskStatus::Idle,
                    true,
                )
                .is_ok(),
        };
        if opened {
            self.nav.sync_rail(&self.workspace);
            self.nav.set_focus(NavFocus::NavApp);
            self.intent.set_visibility(SearchVisibility::Closed);
        }
        opened
    }

    fn step_horizontal(&mut self, direction: NavDirection) -> bool {
        let nav = FullscreenAwareNav::new(
            RailAwareNav::new(
                SplitAwareNav::new(RegionRingNav::new(), self.workspace.layout()),
                self.workspace.rail_mode(),
            ),
            self.workspace.layout(),
        );
        let current = NavState::new(self.nav.focus(), self.workspace.active_split_slot());
        let next = nav.step(current, direction);
        let entering_tasks =
            next.focus() == NavFocus::NavTasks && self.nav.focus() != NavFocus::NavTasks;
        let entering_status =
            next.focus() == NavFocus::NavStatus && self.nav.focus() != NavFocus::NavStatus;
        self.nav.set_focus(next.focus());
        if let Some(slot) = next.split_slot() {
            self.workspace.focus_split_slot(slot);
        }
        if entering_tasks {
            self.nav.sync_rail(&self.workspace);
        }
        if entering_status {
            self.nav.reset_pill_action();
        }
        self.intent
            .set_visibility(if self.nav.focus() == NavFocus::NavSearch {
                SearchVisibility::Open
            } else {
                SearchVisibility::Closed
            });
        true
    }

    fn focus_task_at(&mut self, idx: usize) -> bool {
        let target = self.workspace.tasks().nth(idx).map(|t| t.id());
        if let Some(id) = target {
            let _ = self.workspace.focus_task(id);
            self.nav.set_rail_selected(idx);
            self.nav.set_focus(NavFocus::NavApp);
            self.intent.set_visibility(SearchVisibility::Closed);
            true
        } else {
            false
        }
    }

    fn close_task_at(&mut self, idx: usize) -> bool {
        let target = self.workspace.tasks().nth(idx).map(|t| t.id());
        let Some(id) = target else {
            return false;
        };
        if self.workspace.close_task(id).is_err() {
            return false;
        }
        let remaining = self.workspace.tasks().count();
        self.nav.set_rail_selected(if remaining == 0 {
            0
        } else {
            idx.min(remaining - 1)
        });
        true
    }

    fn close_focused_task(&mut self) -> bool {
        match self.workspace.close_focused() {
            Some(_) => {
                self.nav.sync_rail(&self.workspace);
                true
            }
            None => false,
        }
    }
}

impl RenderableFrame for DesktopSession {
    #[inline(never)]
    fn render_into(&self, fb: &mut DesktopFramebuffer) -> Option<Rect> {
        let telemetry = StatusTelemetry::new("10:00", "WED 09 DEC", true, 100);
        let scene = DesktopScene::new(
            &self.workspace,
            self.intent.overlay_state(&self.workspace),
            ChromeState::new(
                self.nav.focus(),
                telemetry,
                self.nav.view_state(),
                self.power.state(),
            )
            .with_pill_action(self.nav.pill_action()),
            DesktopTheme::for_mode(self.theme),
            None,
        );
        let mut surface = SliceFramebuffer::new(&mut fb.pixels, DESKTOP_WIDTH, DESKTOP_HEIGHT)
            .expect("desktop framebuffer dimensions valid");
        DesktopCompositor::new()
            .render(&scene, &mut surface)
            .dirty()
    }
}

/// Typestate lifecycle of the desktop runtime: either locked behind the Trusted-Path
/// [`RealmGate`] (zero workspace, zero apps, zero session capability) or actively holding a
/// linear [`UserSession`] paired with a [`DesktopSession`].
#[allow(clippy::large_enum_variant)]
enum SessionPhase {
    Locked(RealmGate),
    Active {
        user_session: UserSession,
        desktop: DesktopSession,
    },
}

/// Encapsulated desktop runtime gating [`DesktopSession`] behind [`SessionPhase`]
/// (`Active` ↔ `RealmGate`), consuming linear [`UserSession`] tokens via [`SessionAuthority`],
/// and delegating hardware power transitions to [`MachinePower`] (strictly 4 cohesive attributes).
struct GatedDesktop<P, A> {
    phase: SessionPhase,
    authority: A,
    power: P,
    account: DesktopAccount,
}

impl<P, A> GatedDesktop<P, A> {
    const fn from_parts(
        phase: SessionPhase,
        authority: A,
        power: P,
        account: DesktopAccount,
    ) -> Self {
        Self {
            phase,
            authority,
            power,
            account,
        }
    }

    const fn is_locked(&self) -> bool {
        matches!(self.phase, SessionPhase::Locked(_))
    }

    const fn gate_status(&self) -> Option<RealmGateStatus> {
        match &self.phase {
            SessionPhase::Locked(gate) => Some(gate.status()),
            SessionPhase::Active { .. } => None,
        }
    }

    const fn active_desktop(&self) -> Option<&DesktopSession> {
        match &self.phase {
            SessionPhase::Active { desktop, .. } => Some(desktop),
            SessionPhase::Locked(_) => None,
        }
    }

    const fn power_machine(&self) -> &P {
        &self.power
    }

    fn observe_peek(&mut self, now_ms: u64) -> bool {
        match &mut self.phase {
            SessionPhase::Active { desktop, .. } => desktop.observe_peek(now_ms),
            SessionPhase::Locked(_) => false,
        }
    }
}

impl<P: MachinePower, A: SessionAuthority> GatedDesktop<P, A> {
    /// Secondary constructor authenticating `account` through `authority` into a fresh active
    /// desktop session.
    fn bootstrap_active(
        power: P,
        mut authority: A,
        account: DesktopAccount,
        passphrase: &[u8],
    ) -> Self {
        let user_session = authority
            .login_user(account.user_id, passphrase, account.channel)
            .expect("initial desktop user login");
        Self::from_parts(
            SessionPhase::Active {
                user_session,
                desktop: DesktopSession::seeded(),
            },
            authority,
            power,
            account,
        )
    }

    fn apply(&mut self, event: InputEvent) -> bool {
        match &mut self.phase {
            SessionPhase::Locked(gate) => match gate.apply(event, &mut self.authority) {
                GateOutcome::Unchanged => false,
                GateOutcome::Changed => true,
                GateOutcome::Power(transition) => {
                    let _ = self.power.transition(transition);
                    true
                }
                GateOutcome::Unlocked(user_session) => {
                    self.phase = SessionPhase::Active {
                        user_session,
                        desktop: DesktopSession::seeded_with_focus(NavFocus::NavApp),
                    };
                    true
                }
            },
            SessionPhase::Active { desktop, .. } => match desktop.apply(event) {
                DesktopOutcome::Unchanged => false,
                DesktopOutcome::Changed => true,
                DesktopOutcome::Power(transition) => {
                    let _ = self.power.transition(transition);
                    true
                }
                DesktopOutcome::LogOut => {
                    let theme = desktop.theme();
                    let previous = core::mem::replace(
                        &mut self.phase,
                        SessionPhase::Locked(RealmGate::ready(self.account, theme)),
                    );
                    if let SessionPhase::Active {
                        user_session,
                        desktop: _,
                    } = previous
                    {
                        let _ = self.authority.logout_user(user_session);
                    }
                    true
                }
            },
        }
    }
}

impl<P, A> RenderableFrame for GatedDesktop<P, A> {
    #[inline(never)]
    fn render_into(&self, fb: &mut DesktopFramebuffer) -> Option<Rect> {
        match &self.phase {
            SessionPhase::Locked(gate) => gate.render_into(fb),
            SessionPhase::Active { desktop, .. } => desktop.render_into(fb),
        }
    }
}

/// Minimal 1-method contract rendering a desktop or Realm Gate state into the scanout framebuffer.
trait RenderableFrame {
    /// Paints this frame into `fb` and returns the minimal dirty rectangle written.
    fn render_into(&self, fb: &mut DesktopFramebuffer) -> Option<Rect>;
}

/// Minimal 1-method contract presenting any [`RenderableFrame`] onto a scanout display.
trait DesktopPresenter {
    /// Renders `frame` and flushes the resulting dirty rectangle to the display.
    fn present<R: RenderableFrame>(&mut self, frame: &R) -> Result<Option<Rect>, GpuFault>;
}

/// Minimal 1-method contract exposing read-only ARGB8888 scanout pixels for verification decorators.
trait PixelSnapshot {
    /// Read-only view of the currently rendered ARGB8888 scanout framebuffer.
    fn pixels(&self) -> &[u32];
}

/// Zero-overhead live [`DesktopPresenter`] pairing the DMA framebuffer with `LiveGpu`.
struct LiveDesktopPresenter {
    fb: &'static mut DesktopFramebuffer,
    gpu: LiveGpu,
}

impl LiveDesktopPresenter {
    const fn new(fb: &'static mut DesktopFramebuffer, gpu: LiveGpu) -> Self {
        Self { fb, gpu }
    }

    const fn gpu(&self) -> &LiveGpu {
        &self.gpu
    }
}

impl PixelSnapshot for LiveDesktopPresenter {
    fn pixels(&self) -> &[u32] {
        &self.fb.pixels
    }
}

impl DesktopPresenter for LiveDesktopPresenter {
    fn present<R: RenderableFrame>(&mut self, frame: &R) -> Result<Option<Rect>, GpuFault> {
        let dirty = frame.render_into(self.fb);
        if let Some(rect) = dirty {
            self.gpu.flush_rect(rect)?;
        }
        Ok(dirty)
    }
}

/// Generic boot-verification [`DesktopPresenter`] decorator computing a deterministic FNV-1a
/// snapshot checksum after each presentation so live interactive frames pay zero hashing overhead.
struct ChecksummedPresenter<P> {
    origin: P,
    last_checksum: Option<u64>,
}

impl<P> ChecksummedPresenter<P> {
    const fn from_parts(origin: P, last_checksum: Option<u64>) -> Self {
        Self {
            origin,
            last_checksum,
        }
    }

    const fn new(origin: P) -> Self {
        Self::from_parts(origin, None)
    }

    const fn last_checksum(&self) -> Option<u64> {
        self.last_checksum
    }

    const fn inner(&self) -> &P {
        &self.origin
    }

    fn into_inner(self) -> P {
        self.origin
    }
}

impl<P: DesktopPresenter + PixelSnapshot> DesktopPresenter for ChecksummedPresenter<P> {
    fn present<R: RenderableFrame>(&mut self, frame: &R) -> Result<Option<Rect>, GpuFault> {
        let dirty = self.origin.present(frame)?;
        self.last_checksum = Some(PixelChecksum::new(self.origin.pixels()).value());
        Ok(dirty)
    }
}

/// Scripted boot-time `1× CapsLock` + `WASD` + Split self-test exercising the identical
/// evdev decorator stack against a live [`GatedDesktop`].
struct NavSelfTest;

impl NavSelfTest {
    const fn new() -> Self {
        Self
    }

    fn verify<P: MachinePower, A: SessionAuthority>(&self, gated: &mut GatedDesktop<P, A>) {
        let mut scripted = FkRawEventSource::<16>::new();
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_CAPSLOCK)));
        assert!(scripted.push(RawInputEvent::key_repeat(evdev::KEY_CAPSLOCK)));
        assert!(scripted.push(RawInputEvent::key_release(evdev::KEY_CAPSLOCK)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_T)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_D)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_A)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_D)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_D)));
        assert!(scripted.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_S)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_S)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_W)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_TAB)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_TAB)));

        let mut source = AuditedInputSource::new(
            CountedInputSource::new(EvdevInputSource::new(
                NoRepeatRawSource::new(scripted),
                PointerBounds::new(DESKTOP_WIDTH, DESKTOP_HEIGHT),
            )),
            RingInputLog::<16>::new(),
        );
        let mut step = 0usize;
        while let Ok(Some(ev)) = source.poll_event() {
            assert!(
                gated.apply(ev),
                "expected navigation event to mutate desktop"
            );
            let session = gated
                .active_desktop()
                .expect("desktop must remain active during nav self-test");
            step += 1;
            match step {
                2 => assert_eq!(session.layout().active_split_slot(), Some(SplitSlot::Left)),
                3 => {
                    assert_eq!(session.nav_focus(), NavFocus::NavApp);
                    assert_eq!(session.layout().active_split_slot(), Some(SplitSlot::Right));
                }
                4 => {
                    assert_eq!(session.nav_focus(), NavFocus::NavApp);
                    assert_eq!(session.layout().active_split_slot(), Some(SplitSlot::Left));
                }
                5 => {
                    assert_eq!(session.nav_focus(), NavFocus::NavApp);
                    assert_eq!(session.layout().active_split_slot(), Some(SplitSlot::Right));
                }
                6 => {
                    assert_eq!(session.nav_focus(), NavFocus::NavTasks);
                    assert_eq!(session.rail_selected(), 1);
                }
                7 => assert_eq!(session.rail_selected(), 2),
                8 => assert_eq!(session.rail_selected(), 0),
                9 => assert_eq!(session.rail_selected(), 2),
                10 => assert_eq!(session.nav_focus(), NavFocus::NavApp),
                11 => assert_eq!(session.nav_focus(), NavFocus::NavTasks),
                _ => {}
            }
        }
        let session = gated
            .active_desktop()
            .expect("desktop must remain active after nav self-test");
        assert_eq!(source.inner().events(), 11);
        assert_eq!(source.inner().capslock_toggles(), 1);
        assert_eq!(session.nav_focus(), NavFocus::NavTasks);
        assert_eq!(session.rail_selected(), 1);
        assert!(matches!(
            session.layout(),
            WorkspaceLayout::Split {
                active: SplitSlot::Right,
                ..
            }
        ));
    }
}

/// Scripted boot-time Power modal & Trusted-Path `RealmGate` self-test verifying `Cancel`,
/// real `LogOut` (consuming [`UserSession`] via [`SessionAuthority::logout_user`], locking into
/// [`RealmGate`], rejecting invalid passphrases, and re-authenticating via `login_user`),
/// `Restart`, and `Shut Down`.
struct PowerSelfTest;

impl PowerSelfTest {
    const fn new() -> Self {
        Self
    }

    fn verify(&self) {
        let mut session = GatedDesktop::bootstrap_active(
            FkMachinePower::new(),
            ProvisionedAuthority::new(0xBADC_0FFE_E000_0001).into_authority(),
            DesktopAccount::mario(),
            b"password",
        );
        // Enter nav mode -> Status Pill -> Power -> Modal -> Cancel (no transition).
        assert!(session.apply(InputEvent::CapsLockToggle));
        assert!(session.apply(InputEvent::AltChar('a')));
        assert!(session.apply(InputEvent::AltChar('a')));
        assert_eq!(
            session.active_desktop().map(DesktopSession::nav_focus),
            Some(NavFocus::NavStatus)
        );
        assert!(session.apply(InputEvent::KeyChar('d')));
        assert!(session.apply(InputEvent::Enter));
        assert!(session.apply(InputEvent::KeyChar('s')));
        assert!(session.apply(InputEvent::KeyChar('s')));
        assert!(session.apply(InputEvent::KeyChar('s')));
        assert!(session.apply(InputEvent::Enter));
        assert!(!session.is_locked());
        assert_eq!(session.power_machine().count(), 0);

        // Re-open Power modal -> Log Out (first entry) -> consumes UserSession & enters RealmGate.
        assert!(session.apply(InputEvent::Enter));
        assert!(session.apply(InputEvent::Enter));
        assert!(session.is_locked());
        assert_eq!(session.gate_status(), Some(RealmGateStatus::Ready));
        assert_eq!(session.power_machine().count(), 0);

        // Desktop-only shortcuts must be ignored while locked behind Sign-In gate.
        assert!(!session.apply(InputEvent::CapsLockToggle));
        assert!(!session.apply(InputEvent::CtrlChar('d')));
        assert!(session.is_locked());

        // Wrong passphrase must be rejected by SessionAuthority without unlocking.
        for ch in "wrong".chars() {
            assert!(session.apply(InputEvent::KeyChar(ch)));
        }
        assert!(session.apply(InputEvent::Enter));
        assert!(session.is_locked());
        assert_eq!(session.gate_status(), Some(RealmGateStatus::Rejected));

        // OS-wide Alt+A switches straight to the top-left POWER pill -> Restart & Shut Down.
        assert!(session.apply(InputEvent::AltChar('a')));
        assert!(session.apply(InputEvent::Enter));
        assert!(session.apply(InputEvent::Enter));
        assert_eq!(
            session.power_machine().last_transition(),
            Some(PowerTransition::Restart)
        );
        assert!(session.apply(InputEvent::Enter));
        assert!(session.apply(InputEvent::KeyChar('s')));
        assert!(session.apply(InputEvent::Enter));
        assert_eq!(
            session.power_machine().last_transition(),
            Some(PowerTransition::PowerOff)
        );
        assert_eq!(session.power_machine().count(), 2);
        // Alt+D switches cleanly back to the Sign-In card password box.
        assert!(session.apply(InputEvent::AltChar('d')));

        // Correct passphrase + Tab to SIGN IN button + Enter re-authenticates into a fresh desktop
        // ready for immediate keyboard navigation (NavFocus::NavApp).
        for ch in "password".chars() {
            assert!(session.apply(InputEvent::KeyChar(ch)));
        }
        assert!(session.apply(InputEvent::Tab));
        assert!(session.apply(InputEvent::Enter));
        assert!(!session.is_locked());
        assert_eq!(session.gate_status(), None);
        assert_eq!(
            session.active_desktop().map(DesktopSession::nav_focus),
            Some(NavFocus::NavApp)
        );

        // Immediately after sign-in, Alt+A navigates directly to Status Pill without CapsLock.
        assert!(session.apply(InputEvent::AltChar('a')));
        assert!(session.apply(InputEvent::AltChar('a')));
        assert!(session.apply(InputEvent::KeyChar('d')));
        assert!(session.apply(InputEvent::Enter));
        assert!(session.apply(InputEvent::KeyChar('s')));
        assert!(session.apply(InputEvent::Enter));
        assert_eq!(
            session.power_machine().last_transition(),
            Some(PowerTransition::Restart)
        );
        assert_eq!(session.power_machine().count(), 3);

        // Re-open Power modal -> Shut Down -> PowerTransition::PowerOff.
        assert!(session.apply(InputEvent::Enter));
        assert!(session.apply(InputEvent::KeyChar('s')));
        assert!(session.apply(InputEvent::KeyChar('s')));
        assert!(session.apply(InputEvent::Enter));
        assert_eq!(
            session.power_machine().last_transition(),
            Some(PowerTransition::PowerOff)
        );
        assert_eq!(session.power_machine().count(), 4);
    }
}

/// Active graphical runtime held by [`DesktopLive`] when VirtIO-GPU & VirtIO-Input are present.
struct ActiveDesktop<P> {
    presenter: LiveDesktopPresenter,
    input: LiveInput,
    session: GatedDesktop<P, LiveSessionAuthority>,
    elapsed_ms: u64,
}

impl<P: MachinePower> ActiveDesktop<P> {
    fn poll_and_present(&mut self) {
        self.elapsed_ms = self.elapsed_ms.saturating_add(10);
        let mut changed = false;
        while let Ok(Some(event)) = self.input.poll_event() {
            if self.session.apply(event) {
                changed = true;
            }
        }
        if self.session.observe_peek(self.elapsed_ms) {
            changed = true;
        }
        if changed {
            let _ = self.presenter.present(&self.session);
        }
    }
}

/// Unactivated QEMU VirtIO-GPU & VirtIO-Input desktop ready to bind under the active `TTBR1_EL1`.
struct QemuDesktop<P> {
    virtio: VirtioBusDevice,
    power: P,
}

impl<P: MachinePower> QemuDesktop<P> {
    const fn new(virtio: VirtioBusDevice, power: P) -> Self {
        Self { virtio, power }
    }

    #[inline(never)]
    fn activate(self, console: &mut dyn Console) -> ActiveDesktop<P> {
        let bus = FdtVirtioBus::new(self.virtio);
        let translator = LinearOffsetTranslator::new(KERNEL_VA_OFFSET);
        let geometry = DisplayGeometry::new(DESKTOP_WIDTH, DESKTOP_HEIGHT);
        let fb = DESKTOP_FB.take();

        let gpu_slot = bus
            .find_slot(VirtioDeviceKind::Gpu)
            .expect("no VirtIO-GPU MMIO v2 device found on FDT VirtIO bus");
        let raw_gpu = VirtioGpuDriver::initialize(
            VirtioMmioTransport::new(bus.slot(gpu_slot)),
            VIRTIO_GPU_MEM.take(),
            CoherentCache::new(),
            translator,
            geometry,
            &fb.pixels,
        )
        .expect("VirtIO-GPU initialization failed");
        let gpu = AuditedDisplay::new(
            CountedDisplay::new(ClippedDisplay::new(raw_gpu)),
            RingGpuLog::<8>::new(),
        );

        let input_slot = bus
            .find_slot(VirtioDeviceKind::Input)
            .expect("no VirtIO-Input MMIO v2 device found on FDT VirtIO bus");
        let raw_input = VirtioInputDriver::initialize(
            VirtioMmioTransport::new(bus.slot(input_slot)),
            VIRTIO_INPUT_MEM.take(),
            CoherentCache::new(),
            translator,
        )
        .expect("VirtIO-Input initialization failed");
        let mut input = AuditedInputSource::new(
            CountedInputSource::new(EvdevInputSource::new(
                NoRepeatRawSource::new(raw_input),
                PointerBounds::new(DESKTOP_WIDTH, DESKTOP_HEIGHT),
            )),
            RingInputLog::<8>::new(),
        );
        // Verify live VirtIO-Input queue polls cleanly with no spurious boot events.
        assert_eq!(input.poll_event(), Ok(None));

        // Decorate presenter with FNV-1a checksum verification exclusively for boot self-test.
        let mut verified = ChecksummedPresenter::new(LiveDesktopPresenter::new(fb, gpu));

        // 1. Render initial Calm Light desktop and flush dirty rect to live QEMU VirtIO-GPU.
        let mut session = GatedDesktop::bootstrap_active(
            self.power,
            ProvisionedAuthority::new(0xBADC_0FFE_E000_0000).into_authority(),
            DesktopAccount::mario(),
            b"password",
        );
        let dirty_1 = verified
            .present(&session)
            .expect("VirtIO-GPU initial dirty-rect scanout failed");
        assert!(
            dirty_1.is_some(),
            "initial desktop render must produce a dirty rect"
        );
        let hash_1 = verified
            .last_checksum()
            .expect("boot presenter must record initial checksum");
        assert_eq!(verified.inner().gpu().inner().flushes(), 1);

        // 2. Drive 1x CapsLock + WASD + Split and Power modal contracts through the identical stack.
        NavSelfTest::new().verify(&mut session);
        PowerSelfTest::new().verify();

        // 3. Re-render updated split desktop and flush dirty rect to live QEMU VirtIO-GPU.
        let dirty_2 = verified
            .present(&session)
            .expect("VirtIO-GPU second dirty-rect scanout failed");
        assert!(
            dirty_2.is_some(),
            "updated desktop render must produce a dirty rect"
        );
        let hash_2 = verified
            .last_checksum()
            .expect("boot presenter must record updated checksum");
        assert_ne!(
            hash_1, hash_2,
            "CapsLock+WASD navigation must update pixels"
        );
        assert_eq!(verified.inner().gpu().inner().flushes(), 2);
        assert_eq!(verified.inner().gpu().sink().total(), 2);

        Scribe::new(TaggedConsole::new(console, "[GFX  ] ")).inscribe_line(format_args!(
            "Self-test ok: VirtIO-GPU ({}x{}, dirty-rect scanout, {} flushes) & VirtIO-Input (1x CapsLock+WASD) verified",
            DESKTOP_WIDTH,
            DESKTOP_HEIGHT,
            verified.inner().gpu().inner().flushes(),
        ));

        ActiveDesktop {
            presenter: verified.into_inner(),
            input,
            session,
            elapsed_ms: 0,
        }
    }
}

/// Post-MMU [`Kernel`] decorator bringing up live QEMU `virtio-gpu-device` (dirty-rect scanout)
/// and `virtio-keyboard-device` (`1× CapsLock` + `WASD` semantic input) under the final 4-level
/// `W^X` `TTBR1_EL1` page tables with unmodified `badger-compositor`, `badger-workspace`, and
/// `badger-intent`.
pub struct VerifiedDesktop<K, P> {
    virtio: VirtioBusDevice,
    power: P,
    origin: K,
}

impl<K, P> VerifiedDesktop<K, P> {
    /// Code-free primary constructor wrapping `origin` with the FDT-discovered `virtio` bus and
    /// hardware-blind [`MachinePower`] controller.
    #[must_use]
    pub const fn new(virtio: VirtioBusDevice, power: P, origin: K) -> Self {
        Self {
            virtio,
            power,
            origin,
        }
    }
}

impl<K: Kernel, P: MachinePower> Kernel for VerifiedDesktop<K, P> {
    type Live = DesktopLive<K::Live, P>;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        let Self {
            virtio,
            power,
            origin,
        } = self;
        let live = origin.boot(console);
        let desktop = QemuDesktop::new(virtio, power).activate(console);
        DesktopLive::new(desktop, live)
    }
}

/// [`LiveKernel`] decorator polling live QEMU `virtio-keyboard-device` input events and
/// presenting dirty-rect updates onto `virtio-gpu-device` alongside `origin`.
pub struct DesktopLive<L, P> {
    desktop: ActiveDesktop<P>,
    origin: L,
}

impl<L, P> DesktopLive<L, P> {
    const fn new(desktop: ActiveDesktop<P>, origin: L) -> Self {
        Self { desktop, origin }
    }
}

impl<L: LiveKernel, P: MachinePower> LiveKernel for DesktopLive<L, P> {
    fn step(&mut self) {
        self.desktop.poll_and_present();
        self.origin.step();
    }
}
