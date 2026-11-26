use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::task::{AnnouncedTask, DynamicProcess, Sequence, StaticProcess, Task, TimedTask};

/// Polymorphic Cargo artifact profile contract replacing boolean/enum flag branching.
pub trait ArtifactProfile {
    /// Appends profile-specific CLI flags (such as `--release`) onto `args`.
    fn append_cargo_flags(&self, args: &mut Vec<OsString>);

    /// Resolves the output binary path under `workspace/target/<triple>/...`.
    fn binary_path(&self, workspace: &Path, triple: &str, binary: &str) -> PathBuf;
}

impl<P: ArtifactProfile + ?Sized> ArtifactProfile for &P {
    fn append_cargo_flags(&self, args: &mut Vec<OsString>) {
        (**self).append_cargo_flags(args);
    }

    fn binary_path(&self, workspace: &Path, triple: &str, binary: &str) -> PathBuf {
        (**self).binary_path(workspace, triple, binary)
    }
}

/// Unoptimized `dev` Cargo artifact profile.
#[derive(Clone, Copy, Default)]
pub struct DebugProfile;

impl DebugProfile {
    pub const fn new() -> Self {
        Self
    }
}

impl ArtifactProfile for DebugProfile {
    fn append_cargo_flags(&self, _args: &mut Vec<OsString>) {}

    fn binary_path(&self, workspace: &Path, triple: &str, binary: &str) -> PathBuf {
        workspace
            .join("target")
            .join(triple)
            .join("debug")
            .join(binary)
    }
}

/// Optimized `release` Cargo artifact profile.
#[derive(Clone, Copy, Default)]
pub struct ReleaseProfile;

impl ReleaseProfile {
    pub const fn new() -> Self {
        Self
    }
}

impl ArtifactProfile for ReleaseProfile {
    fn append_cargo_flags(&self, args: &mut Vec<OsString>) {
        args.push(OsString::from("--release"));
    }

    fn binary_path(&self, workspace: &Path, triple: &str, binary: &str) -> PathBuf {
        workspace
            .join("target")
            .join(triple)
            .join("release")
            .join(binary)
    }
}

/// Envelope verifying uniform Rust formatting across the workspace (`cargo fmt --check`).
pub struct FormatAudit<'a> {
    inner: StaticProcess<'a>,
}

impl<'a> FormatAudit<'a> {
    pub const fn new(workspace: &'a Path) -> Self {
        Self {
            inner: StaticProcess::new(workspace, "cargo", &["fmt", "--all", "--", "--check"]),
        }
    }
}

impl Task for FormatAudit<'_> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Envelope enforcing zero Clippy warnings (`-D warnings`) across host and bare-metal targets.
pub struct ClippyAudit<'a> {
    inner: Sequence<StaticProcess<'a>, StaticProcess<'a>>,
}

impl<'a> ClippyAudit<'a> {
    pub const fn new(workspace: &'a Path) -> Self {
        Self {
            inner: Sequence::new(
                StaticProcess::new(
                    workspace,
                    "cargo",
                    &[
                        "clippy",
                        "--workspace",
                        "--exclude",
                        "adapter-aarch64",
                        "--all-targets",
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
                        "adapter-aarch64",
                        "--target",
                        "aarch64-unknown-none",
                        "--",
                        "-D",
                        "warnings",
                    ],
                ),
            ),
        }
    }
}

impl Task for ClippyAudit<'_> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Envelope guarding code style and static analysis (`FormatAudit` + `ClippyAudit`).
pub struct QualityGate<'a> {
    inner:
        Sequence<AnnouncedTask<'static, FormatAudit<'a>>, AnnouncedTask<'static, ClippyAudit<'a>>>,
}

impl<'a> QualityGate<'a> {
    pub const fn new(workspace: &'a Path) -> Self {
        Self {
            inner: Sequence::new(
                AnnouncedTask::new(
                    "Checking formatting (cargo fmt --check)",
                    FormatAudit::new(workspace),
                ),
                AnnouncedTask::new(
                    "Auditing lints (cargo clippy -D warnings)",
                    ClippyAudit::new(workspace),
                ),
            ),
        }
    }
}

impl Task for QualityGate<'_> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Compiles `adapter-aarch64` for the bare-metal `aarch64-unknown-none` target.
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
        let mut args = vec![
            OsString::from("build"),
            OsString::from("--package"),
            OsString::from("adapter-aarch64"),
            OsString::from("--target"),
            OsString::from("aarch64-unknown-none"),
        ];
        self.profile.append_cargo_flags(&mut args);
        DynamicProcess::new(self.workspace, "cargo", args).perform()
    }
}

/// Envelope encapsulating the timed, announced `adapter-aarch64` compilation pipeline.
pub struct WatchedBuild<'a, P> {
    inner: TimedTask<'static, AnnouncedTask<'static, KernelCompilation<'a, P>>>,
}

impl<'a, P> WatchedBuild<'a, P> {
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self {
            inner: TimedTask::new(
                "adapter-aarch64 build",
                AnnouncedTask::new(
                    "Compiling adapter-aarch64 (aarch64-unknown-none)",
                    KernelCompilation::new(workspace, profile),
                ),
            ),
        }
    }
}

impl<P: ArtifactProfile> Task for WatchedBuild<'_, P> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Envelope type-checking host crates and bare-metal `adapter-aarch64`.
pub struct WorkspaceCheck<'a> {
    inner: Sequence<StaticProcess<'a>, StaticProcess<'a>>,
}

impl<'a> WorkspaceCheck<'a> {
    pub const fn new(workspace: &'a Path) -> Self {
        Self {
            inner: Sequence::new(
                StaticProcess::new(
                    workspace,
                    "cargo",
                    &["check", "--workspace", "--exclude", "adapter-aarch64"],
                ),
                StaticProcess::new(
                    workspace,
                    "cargo",
                    &[
                        "check",
                        "--package",
                        "adapter-aarch64",
                        "--target",
                        "aarch64-unknown-none",
                    ],
                ),
            ),
        }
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
    pub const fn new(workspace: &'a Path) -> Self {
        Self {
            inner: StaticProcess::new(
                workspace,
                "cargo",
                &["test", "--workspace", "--exclude", "adapter-aarch64"],
            ),
        }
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
        let mut args = vec![
            OsString::from("run"),
            OsString::from("--package"),
            OsString::from("adapter-linux-sim"),
        ];
        self.profile.append_cargo_flags(&mut args);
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
    }
}
