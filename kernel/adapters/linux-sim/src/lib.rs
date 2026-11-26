#![forbid(unsafe_code)]

//! `adapter-linux-sim` — Runs `badger-core` unmodified as a standard Linux user-space process.

pub mod console;
pub mod cpu;
pub mod sim;

pub use console::{HostTerminal, StreamConsole};
pub use cpu::LinuxHostCpu;
pub use sim::{HostedSimulation, SimBootKernel};
