use badger_core::{
    AsidCompensatedPlatform, BannerKernel, BoundedSystem, CheckedMmuPlatform, ClampedTickReaction,
    Console, CoreReaction, CountedKernel, Kernel, LoggedKernel, Microkernel, MinBudgetSchedule,
    PeriodicTimerPlatform, QuantumWindow, RoundRobinSchedule, SafeSchedule, ScheduledReaction,
    Scribe, TaggedConsole, TimerQuantum,
};

use crate::platform::LinuxSimPlatform;

const MAX_SIM_DOMAINS: u16 = 64;
const MAX_SIM_TASKS: u16 = 32;

const MIN_SIM_SLICE: TimerQuantum = match TimerQuantum::from_micros(50) {
    Some(q) => q,
    None => unreachable!(),
};
const SIM_TICK_QUANTUM: TimerQuantum = match TimerQuantum::from_millis(10) {
    Some(q) => q,
    None => unreachable!(),
};
const MAX_SIM_SLICE: TimerQuantum = match TimerQuantum::from_millis(250) {
    Some(q) => q,
    None => unreachable!(),
};
const SIM_SLICE_WINDOW: QuantumWindow = match QuantumWindow::new(MIN_SIM_SLICE, MAX_SIM_SLICE) {
    Some(w) => w,
    None => unreachable!(),
};

/// Decorator reporting Linux simulation bootstrap parameters prior to `origin.boot(...)`.
pub struct SimBootKernel<K> {
    scheduled_cycles: usize,
    origin: K,
}

impl<K> SimBootKernel<K> {
    /// Wraps `origin` with simulation bootstrap diagnostics.
    pub const fn new(scheduled_cycles: usize, origin: K) -> Self {
        Self {
            scheduled_cycles,
            origin,
        }
    }
}

impl<K: Kernel> Kernel for SimBootKernel<K> {
    type Live = K::Live;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        Scribe::new(TaggedConsole::new(&mut *console, "[SIM ] ")).inscribe_line(format_args!(
            "Hosted Linux simulator attached (budget: {} cycles)",
            self.scheduled_cycles
        ));
        self.origin.boot(console)
    }
}

/// Composed host simulation appliance driving unmodified `badger-core` inside a Linux process.
pub struct HostedSimulation<C> {
    console: C,
    cycles: usize,
}

impl<C> HostedSimulation<C> {
    /// Binds `console` and `cycles` into a deterministic simulation run.
    pub const fn new(console: C, cycles: usize) -> Self {
        Self { console, cycles }
    }
}

impl<C: Console> HostedSimulation<C> {
    /// Boots the decorated microkernel, executes `cycles` steps, and logs completion.
    pub fn run(self) {
        let mut completed_steps = 0;
        let schedule = MinBudgetSchedule::new(
            MIN_SIM_SLICE,
            SafeSchedule::new(
                MAX_SIM_DOMAINS,
                MAX_SIM_TASKS,
                SIM_SLICE_WINDOW,
                MAX_SIM_SLICE,
                RoundRobinSchedule::<32>::new(),
            ),
        );
        let reaction = ClampedTickReaction::new(
            MAX_SIM_SLICE,
            ScheduledReaction::new(schedule, CoreReaction::new()),
        );

        let mut console = BoundedSystem::new(
            BannerKernel::new(
                "Badger OS - Linux Host Simulator",
                SimBootKernel::new(
                    self.cycles,
                    CountedKernel::new(
                        &mut completed_steps,
                        LoggedKernel::new(Microkernel::with_reaction(
                            PeriodicTimerPlatform::new(
                                SIM_TICK_QUANTUM,
                                CheckedMmuPlatform::<_, 64>::new(AsidCompensatedPlatform::new(
                                    LinuxSimPlatform::new(),
                                )),
                            ),
                            reaction,
                        )),
                    ),
                ),
            ),
            self.console,
            self.cycles,
        )
        .run();

        Scribe::new(TaggedConsole::new(&mut console, "[SIM ] ")).inscribe_line(format_args!(
            "Completed {completed_steps} simulated idle cycles; exiting cleanly."
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::StreamConsole;
    use badger_core::SanitizedConsole;

    #[test]
    fn hosted_simulation_boots_badger_core_and_completes_budget() {
        let mut raw = Vec::new();
        HostedSimulation::new(SanitizedConsole::new(StreamConsole::new(&mut raw)), 5).run();

        let text = String::from_utf8(raw).unwrap();
        assert!(text.contains("Badger OS - Linux Host Simulator\n"));
        assert!(text.contains("[SIM ] Hosted Linux simulator attached (budget: 5 cycles)\n"));
        assert!(text.contains("[CORE] Hardware-blind badger-core initialized\n"));
        assert!(text.contains("(linux-sim) active in host user-space\n"));
        assert!(text.contains("[CAPS] ASID: absent (software flush) | IOMMU: absent (DMA policy: forbid(unsafe_code)) | PAC: absent\n"));
        assert!(text.contains("[OK  ] Kernel up and running (idle loop).\n"));
        assert!(text.contains("[SIM ] Completed 5 simulated idle cycles; exiting cleanly.\n"));
    }
}
