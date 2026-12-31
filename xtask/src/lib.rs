#![forbid(unsafe_code)]

//! Object-oriented build, verification, and emulation tasks for Badger OS.

pub mod boot_slot;
pub mod cargo;
pub mod cli;
pub mod policy;
pub mod qemu;
pub mod task;
pub mod test_runner;

pub use cargo::{
    ArtifactProfile, Bootx64PayloadSource, ClippyAudit, DebugProfile, FallbackPeStubPayload,
    FilePreferredPayload, FormatAudit, HostClippyAudit, HostSuite, HostVerifyGate,
    KernelCompilation, LinuxDesktop, LinuxSimulation, QualityGate, ReleaseProfile,
    UefiStubCompilation, WatchedBuild, WatchedUefiStubBuild, WorkspaceCheck,
};
pub use cli::{CliTask, ExitStatus, UsageManual};
pub use policy::{
    BuildRule, CratePolicyAudit, CrateSnapshot, CrateSource, FakeCrateSource, ForbidUnsafeRootRule,
    FsCrateSource, NoStdRootRule, NoUnsafeAllowanceRule, PassRule, PolicyFailure,
    RequiredDependencyRule, VerifiedBusMasterCrateRule, VerifiedSafeNoStdCrateRule,
    WorkspacePolicyAudit,
};
pub use qemu::{
    BootVerdict, QemuBootProbe, QemuMachine, QemuSmokeTest, QemuX86BootProbe, QemuX86ExecutionMode,
    QemuX86SmokeTest, X86BootProfile, X86BootTranscript, X86DesktopBootProfile,
    X86HeadlessBootProfile,
};
pub use task::{
    AnnouncedTask, DynamicProcess, FakeTask, RetriedTask, Sequence, StaticProcess, Task,
    TaskOutcome, TimedTask,
};
pub use test_runner::{
    AffectedSelection, ChangedHostSuite, TestRunner, TestSelection, WorkspaceCrate, WorkspaceGraph,
};
