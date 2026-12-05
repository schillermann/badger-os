use std::ffi::OsString;
use std::path::{Path, PathBuf};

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
/// (`aarch64-unknown-none` and `riscv64gc-unknown-none-elf`).
pub struct ClippyAudit<'a> {
    inner: Sequence<StaticProcess<'a>, Sequence<StaticProcess<'a>, StaticProcess<'a>>>,
}

impl<'a> ClippyAudit<'a> {
    const fn from_inner(
        inner: Sequence<StaticProcess<'a>, Sequence<StaticProcess<'a>, StaticProcess<'a>>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary constructor auditing host workspace crates, `adapter-aarch64`, and `adapter-riscv64`.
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

/// Extracts a flat ARM64 boot image (`adapter-aarch64.img`) from the compiled ELF via `rust-objcopy`
/// so QEMU and firmware recognize the 64-byte ARM64 Image header and pass a live FDT in `x0`.
struct RawKernelImage<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> RawKernelImage<'a, P> {
    const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile> Task for RawKernelImage<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let elf =
            self.profile
                .binary_path(self.workspace, "aarch64-unknown-none", "adapter-aarch64");
        let img = self.profile.binary_path(
            self.workspace,
            "aarch64-unknown-none",
            "adapter-aarch64.img",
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

/// Compiles `adapter-aarch64` for the bare-metal `aarch64-unknown-none` target and generates its
/// flat ARM64 boot image (`adapter-aarch64.img`).
pub struct KernelCompilation<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> KernelCompilation<'a, P> {
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile> Task for KernelCompilation<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let args = [
            "build",
            "--package",
            "adapter-aarch64",
            "--target",
            "aarch64-unknown-none",
        ]
        .iter()
        .chain(self.profile.cargo_flags())
        .map(OsString::from)
        .collect();
        DynamicProcess::new(self.workspace, "cargo", args).perform()?;
        RawKernelImage::new(self.workspace, &self.profile).perform()
    }
}

/// Envelope encapsulating the timed, announced `adapter-aarch64` compilation pipeline.
pub struct WatchedBuild<'a, P> {
    inner: TimedTask<'static, AnnouncedTask<'static, KernelCompilation<'a, P>>>,
}

impl<'a, P> WatchedBuild<'a, P> {
    const fn from_inner(
        inner: TimedTask<'static, AnnouncedTask<'static, KernelCompilation<'a, P>>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping `KernelCompilation` in timing and announcements.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(TimedTask::new(
            "adapter-aarch64 build",
            AnnouncedTask::new(
                "Compiling adapter-aarch64 (aarch64-unknown-none)",
                KernelCompilation::new(workspace, profile),
            ),
        ))
    }
}

impl<P: ArtifactProfile> Task for WatchedBuild<'_, P> {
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
