use std::cell::RefCell;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use crate::cargo::{
    ArtifactProfile, DebugProfile, HostSuite, HostVerifyGate, KernelCompilation, LinuxDesktop,
    LinuxShell, LinuxSimulation, QualityGate, ReleaseProfile, RiscvKernelCompilation,
    RpiZeroImageTask, UefiEspImageTask, VirtualBoxImageTask, WatchedBuild, WatchedLimineBuild,
    WatchedRiscvBuild, WatchedUefiStubBuild, WatchedUserX86Build, WatchedX86Build, WorkspaceCheck,
    X86UsbImageTask,
};
use crate::policy::WorkspacePolicyAudit;
use crate::qemu::{
    QemuLimineX86Machine, QemuLimineX86SmokeTest, QemuMachine, QemuRiscvMachine, QemuSmokeTest,
    QemuX86Machine, QemuX86SmokeTest,
};
use crate::task::{AnnouncedTask, Sequence, Task, TaskPipeline, TimedTask};
use crate::test_runner::ChangedHostSuite;

const MANUAL_TEXT: &str = "\
Badger OS xtask automation

USAGE:
    cargo xtask <SUBCOMMAND> [--release]

SUBCOMMANDS:
    build         Compile `adapter-aarch64` [profile-desktop] for `aarch64-unknown-none`
    build-headless Compile `adapter-aarch64` [profile-headless] for `aarch64-unknown-none`
    build-riscv64 Compile `adapter-riscv64` for `riscv64gc-unknown-none-elf`
    build-rpi-zero Compile `adapter-rpi-zero` (BCM2835 ARMv6) -> `target/badger-rpi-zero/{kernel.img,config.txt}`
    build-x86_64  Compile `adapter-x86_64` [profile-desktop] for `x86_64-unknown-none`
    build-x86_64-headless Compile `adapter-x86_64` [profile-headless] for `x86_64-unknown-none`
    build-uefi-stub Compile `boot-uefi-x86_64` [profile-desktop] PE32+ stub (`x86_64-unknown-uefi` -> `bootx64.efi`)
    build-uefi-stub-headless Compile `boot-uefi-x86_64` [profile-headless] PE32+ stub (`x86_64-unknown-uefi` -> `bootx64.efi`)
    build-limine-x86_64 Compile `boot-limine-x86_64` [profile-desktop] higher-half ELF64 (`x86_64-unknown-none`)
    build-limine-x86_64-headless Compile `boot-limine-x86_64` [profile-headless] higher-half ELF64 (`x86_64-unknown-none`)
    build-user-x86_64 Compile & W^X-verify Ring-3 `x86_64` ELF64 apps (`ipc-client`, `ipc-server`, `calc`, `text`, `ps2`)
    usb-image     Build hybrid Legacy BIOS + UEFI Limine ISO (`target/badger-x86_64.iso`)
    esp-image     Generate a verified UEFI FAT32 ESP disk image (`badger-uefi-esp.img`) for VirtualBox/QEMU x86_64
    vbox-image    Export a verified VirtualBox VDI 1.1 UEFI disk image (`badger-uefi-esp.vdi`)
    run           Build `adapter-aarch64` [profile-headless] and boot interactive UART shell in QEMU
    run-gui       Build `adapter-aarch64` [profile-desktop] and boot graphical desktop in QEMU (`virtio-gpu` + `virtio-input`)
    run-riscv64   Build `adapter-riscv64` and boot it inside QEMU (`virt`, RV64GC/OpenSBI)
    run-x86_64    Build `adapter-x86_64` [profile-desktop], generate ESP image & boot QEMU `q35` + OVMF graphical GOP
    run-x86_64-headless Build `adapter-x86_64` [profile-headless], generate ESP image & boot QEMU `q35` + OVMF serial-only
    smoke-x86_64  Build UEFI ESP image and run automated QEMU `q35` + OVMF serial smoke probe (ACPI + VT-d + GOP)
    run-limine-x86_64 Build hybrid Limine ISO and boot QEMU `q35` in Legacy-BIOS mode (no OVMF)
    smoke-limine-x86_64 Build hybrid Limine ISO and run automated Legacy-BIOS QEMU `q35` serial smoke probe
    sim           Run `badger-core` natively on Linux via `adapter-linux-sim`
    shell         Launch the interactive Badger OS shell natively on Linux via `adapter-linux-sim`
    desktop       Launch the keyboard-first Classic PC desktop prototype (`badger-desktop-shell`)
    test          Run fmt, clippy, build policies, host tests, Linux sim, AArch64/RISC-V builds & QEMU smoke tests
    test-changed  Run only host tests affected by current git changes (+ reverse-deps) with failure-only output
    verify-host   Fast host verification (fmt, policy, host tests, host + adapter-x86_64 clippy)
    lint          Run formatting (`cargo fmt --check`), Clippy (`-D warnings`) & build policy audits
    policy        Verify build-time security policies (`#![forbid(unsafe_code)]`, `badger-dma`, `#![no_std]`)
    check         Type-check all host crates, `adapter-aarch64`, and `adapter-riscv64`
    help          Display this manual
";

/// Writes the `cargo xtask` command reference into an encapsulated [`Write`] destination.
pub struct UsageManual<W> {
    sink: RefCell<W>,
}

impl<W> UsageManual<W> {
    const fn from_cell(sink: RefCell<W>) -> Self {
        Self { sink }
    }

    /// Secondary constructor wrapping `sink` as the manual output target.
    pub const fn new(sink: W) -> Self {
        Self::from_cell(RefCell::new(sink))
    }
}

impl UsageManual<io::Stdout> {
    /// Secondary constructor targeting process standard output.
    #[must_use]
    pub fn stdout() -> Self {
        Self::new(io::stdout())
    }
}

impl<W: Write> Task for UsageManual<W> {
    fn perform(&self) -> Result<(), String> {
        self.sink
            .borrow_mut()
            .write_all(MANUAL_TEXT.as_bytes())
            .map_err(|err| format!("failed to write xtask manual: {err}"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubcommandChoice<'a> {
    DefaultHelp,
    Explicit(&'a str),
}

impl<'a> SubcommandChoice<'a> {
    const fn name(self) -> &'a str {
        match self {
            Self::DefaultHelp => "help",
            Self::Explicit(cmd) => cmd,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProfileChoice {
    Debug,
    Release,
}

/// Immutable CLI fold state representing parsed command tokens without `bool` flags or `mut` state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CliSelection<'a> {
    subcommand: SubcommandChoice<'a>,
    profile: ProfileChoice,
}

impl<'a> CliSelection<'a> {
    const fn new(subcommand: SubcommandChoice<'a>, profile: ProfileChoice) -> Self {
        Self {
            subcommand,
            profile,
        }
    }

    const fn help() -> Self {
        Self::new(SubcommandChoice::DefaultHelp, ProfileChoice::Debug)
    }

    fn absorb(self, token: &'a str) -> Result<Self, String> {
        match token {
            "--release" | "-r" => Ok(Self::new(self.subcommand, ProfileChoice::Release)),
            "--help" | "-h" => Ok(Self::new(SubcommandChoice::Explicit("help"), self.profile)),
            flag if flag.starts_with('-') => Err(format!(
                "unrecognized flag `{flag}` (try `cargo xtask help`)"
            )),
            cmd if self.subcommand == SubcommandChoice::DefaultHelp => {
                Ok(Self::new(SubcommandChoice::Explicit(cmd), self.profile))
            }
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
            "build-headless" => WatchedBuild::headless(self.workspace, profile).perform(),
            "build-riscv64" => WatchedRiscvBuild::new(self.workspace, profile).perform(),
            "build-rpi-zero" => TimedTask::new(
                "Raspberry Pi Zero Rev 1.3 (BCM2835 ARMv6) kernel.img",
                AnnouncedTask::new(
                    "Building Badger Arcade TV Desktop for Raspberry Pi Zero Rev 1.3 (`target/badger-rpi-zero/kernel.img`)",
                    RpiZeroImageTask::new(self.workspace, profile),
                ),
            )
            .perform(),
            "build-x86_64" => WatchedX86Build::new(self.workspace, profile).perform(),
            "build-x86_64-headless" => WatchedX86Build::headless(self.workspace, profile).perform(),
            "build-uefi-stub" => WatchedUefiStubBuild::new(self.workspace, profile).perform(),
            "build-uefi-stub-headless" => {
                WatchedUefiStubBuild::headless(self.workspace, profile).perform()
            }
            "build-limine-x86_64" => WatchedLimineBuild::new(self.workspace, profile).perform(),
            "build-limine-x86_64-headless" => {
                WatchedLimineBuild::headless(self.workspace, profile).perform()
            }
            "build-user-x86_64" => WatchedUserX86Build::new(self.workspace, profile).perform(),
            "usb-image" => TimedTask::new(
                "x86_64 hybrid Limine USB ISO",
                AnnouncedTask::new(
                    "Building hybrid Legacy BIOS + UEFI Limine ISO (`target/badger-x86_64.iso`)",
                    X86UsbImageTask::new(self.workspace, profile),
                ),
            )
            .perform(),
            "esp-image" => TimedTask::new(
                "UEFI FAT32 ESP image",
                AnnouncedTask::new(
                    "Synthesizing verified UEFI FAT32 ESP image for Classic PC / VirtualBox / QEMU x86_64",
                    UefiEspImageTask::new(self.workspace, profile),
                ),
            )
            .perform(),
            "vbox-image" => TimedTask::new(
                "VirtualBox UEFI VDI image",
                AnnouncedTask::new(
                    "Exporting verified VirtualBox VDI 1.1 UEFI disk image",
                    VirtualBoxImageTask::new(self.workspace, profile),
                ),
            )
            .perform(),
            "run-x86_64" => {
                let build = WatchedX86Build::new(self.workspace, profile);
                let esp = UefiEspImageTask::new(self.workspace, profile);
                let qemu = AnnouncedTask::new(
                    "Booting Badger OS x86_64 [profile-desktop] in QEMU q35 + OVMF (UEFI GOP)",
                    QemuX86Machine::new(self.workspace, profile),
                );
                TaskPipeline::new(&[&build, &esp, &qemu]).perform()
            }
            "run-x86_64-headless" => {
                let build = WatchedX86Build::headless(self.workspace, profile);
                let esp = UefiEspImageTask::new(self.workspace, profile);
                let qemu = AnnouncedTask::new(
                    "Booting Badger OS x86_64 [profile-headless] in QEMU q35 + OVMF (serial-only)",
                    QemuX86Machine::headless(self.workspace, profile),
                );
                TaskPipeline::new(&[&build, &esp, &qemu]).perform()
            }
            "smoke-x86_64" => Sequence::new(
                UefiEspImageTask::new(self.workspace, profile),
                QemuX86SmokeTest::new(self.workspace, profile),
            )
            .perform(),
            "run-limine-x86_64" => Sequence::new(
                X86UsbImageTask::new(self.workspace, profile),
                AnnouncedTask::new(
                    "Booting Badger OS Limine ISO in Legacy-BIOS QEMU q35",
                    QemuLimineX86Machine::new(self.workspace),
                ),
            )
            .perform(),
            "smoke-limine-x86_64" => Sequence::new(
                X86UsbImageTask::new(self.workspace, profile),
                QemuLimineX86SmokeTest::new(self.workspace),
            )
            .perform(),
            "run" => Sequence::new(
                WatchedBuild::headless(self.workspace, profile),
                AnnouncedTask::new(
                    "Booting Badger OS headless UART shell in QEMU (Ctrl+A then X to exit)",
                    QemuMachine::new(self.workspace, profile),
                ),
            )
            .perform(),
            "run-gui" => Sequence::new(
                WatchedBuild::new(self.workspace, profile),
                AnnouncedTask::new(
                    "Booting Badger OS graphical desktop in QEMU (VirtIO-GPU + VirtIO-Input)",
                    QemuMachine::graphical(self.workspace, profile),
                ),
            )
            .perform(),
            "run-riscv64" => Sequence::new(
                WatchedRiscvBuild::new(self.workspace, profile),
                AnnouncedTask::new(
                    "Booting Badger OS RISC-V 64 in QEMU (Ctrl+A then X to exit)",
                    QemuRiscvMachine::new(self.workspace, profile),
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
            "shell" => AnnouncedTask::new(
                "Launching interactive Badger OS shell via adapter-linux-sim (type 'exit' or Ctrl+D to quit)",
                LinuxShell::new(self.workspace, profile),
            )
            .perform(),
            "desktop" => AnnouncedTask::new(
                "Launching Badger OS Intent-First Desktop prototype (Ctrl+Q to quit)",
                LinuxDesktop::new(self.workspace, profile),
            )
            .perform(),
            "test" => {
                let gate = QualityGate::new(self.workspace);
                let host = AnnouncedTask::new(
                    "Running host unit tests (badger-abi, badger-dma, badger-core, adapter-linux-sim & xtask)",
                    HostSuite::new(self.workspace),
                );
                let sim = AnnouncedTask::new(
                    "Verifying hosted Linux simulation (adapter-linux-sim)",
                    LinuxSimulation::new(self.workspace, profile),
                );
                let aarch64_desktop = AnnouncedTask::new(
                    "Compiling bare-metal adapter-aarch64 [profile-desktop]",
                    KernelCompilation::new(self.workspace, profile),
                );
                let aarch64_headless = AnnouncedTask::new(
                    "Compiling bare-metal adapter-aarch64 [profile-headless]",
                    KernelCompilation::headless(self.workspace, profile),
                );
                let riscv64 = AnnouncedTask::new(
                    "Compiling bare-metal adapter-riscv64",
                    RiscvKernelCompilation::new(self.workspace, profile),
                );
                let smoke = QemuSmokeTest::new(self.workspace, profile);
                let steps: [&dyn Task; 7] = [
                    &gate,
                    &host,
                    &sim,
                    &aarch64_desktop,
                    &aarch64_headless,
                    &riscv64,
                    &smoke,
                ];
                TimedTask::new("verification suite", TaskPipeline::new(&steps)).perform()
            }
            "test-changed" => TimedTask::new(
                "changed host tests",
                ChangedHostSuite::new(self.workspace),
            )
            .perform(),
            "verify-host" => TimedTask::new(
                "host verification",
                HostVerifyGate::new(self.workspace),
            )
            .perform(),
            "lint" => TimedTask::new("quality gate", QualityGate::new(self.workspace)).perform(),
            "policy" => TimedTask::new(
                "build policy verification",
                AnnouncedTask::new(
                    "Verifying build security policies (forbid(unsafe_code) & badger-dma)",
                    WorkspacePolicyAudit::new(self.workspace),
                ),
            )
            .perform(),
            "check" => TimedTask::new(
                "workspace check",
                AnnouncedTask::new(
                    "Type-checking host crates and bare-metal adapter-aarch64",
                    WorkspaceCheck::new(self.workspace),
                ),
            )
            .perform(),
            "help" => UsageManual::stdout().perform(),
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
            .try_fold(CliSelection::help(), |state, arg| {
                state.absorb(arg.as_str())
            })?;

        match selection.profile {
            ProfileChoice::Release => {
                self.dispatch(selection.subcommand.name(), ReleaseProfile::new())
            }
            ProfileChoice::Debug => self.dispatch(selection.subcommand.name(), DebugProfile::new()),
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
    fn usage_manual_inscribes_command_reference_without_polluting_stdout() {
        let mut captured = Vec::new();
        UsageManual::new(&mut captured).perform().unwrap();
        let text = String::from_utf8(captured).unwrap();
        assert!(text.contains("cargo xtask <SUBCOMMAND> [--release]"));
        assert!(text.contains("shell"));
        assert!(text.contains("run-x86_64"));
        assert!(text.contains("vbox-image"));
        assert!(text.contains("build-uefi-stub"));
        assert!(text.contains("smoke-x86_64"));
        assert!(text.contains("build-limine-x86_64"));
        assert!(text.contains("build-user-x86_64"));
        assert!(text.contains("usb-image"));
        assert!(text.contains("run-limine-x86_64"));
        assert!(text.contains("smoke-limine-x86_64"));
        assert!(text.contains("test-changed"));
        assert!(text.contains("verify-host"));
    }

    #[test]
    fn cli_selection_defaults_to_help_and_absorbs_release_flag() {
        let help = CliSelection::help();
        assert_eq!(help.subcommand.name(), "help");

        let parsed = help.absorb("--release").unwrap().absorb("sim").unwrap();
        assert_eq!(parsed.subcommand.name(), "sim");
        assert_eq!(parsed.profile, ProfileChoice::Release);

        let shell = help.absorb("shell").unwrap();
        assert_eq!(shell.subcommand.name(), "shell");
        assert_eq!(shell.profile, ProfileChoice::Debug);
    }

    #[test]
    fn cli_task_rejects_unknown_flags_and_subcommands() {
        let bad_flag = CliTask::new(Path::new("/workspace"), vec![String::from("--bogus")]);
        assert!(bad_flag.perform().is_err());

        let bad_cmd = CliTask::new(Path::new("/workspace"), vec![String::from("deploy")]);
        assert!(bad_cmd.perform().is_err());
    }
}
