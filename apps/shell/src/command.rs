//! Zero-heap shell command parser ([`CommandLine`]), polymorphic command contract
//! ([`ShellCommand`]), built-in capability-confined commands, and composable Elegant Objects
//! decorators ([`AuditedCommand`], [`SessionGuardedCommand`], [`RateLimitedCommand`]).

use core::fmt::{self, Write as _};

use badger_loader::{InstanceId, LoadedApp, LoaderFault, SourceFault};
use badger_privacy::{FrozenSettingsSnapshot, UserId};
use badger_storage::{AppId, RealmId};

use crate::terminal::{LineWriter, TerminalFault};

/// Maximum arguments accepted after the command verb on a single [`CommandLine`].
pub const MAX_COMMAND_ARGS: usize = 8;

/// Default capacity of [`RingShellLog`].
pub const DEFAULT_SHELL_AUDIT_CAP: usize = 64;

/// Typed failure produced when parsing or executing a shell command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellFault {
    /// Input contained an unterminated double quote.
    UnterminatedQuote,
    /// Input exceeded [`MAX_COMMAND_ARGS`] arguments.
    TooManyArguments,
    /// Command required a missing or invalid argument.
    InvalidArguments,
    /// Command is not recognized by the shell.
    UnknownCommand,
    /// Command requires an active unprivileged user session.
    NoActiveSession,
    /// User attempted `sudo` or privilege escalation (forbidden by design).
    SudoForbidden,
    /// Command exceeded [`RateLimitedCommand`]'s per-session budget.
    RateLimitExceeded,
    /// Dynamic ELF loader returned a fault while launching or unloading an app.
    Loader(LoaderFault),
    /// ELF source returned a fault while fetching a bundle binary.
    Source(SourceFault),
    /// Terminal I/O failed while writing command output.
    Terminal(TerminalFault),
}

impl From<LoaderFault> for ShellFault {
    fn from(fault: LoaderFault) -> Self {
        Self::Loader(fault)
    }
}

impl From<SourceFault> for ShellFault {
    fn from(fault: SourceFault) -> Self {
        Self::Source(fault)
    }
}

impl From<TerminalFault> for ShellFault {
    fn from(fault: TerminalFault) -> Self {
        Self::Terminal(fault)
    }
}

impl fmt::Display for ShellFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnterminatedQuote => f.write_str("unterminated double quote"),
            Self::TooManyArguments => f.write_str("too many command arguments"),
            Self::InvalidArguments => f.write_str("invalid or missing command arguments"),
            Self::UnknownCommand => f.write_str("unknown command (type 'help')"),
            Self::NoActiveSession => f.write_str("denied: no active user session"),
            Self::SudoForbidden => f.write_str(
                "badger: sudo does not exist -- use Trusted Path (Secure Attention Key)",
            ),
            Self::RateLimitExceeded => f.write_str("denied: command rate limit exceeded"),
            Self::Loader(l) => write!(f, "loader error: {l}"),
            Self::Source(s) => write!(f, "source error: {s}"),
            Self::Terminal(t) => write!(f, "terminal error: {t}"),
        }
    }
}

/// Immutable, zero-heap parsed shell command line (`verb` + up to [`MAX_COMMAND_ARGS`] slices).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandLine<'a> {
    verb: &'a str,
    args: [&'a str; MAX_COMMAND_ARGS],
    arg_count: usize,
}

impl<'a> CommandLine<'a> {
    /// Parses `input` into a [`CommandLine`], returning `Ok(None)` for blank/whitespace-only lines.
    pub fn parse(input: &'a str) -> Result<Option<Self>, ShellFault> {
        let bytes = input.as_bytes();
        let mut idx = 0usize;
        let mut verb: Option<&'a str> = None;
        let mut args = [""; MAX_COMMAND_ARGS];
        let mut arg_count = 0usize;

        while idx < bytes.len() {
            while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }
            if idx >= bytes.len() {
                break;
            }

            let token = if bytes[idx] == b'"' {
                idx += 1;
                let start = idx;
                while idx < bytes.len() && bytes[idx] != b'"' {
                    idx += 1;
                }
                if idx >= bytes.len() {
                    return Err(ShellFault::UnterminatedQuote);
                }
                let slice = &input[start..idx];
                idx += 1;
                slice
            } else {
                let start = idx;
                while idx < bytes.len() && !bytes[idx].is_ascii_whitespace() {
                    idx += 1;
                }
                &input[start..idx]
            };

            if verb.is_none() {
                verb = Some(token);
            } else {
                if arg_count >= MAX_COMMAND_ARGS {
                    return Err(ShellFault::TooManyArguments);
                }
                args[arg_count] = token;
                arg_count += 1;
            }
        }

        Ok(verb.map(|v| Self {
            verb: v,
            args,
            arg_count,
        }))
    }

    /// Leading command verb (e.g. `"run"`, `"ps"`, `"whoami"`).
    #[must_use]
    pub const fn verb(&self) -> &'a str {
        self.verb
    }

    /// Argument slice following the verb.
    #[must_use]
    pub fn args(&self) -> &[&'a str] {
        &self.args[..self.arg_count]
    }
}

/// Capability-confined execution environment exposed to [`ShellCommand`]s.
/// Contains zero ambient filesystem paths or root escalation primitives.
pub trait ShellEnv {
    /// Returns `(UserId, RealmId)` when an unprivileged user session is active.
    fn active_identity(&self) -> Option<(UserId, RealmId)>;

    /// Resolves a user-supplied token (either a numeric `AppId` or a registered alias like `"demo-calc"`)
    /// into an [`AppId`].
    fn resolve_app(&self, token: &str) -> Option<AppId> {
        token.parse::<u32>().ok().and_then(AppId::new)
    }

    /// Lists installed applications visible in the active realm.
    fn list_installed_apps(&self, out: &mut [Option<AppId>]) -> usize;

    /// Dynamically loads and launches `app` from the realm's immutable `bundle/` source.
    fn launch_app(&mut self, app: AppId) -> Result<LoadedApp, ShellFault>;

    /// Lists currently running dynamically loaded application instances.
    fn list_running(&self, out: &mut [Option<LoadedApp>]) -> usize;

    /// Unloads / terminates a running application instance by [`InstanceId`].
    fn kill_instance(&mut self, id: InstanceId) -> Result<(), ShellFault>;

    /// Reads the current immutable, read-only System Settings snapshot.
    fn settings_snapshot(&self) -> FrozenSettingsSnapshot;

    /// Signals the interactive shell REPL to exit cleanly.
    fn request_exit(&mut self);

    /// Whether exit has been requested.
    fn is_exiting(&self) -> bool;
}

/// Polymorphic shell command contract.
pub trait ShellCommand<E: ShellEnv> {
    /// Primary verb invoking this command (e.g. `"run"`).
    fn name(&self) -> &'static str;

    /// Short one-line description shown by `help`.
    fn summary(&self) -> &'static str;

    /// Executes the command with `args` against `env`, writing output lines to `out`.
    fn execute(
        &mut self,
        args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault>;
}

impl<E: ShellEnv, C: ShellCommand<E> + ?Sized> ShellCommand<E> for &mut C {
    fn name(&self) -> &'static str {
        (**self).name()
    }

    fn summary(&self) -> &'static str {
        (**self).summary()
    }

    fn execute(
        &mut self,
        args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        (**self).execute(args, env, out)
    }
}

/// Immutable audit record emitted by [`AuditedCommand`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellAuditEvent {
    command: &'static str,
    arg_count: usize,
    succeeded: bool,
}

impl ShellAuditEvent {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(command: &'static str, arg_count: usize, succeeded: bool) -> Self {
        Self {
            command,
            arg_count,
            succeeded,
        }
    }

    /// Name of the invoked command.
    #[must_use]
    pub const fn command(&self) -> &'static str {
        self.command
    }

    /// Number of arguments supplied.
    #[must_use]
    pub const fn arg_count(&self) -> usize {
        self.arg_count
    }

    /// Whether the command completed with `Ok(())`.
    #[must_use]
    pub const fn succeeded(&self) -> bool {
        self.succeeded
    }
}

/// Sink contract receiving [`ShellAuditEvent`]s from [`AuditedCommand`].
pub trait ShellAuditSink {
    /// Appends one [`ShellAuditEvent`].
    fn record(&mut self, event: ShellAuditEvent);
}

/// Zero-heap ring buffer implementing [`ShellAuditSink`].
#[derive(Debug)]
pub struct RingShellLog<const N: usize = DEFAULT_SHELL_AUDIT_CAP> {
    entries: [Option<ShellAuditEvent>; N],
    head: usize,
    len: usize,
}

impl<const N: usize> RingShellLog<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            head: 0,
            len: 0,
        }
    }

    /// Number of retained entries (`<= N`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the log is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Reads the `index`-th retained entry in FIFO order.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<ShellAuditEvent> {
        if index >= self.len || N == 0 {
            return None;
        }
        let start = (self.head + N - self.len) % N;
        self.entries[(start + index) % N]
    }
}

impl<const N: usize> Default for RingShellLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ShellAuditSink for RingShellLog<N> {
    fn record(&mut self, event: ShellAuditEvent) {
        if N == 0 {
            return;
        }
        self.entries[self.head] = Some(event);
        self.head = (self.head + 1) % N;
        if self.len < N {
            self.len += 1;
        }
    }
}

/// Decorator enforcing that a [`ShellCommand`] only executes when an active user session exists.
pub struct SessionGuardedCommand<C> {
    origin: C,
}

impl<C> SessionGuardedCommand<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<E: ShellEnv, C: ShellCommand<E>> ShellCommand<E> for SessionGuardedCommand<C> {
    fn name(&self) -> &'static str {
        self.origin.name()
    }

    fn summary(&self) -> &'static str {
        self.origin.summary()
    }

    fn execute(
        &mut self,
        args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        if env.active_identity().is_none() {
            return Err(ShellFault::NoActiveSession);
        }
        self.origin.execute(args, env, out)
    }
}

/// Decorator bounding how many times a [`ShellCommand`] can be invoked in a session.
pub struct RateLimitedCommand<C> {
    origin: C,
    remaining: usize,
}

impl<C> RateLimitedCommand<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, max_invocations: usize) -> Self {
        Self {
            origin,
            remaining: max_invocations,
        }
    }

    /// Remaining invocation budget.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.remaining
    }
}

impl<E: ShellEnv, C: ShellCommand<E>> ShellCommand<E> for RateLimitedCommand<C> {
    fn name(&self) -> &'static str {
        self.origin.name()
    }

    fn summary(&self) -> &'static str {
        self.origin.summary()
    }

    fn execute(
        &mut self,
        args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        if self.remaining == 0 {
            return Err(ShellFault::RateLimitExceeded);
        }
        self.remaining -= 1;
        self.origin.execute(args, env, out)
    }
}

/// Decorator recording every invocation of a [`ShellCommand`] into a [`ShellAuditSink`].
pub struct AuditedCommand<C, S> {
    origin: C,
    sink: S,
}

impl<C, S> AuditedCommand<C, S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, sink: S) -> Self {
        Self { origin, sink }
    }

    /// Borrows the audit sink.
    #[must_use]
    pub const fn sink(&self) -> &S {
        &self.sink
    }
}

impl<E: ShellEnv, C: ShellCommand<E>, S: ShellAuditSink> ShellCommand<E> for AuditedCommand<C, S> {
    fn name(&self) -> &'static str {
        self.origin.name()
    }

    fn summary(&self) -> &'static str {
        self.origin.summary()
    }

    fn execute(
        &mut self,
        args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        let res = self.origin.execute(args, env, out);
        self.sink.record(ShellAuditEvent::new(
            self.origin.name(),
            args.len(),
            res.is_ok(),
        ));
        res
    }
}

/// Small stack-resident string formatter avoiding heap allocation.
pub(crate) struct StackLine<const CAP: usize = 128> {
    buf: [u8; CAP],
    len: usize,
}

impl<const CAP: usize> StackLine<CAP> {
    pub(crate) const fn new() -> Self {
        Self {
            buf: [0u8; CAP],
            len: 0,
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const CAP: usize> fmt::Write for StackLine<CAP> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let avail = CAP.saturating_sub(self.len);
        let take = bytes.len().min(avail);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        Ok(())
    }
}

/// Built-in `whoami` command reporting the unprivileged user & realm identity.
#[derive(Clone, Copy, Debug, Default)]
pub struct WhoamiCommand;

impl<E: ShellEnv> ShellCommand<E> for WhoamiCommand {
    fn name(&self) -> &'static str {
        "whoami"
    }

    fn summary(&self) -> &'static str {
        "Show active unprivileged user and realm"
    }

    fn execute(
        &mut self,
        _args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        let (user, realm) = env.active_identity().ok_or(ShellFault::NoActiveSession)?;
        let mut line = StackLine::<96>::new();
        let _ = write!(
            line,
            "user={} realm={} (unprivileged)",
            user.raw(),
            realm.raw()
        );
        out.write_line(line.as_str())?;
        Ok(())
    }
}

/// Built-in `apps` command listing installed application bundles visible to the realm.
#[derive(Clone, Copy, Debug, Default)]
pub struct AppsCommand;

impl<E: ShellEnv> ShellCommand<E> for AppsCommand {
    fn name(&self) -> &'static str {
        "apps"
    }

    fn summary(&self) -> &'static str {
        "List installed application bundles in this realm"
    }

    fn execute(
        &mut self,
        _args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        let mut buf = [None; 16];
        let count = env.list_installed_apps(&mut buf);
        if count == 0 {
            out.write_line("no installed apps")?;
            return Ok(());
        }
        for app in buf[..count].iter().flatten() {
            let mut line = StackLine::<96>::new();
            let _ = write!(line, "bundle: {app}");
            out.write_line(line.as_str())?;
        }
        Ok(())
    }
}

/// Built-in `run <app>` command dynamically loading an ELF PIE binary from its bundle.
#[derive(Clone, Copy, Debug, Default)]
pub struct RunCommand;

impl<E: ShellEnv> ShellCommand<E> for RunCommand {
    fn name(&self) -> &'static str {
        "run"
    }

    fn summary(&self) -> &'static str {
        "Dynamically load and launch an installed ELF app"
    }

    fn execute(
        &mut self,
        args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        let Some(&name) = args.first() else {
            return Err(ShellFault::InvalidArguments);
        };
        let app = env.resolve_app(name).ok_or(ShellFault::InvalidArguments)?;
        let loaded = env.launch_app(app)?;
        let img = loaded.image();
        let mut line = StackLine::<128>::new();
        let _ = write!(
            line,
            "launched {} as {} entry={:#x} pages={} relocs={} relro={}",
            loaded.app(),
            loaded.instance(),
            img.entry_va(),
            img.mapped_pages(),
            img.relocations_applied(),
            img.relro_pages_frozen(),
        );
        out.write_line(line.as_str())?;
        Ok(())
    }
}

/// Built-in `ps` command listing active dynamically loaded application instances.
#[derive(Clone, Copy, Debug, Default)]
pub struct PsCommand;

impl<E: ShellEnv> ShellCommand<E> for PsCommand {
    fn name(&self) -> &'static str {
        "ps"
    }

    fn summary(&self) -> &'static str {
        "List active dynamically loaded app instances"
    }

    fn execute(
        &mut self,
        _args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        let mut instances = [None; 16];
        let count = env.list_running(&mut instances);
        if count == 0 {
            out.write_line("no running apps")?;
            return Ok(());
        }
        for loaded in instances[..count].iter().flatten() {
            let img = loaded.image();
            let mut line = StackLine::<128>::new();
            let _ = write!(
                line,
                "{} app={} entry={:#x} pages={}",
                loaded.instance(),
                loaded.app(),
                img.entry_va(),
                img.mapped_pages(),
            );
            out.write_line(line.as_str())?;
        }
        Ok(())
    }
}

/// Built-in `kill <instance_id>` command unloading a running app instance.
#[derive(Clone, Copy, Debug, Default)]
pub struct KillCommand;

impl<E: ShellEnv> ShellCommand<E> for KillCommand {
    fn name(&self) -> &'static str {
        "kill"
    }

    fn summary(&self) -> &'static str {
        "Unload a running app instance by numeric id"
    }

    fn execute(
        &mut self,
        args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        let Some(&raw_id) = args.first() else {
            return Err(ShellFault::InvalidArguments);
        };
        let id = raw_id
            .parse::<u64>()
            .map(InstanceId::new)
            .map_err(|_| ShellFault::InvalidArguments)?;
        env.kill_instance(id)?;
        let mut line = StackLine::<64>::new();
        let _ = write!(line, "unloaded {id}");
        out.write_line(line.as_str())?;
        Ok(())
    }
}

/// Built-in `settings` command inspecting the read-only [`FrozenSettingsSnapshot`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SettingsCommand;

impl<E: ShellEnv> ShellCommand<E> for SettingsCommand {
    fn name(&self) -> &'static str {
        "settings"
    }

    fn summary(&self) -> &'static str {
        "Inspect read-only FrozenSettingsSnapshot"
    }

    fn execute(
        &mut self,
        _args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        let snap = env.settings_snapshot();
        let mut line = StackLine::<128>::new();
        let _ = write!(
            line,
            "settings(ro) rev={} theme={:?} locale={:?} time={:?}",
            snap.revision(),
            snap.theme(),
            snap.locale(),
            snap.time_format(),
        );
        out.write_line(line.as_str())?;
        Ok(())
    }
}

/// Built-in `echo <text...>` command printing arguments safely.
#[derive(Clone, Copy, Debug, Default)]
pub struct EchoCommand;

impl<E: ShellEnv> ShellCommand<E> for EchoCommand {
    fn name(&self) -> &'static str {
        "echo"
    }

    fn summary(&self) -> &'static str {
        "Echo arguments to the terminal"
    }

    fn execute(
        &mut self,
        args: &[&str],
        _env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        let mut line = StackLine::<128>::new();
        for (idx, arg) in args.iter().enumerate() {
            if idx > 0 {
                let _ = line.write_str(" ");
            }
            let _ = line.write_str(arg);
        }
        out.write_line(line.as_str())?;
        Ok(())
    }
}

/// Built-in `sudo` refusal command enforcing Badger OS's sudo-free Trusted Path invariant.
#[derive(Clone, Copy, Debug, Default)]
pub struct SudoRefusalCommand;

impl<E: ShellEnv> ShellCommand<E> for SudoRefusalCommand {
    fn name(&self) -> &'static str {
        "sudo"
    }

    fn summary(&self) -> &'static str {
        "Explain why sudo does not exist on Badger OS"
    }

    fn execute(
        &mut self,
        _args: &[&str],
        _env: &mut E,
        _out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        Err(ShellFault::SudoForbidden)
    }
}

/// Built-in `exit` command terminating the interactive shell session cleanly.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExitCommand;

impl<E: ShellEnv> ShellCommand<E> for ExitCommand {
    fn name(&self) -> &'static str {
        "exit"
    }

    fn summary(&self) -> &'static str {
        "Exit the interactive shell session"
    }

    fn execute(
        &mut self,
        _args: &[&str],
        env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        env.request_exit();
        out.write_line("session closed")?;
        Ok(())
    }
}

/// Built-in `help` command listing all registered built-in shell commands.
#[derive(Clone, Copy, Debug, Default)]
pub struct HelpCommand;

impl<E: ShellEnv> ShellCommand<E> for HelpCommand {
    fn name(&self) -> &'static str {
        "help"
    }

    fn summary(&self) -> &'static str {
        "List available shell commands"
    }

    fn execute(
        &mut self,
        _args: &[&str],
        _env: &mut E,
        out: &mut dyn LineWriter,
    ) -> Result<(), ShellFault> {
        out.write_line("commands: help whoami apps run ps kill settings echo exit")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_parses_quoted_and_unquoted_tokens_and_rejects_unterminated_quotes() {
        let parsed = CommandLine::parse("  echo \"hello badger\"  42 ")
            .expect("parse")
            .expect("non-empty");
        assert_eq!(parsed.verb(), "echo");
        assert_eq!(parsed.args(), &["hello badger", "42"]);

        assert!(CommandLine::parse("   \t ").expect("blank").is_none());
        assert_eq!(
            CommandLine::parse("echo \"unterminated").unwrap_err(),
            ShellFault::UnterminatedQuote
        );
    }
}
