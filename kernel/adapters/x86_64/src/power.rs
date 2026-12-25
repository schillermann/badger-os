//! Shared Ring-0 ACPI power-transition and low-power idle-halt primitives for `adapter-x86_64`
//! (available in both `profile-desktop` and `profile-headless`).

use core::arch::asm;

#[cfg(feature = "profile-desktop")]
use badger_compositor::InputEvent;
use badger_core::{MachinePower, PowerFault, PowerTransition};
use badger_x86_64::{AcpiPowerController, FadtPowerDescriptor};

#[cfg(feature = "profile-desktop")]
use crate::trap;
use crate::{CpuHalt, HardwarePortBus};

/// Low-power Ring-0 CPU sleep waiting until the next APIC timer or PS/2 interrupt wakes the core.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct IrqIdleSleep;

impl IrqIdleSleep {
    /// Code-free primary constructor.
    pub(crate) const fn new() -> Self {
        Self
    }

    /// Halts the CPU with interrupts enabled until the next hardware IRQ arrives.
    pub(crate) fn pause(&self) {
        #[cfg(feature = "profile-desktop")]
        let _ = trap::take_pending_irq_mask();
        // SAFETY: Ring-0 low-power sleep until next APIC timer / PS/2 / serial IRQ wakes the CPU.
        unsafe {
            asm!("sti", "hlt", options(nomem, nostack));
        }
    }
}

/// Hardware [`MachinePower`] adapter routing Trusted-Path Power modals, serial commands, and
/// emergency shortcuts through ACPI `FACP` S5 shutdown / reset registers.
#[derive(Clone, Copy)]
pub(crate) struct AcpiPowerMachine {
    fadt: Option<FadtPowerDescriptor>,
}

impl AcpiPowerMachine {
    /// Code-free primary constructor.
    pub(crate) const fn new(fadt: Option<FadtPowerDescriptor>) -> Self {
        Self { fadt }
    }

    /// Executes an immediate ACPI power transition and halts forever if firmware does not cut power.
    pub(crate) fn execute_now(&self, transition: PowerTransition) -> ! {
        let mut power = AcpiPowerController::new(HardwarePortBus, self.fadt);
        match transition {
            PowerTransition::PowerOff => {
                let _ = power.shutdown_s5();
            }
            PowerTransition::Restart => {
                let _ = power.reboot();
            }
        }
        CpuHalt::new().forever()
    }

    /// Handles emergency `Ctrl+Alt+P` (power off) and `Ctrl+Alt+R` (reboot) hardware shortcuts.
    #[cfg(feature = "profile-desktop")]
    pub(crate) fn handle_emergency_shortcut(self, input: InputEvent) {
        if let InputEvent::Key(stroke) = input {
            let mods = stroke.modifiers();
            if mods.ctrl() && mods.alt() {
                match stroke.resolved_char() {
                    Some('p' | 'P') => self.execute_now(PowerTransition::PowerOff),
                    Some('r' | 'R') => self.execute_now(PowerTransition::Restart),
                    _ => {}
                }
            }
        }
    }
}

impl MachinePower for AcpiPowerMachine {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        self.execute_now(request)
    }
}
