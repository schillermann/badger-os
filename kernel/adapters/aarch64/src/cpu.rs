use core::fmt;

use badger_core::{AsidSupport, Console, HardwareCapabilities, IommuSupport, PacSupport, Scribe};
#[cfg(feature = "profile-desktop")]
use badger_core::{MachinePower, PowerFault, PowerTransition, PsciConduit};

/// ARM PSCI v0.2+ 32-bit `SYSTEM_OFF` function identifier (DEN 0022D §5.1.9).
#[cfg(feature = "profile-desktop")]
const PSCI_SYSTEM_OFF: u64 = 0x8400_0008;
/// ARM PSCI v0.2+ 32-bit `SYSTEM_RESET` function identifier (DEN 0022D §5.1.10).
#[cfg(feature = "profile-desktop")]
const PSCI_SYSTEM_RESET: u64 = 0x8400_0009;

/// Live representation of an [`Aarch64Cpu`] core's active `CurrentEL` register.
#[derive(Clone, Copy)]
struct CurrentExceptionLevel {
    cpu: Aarch64Cpu,
}

impl CurrentExceptionLevel {
    const fn new(cpu: Aarch64Cpu) -> Self {
        Self { cpu }
    }
}

impl fmt::Display for CurrentExceptionLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let _ = self.cpu.core_id;
        let raw_el: u64;
        // SAFETY: `CurrentEL` is always readable at `EL1`+, with no memory or stack side effects.
        unsafe {
            core::arch::asm!(
                "mrs {}, CurrentEL",
                out(reg) raw_el,
                options(nomem, nostack, preserves_flags),
            );
        }
        match (raw_el >> 2) & 0x3 {
            0 => f.write_str("EL0"),
            1 => f.write_str("EL1"),
            2 => f.write_str("EL2"),
            3 => f.write_str("EL3"),
            bits => write!(f, "EL?({bits})"),
        }
    }
}

/// ARMv8-A (`AArch64`) processor substrate encapsulating `EL1` system-register operations.
#[derive(Clone, Copy)]
pub struct Aarch64Cpu {
    core_id: u8,
}

impl Aarch64Cpu {
    /// Primary code-free constructor binding logical `core_id`.
    pub const fn with_core_id(core_id: u8) -> Self {
        Self { core_id }
    }

    /// Secondary constructor representing primary boot core `0` (`MPIDR` `0.0.0.0`).
    pub const fn new() -> Self {
        Self::with_core_id(0)
    }

    /// Reports the active architecture and exception level onto `console`.
    pub fn announce(self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "Architecture aarch64 active in {}",
            CurrentExceptionLevel::new(self)
        ));
    }

    /// Queries `ID_AA64MMFR0_EL1` and `ID_AA64ISAR1_EL1` to build [`HardwareCapabilities`].
    pub fn capabilities(self) -> HardwareCapabilities {
        let mmfr0: u64;
        let isar1: u64;
        // SAFETY: Architectural feature ID registers `ID_AA64MMFR0_EL1` and `ID_AA64ISAR1_EL1`
        // are read-only `EL1` system registers with zero memory or flag side effects.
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

        let pac = if (isar1 >> 4) & 0xff != 0 {
            PacSupport::Hardware
        } else {
            PacSupport::Absent
        };

        HardwareCapabilities::new(asid, IommuSupport::Absent, pac)
    }

    /// Relaxes the processor until the next event (`wfe`).
    pub fn relax(self) {
        // SAFETY: `wfe` is an architectural hint instruction valid in `EL1` with no side effects.
        unsafe {
            core::arch::asm!("wfe", options(nomem, nostack, preserves_flags));
        }
    }

    /// Suspends execution in low-power standby until a physical interrupt asserts (`dsb sy; wfi`).
    ///
    /// On ARMv8-A, `wfi` wakes as soon as an enabled GIC interrupt (such as the Generic Timer PPI)
    /// becomes pending at the CPU interface even while `PSTATE.I == 1`, avoiding lost-wakeup races.
    pub fn wait_for_interrupt(self) {
        let _ = self.core_id;
        // SAFETY: `dsb sy` drains prior MMIO/system-register writes before `wfi` enters standby;
        // neither instruction mutates memory or processor flags.
        unsafe {
            core::arch::asm!("dsb sy", "wfi", options(nomem, nostack, preserves_flags));
        }
    }

    /// Invokes ARM PSCI v0.2+ `SYSTEM_OFF` via the FDT-discovered `conduit` (`hvc` or `smc`).
    ///
    /// Masks all `DAIF` interrupts, drains prior memory/MMIO writes, issues the PSCI call,
    /// and parks the core in `wfe` if firmware does not terminate execution.
    #[cfg(feature = "profile-desktop")]
    pub fn system_off(self, conduit: PsciConduit) -> ! {
        self.psci_call_noreturn(conduit, PSCI_SYSTEM_OFF)
    }

    /// Invokes ARM PSCI v0.2+ `SYSTEM_RESET` via the FDT-discovered `conduit` (`hvc` or `smc`).
    ///
    /// Masks all `DAIF` interrupts, drains prior memory/MMIO writes, issues the PSCI call,
    /// and parks the core in `wfe` if firmware does not reset the machine.
    #[cfg(feature = "profile-desktop")]
    pub fn system_reset(self, conduit: PsciConduit) -> ! {
        self.psci_call_noreturn(conduit, PSCI_SYSTEM_RESET)
    }

    #[cfg(feature = "profile-desktop")]
    fn psci_call_noreturn(self, conduit: PsciConduit, function_id: u64) -> ! {
        let _ = self.core_id;
        match conduit {
            PsciConduit::Hvc => {
                // SAFETY: Masking `DAIF`, draining writes with `dsb sy; isb`, and issuing PSCI
                // `SYSTEM_OFF`/`SYSTEM_RESET` via `hvc #0` (advertised by FDT `/psci`) is a valid
                // EL1 architectural power call with no stack or Rust memory aliasing hazards.
                unsafe {
                    core::arch::asm!(
                        "msr daifset, #0xf",
                        "dsb sy",
                        "isb",
                        "hvc #0",
                        inout("x0") function_id => _,
                        options(nomem, nostack),
                    );
                }
            }
            PsciConduit::Smc => {
                // SAFETY: Masking `DAIF`, draining writes with `dsb sy; isb`, and issuing PSCI
                // `SYSTEM_OFF`/`SYSTEM_RESET` via `smc #0` (advertised by FDT `/psci`) is a valid
                // EL1 architectural power call with no stack or Rust memory aliasing hazards.
                unsafe {
                    core::arch::asm!(
                        "msr daifset, #0xf",
                        "dsb sy",
                        "isb",
                        "smc #0",
                        inout("x0") function_id => _,
                        options(nomem, nostack),
                    );
                }
            }
        }
        loop {
            self.relax();
        }
    }
}

/// ARM PSCI v0.2+ [`MachinePower`] adapter executing `SYSTEM_OFF` / `SYSTEM_RESET` over a
/// validated Devicetree-discovered conduit (`hvc` or `smc`).
#[cfg(feature = "profile-desktop")]
#[derive(Clone, Copy)]
pub struct PsciMachinePower {
    cpu: Aarch64Cpu,
    conduit: PsciConduit,
}

#[cfg(feature = "profile-desktop")]
impl PsciMachinePower {
    /// Code-free primary constructor binding `cpu` and the validated FDT `conduit`.
    #[must_use]
    pub const fn new(cpu: Aarch64Cpu, conduit: PsciConduit) -> Self {
        Self { cpu, conduit }
    }
}

#[cfg(feature = "profile-desktop")]
impl MachinePower for PsciMachinePower {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        match request {
            PowerTransition::PowerOff => self.cpu.system_off(self.conduit),
            PowerTransition::Restart => self.cpu.system_reset(self.conduit),
        }
    }
}

/// Controlled `EL1` interrupt-unmask gate allowing pending GIC interrupts to vector
/// deterministically through `VBAR_EL1 + 0x280` before re-masking `PSTATE.I`.
#[derive(Clone, Copy)]
pub struct El1IrqWindow {
    cpu: Aarch64Cpu,
}

impl El1IrqWindow {
    /// Primary code-free constructor binding `cpu`.
    pub const fn for_cpu(cpu: Aarch64Cpu) -> Self {
        Self { cpu }
    }

    /// Secondary constructor targeting primary boot core `0`.
    pub const fn new() -> Self {
        Self::for_cpu(Aarch64Cpu::new())
    }

    /// Briefly opens `DAIF.I` across an instruction barrier, then re-masks `DAIF.I`.
    pub fn pulse(self) {
        let _ = self.cpu;
        // SAFETY: `VBAR_EL1` is installed before `El1IrqWindow::pulse` is ever invoked, and
        // the `VBAR_EL1` trampoline preserves all GPR + NEON/SIMD registers and re-masks `I`.
        unsafe {
            core::arch::asm!(
                "msr daifclr, #2",
                "isb",
                "msr daifset, #2",
                options(nostack, preserves_flags),
            );
        }
    }
}
