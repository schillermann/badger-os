use std::path::Path;
use std::process::ExitCode;

use crate::cargo::{
    ArtifactProfile, DebugProfile, HostSuite, KernelCompilation, LinuxSimulation, QualityGate,
    ReleaseProfile, WatchedBuild, WorkspaceCheck,
};
use crate::qemu::{QemuMachine, QemuSmokeTest};
use crate::task::{AnnouncedTask, Sequence, Task, TimedTask};

/// Prints the `cargo xtask` command reference.
#[derive(Default)]
pub struct UsageManual;

impl UsageManual {
    pub const fn new() -> Self {
        Self
    }
}

impl Task for UsageManual {
    fn perform(&self) -> Result<(), String> {
        println!(
            "\
Badger OS xtask automation

USAGE:
    cargo xtask <SUBCOMMAND> [--release]

SUBCOMMANDS:
    build   Compile `adapter-aarch64` for `aarch64-unknown-none`
    run     Build `adapter-aarch64` and boot it inside QEMU (`virt`, Cortex-A72)
    sim     Run `badger-core` natively on Linux via `adapter-linux-sim`
    test    Run fmt, clippy, host tests, Linux sim, bare-metal build & QEMU EL1/EL2 smoke tests
    lint    Run formatting (`cargo fmt --check`) and Clippy (`-D warnings`) audits
    check   Type-check all host crates and bare-metal `adapter-aarch64`
    help    Display this manual"
        );
        Ok(())
    }
}

/// Immutable CLI fold state representing parsed command tokens without `mut` variables.
#[derive(Clone, Copy)]
struct CliSelection<'a> {
    subcommand: &'a str,
    chosen: bool,
    release: bool,
}

impl<'a> CliSelection<'a> {
    const fn default_help() -> Self {
        Self {
            subcommand: "help",
            chosen: false,
            release: false,
        }
    }

    fn absorb(self, token: &'a str) -> Result<Self, String> {
        match token {
            "--release" | "-r" => Ok(Self {
                release: true,
                ..self
            }),
            "--help" | "-h" => Ok(Self {
                subcommand: "help",
                chosen: true,
                ..self
            }),
            flag if flag.starts_with('-') => Err(format!(
                "unrecognized flag `{flag}` (try `cargo xtask help`)"
            )),
            cmd if !self.chosen => Ok(Self {
                subcommand: cmd,
                chosen: true,
                ..self
            }),
            extra => Err(format!(
                "unexpected argument `{extra}` (try `cargo xtask help`)"
            )),
        }
    }
}

/// Command-line [`Task`] lazily folding raw CLI arguments without `Option` or `mut` state.
pub struct CliTask<'a> {
    workspace: &'a Path,
    args: Vec<String>,
}

impl<'a> CliTask<'a> {
    /// Code-free constructor binding `workspace` and unparsed CLI `args`.
    pub const fn new(workspace: &'a Path, args: Vec<String>) -> Self {
        Self { workspace, args }
    }

    fn dispatch<P: ArtifactProfile + Copy>(
        &self,
        subcommand: &str,
        profile: P,
    ) -> Result<(), String> {
        match subcommand {
            "build" => WatchedBuild::new(self.workspace, profile).perform(),
            "run" => Sequence::new(
                WatchedBuild::new(self.workspace, profile),
                AnnouncedTask::new(
                    "Booting Badger OS in QEMU (Ctrl+A then X to exit)",
                    QemuMachine::new(self.workspace, profile),
                ),
            )
            .perform(),
            "sim" => TimedTask::new(
                "linux host simulation",
                AnnouncedTask::new(
                    "Running badger-core inside adapter-linux-sim",
                    LinuxSimulation::new(self.workspace, profile),
                ),
            )
            .perform(),
            "test" => TimedTask::new(
                "verification suite",
                Sequence::new(
                    QualityGate::new(self.workspace),
                    Sequence::new(
                        AnnouncedTask::new(
                            "Running host unit tests (badger-core, adapter-linux-sim & xtask)",
                            HostSuite::new(self.workspace),
                        ),
                        Sequence::new(
                            AnnouncedTask::new(
                                "Verifying hosted Linux simulation (adapter-linux-sim)",
                                LinuxSimulation::new(self.workspace, profile),
                            ),
                            Sequence::new(
                                AnnouncedTask::new(
                                    "Compiling bare-metal adapter-aarch64",
                                    KernelCompilation::new(self.workspace, profile),
                                ),
                                QemuSmokeTest::new(self.workspace, profile),
                            ),
                        ),
                    ),
                ),
            )
            .perform(),
            "lint" => TimedTask::new("quality gate", QualityGate::new(self.workspace)).perform(),
            "check" => TimedTask::new(
                "workspace check",
                AnnouncedTask::new(
                    "Type-checking host crates and bare-metal adapter-aarch64",
                    WorkspaceCheck::new(self.workspace),
                ),
            )
            .perform(),
            "help" => UsageManual::new().perform(),
            unknown => Err(format!(
                "unknown subcommand `{unknown}` (try `cargo xtask help`)"
            )),
        }
    }
}

impl Task for CliTask<'_> {
    fn perform(&self) -> Result<(), String> {
        let selection = self
            .args
            .iter()
            .try_fold(CliSelection::default_help(), |state, arg| {
                state.absorb(arg.as_str())
            })?;

        if selection.release {
            self.dispatch(selection.subcommand, ReleaseProfile::new())
        } else {
            self.dispatch(selection.subcommand, DebugProfile::new())
        }
    }
}

/// Terminal process exit code projection of any [`Task`].
pub struct ExitStatus<T> {
    task: T,
}

impl<T> ExitStatus<T> {
    /// Wraps `task` without executing it.
    pub const fn new(task: T) -> Self {
        Self { task }
    }
}

impl<T: Task> ExitStatus<T> {
    /// Executes the underlying [`Task`] and maps its outcome to a process [`ExitCode`].
    pub fn code(self) -> ExitCode {
        match self.task.perform() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("[xtask] error: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_task_defaults_to_help_when_arguments_are_empty() {
        let cli = CliTask::new(Path::new("/workspace"), Vec::new());
        assert!(cli.perform().is_ok());
    }

    #[test]
    fn cli_task_rejects_unknown_flags_and_subcommands() {
        let bad_flag = CliTask::new(Path::new("/workspace"), vec![String::from("--bogus")]);
        assert!(bad_flag.perform().is_err());

        let bad_cmd = CliTask::new(Path::new("/workspace"), vec![String::from("deploy")]);
        assert!(bad_cmd.perform().is_err());
    }
}
