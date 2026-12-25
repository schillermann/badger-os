use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use badger_core::{ElfImage, ElfMachine};
use badger_x86_64::{
    BootableUefiDisk, EspImageFault, EspImageSource, LIVE_DEMO_CMDLINE_ARG, SECTOR_BYTES,
};

use crate::boot_slot::{
    build_verified_update_package, render_installed_limine_conf, Fat32BootSlotBuilder,
    LimineBiosStageExtractor, EEEPC_UPDATE_PKG_REL_PATH,
};
use crate::policy::WorkspacePolicyAudit;
use crate::task::{AnnouncedTask, DynamicProcess, StaticProcess, Task, TaskPipeline, TimedTask};

/// Polymorphic Cargo artifact profile contract replacing boolean/enum flag branching.
pub trait ArtifactProfile {
    /// Returns immutable Cargo CLI flags associated with this profile (e.g. `&["--release"]`).
    fn cargo_flags(&self) -> &'static [&'static str];

    /// Resolves the output binary path under `workspace/target/<triple>/...`.
    fn binary_path(&self, workspace: &Path, triple: &str, binary: &str) -> PathBuf;
}

impl<P: ArtifactProfile + ?Sized> ArtifactProfile for &P {
    fn cargo_flags(&self) -> &'static [&'static str] {
        (**self).cargo_flags()
    }

    fn binary_path(&self, workspace: &Path, triple: &str, binary: &str) -> PathBuf {
        (**self).binary_path(workspace, triple, binary)
    }
}

/// Concrete Cargo target-directory and CLI-flag descriptor shared by profile envelopes.
#[derive(Clone, Copy)]
struct CargoProfile {
    subdir: &'static str,
    flags: &'static [&'static str],
}

impl CargoProfile {
    const fn new(subdir: &'static str, flags: &'static [&'static str]) -> Self {
        Self { subdir, flags }
    }
}

impl ArtifactProfile for CargoProfile {
    fn cargo_flags(&self) -> &'static [&'static str] {
        self.flags
    }

    fn binary_path(&self, workspace: &Path, triple: &str, binary: &str) -> PathBuf {
        workspace
            .join("target")
            .join(triple)
            .join(self.subdir)
            .join(binary)
    }
}

/// Unoptimized `dev` Cargo artifact profile envelope.
#[derive(Clone, Copy)]
pub struct DebugProfile {
    inner: CargoProfile,
}

impl DebugProfile {
    const fn from_inner(inner: CargoProfile) -> Self {
        Self { inner }
    }

    /// Secondary constructor creating the `debug` artifact profile.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_inner(CargoProfile::new("debug", &[]))
    }
}

impl Default for DebugProfile {
    fn default() -> Self {
        Self::new()
    }
}

impl ArtifactProfile for DebugProfile {
    fn cargo_flags(&self) -> &'static [&'static str] {
        self.inner.cargo_flags()
    }

    fn binary_path(&self, workspace: &Path, triple: &str, binary: &str) -> PathBuf {
        self.inner.binary_path(workspace, triple, binary)
    }
}

/// Optimized `release` Cargo artifact profile envelope.
#[derive(Clone, Copy)]
pub struct ReleaseProfile {
    inner: CargoProfile,
}

impl ReleaseProfile {
    const fn from_inner(inner: CargoProfile) -> Self {
        Self { inner }
    }

    /// Secondary constructor creating the `--release` artifact profile.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_inner(CargoProfile::new("release", &["--release"]))
    }
}

impl Default for ReleaseProfile {
    fn default() -> Self {
        Self::new()
    }
}

impl ArtifactProfile for ReleaseProfile {
    fn cargo_flags(&self) -> &'static [&'static str] {
        self.inner.cargo_flags()
    }

    fn binary_path(&self, workspace: &Path, triple: &str, binary: &str) -> PathBuf {
        self.inner.binary_path(workspace, triple, binary)
    }
}

/// Polymorphic ADR-005 device profile contract separating Classic PC graphical boot
/// (`profile-desktop`, no `badger-shell`) from Headless SBC / Bring-up boot
/// (`profile-headless`, no graphics/compositor stack).
pub trait DeviceProfile {
    /// Human-readable device profile label (`"desktop"` or `"headless"`).
    fn label(&self) -> &'static str;

    /// Immutable Cargo feature flags selecting this device profile exclusively.
    fn cargo_feature_flags(&self) -> &'static [&'static str];

    /// Flat ARM64 boot image filename produced for this device profile.
    fn image_name(&self) -> &'static str;

    /// Extra QEMU VirtIO device arguments required exclusively by this profile.
    fn qemu_extra_virtio_args(&self) -> &'static [&'static str];

    /// Verifies that a captured QEMU serial boot transcript satisfies this profile's
    /// required bring-up markers and isolation invariants.
    fn matches_boot_transcript(&self, transcript: &str) -> bool;
}

impl<D: DeviceProfile + ?Sized> DeviceProfile for &D {
    fn label(&self) -> &'static str {
        (**self).label()
    }

    fn cargo_feature_flags(&self) -> &'static [&'static str] {
        (**self).cargo_feature_flags()
    }

    fn image_name(&self) -> &'static str {
        (**self).image_name()
    }

    fn qemu_extra_virtio_args(&self) -> &'static [&'static str] {
        (**self).qemu_extra_virtio_args()
    }

    fn matches_boot_transcript(&self, transcript: &str) -> bool {
        (**self).matches_boot_transcript(transcript)
    }
}

/// Classic PC graphical device profile (`profile-desktop`): boots directly into
/// `badger-compositor` + Intent-First Desktop with zero `badger-shell` in the boot path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesktopDeviceProfile;

impl DesktopDeviceProfile {
    /// Code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl DeviceProfile for DesktopDeviceProfile {
    fn label(&self) -> &'static str {
        "desktop"
    }

    fn cargo_feature_flags(&self) -> &'static [&'static str] {
        &["--no-default-features", "--features", "profile-desktop"]
    }

    fn image_name(&self) -> &'static str {
        "adapter-aarch64-desktop.img"
    }

    fn qemu_extra_virtio_args(&self) -> &'static [&'static str] {
        &[
            "-device",
            "virtio-gpu-device",
            "-device",
            "virtio-keyboard-device",
        ]
    }

    fn matches_boot_transcript(&self, transcript: &str) -> bool {
        transcript.contains("Badger OS - AArch64 Desktop Profile")
            && transcript.contains("[GFX  ] Self-test ok: VirtIO-GPU (")
            && transcript.contains(
                ", dirty-rect scanout, 2 flushes) & VirtIO-Input (Alt shortcuts) verified\r\n",
            )
            && !transcript.contains("Badger OS Interactive Shell")
    }
}

/// Headless SBC / Bring-up device profile (`profile-headless`): boots into `badger-shell`
/// over serial UART with zero graphics or compositor stack compiled in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeadlessDeviceProfile;

impl HeadlessDeviceProfile {
    /// Code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl DeviceProfile for HeadlessDeviceProfile {
    fn label(&self) -> &'static str {
        "headless"
    }

    fn cargo_feature_flags(&self) -> &'static [&'static str] {
        &["--no-default-features", "--features", "profile-headless"]
    }

    fn image_name(&self) -> &'static str {
        "adapter-aarch64-headless.img"
    }

    fn qemu_extra_virtio_args(&self) -> &'static [&'static str] {
        &[]
    }

    fn matches_boot_transcript(&self, transcript: &str) -> bool {
        transcript.contains("Badger OS - AArch64 Headless Profile")
            && !transcript.contains("[GFX  ]")
    }
}

/// Envelope verifying uniform Rust formatting across the workspace (`cargo fmt --check`).
pub struct FormatAudit<'a> {
    inner: StaticProcess<'a>,
}

impl<'a> FormatAudit<'a> {
    const fn from_inner(inner: StaticProcess<'a>) -> Self {
        Self { inner }
    }

    /// Secondary constructor binding `cargo fmt --all -- --check` in `workspace`.
    pub const fn new(workspace: &'a Path) -> Self {
        Self::from_inner(StaticProcess::new(
            workspace,
            "cargo",
            &["fmt", "--all", "--", "--check"],
        ))
    }
}

impl Task for FormatAudit<'_> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Envelope enforcing zero Clippy warnings (`-D warnings`) across host and bare-metal targets
/// (`aarch64-unknown-none` desktop + headless profiles, and `riscv64gc-unknown-none-elf`).
pub struct ClippyAudit<'a> {
    workspace: &'a Path,
}

impl<'a> ClippyAudit<'a> {
    /// Code-free primary constructor binding `workspace`.
    pub const fn new(workspace: &'a Path) -> Self {
        Self { workspace }
    }
}

impl Task for ClippyAudit<'_> {
    fn perform(&self) -> Result<(), String> {
        let host = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "clippy",
                "--workspace",
                "--exclude",
                "adapter-aarch64",
                "--exclude",
                "adapter-riscv64",
                "--exclude",
                "adapter-x86_64",
                "--exclude",
                "boot-limine-x86_64",
                "--exclude",
                "boot-uefi-x86_64",
                "--exclude",
                "badger-app-demo-calc",
                "--exclude",
                "badger-app-demo-echo",
                "--exclude",
                "badger-app-ipc-client",
                "--exclude",
                "badger-app-ipc-server",
                "--exclude",
                "badger-driver-pl011",
                "--exclude",
                "badger-driver-rpi-sd",
                "--exclude",
                "badger-driver-virtio-blk",
                "--exclude",
                "badger-driver-virtio-net",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        );
        let aarch64_desktop = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "clippy",
                "--package",
                "adapter-aarch64",
                "--no-default-features",
                "--features",
                "profile-desktop",
                "--target",
                "aarch64-unknown-none",
                "--",
                "-D",
                "warnings",
            ],
        );
        let aarch64_headless = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "clippy",
                "--package",
                "adapter-aarch64",
                "--no-default-features",
                "--features",
                "profile-headless",
                "--package",
                "badger-abi",
                "--package",
                "badger-dma",
                "--package",
                "badger-app-demo-calc",
                "--package",
                "badger-app-demo-echo",
                "--package",
                "badger-app-ipc-client",
                "--package",
                "badger-app-ipc-server",
                "--package",
                "badger-shell",
                "--package",
                "badger-driver-pl011",
                "--package",
                "badger-rpi",
                "--package",
                "badger-driver-rpi-sd",
                "--package",
                "badger-virtio",
                "--package",
                "badger-driver-virtio-blk",
                "--package",
                "badger-driver-virtio-net",
                "--package",
                "badger-store",
                "--package",
                "badger-storage",
                "--package",
                "badger-privacy",
                "--package",
                "badger-loader",
                "--target",
                "aarch64-unknown-none",
                "--",
                "-D",
                "warnings",
            ],
        );
        let riscv64 = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "clippy",
                "--package",
                "adapter-riscv64",
                "--package",
                "badger-riscv64",
                "--package",
                "badger-core",
                "--package",
                "badger-abi",
                "--package",
                "badger-dma",
                "--package",
                "badger-app-demo-calc",
                "--package",
                "badger-app-demo-echo",
                "--package",
                "badger-app-ipc-client",
                "--package",
                "badger-app-ipc-server",
                "--package",
                "badger-virtio",
                "--package",
                "badger-driver-virtio-blk",
                "--package",
                "badger-driver-virtio-net",
                "--target",
                "riscv64gc-unknown-none-elf",
                "--",
                "-D",
                "warnings",
            ],
        );
        let x86_64_desktop = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "clippy",
                "--package",
                "boot-limine-x86_64",
                "--no-default-features",
                "--features",
                "profile-desktop",
                "--package",
                "badger-ahci",
                "--package",
                "badger-ps2",
                "--package",
                "badger-app-ipc-client",
                "--package",
                "badger-app-ipc-server",
                "--target",
                "x86_64-unknown-none",
                "--",
                "-D",
                "warnings",
            ],
        );
        let x86_64_headless = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "clippy",
                "--package",
                "boot-limine-x86_64",
                "--no-default-features",
                "--features",
                "profile-headless",
                "--target",
                "x86_64-unknown-none",
                "--",
                "-D",
                "warnings",
            ],
        );
        TaskPipeline::new(&[
            &host,
            &aarch64_desktop,
            &aarch64_headless,
            &riscv64,
            &x86_64_desktop,
            &x86_64_headless,
        ])
        .perform()
    }
}

/// Envelope enforcing zero Clippy warnings (`-D warnings`) strictly on host-compilable crates
/// plus `adapter-x86_64` (`profile-desktop` + `profile-headless`, `--lib`), requiring no cross
/// targets for rapid edit-verify loops (`cargo xtask verify-host`).
pub struct HostClippyAudit<'a> {
    workspace: &'a Path,
}

impl<'a> HostClippyAudit<'a> {
    /// Code-free primary constructor binding `workspace`.
    pub const fn new(workspace: &'a Path) -> Self {
        Self { workspace }
    }
}

impl Task for HostClippyAudit<'_> {
    fn perform(&self) -> Result<(), String> {
        let host = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "clippy",
                "--workspace",
                "--exclude",
                "adapter-aarch64",
                "--exclude",
                "adapter-riscv64",
                "--exclude",
                "adapter-x86_64",
                "--exclude",
                "boot-limine-x86_64",
                "--exclude",
                "boot-uefi-x86_64",
                "--exclude",
                "badger-app-demo-calc",
                "--exclude",
                "badger-app-demo-echo",
                "--exclude",
                "badger-app-ipc-client",
                "--exclude",
                "badger-app-ipc-server",
                "--exclude",
                "badger-driver-pl011",
                "--exclude",
                "badger-driver-rpi-sd",
                "--exclude",
                "badger-driver-virtio-blk",
                "--exclude",
                "badger-driver-virtio-net",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        );
        let x86_desktop = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "clippy",
                "--package",
                "adapter-x86_64",
                "--lib",
                "--no-default-features",
                "--features",
                "profile-desktop",
                "--",
                "-D",
                "warnings",
            ],
        );
        let x86_headless = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "clippy",
                "--package",
                "adapter-x86_64",
                "--lib",
                "--no-default-features",
                "--features",
                "profile-headless",
                "--",
                "-D",
                "warnings",
            ],
        );
        TaskPipeline::new(&[&host, &x86_desktop, &x86_headless]).perform()
    }
}

/// Fast single-command host verification gate (`FormatAudit` + `WorkspacePolicyAudit` +
/// `HostSuite` + `HostClippyAudit`) for rapid iteration without QEMU or cross-target overhead.
pub struct HostVerifyGate<'a> {
    workspace: &'a Path,
}

impl<'a> HostVerifyGate<'a> {
    /// Code-free primary constructor binding `workspace`.
    pub const fn new(workspace: &'a Path) -> Self {
        Self { workspace }
    }
}

impl Task for HostVerifyGate<'_> {
    fn perform(&self) -> Result<(), String> {
        let fmt = AnnouncedTask::new(
            "Checking formatting (cargo fmt --check)",
            FormatAudit::new(self.workspace),
        );
        let policy = AnnouncedTask::new(
            "Verifying build security policies (forbid(unsafe_code) & badger-dma)",
            WorkspacePolicyAudit::new(self.workspace),
        );
        let tests = AnnouncedTask::new(
            "Running host unit & simulation tests",
            HostSuite::new(self.workspace),
        );
        let clippy = AnnouncedTask::new(
            "Auditing host & adapter-x86_64 lints (cargo clippy -D warnings)",
            HostClippyAudit::new(self.workspace),
        );
        TaskPipeline::new(&[&fmt, &policy, &tests, &clippy]).perform()
    }
}

/// Envelope guarding code style, static analysis, and build verification policies
/// (`FormatAudit` + `ClippyAudit` + `WorkspacePolicyAudit`).
pub struct QualityGate<'a> {
    workspace: &'a Path,
}

impl<'a> QualityGate<'a> {
    /// Code-free primary constructor binding `workspace`.
    pub const fn new(workspace: &'a Path) -> Self {
        Self { workspace }
    }
}

impl Task for QualityGate<'_> {
    fn perform(&self) -> Result<(), String> {
        let fmt = AnnouncedTask::new(
            "Checking formatting (cargo fmt --check)",
            FormatAudit::new(self.workspace),
        );
        let clippy = AnnouncedTask::new(
            "Auditing lints (cargo clippy -D warnings)",
            ClippyAudit::new(self.workspace),
        );
        let policy = AnnouncedTask::new(
            "Verifying build security policies (forbid(unsafe_code) & badger-dma)",
            WorkspacePolicyAudit::new(self.workspace),
        );
        TaskPipeline::new(&[&fmt, &clippy, &policy]).perform()
    }
}

/// Extracts a flat ARM64 boot image from the compiled ELF via `rust-objcopy`
/// so QEMU and firmware recognize the 64-byte ARM64 Image header and pass a live FDT in `x0`.
struct RawKernelImage<'a, P, D> {
    workspace: &'a Path,
    profile: P,
    device: D,
}

impl<'a, P, D> RawKernelImage<'a, P, D> {
    const fn new(workspace: &'a Path, profile: P, device: D) -> Self {
        Self {
            workspace,
            profile,
            device,
        }
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for RawKernelImage<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        let elf =
            self.profile
                .binary_path(self.workspace, "aarch64-unknown-none", "adapter-aarch64");
        let img = self.profile.binary_path(
            self.workspace,
            "aarch64-unknown-none",
            self.device.image_name(),
        );
        let args = vec![
            OsString::from("-O"),
            OsString::from("binary"),
            elf.into_os_string(),
            img.into_os_string(),
        ];
        DynamicProcess::new(self.workspace, "rust-objcopy", args).perform()
    }
}

/// Compiles `adapter-aarch64` for the bare-metal `aarch64-unknown-none` target under a specific
/// ADR-005 [`DeviceProfile`] and generates its flat ARM64 boot image.
pub struct KernelCompilation<'a, P, D = DesktopDeviceProfile> {
    workspace: &'a Path,
    profile: P,
    device: D,
}

impl<'a, P, D> KernelCompilation<'a, P, D> {
    /// Primary code-free constructor binding `workspace`, artifact `profile`, and `device` profile.
    pub const fn with_device(workspace: &'a Path, profile: P, device: D) -> Self {
        Self {
            workspace,
            profile,
            device,
        }
    }
}

impl<'a, P> KernelCompilation<'a, P, DesktopDeviceProfile> {
    /// Secondary constructor targeting the Classic PC graphical desktop profile (`profile-desktop`).
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::with_device(workspace, profile, DesktopDeviceProfile::new())
    }
}

impl<'a, P> KernelCompilation<'a, P, HeadlessDeviceProfile> {
    /// Secondary constructor targeting the Headless SBC / Bring-up profile (`profile-headless`).
    pub const fn headless(workspace: &'a Path, profile: P) -> Self {
        Self::with_device(workspace, profile, HeadlessDeviceProfile::new())
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for KernelCompilation<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        let args = [
            "build",
            "--package",
            "adapter-aarch64",
            "--target",
            "aarch64-unknown-none",
        ]
        .iter()
        .chain(self.device.cargo_feature_flags())
        .chain(self.profile.cargo_flags())
        .map(OsString::from)
        .collect();
        DynamicProcess::new(self.workspace, "cargo", args).perform()?;
        RawKernelImage::new(self.workspace, &self.profile, &self.device).perform()
    }
}

/// Envelope encapsulating the timed, announced `adapter-aarch64` compilation pipeline.
pub struct WatchedBuild<'a, P, D = DesktopDeviceProfile> {
    inner: TimedTask<'static, AnnouncedTask<'static, KernelCompilation<'a, P, D>>>,
}

impl<'a, P, D> WatchedBuild<'a, P, D> {
    const fn from_inner(
        inner: TimedTask<'static, AnnouncedTask<'static, KernelCompilation<'a, P, D>>>,
    ) -> Self {
        Self { inner }
    }
}

impl<'a, P> WatchedBuild<'a, P, DesktopDeviceProfile> {
    /// Secondary constructor wrapping desktop `KernelCompilation` in timing and announcements.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "adapter-aarch64 desktop build",
            AnnouncedTask::new(
                "Compiling adapter-aarch64 [profile-desktop] (aarch64-unknown-none)",
                KernelCompilation::new(workspace, profile),
            ),
        ))
    }
}

impl<'a, P> WatchedBuild<'a, P, HeadlessDeviceProfile> {
    /// Secondary constructor wrapping headless `KernelCompilation` in timing and announcements.
    pub const fn headless(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "adapter-aarch64 headless build",
            AnnouncedTask::new(
                "Compiling adapter-aarch64 [profile-headless] (aarch64-unknown-none)",
                KernelCompilation::headless(workspace, profile),
            ),
        ))
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for WatchedBuild<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Compiles `adapter-riscv64` for `riscv64gc-unknown-none-elf` and extracts its raw boot image
/// (`adapter-riscv64.img`) via `rust-objcopy`.
pub struct RiscvKernelCompilation<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> RiscvKernelCompilation<'a, P> {
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile> Task for RiscvKernelCompilation<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let args = [
            "build",
            "--package",
            "adapter-riscv64",
            "--target",
            "riscv64gc-unknown-none-elf",
        ]
        .iter()
        .chain(self.profile.cargo_flags())
        .map(OsString::from)
        .collect();
        DynamicProcess::new(self.workspace, "cargo", args).perform()?;

        let elf = self.profile.binary_path(
            self.workspace,
            "riscv64gc-unknown-none-elf",
            "adapter-riscv64",
        );
        let img = self.profile.binary_path(
            self.workspace,
            "riscv64gc-unknown-none-elf",
            "adapter-riscv64.img",
        );
        let objcopy_args = vec![
            OsString::from("-O"),
            OsString::from("binary"),
            elf.into_os_string(),
            img.into_os_string(),
        ];
        DynamicProcess::new(self.workspace, "rust-objcopy", objcopy_args).perform()
    }
}

/// Envelope encapsulating the timed, announced `adapter-riscv64` compilation pipeline.
pub struct WatchedRiscvBuild<'a, P> {
    inner: TimedTask<'static, AnnouncedTask<'static, RiscvKernelCompilation<'a, P>>>,
}

impl<'a, P> WatchedRiscvBuild<'a, P> {
    const fn from_inner(
        inner: TimedTask<'static, AnnouncedTask<'static, RiscvKernelCompilation<'a, P>>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping `RiscvKernelCompilation` in timing and announcements.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "adapter-riscv64 build",
            AnnouncedTask::new(
                "Compiling adapter-riscv64 (riscv64gc-unknown-none-elf)",
                RiscvKernelCompilation::new(workspace, profile),
            ),
        ))
    }
}

impl<P: ArtifactProfile> Task for WatchedRiscvBuild<'_, P> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Compiles `adapter-x86_64` for `x86_64-unknown-none` under an ADR-005 [`DeviceProfile`].
pub struct X86KernelCompilation<'a, P, D = DesktopDeviceProfile> {
    workspace: &'a Path,
    profile: P,
    device: D,
}

impl<'a, P, D> X86KernelCompilation<'a, P, D> {
    /// Primary code-free constructor.
    pub const fn with_device(workspace: &'a Path, profile: P, device: D) -> Self {
        Self {
            workspace,
            profile,
            device,
        }
    }
}

impl<'a, P> X86KernelCompilation<'a, P, DesktopDeviceProfile> {
    /// Secondary constructor targeting the Classic PC graphical desktop profile (`profile-desktop`).
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::with_device(workspace, profile, DesktopDeviceProfile::new())
    }
}

impl<'a, P> X86KernelCompilation<'a, P, HeadlessDeviceProfile> {
    /// Secondary constructor targeting the ADR-005 headless serial-only profile (`profile-headless`).
    pub const fn headless(workspace: &'a Path, profile: P) -> Self {
        Self::with_device(workspace, profile, HeadlessDeviceProfile::new())
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for X86KernelCompilation<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        let args = [
            "build",
            "--package",
            "adapter-x86_64",
            "--target",
            "x86_64-unknown-none",
        ]
        .iter()
        .chain(self.device.cargo_feature_flags())
        .chain(self.profile.cargo_flags())
        .map(OsString::from)
        .collect();
        DynamicProcess::new(self.workspace, "cargo", args).perform()
    }
}

/// Envelope encapsulating the timed, announced `adapter-x86_64` compilation pipeline.
pub struct WatchedX86Build<'a, P, D = DesktopDeviceProfile> {
    inner: TimedTask<'static, AnnouncedTask<'static, X86KernelCompilation<'a, P, D>>>,
}

impl<'a, P, D> WatchedX86Build<'a, P, D> {
    const fn from_inner(
        inner: TimedTask<'static, AnnouncedTask<'static, X86KernelCompilation<'a, P, D>>>,
    ) -> Self {
        Self { inner }
    }
}

impl<'a, P> WatchedX86Build<'a, P, DesktopDeviceProfile> {
    /// Secondary constructor wrapping `X86KernelCompilation` in timing and announcements.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "adapter-x86_64 build",
            AnnouncedTask::new(
                "Compiling adapter-x86_64 [profile-desktop] (x86_64-unknown-none)",
                X86KernelCompilation::new(workspace, profile),
            ),
        ))
    }
}

impl<'a, P> WatchedX86Build<'a, P, HeadlessDeviceProfile> {
    /// Secondary constructor wrapping headless `X86KernelCompilation` in timing and announcements.
    pub const fn headless(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "adapter-x86_64 headless build",
            AnnouncedTask::new(
                "Compiling adapter-x86_64 [profile-headless] (x86_64-unknown-none)",
                X86KernelCompilation::headless(workspace, profile),
            ),
        ))
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for WatchedX86Build<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Compiles the dedicated `x86_64-unknown-uefi` PE32+ bootloader stub (`boot-uefi-x86_64` ->
/// `bootx64.efi`) under an ADR-005 [`DeviceProfile`].
pub struct UefiStubCompilation<'a, P, D = DesktopDeviceProfile> {
    workspace: &'a Path,
    profile: P,
    device: D,
}

impl<'a, P, D> UefiStubCompilation<'a, P, D> {
    /// Primary code-free constructor.
    pub const fn with_device(workspace: &'a Path, profile: P, device: D) -> Self {
        Self {
            workspace,
            profile,
            device,
        }
    }
}

impl<'a, P> UefiStubCompilation<'a, P, DesktopDeviceProfile> {
    /// Secondary constructor targeting the Classic PC graphical desktop profile (`profile-desktop`).
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::with_device(workspace, profile, DesktopDeviceProfile::new())
    }
}

impl<'a, P> UefiStubCompilation<'a, P, HeadlessDeviceProfile> {
    /// Secondary constructor targeting the ADR-005 headless serial-only profile (`profile-headless`).
    pub const fn headless(workspace: &'a Path, profile: P) -> Self {
        Self::with_device(workspace, profile, HeadlessDeviceProfile::new())
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for UefiStubCompilation<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        let args = [
            "build",
            "--package",
            "boot-uefi-x86_64",
            "--target",
            "x86_64-unknown-uefi",
        ]
        .iter()
        .chain(self.device.cargo_feature_flags())
        .chain(self.profile.cargo_flags())
        .map(OsString::from)
        .collect();
        DynamicProcess::new(self.workspace, "cargo", args).perform()
    }
}

/// Envelope encapsulating the timed, announced `boot-uefi-x86_64` PE32+ build pipeline.
pub struct WatchedUefiStubBuild<'a, P, D = DesktopDeviceProfile> {
    inner: TimedTask<'static, AnnouncedTask<'static, UefiStubCompilation<'a, P, D>>>,
}

impl<'a, P, D> WatchedUefiStubBuild<'a, P, D> {
    const fn from_inner(
        inner: TimedTask<'static, AnnouncedTask<'static, UefiStubCompilation<'a, P, D>>>,
    ) -> Self {
        Self { inner }
    }
}

impl<'a, P> WatchedUefiStubBuild<'a, P, DesktopDeviceProfile> {
    /// Secondary constructor wrapping desktop `UefiStubCompilation` in timing and announcements.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "boot-uefi-x86_64 desktop build",
            AnnouncedTask::new(
                "Compiling boot-uefi-x86_64 [profile-desktop] (x86_64-unknown-uefi -> bootx64.efi)",
                UefiStubCompilation::new(workspace, profile),
            ),
        ))
    }
}

impl<'a, P> WatchedUefiStubBuild<'a, P, HeadlessDeviceProfile> {
    /// Secondary constructor wrapping headless `UefiStubCompilation` in timing and announcements.
    pub const fn headless(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "boot-uefi-x86_64 headless build",
            AnnouncedTask::new(
                "Compiling boot-uefi-x86_64 [profile-headless] (x86_64-unknown-uefi -> bootx64.efi)",
                UefiStubCompilation::headless(workspace, profile),
            ),
        ))
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for WatchedUefiStubBuild<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Polymorphic contract supplying the `BOOTX64.EFI` payload bytes embedded into FAT32 ESP / VDI images.
pub trait Bootx64PayloadSource {
    /// Loads the `BOOTX64.EFI` binary payload.
    fn load_bytes(&self) -> Vec<u8>;
}

/// Deterministic fallback `BOOTX64.EFI` PE stub used when no cross-compiled UEFI binary is present.
#[derive(Clone, Copy, Debug, Default)]
pub struct FallbackPeStubPayload;

impl FallbackPeStubPayload {
    /// Deterministic PE/MZ fallback marker bytes.
    pub const STUB_BYTES: &'static [u8] = b"MZ\x90\x00BADGER-OS-X86_64-UEFI-ESP-STUB";

    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Bootx64PayloadSource for FallbackPeStubPayload {
    fn load_bytes(&self) -> Vec<u8> {
        Self::STUB_BYTES.to_vec()
    }
}

/// [`Bootx64PayloadSource`] decorator attempting to read a compiled binary from `path` first,
/// transparently falling back to `origin` if missing or empty.
pub struct FilePreferredPayload<S> {
    path: PathBuf,
    origin: S,
}

impl<S> FilePreferredPayload<S> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(path: PathBuf, origin: S) -> Self {
        Self { path, origin }
    }
}

impl<S: Bootx64PayloadSource> Bootx64PayloadSource for FilePreferredPayload<S> {
    fn load_bytes(&self) -> Vec<u8> {
        match fs::read(&self.path) {
            Ok(bytes) if !bytes.is_empty() => bytes,
            _ => self.origin.load_bytes(),
        }
    }
}

impl<S: Bootx64PayloadSource + ?Sized> Bootx64PayloadSource for &S {
    fn load_bytes(&self) -> Vec<u8> {
        (**self).load_bytes()
    }
}

/// [`Bootx64PayloadSource`] returning the first non-empty file from `candidates` or falling back
/// to `fallback` without nested `FilePreferredPayload<FilePreferredPayload<...>>` chains (`R15`).
struct FirstExistingPayload<'a, F> {
    candidates: &'a [PathBuf],
    fallback: F,
}

impl<'a, F> FirstExistingPayload<'a, F> {
    const fn new(candidates: &'a [PathBuf], fallback: F) -> Self {
        Self {
            candidates,
            fallback,
        }
    }
}

impl<F: Bootx64PayloadSource> Bootx64PayloadSource for FirstExistingPayload<'_, F> {
    fn load_bytes(&self) -> Vec<u8> {
        for path in self.candidates {
            if let Ok(bytes) = fs::read(path) {
                if !bytes.is_empty() {
                    return bytes;
                }
            }
        }
        self.fallback.load_bytes()
    }
}

/// Encapsulated UEFI `BOOTX64.EFI` payload loader & disk image emitter shared by
/// [`UefiEspImageTask`] and [`VirtualBoxImageTask`].
struct UefiDiskImage<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> UefiDiskImage<'a, P> {
    const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile> UefiDiskImage<'_, P> {
    fn load_bootx64_payload(&self) -> Vec<u8> {
        let candidates = [
            self.profile
                .binary_path(self.workspace, "x86_64-unknown-uefi", "bootx64.efi"),
            self.profile
                .binary_path(self.workspace, "x86_64-unknown-none", "adapter-x86_64"),
        ];
        FirstExistingPayload::new(&candidates, FallbackPeStubPayload::new()).load_bytes()
    }

    fn emit<S: EspImageSource>(
        &self,
        source: &S,
        file_name: &str,
        label: &str,
    ) -> Result<(), String> {
        let mut buf = vec![0u8; source.image_bytes()];
        let written = source
            .write_into(&mut buf)
            .map_err(|fault| format!("{label} synthesis failed: {fault}"))?;
        let out_path = self
            .profile
            .binary_path(self.workspace, "x86_64-unknown-none", file_name);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create output dir for {file_name}: {err}"))?;
        }
        fs::write(&out_path, &buf[..written])
            .map_err(|err| format!("failed to write {file_name}: {err}"))?;
        println!(
            "[xtask] wrote verified {label} ({written} bytes) -> {}",
            out_path.display()
        );
        Ok(())
    }
}

/// Synthesizes a verified bootable FAT32 UEFI EFI System Partition (`.img`) embedding
/// `/EFI/BOOT/BOOTX64.EFI` for Classic PCs, VirtualBox, and QEMU `x86_64`.
pub struct UefiEspImageTask<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> UefiEspImageTask<'a, P> {
    /// Primary code-free constructor.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile + Copy> Task for UefiEspImageTask<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let emitter = UefiDiskImage::new(self.workspace, self.profile);
        let payload = emitter.load_bootx64_payload();
        let image = BootableUefiDisk::new(&payload);
        emitter.emit(&image, "badger-uefi-esp.img", "UEFI FAT32 ESP image")
    }
}

/// [`EspImageSource`] decorator wrapping any verified FAT32 UEFI ESP image in a VirtualBox
/// VDI 1.1 static (fixed) disk image container (`.vdi`) with zero external tool dependencies.
pub struct VirtualBoxVdiImage<S> {
    origin: S,
}

impl<S> VirtualBoxVdiImage<S> {
    /// VirtualBox VDI 1.1 binary magic signature (`0xBEDA107F`).
    pub const VDI_SIGNATURE: u32 = 0xBEDA_107F;
    /// VirtualBox VDI format version 1.1 (`0x0001_0001`).
    pub const VDI_VERSION_1_1: u32 = 0x0001_0001;
    /// VirtualBox static/fixed disk image type discriminator.
    pub const VDI_TYPE_FIXED: u32 = 2;
    /// Standard VDI block size (1 MiB).
    const VDI_BLOCK_BYTES: usize = 1024 * 1024;
    /// VDI 1.1 header region size (512 bytes, block map starts immediately after).
    const VDI_HEADER_REGION: usize = 512;

    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`EspImageSource`].
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.origin
    }
}

impl<S: EspImageSource> VirtualBoxVdiImage<S> {
    fn block_count(&self) -> usize {
        self.origin
            .image_bytes()
            .div_ceil(Self::VDI_BLOCK_BYTES)
            .max(1)
    }

    fn block_map_bytes(&self) -> usize {
        let raw = self.block_count() * 4;
        raw.div_ceil(SECTOR_BYTES) * SECTOR_BYTES
    }

    /// Byte offset inside the `.vdi` file where the embedded FAT32 ESP begins.
    #[must_use]
    pub fn data_offset(&self) -> usize {
        Self::VDI_HEADER_REGION + self.block_map_bytes()
    }
}

impl<S: EspImageSource> EspImageSource for VirtualBoxVdiImage<S> {
    fn image_bytes(&self) -> usize {
        self.data_offset() + self.origin.image_bytes()
    }

    fn write_into(&self, dst: &mut [u8]) -> Result<usize, EspImageFault> {
        let total = self.image_bytes();
        if dst.len() < total {
            return Err(EspImageFault::BufferTooSmall);
        }
        let disk_bytes = self.origin.image_bytes();
        let blocks = self.block_count() as u32;
        let offset_blocks = Self::VDI_HEADER_REGION as u32;
        let offset_data = self.data_offset();

        dst[..offset_data].fill(0);
        let banner = b"<<< Oracle VM VirtualBox Disk Image >>>\n";
        dst[0..banner.len()].copy_from_slice(banner);
        dst[64..68].copy_from_slice(&Self::VDI_SIGNATURE.to_le_bytes());
        dst[68..72].copy_from_slice(&Self::VDI_VERSION_1_1.to_le_bytes());
        dst[72..76].copy_from_slice(&400u32.to_le_bytes()); // VDI 1.1 header size
        dst[76..80].copy_from_slice(&Self::VDI_TYPE_FIXED.to_le_bytes());
        let desc = b"Badger OS x86_64 UEFI ESP";
        dst[84..84 + desc.len()].copy_from_slice(desc);
        dst[340..344].copy_from_slice(&offset_blocks.to_le_bytes());
        dst[344..348].copy_from_slice(&(offset_data as u32).to_le_bytes());
        dst[360..364].copy_from_slice(&(SECTOR_BYTES as u32).to_le_bytes());
        dst[368..376].copy_from_slice(&(disk_bytes as u64).to_le_bytes());
        dst[376..380].copy_from_slice(&(Self::VDI_BLOCK_BYTES as u32).to_le_bytes());
        dst[384..388].copy_from_slice(&blocks.to_le_bytes());
        dst[388..392].copy_from_slice(&blocks.to_le_bytes());
        // Deterministic Badger OS VDI UUID.
        dst[392..408].copy_from_slice(&[
            0xBA, 0xD6, 0xE2, 0x05, 0x86, 0x64, 0x4E, 0xF1, 0x8B, 0xAD, 0x6E, 0x20, 0x55, 0x45,
            0x46, 0x49,
        ]);

        // Linear identity block map for fixed VDI image.
        for idx in 0..blocks {
            let off = Self::VDI_HEADER_REGION + (idx as usize) * 4;
            dst[off..off + 4].copy_from_slice(&idx.to_le_bytes());
        }

        let payload_written = self.origin.write_into(&mut dst[offset_data..])?;
        Ok(offset_data + payload_written)
    }
}

/// Exports a verified VirtualBox `.vdi` UEFI disk image (`badger-uefi-esp.vdi`) wrapping
/// the verified FAT32 ESP image for direct VirtualBox VM attachment.
pub struct VirtualBoxImageTask<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> VirtualBoxImageTask<'a, P> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile + Copy> Task for VirtualBoxImageTask<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let emitter = UefiDiskImage::new(self.workspace, self.profile);
        let payload = emitter.load_bootx64_payload();
        let vdi = VirtualBoxVdiImage::new(BootableUefiDisk::new(&payload));
        emitter.emit(&vdi, "badger-uefi-esp.vdi", "VirtualBox UEFI VDI image")
    }
}

/// Envelope type-checking host crates, `adapter-aarch64`, and `adapter-riscv64`.
pub struct WorkspaceCheck<'a> {
    workspace: &'a Path,
}

impl<'a> WorkspaceCheck<'a> {
    /// Code-free primary constructor binding `workspace`.
    pub const fn new(workspace: &'a Path) -> Self {
        Self { workspace }
    }
}

impl Task for WorkspaceCheck<'_> {
    fn perform(&self) -> Result<(), String> {
        let host = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "check",
                "--workspace",
                "--exclude",
                "adapter-aarch64",
                "--exclude",
                "adapter-riscv64",
                "--exclude",
                "adapter-x86_64",
                "--exclude",
                "boot-limine-x86_64",
                "--exclude",
                "boot-uefi-x86_64",
                "--exclude",
                "badger-app-demo-calc",
                "--exclude",
                "badger-app-demo-echo",
                "--exclude",
                "badger-app-ipc-client",
                "--exclude",
                "badger-app-ipc-server",
                "--exclude",
                "badger-driver-pl011",
                "--exclude",
                "badger-driver-rpi-sd",
                "--exclude",
                "badger-driver-virtio-blk",
                "--exclude",
                "badger-driver-virtio-net",
            ],
        );
        let aarch64 = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "check",
                "--package",
                "adapter-aarch64",
                "--package",
                "badger-abi",
                "--package",
                "badger-dma",
                "--package",
                "badger-app-demo-calc",
                "--package",
                "badger-app-demo-echo",
                "--package",
                "badger-app-ipc-client",
                "--package",
                "badger-app-ipc-server",
                "--package",
                "badger-shell",
                "--package",
                "badger-driver-pl011",
                "--package",
                "badger-rpi",
                "--package",
                "badger-driver-rpi-sd",
                "--package",
                "badger-virtio",
                "--package",
                "badger-driver-virtio-blk",
                "--package",
                "badger-driver-virtio-net",
                "--package",
                "badger-store",
                "--package",
                "badger-storage",
                "--package",
                "badger-privacy",
                "--package",
                "badger-loader",
                "--target",
                "aarch64-unknown-none",
            ],
        );
        let riscv64 = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "check",
                "--package",
                "adapter-riscv64",
                "--package",
                "badger-riscv64",
                "--package",
                "badger-core",
                "--package",
                "badger-abi",
                "--package",
                "badger-dma",
                "--package",
                "badger-app-demo-calc",
                "--package",
                "badger-app-demo-echo",
                "--package",
                "badger-app-ipc-client",
                "--package",
                "badger-app-ipc-server",
                "--package",
                "badger-virtio",
                "--package",
                "badger-driver-virtio-blk",
                "--package",
                "badger-driver-virtio-net",
                "--target",
                "riscv64gc-unknown-none-elf",
            ],
        );
        let x86_64 = StaticProcess::new(
            self.workspace,
            "cargo",
            &[
                "check",
                "--package",
                "boot-limine-x86_64",
                "--package",
                "badger-ahci",
                "--package",
                "badger-ps2",
                "--package",
                "badger-app-ipc-client",
                "--package",
                "badger-app-ipc-server",
                "--target",
                "x86_64-unknown-none",
            ],
        );
        TaskPipeline::new(&[&host, &aarch64, &riscv64, &x86_64]).perform()
    }
}

/// Envelope executing deterministic host unit tests (`badger-core`, `adapter-linux-sim`, `xtask`).
pub struct HostSuite<'a> {
    inner: StaticProcess<'a>,
}

impl<'a> HostSuite<'a> {
    const fn from_inner(inner: StaticProcess<'a>) -> Self {
        Self { inner }
    }

    /// Secondary constructor running host unit tests across workspace crates.
    pub const fn new(workspace: &'a Path) -> Self {
        Self::from_inner(StaticProcess::new(
            workspace,
            "cargo",
            &[
                "test",
                "--workspace",
                "--exclude",
                "adapter-aarch64",
                "--exclude",
                "adapter-riscv64",
                "--exclude",
                "adapter-x86_64",
                "--exclude",
                "boot-limine-x86_64",
                "--exclude",
                "boot-uefi-x86_64",
                "--exclude",
                "badger-app-demo-calc",
                "--exclude",
                "badger-app-demo-echo",
                "--exclude",
                "badger-app-ipc-client",
                "--exclude",
                "badger-app-ipc-server",
                "--exclude",
                "badger-driver-pl011",
                "--exclude",
                "badger-driver-rpi-sd",
                "--exclude",
                "badger-driver-virtio-blk",
                "--exclude",
                "badger-driver-virtio-net",
            ],
        ))
    }
}

impl Task for HostSuite<'_> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Runs `adapter-linux-sim` directly on the Linux host as an unprivileged process.
pub struct LinuxSimulation<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> LinuxSimulation<'a, P> {
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile> Task for LinuxSimulation<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let args = ["run", "--package", "adapter-linux-sim"]
            .iter()
            .chain(self.profile.cargo_flags())
            .map(OsString::from)
            .collect();
        DynamicProcess::new(self.workspace, "cargo", args).perform()
    }
}

/// Launches the interactive Badger OS shell on the Linux host via `adapter-linux-sim --shell`.
pub struct LinuxShell<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> LinuxShell<'a, P> {
    /// Code-free primary constructor binding `workspace` and `profile`.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile> Task for LinuxShell<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let args = ["run", "--package", "adapter-linux-sim"]
            .iter()
            .chain(self.profile.cargo_flags())
            .chain(["--", "--shell"].iter())
            .map(OsString::from)
            .collect();
        DynamicProcess::new(self.workspace, "cargo", args).perform()
    }
}

/// Relative path of the hybrid BIOS+UEFI Limine USB/CD ISO image produced for the Asus Eee PC 1015PX.
pub const EEEPC_ISO_REL_PATH: &str = "target/badger-eeepc-1015px.iso";

/// Compiles `boot-limine-x86_64` for `x86_64-unknown-none` in the canonical `-2 GiB` higher half
/// (`-C code-model=kernel`) under an ADR-005 [`DeviceProfile`].
pub struct LimineKernelCompilation<'a, P, D = DesktopDeviceProfile> {
    workspace: &'a Path,
    profile: P,
    device: D,
}

impl<'a, P, D> LimineKernelCompilation<'a, P, D> {
    /// Primary code-free constructor.
    pub const fn with_device(workspace: &'a Path, profile: P, device: D) -> Self {
        Self {
            workspace,
            profile,
            device,
        }
    }
}

impl<'a, P> LimineKernelCompilation<'a, P, DesktopDeviceProfile> {
    /// Secondary constructor targeting the Classic PC graphical desktop profile (`profile-desktop`).
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::with_device(workspace, profile, DesktopDeviceProfile::new())
    }
}

impl<'a, P> LimineKernelCompilation<'a, P, HeadlessDeviceProfile> {
    /// Secondary constructor targeting the ADR-005 headless serial-only profile (`profile-headless`).
    pub const fn headless(workspace: &'a Path, profile: P) -> Self {
        Self::with_device(workspace, profile, HeadlessDeviceProfile::new())
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for LimineKernelCompilation<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        let args = [
            "build",
            "--package",
            "boot-limine-x86_64",
            "--target",
            "x86_64-unknown-none",
            "--config",
            "target.x86_64-unknown-none.rustflags=[\"-C\", \"code-model=kernel\", \"-C\", \"relocation-model=static\"]",
        ]
        .iter()
        .chain(self.device.cargo_feature_flags())
        .chain(self.profile.cargo_flags())
        .map(OsString::from)
        .collect();
        DynamicProcess::new(self.workspace, "cargo", args).perform()
    }
}

/// Envelope encapsulating the timed, announced `boot-limine-x86_64` compilation pipeline.
pub struct WatchedLimineBuild<'a, P, D = DesktopDeviceProfile> {
    inner: TimedTask<'static, AnnouncedTask<'static, LimineKernelCompilation<'a, P, D>>>,
}

impl<'a, P, D> WatchedLimineBuild<'a, P, D> {
    const fn from_inner(
        inner: TimedTask<'static, AnnouncedTask<'static, LimineKernelCompilation<'a, P, D>>>,
    ) -> Self {
        Self { inner }
    }
}

impl<'a, P> WatchedLimineBuild<'a, P, DesktopDeviceProfile> {
    /// Secondary constructor wrapping desktop `LimineKernelCompilation` in timing and announcements.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "boot-limine-x86_64 desktop build",
            AnnouncedTask::new(
                "Compiling boot-limine-x86_64 [profile-desktop] (x86_64-unknown-none, higher-half)",
                LimineKernelCompilation::new(workspace, profile),
            ),
        ))
    }
}

impl<'a, P> WatchedLimineBuild<'a, P, HeadlessDeviceProfile> {
    /// Secondary constructor wrapping headless `LimineKernelCompilation` in timing and announcements.
    pub const fn headless(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "boot-limine-x86_64 headless build",
            AnnouncedTask::new(
                "Compiling boot-limine-x86_64 [profile-headless] (x86_64-unknown-none, higher-half)",
                LimineKernelCompilation::headless(workspace, profile),
            ),
        ))
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for WatchedLimineBuild<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Immutable single boot menu entry inside a Limine v8/v9/v10 `limine.conf` (5 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimineEntry<'a> {
    title: &'a str,
    kernel_path: &'a str,
    cmdline: Option<&'a str>,
    module_path: Option<&'a str>,
    resolution: &'a str,
}

impl<'a> LimineEntry<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        title: &'a str,
        kernel_path: &'a str,
        cmdline: Option<&'a str>,
        module_path: Option<&'a str>,
        resolution: &'a str,
    ) -> Self {
        Self {
            title,
            kernel_path,
            cmdline,
            module_path,
            resolution,
        }
    }

    fn render_into(&self, out: &mut String) {
        out.push_str(&format!(
            "\n/{}\n    protocol: limine\n    path: {}\n",
            self.title, self.kernel_path
        ));
        if let Some(cmdline) = self.cmdline {
            out.push_str(&format!("    cmdline: {cmdline}\n"));
        }
        if let Some(module_path) = self.module_path {
            out.push_str(&format!("    module_path: {module_path}\n"));
        }
        out.push_str(&format!("    resolution: {}\n", self.resolution));
    }
}

/// Immutable `limine.conf` descriptor for hybrid BIOS+UEFI Badger OS boot images (3 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimineConfig<'a> {
    timeout_secs: u32,
    primary: LimineEntry<'a>,
    secondary: Option<LimineEntry<'a>>,
}

impl<'a> LimineConfig<'a> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(
        timeout_secs: u32,
        primary: LimineEntry<'a>,
        secondary: Option<LimineEntry<'a>>,
    ) -> Self {
        Self {
            timeout_secs,
            primary,
            secondary,
        }
    }

    /// Secondary constructor targeting the Asus Eee PC 1015PX (`1024x600x32`) with both a
    /// volatile RAM Live-Demo entry (default) and a native GPT A/B SATA install/update entry.
    #[must_use]
    pub const fn eeepc_1015px() -> Self {
        const KERNEL: &str = "boot():/boot/badger-limine-x86_64.elf";
        const RES: &str = "1024x600x32";
        Self::new(
            2,
            LimineEntry::new(
                "Badger OS Live Demo (RAM - no install)",
                KERNEL,
                Some(LIVE_DEMO_CMDLINE_ARG),
                None,
                RES,
            ),
            Some(LimineEntry::new(
                "Install / Update Badger OS (Internal SATA Disk)",
                KERNEL,
                None,
                Some("boot():/boot/badger-update.bin"),
                RES,
            )),
        )
    }

    /// Renders a Limine v8/v9/v10-compatible `limine.conf` text body.
    #[must_use]
    pub fn render(&self) -> String {
        let mut text = format!("timeout: {}\n", self.timeout_secs);
        self.primary.render_into(&mut text);
        if let Some(secondary) = &self.secondary {
            secondary.render_into(&mut text);
        }
        text
    }
}

/// Immutable `xorriso -as mkisofs` command-line builder producing a hybrid Legacy BIOS + UEFI
/// El Torito bootable ISO image compatible with `limine bios-install` and `dd` to USB sticks.
pub struct XorrisoIsoArgs<'a> {
    iso_root: &'a Path,
    output_iso: &'a Path,
}

impl<'a> XorrisoIsoArgs<'a> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(iso_root: &'a Path, output_iso: &'a Path) -> Self {
        Self {
            iso_root,
            output_iso,
        }
    }

    /// Renders the complete `xorriso` argument vector.
    #[must_use]
    pub fn as_args(&self) -> Vec<OsString> {
        vec![
            OsString::from("-as"),
            OsString::from("mkisofs"),
            OsString::from("-R"),
            OsString::from("-r"),
            OsString::from("-J"),
            OsString::from("-b"),
            OsString::from("boot/limine/limine-bios-cd.bin"),
            OsString::from("-no-emul-boot"),
            OsString::from("-boot-load-size"),
            OsString::from("4"),
            OsString::from("-boot-info-table"),
            OsString::from("--efi-boot"),
            OsString::from("boot/limine/limine-uefi-cd.bin"),
            OsString::from("-efi-boot-part"),
            OsString::from("--efi-boot-image"),
            OsString::from("--protective-msdos-label"),
            self.iso_root.as_os_str().to_os_string(),
            OsString::from("-o"),
            self.output_iso.as_os_str().to_os_string(),
        ]
    }
}

/// Locates or bootstraps Limine `v8.x-binary` bootloader assets (`limine-bios.sys`,
/// `limine-bios-cd.bin`, `limine-uefi-cd.bin`, `BOOTX64.EFI`, and the `limine` CLI).
struct LimineAssetDir<'a> {
    workspace: &'a Path,
}

impl<'a> LimineAssetDir<'a> {
    const LIMINE_REPO: &'static str = "https://github.com/limine-bootloader/limine.git";
    const LIMINE_BRANCH: &'static str = "v8.x-binary";

    const fn new(workspace: &'a Path) -> Self {
        Self { workspace }
    }

    fn resolve(&self) -> Result<PathBuf, String> {
        if let Ok(env_dir) = std::env::var("LIMINE_DIR") {
            let path = PathBuf::from(&env_dir);
            if path.join("limine-bios.sys").exists() {
                return Ok(path);
            }
            return Err(format!(
                "LIMINE_DIR=`{env_dir}` is missing `limine-bios.sys`"
            ));
        }
        let system_dir = Path::new("/usr/share/limine");
        if system_dir.join("limine-bios.sys").exists() {
            return Ok(system_dir.to_path_buf());
        }
        let cached = self.workspace.join("target").join("limine");
        if !cached.join("limine-bios.sys").exists() {
            let args = vec![
                OsString::from("clone"),
                OsString::from(Self::LIMINE_REPO),
                OsString::from("--branch"),
                OsString::from(Self::LIMINE_BRANCH),
                OsString::from("--depth=1"),
                cached.as_os_str().to_os_string(),
            ];
            DynamicProcess::with_missing_hint(
                self.workspace,
                "git",
                args,
                Some("install `git` or set `LIMINE_DIR=/path/to/limine`"),
            )
            .perform()?;
        }
        if !cached.join("limine").exists() {
            let args = vec![
                OsString::from("-C"),
                cached.as_os_str().to_os_string(),
                OsString::from("limine"),
            ];
            DynamicProcess::with_missing_hint(
                self.workspace,
                "make",
                args,
                Some("install `build-essential` (e.g. `sudo apt install build-essential`) or set `LIMINE_DIR=/path/to/limine`"),
            )
            .perform()?;
        }
        Ok(cached)
    }

    fn limine_cli(asset_dir: &Path) -> PathBuf {
        let local = asset_dir.join("limine");
        if local.exists() {
            local
        } else {
            PathBuf::from("limine")
        }
    }
}

/// Builds a hybrid Legacy BIOS + UEFI bootable Limine ISO (`target/badger-eeepc-1015px.iso`)
/// embedding `boot-limine-x86_64` (`profile-desktop`) and `limine.conf` (`1024x600x32`).
pub struct EeepcUsbImageTask<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> EeepcUsbImageTask<'a, P> {
    /// Primary code-free constructor.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile + Copy> Task for EeepcUsbImageTask<'_, P> {
    fn perform(&self) -> Result<(), String> {
        LimineKernelCompilation::new(self.workspace, self.profile).perform()?;

        let kernel_elf = self.profile.binary_path(
            self.workspace,
            "x86_64-unknown-none",
            "badger-limine-x86_64",
        );
        if !kernel_elf.exists() {
            return Err(format!(
                "missing compiled Limine kernel ELF `{}`",
                kernel_elf.display()
            ));
        }

        let limine_dir = LimineAssetDir::new(self.workspace).resolve()?;
        let iso_root = self.workspace.join("target").join("eeepc-iso-root");
        let boot_dir = iso_root.join("boot");
        let limine_boot_dir = boot_dir.join("limine");
        let efi_boot_dir = iso_root.join("EFI").join("BOOT");
        if iso_root.exists() {
            fs::remove_dir_all(&iso_root)
                .map_err(|err| format!("failed to clean ISO staging directory: {err}"))?;
        }
        fs::create_dir_all(&limine_boot_dir)
            .map_err(|err| format!("failed to create ISO boot/limine dir: {err}"))?;
        fs::create_dir_all(&efi_boot_dir)
            .map_err(|err| format!("failed to create ISO EFI/BOOT dir: {err}"))?;

        fs::copy(&kernel_elf, boot_dir.join("badger-limine-x86_64.elf"))
            .map_err(|err| format!("failed to stage kernel ELF into ISO root: {err}"))?;

        let conf = LimineConfig::eeepc_1015px().render();
        fs::write(limine_boot_dir.join("limine.conf"), &conf)
            .map_err(|err| format!("failed to write boot/limine/limine.conf: {err}"))?;
        fs::write(iso_root.join("limine.conf"), &conf)
            .map_err(|err| format!("failed to write root limine.conf: {err}"))?;

        for asset in [
            "limine-bios.sys",
            "limine-bios-cd.bin",
            "limine-uefi-cd.bin",
        ] {
            let src = limine_dir.join(asset);
            fs::copy(&src, limine_boot_dir.join(asset)).map_err(|err| {
                format!("failed to stage Limine asset `{}`: {err}", src.display())
            })?;
        }
        let uefi_loader = limine_dir.join("BOOTX64.EFI");
        let uefi_bytes = if uefi_loader.exists() {
            fs::copy(&uefi_loader, efi_boot_dir.join("BOOTX64.EFI"))
                .map_err(|err| format!("failed to stage Limine BOOTX64.EFI: {err}"))?;
            Some(
                fs::read(&uefi_loader)
                    .map_err(|err| format!("failed to read Limine BOOTX64.EFI: {err}"))?,
            )
        } else {
            None
        };

        // Build self-verifying GPT A/B SATA update package (`badger-update.bin`) for the USB
        // stick's native installer/updater entry.
        let limine_cli = LimineAssetDir::limine_cli(&limine_dir);
        let stages = LimineBiosStageExtractor::new(self.workspace, &limine_cli).extract()?;
        let kernel_bytes = fs::read(&kernel_elf)
            .map_err(|err| format!("failed to read compiled Limine kernel ELF: {err}"))?;
        let limine_sys_bytes = fs::read(limine_dir.join("limine-bios.sys"))
            .map_err(|err| format!("failed to read limine-bios.sys: {err}"))?;
        let installed_conf = render_installed_limine_conf();
        let boot_slot_img = Fat32BootSlotBuilder::new(
            &kernel_bytes,
            &limine_sys_bytes,
            installed_conf.as_bytes(),
            uefi_bytes.as_deref(),
        )
        .build()?;
        let update_pkg_bytes = build_verified_update_package(
            badger_x86_64::OsVersion::new(0, 1, 0),
            &stages,
            &boot_slot_img,
        )?;
        let update_pkg_out = self.workspace.join(EEEPC_UPDATE_PKG_REL_PATH);
        fs::write(&update_pkg_out, &update_pkg_bytes)
            .map_err(|err| format!("failed to write {}: {err}", update_pkg_out.display()))?;
        fs::write(boot_dir.join("badger-update.bin"), &update_pkg_bytes)
            .map_err(|err| format!("failed to stage boot/badger-update.bin into ISO: {err}"))?;

        let output_iso = self.workspace.join(EEEPC_ISO_REL_PATH);
        let xorriso_args = XorrisoIsoArgs::new(&iso_root, &output_iso).as_args();
        DynamicProcess::with_missing_hint(
            self.workspace,
            "xorriso",
            xorriso_args,
            Some("install `xorriso`, e.g. `sudo apt install xorriso` — see docs/DEVELOPMENT.md"),
        )
        .perform()?;

        let cli_program = limine_cli.to_string_lossy().into_owned();
        let install_args = vec![
            OsString::from("bios-install"),
            output_iso.as_os_str().to_os_string(),
        ];
        DynamicProcess::new(self.workspace, &cli_program, install_args).perform()?;

        println!(
            "[xtask] wrote verified GPT A/B update package -> {} ({} KiB)",
            update_pkg_out.display(),
            update_pkg_bytes.len() / 1024
        );
        println!(
            "[xtask] wrote hybrid BIOS+UEFI Limine ISO -> {}",
            output_iso.display()
        );
        println!(
            "[xtask] USB flash hint: sudo dd if={} of=/dev/sdX bs=4M status=progress oflag=sync",
            EEEPC_ISO_REL_PATH
        );
        Ok(())
    }
}

/// Compiles all isolated Ring-3 `x86_64-unknown-none` `ELF64` user-space apps & drivers
/// (`ipc-client`, `ipc-server`, `badger-calc-el0`, `badger-text-el0`, `badger-ps2-el0`) using
/// `targets/user-x86_64.ld` and verifies every output image through `badger_core::Elf64Image`
/// (`ElfMachine::X86_64`, strict `W^X`).
pub struct UserX86AppsCompilation<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> UserX86AppsCompilation<'a, P> {
    const STATIC_RUSTFLAGS: &'static str =
        "target.x86_64-unknown-none.rustflags=[\"-C\", \"relocation-model=static\"]";

    /// Primary code-free constructor.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }

    fn verify_elf64(path: &Path, label: &str) -> Result<(), String> {
        let bytes = fs::read(path).map_err(|err| {
            format!(
                "failed to read built Ring-3 ELF `{}`: {err}",
                path.display()
            )
        })?;
        let image = ElfImage::parse(&bytes, ElfMachine::X86_64).map_err(|fault| {
            format!(
                "Ring-3 ELF `{label}` ({}) failed badger-core W^X validation: {fault}",
                path.display()
            )
        })?;
        println!(
            "[xtask] verified Ring-3 ELF64 `{label}`: entry={:#x}, segments={}, pages={}",
            image.entry_point(),
            image.segments().count(),
            image.total_pages(),
        );
        Ok(())
    }
}

impl<P: ArtifactProfile> Task for UserX86AppsCompilation<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let ipc_args = [
            "build",
            "--package",
            "badger-app-ipc-client",
            "--package",
            "badger-app-ipc-server",
            "--target",
            "x86_64-unknown-none",
            "--config",
            Self::STATIC_RUSTFLAGS,
        ]
        .iter()
        .chain(self.profile.cargo_flags())
        .map(OsString::from)
        .collect();
        DynamicProcess::new(self.workspace, "cargo", ipc_args).perform()?;

        for (pkg, bin) in [
            ("badger-calc", "badger-calc-el0"),
            ("badger-text", "badger-text-el0"),
            ("badger-ps2", "badger-ps2-el0"),
        ] {
            let args = [
                "build",
                "--package",
                pkg,
                "--bin",
                bin,
                "--features",
                "el0-bin",
                "--target",
                "x86_64-unknown-none",
                "--config",
                Self::STATIC_RUSTFLAGS,
            ]
            .iter()
            .chain(self.profile.cargo_flags())
            .map(OsString::from)
            .collect();
            DynamicProcess::new(self.workspace, "cargo", args).perform()?;
        }

        for bin in [
            "badger-app-ipc-client",
            "badger-app-ipc-server",
            "badger-calc-el0",
            "badger-text-el0",
            "badger-ps2-el0",
        ] {
            let path = self
                .profile
                .binary_path(self.workspace, "x86_64-unknown-none", bin);
            Self::verify_elf64(&path, bin)?;
        }
        Ok(())
    }
}

/// Envelope encapsulating the timed, announced `x86_64` Ring-3 user-space ELF64 build & audit.
pub struct WatchedUserX86Build<'a, P> {
    inner: TimedTask<'static, AnnouncedTask<'static, UserX86AppsCompilation<'a, P>>>,
}

impl<'a, P> WatchedUserX86Build<'a, P> {
    const fn from_inner(
        inner: TimedTask<'static, AnnouncedTask<'static, UserX86AppsCompilation<'a, P>>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping `UserX86AppsCompilation` in timing and announcements.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "x86_64 Ring-3 ELF64 apps build",
            AnnouncedTask::new(
                "Compiling & verifying x86_64 Ring-3 ELF64 apps (ipc-client, ipc-server, calc, text, ps2)",
                UserX86AppsCompilation::new(workspace, profile),
            ),
        ))
    }
}

impl<P: ArtifactProfile> Task for WatchedUserX86Build<'_, P> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Launches the interactive keyboard-first Badger OS desktop prototype (`badger-desktop-shell`).
pub struct LinuxDesktop<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> LinuxDesktop<'a, P> {
    /// Code-free primary constructor binding `workspace` and `profile`.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile> Task for LinuxDesktop<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let args = ["run", "--package", "badger-desktop-shell"]
            .iter()
            .chain(self.profile.cargo_flags())
            .map(OsString::from)
            .collect();
        DynamicProcess::new(self.workspace, "cargo", args).perform()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_profiles_resolve_distinct_target_paths() {
        let root = Path::new("/workspace");
        assert_eq!(
            DebugProfile::new().binary_path(root, "aarch64-unknown-none", "adapter-aarch64"),
            PathBuf::from("/workspace/target/aarch64-unknown-none/debug/adapter-aarch64")
        );
        assert_eq!(
            ReleaseProfile::new().binary_path(root, "aarch64-unknown-none", "adapter-aarch64"),
            PathBuf::from("/workspace/target/aarch64-unknown-none/release/adapter-aarch64")
        );
        assert_eq!(
            DebugProfile::new().binary_path(root, "riscv64gc-unknown-none-elf", "adapter-riscv64"),
            PathBuf::from("/workspace/target/riscv64gc-unknown-none-elf/debug/adapter-riscv64")
        );
    }

    #[test]
    fn virtualbox_vdi_decorator_wraps_verified_mbr_fat32_esp_with_valid_vdi11_header() {
        let pe_stub = b"MZ\x90\x00BADGER-VBOX-UEFI";
        let vdi = VirtualBoxVdiImage::new(BootableUefiDisk::compact(pe_stub));
        let mut buf = vec![0u8; vdi.image_bytes()];
        let written = vdi.write_into(&mut buf).unwrap();

        assert_eq!(written, buf.len());
        assert!(buf.starts_with(b"<<< Oracle VM VirtualBox Disk Image >>>\n"));
        assert_eq!(
            u32::from_le_bytes(buf[64..68].try_into().unwrap()),
            VirtualBoxVdiImage::<BootableUefiDisk<'_>>::VDI_SIGNATURE
        );
        assert_eq!(
            u32::from_le_bytes(buf[68..72].try_into().unwrap()),
            VirtualBoxVdiImage::<BootableUefiDisk<'_>>::VDI_VERSION_1_1
        );
        assert_eq!(
            u32::from_le_bytes(buf[76..80].try_into().unwrap()),
            VirtualBoxVdiImage::<BootableUefiDisk<'_>>::VDI_TYPE_FIXED
        );
        let data_off = vdi.data_offset();
        assert_eq!(&buf[data_off + 510..data_off + 512], &[0x55, 0xAA]);
        assert_eq!(buf[data_off + 450], badger_x86_64::MBR_PART_TYPE_ESP);
        let part_off = data_off + SECTOR_BYTES;
        assert_eq!(&buf[part_off + 82..part_off + 90], b"FAT32   ");
    }

    #[test]
    fn bootx64_payload_decorator_falls_back_cleanly_and_prefers_existing_file() {
        let fallback = FilePreferredPayload::new(
            PathBuf::from("/nonexistent/bootx64.efi"),
            FallbackPeStubPayload::new(),
        );
        assert_eq!(fallback.load_bytes(), FallbackPeStubPayload::STUB_BYTES);

        let dir = std::env::temp_dir().join("badger-xtask-payload-test");
        let _ = fs::create_dir_all(&dir);
        let efi_path = dir.join("bootx64.efi");
        let custom_pe = b"MZ\x90\x00LIVE-PE32PLUS-UEFI-STUB";
        fs::write(&efi_path, custom_pe).unwrap();

        let preferred = FilePreferredPayload::new(
            efi_path.clone(),
            FilePreferredPayload::new(
                PathBuf::from("/nonexistent/adapter-x86_64"),
                FallbackPeStubPayload::new(),
            ),
        );
        assert_eq!(preferred.load_bytes(), custom_pe);
        let _ = fs::remove_file(&efi_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn limine_config_renders_eeepc_1015px_entry_with_1024x600_resolution() {
        let conf = LimineConfig::eeepc_1015px().render();
        assert!(conf.contains("timeout: 2"));
        assert!(conf.contains("/Badger OS Live Demo (RAM - no install)"));
        assert!(conf.contains("protocol: limine"));
        assert!(conf.contains("path: boot():/boot/badger-limine-x86_64.elf"));
        assert!(conf.contains("cmdline: badger.mode=live-demo"));
        assert!(conf.contains("resolution: 1024x600x32"));
        assert!(conf.contains("/Install / Update Badger OS (Internal SATA Disk)"));
        assert!(conf.contains("module_path: boot():/boot/badger-update.bin"));
    }

    #[test]
    fn xorriso_iso_args_configure_hybrid_bios_and_uefi_el_torito_boot() {
        let args: Vec<String> = XorrisoIsoArgs::new(
            Path::new("/workspace/target/eeepc-iso-root"),
            Path::new("/workspace/target/badger-eeepc-1015px.iso"),
        )
        .as_args()
        .into_iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
        assert!(args.contains(&String::from("mkisofs")));
        assert!(args.contains(&String::from("boot/limine/limine-bios-cd.bin")));
        assert!(args.contains(&String::from("boot/limine/limine-uefi-cd.bin")));
        assert!(args.contains(&String::from("--protective-msdos-label")));
        assert!(args.contains(&String::from("/workspace/target/badger-eeepc-1015px.iso")));
    }
}
