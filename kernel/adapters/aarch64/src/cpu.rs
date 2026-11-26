use core::fmt;

use badger_core::{Console, Machine, Scribe};

/// ARMv8-A hardware exception level decoded from `CurrentEL`.
#[derive(Clone, Copy)]
enum ExceptionLevel {
    El0,
    El1,
    El2,
    El3,
    Unrecognized(u64),
}

impl ExceptionLevel {
    fn current() -> Self {
        let raw_el: u64;
        unsafe {
            core::arch::asm!(
                "mrs {}, CurrentEL",
                out(reg) raw_el,
                options(nomem, nostack, preserves_flags),
            );
        }
        match (raw_el >> 2) & 0x3 {
            0 => Self::El0,
            1 => Self::El1,
            2 => Self::El2,
            3 => Self::El3,
            other => Self::Unrecognized(other),
        }
    }
}

impl fmt::Display for ExceptionLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::El0 => f.write_str("EL0"),
            Self::El1 => f.write_str("EL1"),
            Self::El2 => f.write_str("EL2"),
            Self::El3 => f.write_str("EL3"),
            Self::Unrecognized(bits) => write!(f, "EL?({bits})"),
        }
    }
}

/// ARMv8-A (`AArch64`) processor substrate implementing [`Machine`].
pub struct Aarch64Cpu {
    _private: (),
}

impl Aarch64Cpu {
    /// Constructs a handle representing the active AArch64 CPU core.
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

impl Machine for Aarch64Cpu {
    fn announce(&self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "Architecture aarch64 active in {}",
            ExceptionLevel::current()
        ));
    }

    fn relax(&mut self) {
        unsafe {
            core::arch::asm!("wfe", options(nomem, nostack, preserves_flags));
        }
    }
}
