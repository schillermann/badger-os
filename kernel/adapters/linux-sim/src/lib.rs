#![forbid(unsafe_code)]

//! `adapter-linux-sim` — Runs `badger-core` unmodified as a standard Linux user-space process.

pub mod console;
pub mod platform;
pub mod shell;
pub mod sim;

pub use console::{HostTerminal, StreamConsole};
pub use platform::LinuxSimPlatform;
pub use shell::{HostedShell, StreamByteSink, StreamByteSource};
pub use sim::{HostedSimulation, SimBootKernel};
