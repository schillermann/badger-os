//! Trusted-Path [`RealmGate`], [`DesktopAuthority`] envelope (`R15`), and [`GatedDesktop`]
//! lifecycle state machine (`Active` ↔ `Locked`).

use badger_abi::{CapSlot, ChannelHandle, LanguageTag};
use badger_compositor::{
    Framebuffer, GateChrome, GateControls, GateFocus, GateGeometry, GateKeyControls,
    GatePointerControls, GatePowerMenuControls, GatePowerMenuState, GatePowerOption, InputEvent,
    RealmGateCommand, RealmGateCompositor, RealmGateScene, RealmGateStatus, Rect, SharedClock,
    StatusTelemetry, VisualPreferences,
};
use badger_core::{MachinePower, PowerTransition};
use badger_privacy::{
    AuditedConsole, AuthFault, LockoutConsole, OperatorConsole, RingAuditLog, SecureAttentionKey,
    SessionAuthority, UserId, UserSession,
};
use badger_storage::{QuotaLimit, RealmId};
use badger_workspace::RailMode;

use crate::apps::{HostedApps, MountedDesktop};
use crate::focus::DesktopFocus;
use crate::session::{DesktopOutcome, DesktopSession};
use crate::settings::{KeyboardLayout, SharedSettings};
use crate::ScreenSize;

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
pub struct DesktopAccount {
    user_id: UserId,
    label: &'static str,
    channel: ChannelHandle,
}

impl DesktopAccount {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(user_id: UserId, label: &'static str, channel: ChannelHandle) -> Self {
        Self {
            user_id,
            label,
            channel,
        }
    }

    /// Default pre-provisioned interactive desktop user account (`MARIO`, user ID 2).
    #[must_use]
    pub fn mario() -> Self {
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
pub struct RealmGate {
    account: DesktopAccount,
    passphrase: PassphraseBuffer,
    status: RealmGateStatus,
    chrome: GateChrome,
    visual: VisualPreferences,
}

impl RealmGate {
    const fn from_parts(
        account: DesktopAccount,
        passphrase: PassphraseBuffer,
        status: RealmGateStatus,
        chrome: GateChrome,
        visual: VisualPreferences,
    ) -> Self {
        Self {
            account,
            passphrase,
            status,
            chrome,
            visual,
        }
    }

    const fn ready(account: DesktopAccount, visual: VisualPreferences) -> Self {
        Self::from_parts(
            account,
            PassphraseBuffer::empty(),
            RealmGateStatus::Ready,
            GateChrome::new(GateFocus::Passphrase, GatePowerMenuState::Closed),
            visual,
        )
    }

    const fn status(&self) -> RealmGateStatus {
        self.status
    }

    fn apply<A: DesktopAuth>(
        &mut self,
        event: InputEvent,
        authority: &mut A,
        screen: ScreenSize,
    ) -> GateOutcome {
        let menu = self.chrome.power_menu();
        let controls = GatePointerControls::new(
            GatePowerMenuControls::new(GateKeyControls::new(), menu),
            GateGeometry::compute(screen.bounds()),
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

    fn submit<A: DesktopAuth>(&mut self, authority: &mut A) -> GateOutcome {
        let outcome = authority.login(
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

    #[inline(never)]
    fn render_into(&self, fb: &mut dyn Framebuffer) -> Option<Rect> {
        let scene = RealmGateScene::from_parts(
            self.account.label,
            self.passphrase.len(),
            self.status,
            self.chrome,
            self.visual.resolved_theme(),
        );
        let mut surface = fb;
        RealmGateCompositor::new()
            .render(&scene, &mut surface)
            .dirty()
    }
}

/// Narrow 2-method authentication contract required by [`RealmGate`] and [`GatedDesktop`]
/// (`R14`, `G4` — avoids forwarding 9 unused operator/admin methods from [`SessionAuthority`]).
pub trait DesktopAuth {
    /// Authenticates `user` with `passphrase`, returning a linear [`UserSession`] token.
    fn login(
        &mut self,
        user: UserId,
        passphrase: &[u8],
        channel: ChannelHandle,
    ) -> Result<UserSession, AuthFault>;

    /// Consumes `session` on residue-free logout.
    fn logout(&mut self, session: UserSession) -> Result<(), AuthFault>;
}

/// Named envelope encapsulating the composed Trusted-Path authentication stack
/// (`LockoutConsole -> AuditedConsole -> OperatorConsole`) so generic decorator chains never leak
/// into desktop signatures (`R15`).
pub struct DesktopAuthority {
    inner: LockoutConsole<AuditedConsole<OperatorConsole<2, 2>, RingAuditLog<8>>>,
}

impl DesktopAuth for DesktopAuthority {
    fn login(
        &mut self,
        user: UserId,
        passphrase: &[u8],
        channel: ChannelHandle,
    ) -> Result<UserSession, AuthFault> {
        self.inner.login_user(user, passphrase, channel)
    }

    fn logout(&mut self, session: UserSession) -> Result<(), AuthFault> {
        self.inner.logout_user(session)
    }
}

/// Pre-provisioned multi-user desktop [`DesktopAuthority`] (Owner + Mario) consuming itself
/// into the encapsulated lockout + audit + operator console stack.
pub struct ProvisionedAuthority {
    authority_seed: u64,
}

impl ProvisionedAuthority {
    /// Code-free primary constructor binding the deterministic authentication seed.
    #[must_use]
    pub const fn new(authority_seed: u64) -> Self {
        Self { authority_seed }
    }

    /// Consumes this descriptor and returns a provisioned [`DesktopAuthority`].
    #[inline(never)]
    #[must_use]
    pub fn into_authority(self) -> DesktopAuthority {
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
        DesktopAuthority {
            inner: LockoutConsole::new(AuditedConsole::new(op, RingAuditLog::<8>::new()), 3),
        }
    }
}

/// Typestate lifecycle of the desktop runtime: either locked behind the Trusted-Path
/// [`RealmGate`] (zero workspace, zero apps, zero session capability) or actively holding a
/// linear [`UserSession`] paired with a [`DesktopSession`].
#[allow(clippy::large_enum_variant)]
enum SessionPhase<'a> {
    Locked(RealmGate),
    Active {
        user_session: UserSession,
        desktop: DesktopSession<'a>,
    },
}

/// Cohesive desktop environment value object pairing the active account identity with the
/// injected monotonic clock and shared accessibility/language settings.
#[derive(Clone, Copy)]
struct DesktopEnvironment<'a> {
    account: DesktopAccount,
    clock: &'a SharedClock,
    settings: &'a SharedSettings,
}

impl<'a> DesktopEnvironment<'a> {
    const fn new(
        account: DesktopAccount,
        clock: &'a SharedClock,
        settings: &'a SharedSettings,
    ) -> Self {
        Self {
            account,
            clock,
            settings,
        }
    }
}

/// Encapsulated desktop runtime gating [`DesktopSession`] behind [`SessionPhase`]
/// (`Active` ↔ `RealmGate`), consuming linear [`UserSession`] tokens via [`SessionAuthority`],
/// borrowing caller-owned [`HostedApps`] without stack copies, and delegating hardware power
/// transitions to [`MachinePower`] (strictly 5 cohesive attributes).
pub struct GatedDesktop<'a, P, A = DesktopAuthority> {
    phase: SessionPhase<'a>,
    apps: HostedApps<'a>,
    authority: A,
    power: P,
    env: DesktopEnvironment<'a>,
}

impl<'a, P, A> GatedDesktop<'a, P, A> {
    const fn from_parts(
        phase: SessionPhase<'a>,
        apps: HostedApps<'a>,
        authority: A,
        power: P,
        env: DesktopEnvironment<'a>,
    ) -> Self {
        Self {
            phase,
            apps,
            authority,
            power,
            env,
        }
    }

    /// Returns `true` when locked behind the Trusted-Path [`RealmGate`].
    #[must_use]
    pub const fn is_locked(&self) -> bool {
        matches!(self.phase, SessionPhase::Locked(_))
    }

    /// Current [`RealmGateStatus`] when locked, or `None` while an active session is running.
    #[must_use]
    pub const fn gate_status(&self) -> Option<RealmGateStatus> {
        match &self.phase {
            SessionPhase::Locked(gate) => Some(gate.status()),
            SessionPhase::Active { .. } => None,
        }
    }

    /// Active [`DesktopSession`] when unlocked, or `None` when locked behind [`RealmGate`].
    #[must_use]
    pub const fn active_desktop(&self) -> Option<&DesktopSession<'a>> {
        match &self.phase {
            SessionPhase::Active { desktop, .. } => Some(desktop),
            SessionPhase::Locked(_) => None,
        }
    }

    /// Immutable reference to the hosted applications facade.
    #[must_use]
    pub const fn apps(&self) -> &HostedApps<'a> {
        &self.apps
    }

    /// Immutable reference to the injected [`MachinePower`] controller.
    #[must_use]
    pub const fn power_machine(&self) -> &P {
        &self.power
    }

    /// Active OS UI language.
    #[must_use]
    pub fn active_language(&self) -> LanguageTag {
        self.env.settings.get().language()
    }

    /// Active physical [`KeyboardLayout`].
    #[must_use]
    pub fn active_keyboard(&self) -> KeyboardLayout {
        self.env.settings.get().keyboard()
    }
}

impl<'a, P: MachinePower, A: DesktopAuth> GatedDesktop<'a, P, A> {
    /// Advances the desktop monotonic clock to `now_ms`, driving hidden-rail peek animations and
    /// debounced `AutoSaveHost` persistence.
    pub fn observe_tick(&mut self, now_ms: u64) -> bool {
        self.env.clock.advance(now_ms);
        match &mut self.phase {
            SessionPhase::Active { desktop, .. } => {
                let peek_changed = desktop.observe_peek(now_ms);
                let saved = self.apps.tick();
                if saved {
                    desktop.sync_focused_title(&self.apps);
                }
                peek_changed || saved
            }
            SessionPhase::Locked(_) => false,
        }
    }

    /// Secondary constructor authenticating `account` through `authority` into a fresh active
    /// seeded desktop session backed by `mounted`.
    #[must_use]
    pub fn bootstrap_active(
        mounted: MountedDesktop<'a>,
        power: P,
        mut authority: A,
        account: DesktopAccount,
        passphrase: &[u8],
    ) -> Self {
        let mut apps =
            HostedApps::declarative_default(mounted.host, mounted.settings, mounted.body_search);
        apps.reset_session();
        let env = DesktopEnvironment::new(account, mounted.clock, mounted.settings);
        let user_session = authority
            .login(account.user_id, passphrase, account.channel)
            .expect("initial desktop user login");
        Self::from_parts(
            SessionPhase::Active {
                user_session,
                desktop: DesktopSession::seeded(env.settings),
            },
            apps,
            authority,
            power,
            env,
        )
    }

    /// Secondary constructor authenticating `account` through `authority` into a clean live
    /// desktop session opening an interactive welcome Note card.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn bootstrap_welcome(
        mounted: MountedDesktop<'a>,
        power: P,
        mut authority: A,
        account: DesktopAccount,
        passphrase: &[u8],
        title: &str,
        detail: &str,
        seed_text: &str,
    ) -> Self {
        let mut apps =
            HostedApps::declarative_default(mounted.host, mounted.settings, mounted.body_search);
        apps.reset_session();
        let env = DesktopEnvironment::new(account, mounted.clock, mounted.settings);
        let user_session = authority
            .login(account.user_id, passphrase, account.channel)
            .expect("initial desktop user login");
        let desktop =
            DesktopSession::welcome_note(env.settings, &mut apps, title, detail, seed_text);
        Self::from_parts(
            SessionPhase::Active {
                user_session,
                desktop,
            },
            apps,
            authority,
            power,
            env,
        )
    }

    /// Processes one semantic [`InputEvent`] against either the locked [`RealmGate`] or the active
    /// [`DesktopSession`], returning `true` when repainting is required.
    pub fn apply(&mut self, event: InputEvent, screen: ScreenSize) -> bool {
        match &mut self.phase {
            SessionPhase::Locked(gate) => match gate.apply(event, &mut self.authority, screen) {
                GateOutcome::Unchanged => false,
                GateOutcome::Changed => true,
                GateOutcome::Power(transition) => {
                    let _ = self.power.transition(transition);
                    true
                }
                GateOutcome::Unlocked(user_session) => {
                    self.apps.reset_session();
                    let mut desktop =
                        DesktopSession::seeded_with_focus(DesktopFocus::App, self.env.settings);
                    desktop.workspace.set_rail_mode(RailMode::Hidden);
                    self.phase = SessionPhase::Active {
                        user_session,
                        desktop,
                    };
                    true
                }
            },
            SessionPhase::Active { desktop, .. } => {
                match desktop.apply(event, screen, &mut self.apps) {
                    DesktopOutcome::Unchanged => false,
                    DesktopOutcome::Changed => true,
                    DesktopOutcome::Power(transition) => {
                        let _ = self.power.transition(transition);
                        true
                    }
                    DesktopOutcome::LogOut => {
                        let visual = self.env.settings.get().visual();
                        self.apps.reset_session();
                        let previous = core::mem::replace(
                            &mut self.phase,
                            SessionPhase::Locked(RealmGate::ready(self.env.account, visual)),
                        );
                        if let SessionPhase::Active {
                            user_session,
                            desktop: _,
                        } = previous
                        {
                            let _ = self.authority.logout(user_session);
                        }
                        true
                    }
                }
            }
        }
    }

    /// Renders either the locked [`RealmGate`] or active [`DesktopSession`] into `fb` using live
    /// `telemetry`, returning the minimal dirty rectangle painted.
    #[inline(never)]
    pub fn render_into(
        &self,
        fb: &mut dyn Framebuffer,
        telemetry: StatusTelemetry<'_>,
    ) -> Option<Rect> {
        match &self.phase {
            SessionPhase::Locked(gate) => gate.render_into(fb),
            SessionPhase::Active { desktop, .. } => {
                desktop.render_into_with_apps(fb, telemetry, &self.apps)
            }
        }
    }
}
