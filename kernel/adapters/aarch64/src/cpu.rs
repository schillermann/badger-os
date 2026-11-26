use core::fmt;

use badger_core::{AsidSupport, Console, HardwareCapabilities, IommuSupport, PacSupport, Scribe};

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

/// ARMv8-A (`AArch64`) processor substrate encapsulating `EL1` system-register operations.
#[derive(Clone, Copy)]
pub struct Aarch64Cpu {
    _private: (),
}

impl Aarch64Cpu {
    /// Constructs a handle representing the active AArch64 CPU core.
    pub const fn new() -> Self {
        Self { _private: () }
    }

    /// Reports the active architecture and exception level onto `console`.
    pub fn announce(self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "Architecture aarch64 active in {}",
            ExceptionLevel::current()
        ));
    }

    /// Queries `ID_AA64MMFR0_EL1` and `ID_AA64ISAR1_EL1` to build [`HardwareCapabilities`].
    pub fn capabilities(self) -> HardwareCapabilities {
        let mmfr0: u64;
        let isar1: u64;
        unsafe {
            core::arch::asm!(
                "mrs {0}, id_aa64mmfr0_el1",
                "mrs {1}, id_aa64isar1_el1",
                out(reg) mmfr0,
                out(reg) isar1,
                options(nomem, nostack, preserves_flags),
            );
        }

        let asid = match (mmfr0 >> 4) & 0xf {
            0b0000 => AsidSupport::Hardware { bits: 8 },
            0b0010 => AsidSupport::Hardware { bits: 16 },
            _ => AsidSupport::Absent,
        };

        // APA (bits [7:4]) or API (bits [11:8]) non-zero indicates ARMv8.3+ Pointer Auth.
        let pac = if (isar1 >> 4) & 0xff != 0 {
            PacSupport::Hardware
        } else {
            PacSupport::Absent
        };

        // System SMMU discovery arrives with FDT parsing; conservatively report Absent until bound.
        HardwareCapabilities::new(asid, IommuSupport::Absent, pac)
    }

    /// Invalidates all EL1 stage-1 TLB entries (`tlbi vmalle1`) with synchronization barriers.
    pub fn flush_tlb_el1(self) {
        unsafe {
            core::arch::asm!(
                "tlbi vmalle1",
                "dsb ish",
                "isb",
                options(nostack, preserves_flags),
            );
        }
    }

    /// Relaxes the processor until the next event (`wfe`).
    pub fn relax(self) {
        unsafe {
            core::arch::asm!("wfe", options(nomem, nostack, preserves_flags));
        }
    }
}
