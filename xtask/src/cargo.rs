use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use badger_x86_64::{BootableUefiDisk, EspImageFault, EspImageSource, SECTOR_BYTES};

use crate::policy::WorkspacePolicyAudit;
use crate::task::{AnnouncedTask, DynamicProcess, Sequence, StaticProcess, Task, TimedTask};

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
                ", dirty-rect scanout, 2 flushes) & VirtIO-Input (1x CapsLock+WASD) verified\r\n",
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
    inner: Sequence<
        StaticProcess<'a>,
        Sequence<StaticProcess<'a>, Sequence<StaticProcess<'a>, StaticProcess<'a>>>,
    >,
}

impl<'a> ClippyAudit<'a> {
    const fn from_inner(
        inner: Sequence<
            StaticProcess<'a>,
            Sequence<StaticProcess<'a>, Sequence<StaticProcess<'a>, StaticProcess<'a>>>,
        >,
    ) -> Self {
        Self { inner }
    }

    /// Secondary constructor auditing host workspace crates, `adapter-aarch64` (both
    /// `profile-desktop` and `profile-headless`), and `adapter-riscv64`.
    pub const fn new(workspace: &'a Path) -> Self {
        Self::from_inner(Sequence::new(
            StaticProcess::new(
                workspace,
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
            ),
            Sequence::new(
                StaticProcess::new(
                    workspace,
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
                ),
                Sequence::new(
                    StaticProcess::new(
                        workspace,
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
                    ),
                    StaticProcess::new(
                        workspace,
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
                    ),
                ),
            ),
        ))
    }
}

impl Task for ClippyAudit<'_> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Envelope guarding code style, static analysis, and build verification policies
/// (`FormatAudit` + `ClippyAudit` + `WorkspacePolicyAudit`).
pub struct QualityGate<'a> {
    inner: Sequence<
        AnnouncedTask<'static, FormatAudit<'a>>,
        Sequence<
            AnnouncedTask<'static, ClippyAudit<'a>>,
            AnnouncedTask<'static, WorkspacePolicyAudit<'a>>,
        >,
    >,
}

impl<'a> QualityGate<'a> {
    const fn from_inner(
        inner: Sequence<
            AnnouncedTask<'static, FormatAudit<'a>>,
            Sequence<
                AnnouncedTask<'static, ClippyAudit<'a>>,
                AnnouncedTask<'static, WorkspacePolicyAudit<'a>>,
            >,
        >,
    ) -> Self {
        Self { inner }
    }

    /// Secondary constructor combining formatting, Clippy lints, and build policy verification.
    pub const fn new(workspace: &'a Path) -> Self {
        Self::from_inner(Sequence::new(
            AnnouncedTask::new(
                "Checking formatting (cargo fmt --check)",
                FormatAudit::new(workspace),
            ),
            Sequence::new(
                AnnouncedTask::new(
                    "Auditing lints (cargo clippy -D warnings)",
                    ClippyAudit::new(workspace),
                ),
                AnnouncedTask::new(
                    "Verifying build security policies (forbid(unsafe_code) & badger-dma)",
                    WorkspacePolicyAudit::new(workspace),
                ),
            ),
        ))
    }
}

impl Task for QualityGate<'_> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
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
        let uefi_stub_path =
            self.profile
                .binary_path(self.workspace, "x86_64-unknown-uefi", "bootx64.efi");
        let kernel_path =
            self.profile
                .binary_path(self.workspace, "x86_64-unknown-none", "adapter-x86_64");
        FilePreferredPayload::new(
            uefi_stub_path,
            FilePreferredPayload::new(kernel_path, FallbackPeStubPayload::new()),
        )
        .load_bytes()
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
    inner: Sequence<StaticProcess<'a>, Sequence<StaticProcess<'a>, StaticProcess<'a>>>,
}

impl<'a> WorkspaceCheck<'a> {
    const fn from_inner(
        inner: Sequence<StaticProcess<'a>, Sequence<StaticProcess<'a>, StaticProcess<'a>>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary constructor checking all host crates plus `adapter-aarch64` and `adapter-riscv64`.
    pub const fn new(workspace: &'a Path) -> Self {
        Self::from_inner(Sequence::new(
            StaticProcess::new(
                workspace,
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
            ),
            Sequence::new(
                StaticProcess::new(
                    workspace,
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
                ),
                StaticProcess::new(
                    workspace,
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
                ),
            ),
        ))
    }
}

impl Task for WorkspaceCheck<'_> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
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
}
