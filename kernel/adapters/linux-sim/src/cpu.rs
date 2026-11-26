use std::thread;

use badger_core::{Console, Machine, Scribe};

/// Hosted Linux process substrate implementing [`Machine`] in unprivileged user space.
#[derive(Clone, Copy, Default)]
pub struct LinuxHostCpu {
    _private: (),
}

impl LinuxHostCpu {
    /// Constructs a handle representing the simulated host processor.
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

impl Machine for LinuxHostCpu {
    fn announce(&self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "Architecture {} (linux-sim) active in host user-space",
            std::env::consts::ARCH
        ));
    }

    fn relax(&mut self) {
        thread::yield_now();
    }
}
