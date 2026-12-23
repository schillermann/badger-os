//! # `badger-shell`
//!
//! Capability-confined, `sudo`-free interactive shell for Badger OS, pure `#![no_std]`,
//! `#![forbid(unsafe_code)]`, and zero-heap in Elegant Objects style:
//! - **Terminal I/O & Decorators** ([`LineInput`], [`LineOutput`], [`Terminal`],
//!   [`BufferedTerminal`], [`PromptedTerminal`], [`TranscriptTerminal`]).
//! - **Command Parser, Built-Ins & Decorators** ([`CommandLine`], [`ShellCommand`],
//!   [`AuditedCommand`], [`SessionGuardedCommand`], [`RateLimitedCommand`], [`RingShellLog`]).
//! - **Realm-Scoped REPL** ([`InteractiveShell`], [`RealmShellEnv`]) wired directly to
//!   `badger-loader` (`AppLaunch` + `ElfSource`) and `badger-privacy` (`UserSession` +
//!   `FrozenSettingsSnapshot`).

#![no_std]
#![forbid(unsafe_code)]

pub mod command;
pub mod shell;
pub mod terminal;

pub use command::{
    AppsCommand, AuditedCommand, CommandLine, EchoCommand, ExitCommand, HelpCommand, KillCommand,
    PsCommand, RateLimitedCommand, RingShellLog, RunCommand, SessionGuardedCommand,
    SettingsCommand, ShellAuditEvent, ShellAuditSink, ShellCommand, ShellEnv, ShellFault,
    SudoRefusalCommand, WhoamiCommand, DEFAULT_SHELL_AUDIT_CAP, MAX_COMMAND_ARGS,
};
pub use shell::{InteractiveShell, RealmShellEnv, DEFAULT_ELF_STAGING_BYTES};
pub use terminal::{
    BannerTerminal, BufferedTerminal, ByteSink, ByteSource, CrLfByteSink, FakeByteSink,
    FakeByteSource, InlineOutput, InlineTerminal, KeystrokeEcho, LineInput, LineOutput,
    LivePromptTerminal, PromptedTerminal, SerialTerminal, SilentEcho, Terminal, TerminalFault,
    TranscriptTerminal, Vt100Echo, DEFAULT_LINE_WIDTH, DEFAULT_TERMINAL_LINES,
};
