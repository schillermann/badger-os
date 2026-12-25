//! Trusted-Path multi-user [`RealmGate`], [`DesktopAuthority`] envelope (`R15`), and encrypted
//! [`GatedDesktop`] lifecycle state machine (`Active` ↔ `Locked`).

use core::cell::RefCell;

use badger_abi::{ChannelHandle, LanguageTag};
use badger_compositor::{
    Framebuffer, GateChrome, GateControls, GateFocus, GateGeometry, GateKeyControls,
    GatePointerControls, GatePowerMenuControls, GatePowerMenuState, GatePowerOption, InputEvent,
    RealmGateCommand, RealmGateCompositor, RealmGateScene, RealmGateStatus, Rect, SharedClock,
    StatusTelemetry, VisualPreferences,
};
use badger_core::{MachinePower, PowerTransition};
use badger_privacy::{
    AuditedConsole, AuthFault, LockoutConsole, OperatorConsole, PersistedUserRecord, RingAuditLog,
    SecureAttentionKey, SessionAuthority, TrustedPathSeal, UserAdminCap, UserId, UserSession,
};
use badger_storage::{PersistentRealmVault, QuotaLimit, RealmId, RealmKey};

use crate::accounts::{
    AccountEntry, AccountFault, AccountName, AccountRegistry, AccountVault, PassphraseBuffer,
    DEFAULT_REALM_QUOTA, MAX_DESKTOP_ACCOUNTS,
};
use crate::apps::{HostedApps, MountedDesktop, NOTE_CATALOG_ROOT, NOTE_VERSION_ROOT};
use crate::operator::{OperatorNotice, OperatorRequest, OperatorUserList};
use crate::session::{DesktopOutcome, DesktopSession};
use crate::settings::{KeyboardLayout, SharedSettings};
use crate::ScreenSize;

/// Immutable welcome note specification opened once right after First-Boot Setup (`R14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WelcomeNote<'a> {
    title: &'a str,
    detail: &'a str,
    body: &'a str,
}

impl<'a> WelcomeNote<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(title: &'a str, detail: &'a str, body: &'a str) -> Self {
        Self {
            title,
            detail,
            body,
        }
    }

    /// Note card title.
    #[must_use]
    pub const fn title(self) -> &'a str {
        self.title
    }

    /// Note card subtitle / detail.
    #[must_use]
    pub const fn detail(self) -> &'a str {
        self.detail
    }

    /// Initial plain-text note body.
    #[must_use]
    pub const fn body(self) -> &'a str {
        self.body
    }
}

/// Typed outcome produced when applying an [`InputEvent`] to [`RealmGate`].
enum GateOutcome {
    Unchanged,
    Changed,
    Unlocked {
        session: UserSession,
        realm_key: RealmKey,
    },
    Power(PowerTransition),
}

/// Multi-user account roster selected inside [`RealmGate`].
#[derive(Clone, Copy)]
struct GateAccountSelection {
    registry: AccountRegistry,
    selected: usize,
}

impl GateAccountSelection {
    const fn new(registry: AccountRegistry) -> Self {
        Self {
            registry,
            selected: 0,
        }
    }

    fn count(&self) -> usize {
        self.registry.len()
    }

    const fn selected_index(&self) -> usize {
        self.selected
    }

    fn selected_entry(&self) -> Option<AccountEntry> {
        self.registry.get(self.selected).copied()
    }

    fn selected_label(&self) -> &str {
        self.registry
            .get(self.selected)
            .map_or("USER", AccountEntry::label)
    }

    fn is_owner_selected(&self) -> bool {
        self.selected_entry()
            .is_some_and(|entry| self.registry.is_owner(entry.user()))
    }

    fn step(&mut self, forward: bool) -> bool {
        let count = self.registry.len();
        if count <= 1 {
            return false;
        }
        self.selected = if forward {
            (self.selected + 1) % count
        } else if self.selected == 0 {
            count - 1
        } else {
            self.selected - 1
        };
        true
    }
}

/// Encapsulated Sign-In / Realm Gate state held while no user session is active: zero workspace,
/// zero applications, zero unlocked realm keys, and zero ambient capabilities exist in this state
/// (strictly 5 cohesive attributes).
pub struct RealmGate {
    accounts: GateAccountSelection,
    passphrase: PassphraseBuffer,
    status: RealmGateStatus,
    chrome: GateChrome,
    visual: VisualPreferences,
}

impl RealmGate {
    const fn from_parts(
        accounts: GateAccountSelection,
        passphrase: PassphraseBuffer,
        status: RealmGateStatus,
        chrome: GateChrome,
        visual: VisualPreferences,
    ) -> Self {
        Self {
            accounts,
            passphrase,
            status,
            chrome,
            visual,
        }
    }

    const fn for_registry(registry: AccountRegistry, visual: VisualPreferences) -> Self {
        Self::from_parts(
            GateAccountSelection::new(registry),
            PassphraseBuffer::empty(),
            RealmGateStatus::Ready,
            GateChrome::new(GateFocus::Passphrase, GatePowerMenuState::Closed),
            visual,
        )
    }

    const fn status(&self) -> RealmGateStatus {
        self.status
    }

    fn selected_user_label(&self) -> &str {
        self.accounts.selected_label()
    }

    fn apply<A: SessionAuth>(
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
                let had_input = !self.passphrase.is_empty();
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
            RealmGateCommand::PrevUser => self.switch_user(false),
            RealmGateCommand::NextUser => self.switch_user(true),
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

    fn switch_user(&mut self, forward: bool) -> GateOutcome {
        if self.accounts.step(forward) {
            self.passphrase.zeroize();
            if self.status == RealmGateStatus::Rejected {
                self.status = RealmGateStatus::Ready;
            }
            GateOutcome::Changed
        } else {
            GateOutcome::Unchanged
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

    fn submit<A: SessionAuth>(&mut self, authority: &mut A) -> GateOutcome {
        let Some(entry) = self.accounts.selected_entry() else {
            self.passphrase.zeroize();
            self.status = RealmGateStatus::Rejected;
            return GateOutcome::Changed;
        };
        let outcome = authority.login(entry.user(), self.passphrase.as_bytes(), entry.channel());
        let realm_key = if outcome.is_ok() {
            entry.derive_realm_key(self.passphrase.as_bytes()).ok()
        } else {
            None
        };
        self.passphrase.zeroize();
        match (outcome, realm_key) {
            (Ok(session), Some(realm_key)) => GateOutcome::Unlocked { session, realm_key },
            (Ok(session), None) => {
                let _ = authority.logout(session);
                self.status = RealmGateStatus::Rejected;
                GateOutcome::Changed
            }
            (Err(AuthFault::AuthenticationLocked { .. }), _) => {
                self.status = RealmGateStatus::LockedOut;
                GateOutcome::Changed
            }
            (Err(_), _) => {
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
    fn render_into(&self, fb: &mut dyn Framebuffer, mode: SessionMode) -> Option<Rect> {
        let mut scene = RealmGateScene::from_parts(
            self.accounts.selected_label(),
            self.passphrase.len(),
            self.status,
            self.chrome,
            self.visual.resolved_theme(),
        )
        .with_user_position(self.accounts.selected_index(), self.accounts.count());
        if mode == SessionMode::LiveDemo && self.accounts.is_owner_selected() {
            match self.status {
                RealmGateStatus::Ready => {
                    scene = scene.with_status_hint("LIVE-DEMO - PASSWORD: demo");
                }
                RealmGateStatus::Rejected => {
                    scene = scene.with_status_hint("WRONG PASSWORD - DEMO: demo");
                }
                RealmGateStatus::LockedOut => {}
            }
        }
        let mut surface = fb;
        RealmGateCompositor::new()
            .render(&scene, &mut surface)
            .dirty()
    }
}

/// Narrow 2-method user session authentication contract required by [`RealmGate`] (`R14`).
pub trait SessionAuth {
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

/// Narrow 4-method Trusted-Path Operator Console administration contract (`R14`).
pub trait OperatorAuth {
    /// Enters the Trusted-Path Operator Console using a linear hardware [`TrustedPathSeal`] and
    /// the Device Owner's passphrase.
    fn enter_operator_console(
        &mut self,
        seal: TrustedPathSeal,
        owner_passphrase: &[u8],
    ) -> Result<UserAdminCap, AuthFault>;

    /// Exits the Operator Console, consuming the linear [`UserAdminCap`].
    fn exit_operator_console(&mut self, admin: UserAdminCap) -> Result<(), AuthFault>;

    /// Creates a new user account under `admin`, returning its salted [`PersistedUserRecord`].
    fn create_user(
        &mut self,
        admin: &UserAdminCap,
        user: UserId,
        realm: RealmId,
        passphrase: &[u8],
        quota: QuotaLimit,
    ) -> Result<PersistedUserRecord, AuthFault>;

    /// Deletes non-owner account `user` under `admin`.
    fn delete_user(&mut self, admin: &UserAdminCap, user: UserId) -> Result<(), AuthFault>;
}

/// Zero-method marker trait uniting [`SessionAuth`] and [`OperatorAuth`] for [`GatedDesktop`].
pub trait DesktopAuth: SessionAuth + OperatorAuth {}

impl<T: SessionAuth + OperatorAuth + ?Sized> DesktopAuth for T {}

/// Named envelope encapsulating the composed Trusted-Path authentication stack
/// (`LockoutConsole -> AuditedConsole -> OperatorConsole`) so generic decorator chains never leak
/// into desktop signatures (`R15`).
pub struct DesktopAuthority {
    inner: LockoutConsole<
        AuditedConsole<
            OperatorConsole<MAX_DESKTOP_ACCOUNTS, MAX_DESKTOP_ACCOUNTS>,
            RingAuditLog<16>,
        >,
    >,
}

impl DesktopAuthority {
    /// Wraps a constructed [`OperatorConsole`] in the standard audit + 3-attempt brute-force
    /// lockout stack used by persistent installations.
    #[must_use]
    pub fn from_operator_console(
        op: OperatorConsole<MAX_DESKTOP_ACCOUNTS, MAX_DESKTOP_ACCOUNTS>,
    ) -> Self {
        Self {
            inner: LockoutConsole::new(AuditedConsole::new(op, RingAuditLog::<16>::new()), 3),
        }
    }

    /// Wraps a constructed [`OperatorConsole`] in the audit stack with brute-force lockout
    /// disabled (`max_failures = 0`), strictly for volatile RAM Live-Demo sessions so testers can
    /// explore wrong passwords on `RealmGate` / Operator Console without getting locked out.
    #[must_use]
    pub fn unlimited_from_operator_console(
        op: OperatorConsole<MAX_DESKTOP_ACCOUNTS, MAX_DESKTOP_ACCOUNTS>,
    ) -> Self {
        Self {
            inner: LockoutConsole::new(AuditedConsole::new(op, RingAuditLog::<16>::new()), 0),
        }
    }

    /// Restores a live [`DesktopAuthority`] from a persisted [`AccountRegistry`].
    pub fn from_registry(registry: &AccountRegistry) -> Result<Self, AuthFault> {
        Ok(Self::from_operator_console(
            registry.into_operator_console()?,
        ))
    }
}

impl SessionAuth for DesktopAuthority {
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

impl OperatorAuth for DesktopAuthority {
    fn enter_operator_console(
        &mut self,
        seal: TrustedPathSeal,
        owner_passphrase: &[u8],
    ) -> Result<UserAdminCap, AuthFault> {
        self.inner.enter_operator_console(seal, owner_passphrase)
    }

    fn exit_operator_console(&mut self, admin: UserAdminCap) -> Result<(), AuthFault> {
        self.inner.exit_operator_console(admin)
    }

    fn create_user(
        &mut self,
        admin: &UserAdminCap,
        user: UserId,
        realm: RealmId,
        passphrase: &[u8],
        quota: QuotaLimit,
    ) -> Result<PersistedUserRecord, AuthFault> {
        self.inner
            .create_user(admin, user, realm, passphrase, quota)?;
        self.inner
            .inner()
            .inner()
            .persisted_record(user)
            .ok_or(AuthFault::UserNotFound(user))
    }

    fn delete_user(&mut self, admin: &UserAdminCap, user: UserId) -> Result<(), AuthFault> {
        let _ = self.inner.delete_user(admin, user)?;
        Ok(())
    }
}

/// Typestate lifecycle of the desktop runtime: either locked behind the Trusted-Path
/// [`RealmGate`] (zero workspace, zero apps, zero unlocked realm keys) or actively holding a
/// linear [`UserSession`] paired with a [`DesktopSession`].
#[allow(clippy::large_enum_variant)]
enum SessionPhase<'a> {
    Locked(RealmGate),
    Active {
        user_session: UserSession,
        desktop: DesktopSession<'a>,
    },
}

/// Cohesive Trusted-Path multi-user administration domain object linking persistent
/// [`AccountRegistry`], encrypted [`PersistentRealmVault`], hardware [`SecureAttentionKey`], and
/// linear [`UserAdminCap`].
struct RealmSessionContext<'a> {
    accounts: AccountRegistry,
    vault: &'a RefCell<dyn PersistentRealmVault + 'a>,
    sak: SecureAttentionKey,
    admin_cap: Option<UserAdminCap>,
}

impl<'a> RealmSessionContext<'a> {
    const fn from_parts(
        accounts: AccountRegistry,
        vault: &'a RefCell<dyn PersistentRealmVault + 'a>,
        sak: SecureAttentionKey,
        admin_cap: Option<UserAdminCap>,
    ) -> Self {
        Self {
            accounts,
            vault,
            sak,
            admin_cap,
        }
    }

    fn new(accounts: AccountRegistry, vault: &'a RefCell<dyn PersistentRealmVault + 'a>) -> Self {
        let sak = SecureAttentionKey::new(accounts.console_id());
        Self::from_parts(accounts, vault, sak, None)
    }

    fn unlock_operator<A: OperatorAuth>(
        &mut self,
        authority: &mut A,
        owner_passphrase: PassphraseBuffer,
    ) -> Result<(), AuthFault> {
        self.lock_operator(authority);
        let seal = self.sak.press();
        let res = authority.enter_operator_console(seal, owner_passphrase.as_bytes());
        drop(owner_passphrase);
        self.admin_cap = Some(res?);
        Ok(())
    }

    fn lock_operator<A: OperatorAuth>(&mut self, authority: &mut A) {
        if let Some(admin) = self.admin_cap.take() {
            let _ = authority.exit_operator_console(admin);
        }
    }

    fn create_user<A: OperatorAuth>(
        &mut self,
        authority: &mut A,
        name: AccountName,
        passphrase: PassphraseBuffer,
    ) -> Result<OperatorNotice, ()> {
        let Some(admin) = self.admin_cap.as_ref() else {
            return Err(());
        };
        if self.accounts.contains_name(&name) {
            return Ok(OperatorNotice::DuplicateName);
        }
        if self.accounts.len() >= MAX_DESKTOP_ACCOUNTS {
            return Ok(OperatorNotice::TableFull);
        }
        let Some((user_id, realm_id)) = self.accounts.allocate_next_ids() else {
            return Ok(OperatorNotice::TableFull);
        };
        let created = authority.create_user(
            admin,
            user_id,
            realm_id,
            passphrase.as_bytes(),
            DEFAULT_REALM_QUOTA,
        );
        drop(passphrase);
        let record = match created {
            Ok(rec) => rec,
            Err(AuthFault::UserTableFull) => return Ok(OperatorNotice::TableFull),
            Err(_) => return Ok(OperatorNotice::StorageError),
        };
        let entry = AccountEntry::new(name, record);
        let persisted = {
            let mut vault = self.vault.borrow_mut();
            vault
                .create_realm(realm_id, DEFAULT_REALM_QUOTA)
                .and_then(|()| {
                    self.accounts
                        .insert(entry)
                        .map_err(|_| badger_storage::StorageFault::TableFull)
                })
                .and_then(|()| AccountVault::new(&mut *vault).save(&self.accounts))
        };
        if persisted.is_ok() {
            Ok(OperatorNotice::UserCreated)
        } else {
            let _ = authority.delete_user(admin, user_id);
            let _ = self.accounts.remove(user_id);
            Ok(OperatorNotice::StorageError)
        }
    }

    fn delete_user<A: OperatorAuth>(
        &mut self,
        authority: &mut A,
        active_user: UserId,
        target_user: UserId,
    ) -> Result<OperatorNotice, ()> {
        let Some(admin) = self.admin_cap.as_ref() else {
            return Err(());
        };
        if self.accounts.is_owner(target_user) {
            return Ok(OperatorNotice::CannotDeleteOwner);
        }
        if target_user == active_user {
            return Ok(OperatorNotice::CannotDeleteActiveUser);
        }
        let Some(target_realm) = self
            .accounts
            .find_by_user(target_user)
            .map(AccountEntry::realm)
        else {
            return Ok(OperatorNotice::None);
        };
        if let Err(err) = authority.delete_user(admin, target_user) {
            return Ok(match err {
                AuthFault::CannotDeleteOwner => OperatorNotice::CannotDeleteOwner,
                _ => OperatorNotice::StorageError,
            });
        }
        let persisted = match self.accounts.remove(target_user) {
            Ok(_) => {
                let mut vault = self.vault.borrow_mut();
                let _ = vault.purge_realm(target_realm, &[NOTE_CATALOG_ROOT, NOTE_VERSION_ROOT]);
                AccountVault::new(&mut *vault).save(&self.accounts)
            }
            Err(AccountFault::CannotDeleteOwner) => return Ok(OperatorNotice::CannotDeleteOwner),
            Err(_) => Err(badger_storage::StorageFault::CorruptEnvelope),
        };
        Ok(if persisted.is_ok() {
            OperatorNotice::UserDeleted
        } else {
            OperatorNotice::StorageError
        })
    }
}

/// Lifecycle policy separating persistent multi-user installations from volatile RAM Live-Demo
/// sessions (`R14`, `G5`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionMode {
    /// Persistent installation: strict 3-attempt lockout, standard password prompts.
    Persistent,
    /// Volatile RAM Live-Demo: boots directly onto the desktop with default account `Demo`
    /// (password `demo`, no hard lockout) and displays the live password reminder on both
    /// [`RealmGate`] and the locked Operator Console (`Alt+O`).
    LiveDemo,
}

/// Cohesive desktop environment pairing the unified encrypted realm context with the injected
/// monotonic clock, shared accessibility/language settings, and [`SessionMode`] (4 attributes).
struct DesktopEnvironment<'a> {
    realm: RealmSessionContext<'a>,
    clock: &'a SharedClock,
    settings: &'a SharedSettings,
    mode: SessionMode,
}

impl<'a> DesktopEnvironment<'a> {
    fn with_mode(
        accounts: AccountRegistry,
        vault: &'a RefCell<dyn PersistentRealmVault + 'a>,
        clock: &'a SharedClock,
        settings: &'a SharedSettings,
        mode: SessionMode,
    ) -> Self {
        Self {
            realm: RealmSessionContext::new(accounts, vault),
            clock,
            settings,
            mode,
        }
    }

    fn new(
        accounts: AccountRegistry,
        vault: &'a RefCell<dyn PersistentRealmVault + 'a>,
        clock: &'a SharedClock,
        settings: &'a SharedSettings,
    ) -> Self {
        Self::with_mode(accounts, vault, clock, settings, SessionMode::Persistent)
    }

    fn live_demo(
        accounts: AccountRegistry,
        vault: &'a RefCell<dyn PersistentRealmVault + 'a>,
        clock: &'a SharedClock,
        settings: &'a SharedSettings,
    ) -> Self {
        Self::with_mode(accounts, vault, clock, settings, SessionMode::LiveDemo)
    }

    fn make_locked_gate(&self, visual: VisualPreferences) -> RealmGate {
        RealmGate::for_registry(self.realm.accounts, visual)
    }
}

/// Unified encrypted multi-user desktop runtime gating [`DesktopSession`] behind [`SessionPhase`]
/// (`Active` ↔ `RealmGate`), consuming linear [`UserSession`] tokens via [`DesktopAuth`],
/// coordinating encrypted [`PersistentRealmVault`] unlock/lock/shred and Trusted-Path Operator
/// Console user administration, borrowing caller-owned [`HostedApps`] without stack copies, and
/// delegating hardware power transitions to [`MachinePower`] (strictly 5 cohesive attributes).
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

    /// Returns `true` when running as a volatile RAM Live-Demo session.
    #[must_use]
    pub const fn is_live_demo(&self) -> bool {
        matches!(self.env.mode, SessionMode::LiveDemo)
    }

    /// Current [`RealmGateStatus`] when locked, or `None` while an active session is running.
    #[must_use]
    pub const fn gate_status(&self) -> Option<RealmGateStatus> {
        match &self.phase {
            SessionPhase::Locked(gate) => Some(gate.status()),
            SessionPhase::Active { .. } => None,
        }
    }

    /// Currently highlighted user label on the Login Screen, or `None` when unlocked.
    #[must_use]
    pub fn gate_user_label(&self) -> Option<&str> {
        match &self.phase {
            SessionPhase::Locked(gate) => Some(gate.selected_user_label()),
            SessionPhase::Active { .. } => None,
        }
    }

    /// Active signed-in [`UserId`], or `None` when locked behind [`RealmGate`].
    #[must_use]
    pub const fn active_user(&self) -> Option<UserId> {
        match &self.phase {
            SessionPhase::Active { user_session, .. } => Some(user_session.user()),
            SessionPhase::Locked(_) => None,
        }
    }

    /// Persistent multi-user [`AccountRegistry`].
    #[must_use]
    pub const fn accounts(&self) -> &AccountRegistry {
        &self.env.realm.accounts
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

    fn sync_operator_users(&mut self, active: UserId) {
        let live_demo = self.is_live_demo();
        self.apps
            .sync_operator_users(OperatorUserList::from_registry(
                &self.env.realm.accounts,
                Some(active),
                live_demo,
            ));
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

    /// Boots directly into the real multi-user Login Screen ([`SessionPhase::Locked`]) backed by
    /// persistent encrypted [`PersistentRealmVault`] storage — zero auto-login and zero unlocked
    /// realm keys.
    #[must_use]
    pub fn locked(
        mounted: MountedDesktop<'a>,
        power: P,
        authority: A,
        accounts: AccountRegistry,
        vault: &'a RefCell<dyn PersistentRealmVault + 'a>,
    ) -> Self {
        let mut apps =
            HostedApps::declarative_default(mounted.host, mounted.settings, mounted.body_search);
        apps.reset_session();
        let visual = mounted.settings.get().visual();
        let env = DesktopEnvironment::new(accounts, vault, mounted.clock, mounted.settings);
        let gate = env.make_locked_gate(visual);
        Self::from_parts(SessionPhase::Locked(gate), apps, authority, power, env)
    }

    fn start_welcome(
        mounted: MountedDesktop<'a>,
        power: P,
        authority: A,
        env: DesktopEnvironment<'a>,
        session: UserSession,
        welcome: WelcomeNote<'_>,
    ) -> Self {
        let mut apps =
            HostedApps::declarative_default(mounted.host, mounted.settings, mounted.body_search);
        apps.reset_session();
        let _ = apps.reload_archive();
        let desktop = DesktopSession::welcome_note(
            env.settings,
            &mut apps,
            welcome.title(),
            welcome.detail(),
            welcome.body(),
        );
        let active = session.user();
        let mut gated = Self::from_parts(
            SessionPhase::Active {
                user_session: session,
                desktop,
            },
            apps,
            authority,
            power,
            env,
        );
        gated.sync_operator_users(active);
        gated
    }

    /// Enters the newly provisioned Device Owner session strictly after First-Boot Setup formats
    /// persistent storage and unlocks the Owner's encrypted realm.
    #[must_use]
    pub fn unlocked_owner_welcome(
        mounted: MountedDesktop<'a>,
        power: P,
        authority: A,
        accounts: AccountRegistry,
        vault: &'a RefCell<dyn PersistentRealmVault + 'a>,
        owner_session: UserSession,
        welcome: WelcomeNote<'_>,
    ) -> Self {
        let env = DesktopEnvironment::new(accounts, vault, mounted.clock, mounted.settings);
        Self::start_welcome(mounted, power, authority, env, owner_session, welcome)
    }

    /// Enters a volatile RAM-only Live-Demo session directly on the desktop (zero writes to
    /// persistent disk). Selecting Log Out (`Alt+P`) locks the volatile realm and opens the real
    /// [`RealmGate`] Lockscreen with a visible default-password hint (`demo`) so users can explore
    /// locking, signing back in, and multi-user switching without ever restarting.
    #[must_use]
    pub fn live_demo_welcome(
        mounted: MountedDesktop<'a>,
        power: P,
        authority: A,
        accounts: AccountRegistry,
        vault: &'a RefCell<dyn PersistentRealmVault + 'a>,
        demo_session: UserSession,
        welcome: WelcomeNote<'_>,
    ) -> Self {
        let env = DesktopEnvironment::live_demo(accounts, vault, mounted.clock, mounted.settings);
        Self::start_welcome(mounted, power, authority, env, demo_session, welcome)
    }

    /// Enters an unlocked session with seeded sample workspace tasks (for deterministic compositor
    /// layout & navigation verification).
    #[must_use]
    pub fn unlocked_seeded(
        mounted: MountedDesktop<'a>,
        power: P,
        authority: A,
        accounts: AccountRegistry,
        vault: &'a RefCell<dyn PersistentRealmVault + 'a>,
        user_session: UserSession,
    ) -> Self {
        let mut apps =
            HostedApps::declarative_default(mounted.host, mounted.settings, mounted.body_search);
        apps.reset_session();
        let _ = apps.reload_archive();
        let env = DesktopEnvironment::new(accounts, vault, mounted.clock, mounted.settings);
        let desktop = DesktopSession::seeded(env.settings);
        let active = user_session.user();
        let mut gated = Self::from_parts(
            SessionPhase::Active {
                user_session,
                desktop,
            },
            apps,
            authority,
            power,
            env,
        );
        gated.sync_operator_users(active);
        gated
    }

    fn process_operator_requests(&mut self, active_user: UserId) {
        if !self.apps.is_operator_open() {
            self.env.realm.lock_operator(&mut self.authority);
            return;
        }
        let Some(request) = self.apps.take_pending_operator_request() else {
            return;
        };
        match request {
            OperatorRequest::Unlock(owner_passphrase) => {
                let res = self
                    .env
                    .realm
                    .unlock_operator(&mut self.authority, owner_passphrase);
                if res.is_ok() {
                    self.sync_operator_users(active_user);
                }
                self.apps.apply_operator_unlock(res);
            }
            OperatorRequest::Lock => {
                self.env.realm.lock_operator(&mut self.authority);
                self.apps.lock_operator_ui();
            }
            OperatorRequest::CreateUser { name, passphrase } => {
                match self
                    .env
                    .realm
                    .create_user(&mut self.authority, name, passphrase)
                {
                    Ok(notice) => {
                        let created = notice == OperatorNotice::UserCreated;
                        if created {
                            self.sync_operator_users(active_user);
                        }
                        self.apps.apply_operator_notice(notice, created);
                    }
                    Err(()) => self.apps.lock_operator_ui(),
                }
            }
            OperatorRequest::DeleteUser(target_user) => {
                match self
                    .env
                    .realm
                    .delete_user(&mut self.authority, active_user, target_user)
                {
                    Ok(notice) => {
                        self.sync_operator_users(active_user);
                        self.apps.apply_operator_notice(notice, false);
                    }
                    Err(()) => self.apps.lock_operator_ui(),
                }
            }
        }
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
                GateOutcome::Unlocked {
                    session: user_session,
                    realm_key,
                } => {
                    self.apps.reset_session();
                    let unlock_ok = self
                        .env
                        .realm
                        .vault
                        .borrow_mut()
                        .unlock_realm(user_session.realm(), realm_key)
                        .is_ok();
                    if !unlock_ok {
                        let _ = self.authority.logout(user_session);
                        return true;
                    }
                    let _ = self.apps.reload_archive();
                    let active = user_session.user();
                    self.phase = SessionPhase::Active {
                        user_session,
                        desktop: DesktopSession::clean(self.env.settings),
                    };
                    self.sync_operator_users(active);
                    true
                }
            },
            SessionPhase::Active {
                user_session,
                desktop,
            } => {
                let active_user = user_session.user();
                match desktop.apply(event, screen, &mut self.apps) {
                    DesktopOutcome::Unchanged => false,
                    DesktopOutcome::Changed => {
                        self.process_operator_requests(active_user);
                        true
                    }
                    DesktopOutcome::Power(transition) => {
                        self.env.realm.lock_operator(&mut self.authority);
                        self.env.realm.vault.borrow_mut().lock_active_realm();
                        let _ = self.power.transition(transition);
                        true
                    }
                    DesktopOutcome::LogOut => {
                        self.env.realm.lock_operator(&mut self.authority);
                        let visual = self.env.settings.get().visual();
                        self.apps.reset_session();
                        self.env.realm.vault.borrow_mut().lock_active_realm();
                        self.apps.clear_cached_archive();
                        let next_gate = self.env.make_locked_gate(visual);
                        let previous =
                            core::mem::replace(&mut self.phase, SessionPhase::Locked(next_gate));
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
            SessionPhase::Locked(gate) => gate.render_into(fb, self.env.mode),
            SessionPhase::Active { desktop, .. } => {
                desktop.render_into_with_apps(fb, telemetry, &self.apps)
            }
        }
    }
}
