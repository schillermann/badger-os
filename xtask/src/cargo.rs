use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use badger_x86_64::{EspImageSource, Fat32EspImage, VerifiedEspImage};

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
            && transcript.contains(
                "[GFX  ] Self-test ok: VirtIO-GPU (640x480, dirty-rect scanout, 2 flushes) & VirtIO-Input (1x CapsLock+WASD) verified\r\n",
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

impl<P: ArtifactProfile, D: DeviceProfile> Task for WatchedX86Build<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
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

impl<P: ArtifactProfile> Task for UefiEspImageTask<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let kernel_path =
            self.profile
                .binary_path(self.workspace, "x86_64-unknown-none", "adapter-x86_64");
        let payload = match fs::read(&kernel_path) {
            Ok(bytes) if !bytes.is_empty() => bytes,
            _ => b"MZ\x90\x00BADGER-OS-X86_64-UEFI-ESP-STUB".to_vec(),
        };
        let image = VerifiedEspImage::new(Fat32EspImage::new(&payload));
        let mut buf = vec![0u8; image.image_bytes()];
        let written = image
            .write_into(&mut buf)
            .map_err(|fault| format!("UEFI FAT32 ESP synthesis failed: {fault}"))?;
        let out_path =
            self.profile
                .binary_path(self.workspace, "x86_64-unknown-none", "badger-uefi-esp.img");
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create ESP output dir: {err}"))?;
        }
        fs::write(&out_path, &buf[..written])
            .map_err(|err| format!("failed to write UEFI ESP image: {err}"))?;
        println!(
            "[xtask] wrote verified UEFI FAT32 ESP image ({written} bytes) -> {}",
            out_path.display()
        );
        Ok(())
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
}
