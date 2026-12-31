//! Interactive shell REPL ([`InteractiveShell`]) and capability-confined realm environment
//! ([`RealmShellEnv`]) combining `badger-loader` (`AppLaunch` + `ElfSource`), `badger-privacy`
//! (`UserSession` + `FrozenSettingsSnapshot`), and decorated [`ShellCommand`]s.

use core::fmt::Write as _;

use badger_loader::{AppLaunch, ElfSource, InstanceId, LaunchRequest, LoadedApp};
use badger_privacy::{FrozenSettingsSnapshot, UserId, UserSession};
use badger_storage::{AppId, RealmId};

use crate::command::{
    AppsCommand, AuditedCommand, CommandLine, EchoCommand, ExitCommand, HelpCommand, KillCommand,
    PsCommand, RateLimitedCommand, RingShellLog, RunCommand, SessionGuardedCommand,
    SettingsCommand, ShellAuditSink, ShellCommand, ShellEnv, ShellFault, StackLine,
    SudoRefusalCommand, WhoamiCommand, DEFAULT_SHELL_AUDIT_CAP,
};
use crate::terminal::{Terminal, DEFAULT_LINE_WIDTH};

/// Default ELF staging buffer capacity (4 KiB) used by [`RealmShellEnv`].
pub const DEFAULT_ELF_STAGING_BYTES: usize = 4096;

/// Maximum human-readable application aliases mapped by [`RealmShellEnv`].
pub const MAX_APP_ALIASES: usize = 8;

/// Capability-confined [`ShellEnv`] backed by an unprivileged [`UserSession`], an [`ElfSource`],
/// an [`AppLaunch`], and an immutable [`FrozenSettingsSnapshot`].
pub struct RealmShellEnv<S, L, const STAGING: usize = DEFAULT_ELF_STAGING_BYTES> {
    session: Option<UserSession>,
    source: S,
    loader: L,
    settings: FrozenSettingsSnapshot,
    aliases: [Option<(&'static str, AppId)>; MAX_APP_ALIASES],
    exiting: bool,
    staging: [u8; STAGING],
}

impl<S, L, const STAGING: usize> RealmShellEnv<S, L, STAGING> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        session: Option<UserSession>,
        source: S,
        loader: L,
        settings: FrozenSettingsSnapshot,
    ) -> Self {
        Self {
            session,
            source,
            loader,
            settings,
            aliases: [None; MAX_APP_ALIASES],
            exiting: false,
            staging: [0u8; STAGING],
        }
    }

    /// Registers a friendly name alias (e.g. `"demo-calc"`) mapping to `app`.
    pub fn register_alias(&mut self, alias: &'static str, app: AppId) -> bool {
        for slot in &mut self.aliases {
            if slot.is_some_and(|(name, _)| name == alias) {
                *slot = Some((alias, app));
                return true;
            }
        }
        if let Some(free) = self.aliases.iter_mut().find(|s| s.is_none()) {
            *free = Some((alias, app));
            true
        } else {
            false
        }
    }

    /// Borrows the underlying [`ElfSource`].
    #[must_use]
    pub const fn source(&self) -> &S {
        &self.source
    }

    /// Borrows the underlying [`AppLaunch`].
    #[must_use]
    pub const fn loader(&self) -> &L {
        &self.loader
    }

    /// Mutably borrows the underlying [`AppLaunch`].
    pub fn loader_mut(&mut self) -> &mut L {
        &mut self.loader
    }
}

impl<S: ElfSource, L: AppLaunch, const STAGING: usize> ShellEnv for RealmShellEnv<S, L, STAGING> {
    fn active_identity(&self) -> Option<(UserId, RealmId)> {
        self.session.as_ref().map(|s| (s.user(), s.realm()))
    }

    fn resolve_app(&self, token: &str) -> Option<AppId> {
        if let Some(app) =
            self.aliases
                .iter()
                .flatten()
                .find_map(|&(name, id)| if name == token { Some(id) } else { None })
        {
            return Some(app);
        }
        token.parse::<u32>().ok().and_then(AppId::new)
    }

    fn list_installed_apps(&self, out: &mut [Option<AppId>]) -> usize {
        self.source.list_apps(out)
    }

    fn launch_app(&mut self, app: AppId) -> Result<LoadedApp, ShellFault> {
        let (_, realm) = self.active_identity().ok_or(ShellFault::NoActiveSession)?;
        let len = self.source.fetch_elf(app, &mut self.staging)?;
        let outcome = self
            .loader
            .load(LaunchRequest::new(realm, app), &self.staging[..len]);
        self.staging[..len].fill(0);
        Ok(outcome?)
    }

    fn list_running(&self, out: &mut [Option<LoadedApp>]) -> usize {
        let Some((_, realm)) = self.active_identity() else {
            return 0;
        };
        let mut all = [None; 16];
        let total = self.loader.list_instances(&mut all);
        let mut written = 0usize;
        for loaded in all[..total].iter().flatten() {
            if loaded.realm() == realm {
                if written >= out.len() {
                    break;
                }
                out[written] = Some(*loaded);
                written += 1;
            }
        }
        written
    }

    fn kill_instance(&mut self, id: InstanceId) -> Result<(), ShellFault> {
        let (_, realm) = self.active_identity().ok_or(ShellFault::NoActiveSession)?;
        // Enforce realm confinement: a user can only unload instances belonging to their own realm.
        if let Some(inst) = self.loader.instance(id) {
            if inst.realm() != realm {
                return Err(ShellFault::NoActiveSession);
            }
        }
        self.loader.unload(id)?;
        Ok(())
    }

    fn settings_snapshot(&self) -> FrozenSettingsSnapshot {
        self.settings
    }

    fn request_exit(&mut self) {
        self.exiting = true;
    }

    fn is_exiting(&self) -> bool {
        self.exiting
    }
}

/// Interactive capability-confined shell driving a [`Terminal`] and [`ShellEnv`] through
/// decorated built-in [`ShellCommand`]s.
pub struct InteractiveShell<E, T, A = RingShellLog<DEFAULT_SHELL_AUDIT_CAP>> {
    env: E,
    terminal: T,
    audit: A,
    run_cmd: SessionGuardedCommand<RateLimitedCommand<RunCommand>>,
    steps: u64,
}

impl<E, T> InteractiveShell<E, T, RingShellLog<DEFAULT_SHELL_AUDIT_CAP>> {
    /// Secondary constructor wiring a default [`RingShellLog`] audit trail and a generous
    /// per-session `run` rate limit (`64` launches).
    #[must_use]
    pub const fn new(env: E, terminal: T) -> Self {
        Self::with_audit(env, terminal, RingShellLog::new(), 64)
    }
}

impl<E, T, A> InteractiveShell<E, T, A> {
    /// Code-free primary constructor accepting an explicit [`ShellAuditSink`] and `run` budget.
    #[must_use]
    pub const fn with_audit(env: E, terminal: T, audit: A, run_budget: usize) -> Self {
        Self {
            env,
            terminal,
            audit,
            run_cmd: SessionGuardedCommand::new(RateLimitedCommand::new(RunCommand, run_budget)),
            steps: 0,
        }
    }

    /// Borrows the underlying [`ShellEnv`].
    #[must_use]
    pub const fn env(&self) -> &E {
        &self.env
    }

    /// Borrows the underlying [`Terminal`].
    #[must_use]
    pub const fn terminal(&self) -> &T {
        &self.terminal
    }

    /// Borrows the [`ShellAuditSink`].
    #[must_use]
    pub const fn audit(&self) -> &A {
        &self.audit
    }

    /// Total command lines processed so far.
    #[must_use]
    pub const fn steps(&self) -> u64 {
        self.steps
    }
}

/// Internal forwarding sink adapter so [`AuditedCommand`] writes into `InteractiveShell`'s audit log.
struct SinkRef<'a, A>(&'a mut A);

impl<A: ShellAuditSink> ShellAuditSink for SinkRef<'_, A> {
    fn record(&mut self, event: crate::command::ShellAuditEvent) {
        self.0.record(event);
    }
}

impl<E: ShellEnv, T: Terminal, A: ShellAuditSink> InteractiveShell<E, T, A> {
    /// Processes a single line from the terminal. Returns `Ok(true)` if the shell should continue,
    /// or `Ok(false)` on EOF or after `exit`.
    pub fn step(&mut self) -> Result<bool, ShellFault> {
        if self.env.is_exiting() {
            return Ok(false);
        }

        let mut line_buf = [0u8; DEFAULT_LINE_WIDTH];
        let Some(raw_line) = self.terminal.read_line(&mut line_buf)? else {
            return Ok(false);
        };

        self.steps = self.steps.wrapping_add(1);
        let parsed = match CommandLine::parse(raw_line) {
            Ok(Some(cmd)) => cmd,
            Ok(None) => return Ok(true),
            Err(fault) => {
                self.report_fault(fault)?;
                return Ok(true);
            }
        };

        let result = self.dispatch(parsed);
        if let Err(fault) = result {
            self.report_fault(fault)?;
        }

        Ok(!self.env.is_exiting())
    }

    /// Runs the interactive REPL until EOF or `exit`, returning the number of lines processed.
    pub fn run_until_exit(&mut self) -> Result<u64, ShellFault> {
        while self.step()? {}
        Ok(self.steps)
    }

    fn dispatch(&mut self, line: CommandLine<'_>) -> Result<(), ShellFault> {
        let args = line.args();
        let sink = SinkRef(&mut self.audit);
        match line.verb() {
            "help" => AuditedCommand::new(HelpCommand, sink).execute(
                args,
                &mut self.env,
                &mut self.terminal,
            ),
            "whoami" => AuditedCommand::new(SessionGuardedCommand::new(WhoamiCommand), sink)
                .execute(args, &mut self.env, &mut self.terminal),
            "apps" => AuditedCommand::new(SessionGuardedCommand::new(AppsCommand), sink).execute(
                args,
                &mut self.env,
                &mut self.terminal,
            ),
            "run" => {
                let mut cmd = AuditedCommand::new(&mut self.run_cmd, sink);
                cmd.execute(args, &mut self.env, &mut self.terminal)
            }
            "ps" => AuditedCommand::new(SessionGuardedCommand::new(PsCommand), sink).execute(
                args,
                &mut self.env,
                &mut self.terminal,
            ),
            "kill" => AuditedCommand::new(SessionGuardedCommand::new(KillCommand), sink).execute(
                args,
                &mut self.env,
                &mut self.terminal,
            ),
            "settings" => AuditedCommand::new(SessionGuardedCommand::new(SettingsCommand), sink)
                .execute(args, &mut self.env, &mut self.terminal),
            "echo" => AuditedCommand::new(EchoCommand, sink).execute(
                args,
                &mut self.env,
                &mut self.terminal,
            ),
            "sudo" => AuditedCommand::new(SudoRefusalCommand, sink).execute(
                args,
                &mut self.env,
                &mut self.terminal,
            ),
            "exit" => AuditedCommand::new(ExitCommand, sink).execute(
                args,
                &mut self.env,
                &mut self.terminal,
            ),
            _ => Err(ShellFault::UnknownCommand),
        }
    }

    fn report_fault(&mut self, fault: ShellFault) -> Result<(), ShellFault> {
        let mut msg = StackLine::<DEFAULT_LINE_WIDTH>::new();
        let _ = write!(msg, "error: {fault}");
        self.terminal.write_line(msg.as_str())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{BufferedTerminal, PromptedTerminal, TranscriptTerminal};
    use badger_abi::{CapSlot, ChannelHandle, FrozenPage};
    use badger_loader::{
        DynamicAppLaunch, FakeElfSource, FakePageCanvas, PieOnlyLaunch, SlidingAslrBias,
        SyntheticElf,
    };
    use badger_privacy::{
        OperatorConsole, SecureAttentionKey, SessionAuthority, SettingsCatalog, SettingsVault,
    };

    #[test]
    fn interactive_shell_runs_full_capability_confined_session_and_rejects_sudo() {
        // 1. Authenticate an unprivileged user session via badger-privacy
        let owner = UserId::new(1).expect("owner");
        let owner_realm = RealmId::new(1).expect("owner realm");
        let alice = UserId::new(2).expect("alice");
        let alice_realm = RealmId::new(2).expect("alice realm");

        let mut console = OperatorConsole::<4, 4>::bootstrap(
            0x7001,
            owner,
            owner_realm,
            b"owner-secret",
            badger_storage::QuotaLimit::new(4096, 32),
        )
        .expect("operator console");
        let mut sak = SecureAttentionKey::new(0x7001);
        let admin = console
            .enter_operator_console(sak.press(), b"owner-secret")
            .expect("owner auth");
        console
            .create_user(
                &admin,
                alice,
                alice_realm,
                b"alice-secret",
                badger_storage::QuotaLimit::new(4096, 32),
            )
            .expect("register alice");
        console.exit_operator_console(admin).expect("exit operator");
        let session = console
            .login_user(alice, b"alice-secret", ChannelHandle::new(CapSlot::new(10)))
            .expect("alice login");

        // 2. Populate FakeElfSource with a valid AArch64 PIE app
        let calc = AppId::new(100).expect("app id");
        let mut elf = [0u8; 0x600];
        let len = SyntheticElf::aarch64_pie(0x1200)
            .write_into(&mut elf)
            .expect("pie");
        let mut source = FakeElfSource::<4, 0x600>::new();
        source.insert(calc, &elf[..len]).expect("insert");

        // 3. Stack PIE-only dynamic loader
        let loader = PieOnlyLaunch::new(DynamicAppLaunch::<_, _, 4>::new(
            SlidingAslrBias::default_user_window(99),
            FakePageCanvas::<16>::new(),
        ));
        let settings =
            SettingsVault::<4>::new(0x7001, FrozenPage::new(CapSlot::new(20))).snapshot();
        let mut env = RealmShellEnv::<_, _, 0x600>::new(Some(session), source, loader, settings);
        assert!(env.register_alias("demo-calc", calc));

        // 4. Script interactive session through PromptedTerminal + TranscriptTerminal
        let mut raw_term = BufferedTerminal::<32, 128>::new();
        for cmd in [
            "whoami",
            "apps",
            "run demo-calc",
            "ps",
            "sudo rm -rf /",
            "settings",
            "kill 1",
            "ps",
            "exit",
        ] {
            raw_term.push_input(cmd).expect("push");
        }
        let term = TranscriptTerminal::<_, 32, 128>::new(PromptedTerminal::new(
            raw_term,
            "badger[realm:2]> ",
        ));

        let mut shell = InteractiveShell::new(env, term);
        let steps = shell.run_until_exit().expect("run");
        assert_eq!(steps, 9);
        assert!(shell.env().is_exiting());
        assert_eq!(shell.env().loader().active_count(), 0);

        // Verify transcript lines
        let t = shell.terminal();
        assert_eq!(t.line(0), Some("user=2 realm=2 (unprivileged)"));
        assert_eq!(t.line(1), Some("bundle: app#100"));
        assert!(t.line(2).unwrap().starts_with("launched app#100 as inst#1"));
        assert!(t.line(3).unwrap().starts_with("inst#1 app=app#100"));
        assert!(t.line(4).unwrap().contains("sudo does not exist"));
        assert!(t.line(5).unwrap().starts_with("settings(ro) rev=1"));
        assert_eq!(t.line(6), Some("unloaded inst#1"));
        assert_eq!(t.line(7), Some("no running apps"));
        assert_eq!(t.line(8), Some("session closed"));

        // Every command invocation was audited
        assert_eq!(shell.audit().len(), 9);
        assert!(!shell.audit().get(4).unwrap().succeeded()); // sudo denied
    }

    #[test]
    fn session_guard_rate_limit_and_cross_realm_isolation_are_enforced() {
        let calc = AppId::new(100).expect("app id");
        let mut elf = [0u8; 0x600];
        let len = SyntheticElf::aarch64_pie(0x1200)
            .write_into(&mut elf)
            .expect("pie");

        // 1. Unauthenticated shell (session = None) denies guarded commands without ambient authority
        let mut source_unauth = FakeElfSource::<4, 0x600>::new();
        source_unauth.insert(calc, &elf[..len]).expect("insert");
        let loader_unauth = PieOnlyLaunch::new(DynamicAppLaunch::<_, _, 4>::new(
            SlidingAslrBias::default_user_window(11),
            FakePageCanvas::<8>::new(),
        ));
        let settings =
            SettingsVault::<4>::new(0x7002, FrozenPage::new(CapSlot::new(21))).snapshot();
        let env_unauth =
            RealmShellEnv::<_, _, 0x600>::new(None, source_unauth, loader_unauth, settings);
        let mut term_unauth = BufferedTerminal::<8, 128>::new();
        term_unauth.push_input("whoami").expect("push");
        term_unauth.push_input("run 100").expect("push");
        term_unauth.push_input("exit").expect("push");
        let mut shell_unauth =
            InteractiveShell::with_audit(env_unauth, term_unauth, RingShellLog::<8>::new(), 1);
        shell_unauth.run_until_exit().expect("run");
        assert!(shell_unauth
            .terminal()
            .output_line(0)
            .unwrap()
            .contains("no active user session"));
        assert!(shell_unauth
            .terminal()
            .output_line(1)
            .unwrap()
            .contains("no active user session"));

        // 2. Authenticated shell with run_budget=1 enforces RateLimitedCommand and hides foreign-realm apps
        let owner = UserId::new(1).expect("owner");
        let owner_realm = RealmId::new(1).expect("owner realm");
        let alice = UserId::new(2).expect("alice");
        let alice_realm = RealmId::new(2).expect("alice realm");
        let bob_realm = RealmId::new(3).expect("bob realm");
        let mut console = OperatorConsole::<4, 4>::bootstrap(
            0x7003,
            owner,
            owner_realm,
            b"owner-secret",
            badger_storage::QuotaLimit::new(4096, 32),
        )
        .expect("op");
        let mut sak = SecureAttentionKey::new(0x7003);
        let admin = console
            .enter_operator_console(sak.press(), b"owner-secret")
            .expect("admin");
        console
            .create_user(
                &admin,
                alice,
                alice_realm,
                b"alice-secret",
                badger_storage::QuotaLimit::new(4096, 32),
            )
            .expect("alice");
        console.exit_operator_console(admin).expect("exit");
        let session = console
            .login_user(alice, b"alice-secret", ChannelHandle::new(CapSlot::new(12)))
            .expect("login");

        let mut source = FakeElfSource::<4, 0x600>::new();
        source.insert(calc, &elf[..len]).expect("insert");
        let mut loader = PieOnlyLaunch::new(DynamicAppLaunch::<_, _, 4>::new(
            SlidingAslrBias::default_user_window(22),
            FakePageCanvas::<16>::new(),
        ));
        // Preload a foreign instance belonging to Bob's realm (inst#1)
        loader
            .load(LaunchRequest::new(bob_realm, calc), &elf[..len])
            .expect("bob load");

        let env = RealmShellEnv::<_, _, 0x600>::new(Some(session), source, loader, settings);
        let mut term = BufferedTerminal::<16, 128>::new();
        for cmd in ["ps", "kill 1", "run 100", "run 100", "exit"] {
            term.push_input(cmd).expect("push");
        }
        let mut shell = InteractiveShell::with_audit(env, term, RingShellLog::<16>::new(), 1);
        shell.run_until_exit().expect("run");

        // Bob's inst#1 is invisible to Alice's `ps` and protected from Alice's `kill 1`
        assert_eq!(shell.terminal().output_line(0), Some("no running apps"));
        assert!(shell
            .terminal()
            .output_line(1)
            .unwrap()
            .contains("no active user session"));
        // First `run 100` succeeds (inst#2), second hits RateLimitedCommand budget!
        assert!(shell
            .terminal()
            .output_line(2)
            .unwrap()
            .starts_with("launched app#100 as inst#2"));
        assert!(shell
            .terminal()
            .output_line(3)
            .unwrap()
            .contains("rate limit exceeded"));
    }
}
