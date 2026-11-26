#![forbid(unsafe_code)]

//! `adapter-linux-sim` — Runs `badger-core` unmodified as a standard Linux user-space process.

pub mod adapter;
pub mod console;
pub mod sim;

pub use adapter::LinuxSimAdapter;
pub use console::{HostTerminal, StreamConsole};
pub use sim::{HostedSimulation, SimBootKernel};
