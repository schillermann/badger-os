#![forbid(unsafe_code)]

//! Object-oriented build, verification, and emulation tasks for Badger OS.

pub mod cargo;
pub mod cli;
pub mod qemu;
pub mod task;

pub use cargo::{
    ArtifactProfile, ClippyAudit, DebugProfile, FormatAudit, HostSuite, KernelCompilation,
    LinuxSimulation, QualityGate, ReleaseProfile, WatchedBuild, WorkspaceCheck,
};
pub use cli::{CliTask, ExitStatus, UsageManual};
pub use qemu::{QemuBootProbe, QemuMachine, QemuSmokeTest};
pub use task::{
    AnnouncedTask, DynamicProcess, FkTask, RetriedTask, Sequence, StaticProcess, Task, TaskOutcome,
    TimedTask,
};
