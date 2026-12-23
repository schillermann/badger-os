use badger_core::{
    ActiveMicrokernel, AsidCompensatedPlatform, BannerKernel, BoundedSystem, CheckedMmuPlatform,
    ClampedTickReaction, Console, CoreReaction, CountedKernel, CountedLiveKernel, Kernel,
    LoggedKernel, Microkernel, MinBudgetSchedule, PeriodicTimerPlatform, QuantumWindow,
    RoundRobinSchedule, SafeSchedule, ScheduledReaction, Scribe, TaggedConsole, TimerQuantum,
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

/// Named envelope encapsulating counted + logged microkernel execution (`R15`).
struct ObservedSimKernel<'a, P, R> {
    inner: CountedKernel<'a, LoggedKernel<Microkernel<P, R>>>,
}

impl<'a, P, R> ObservedSimKernel<'a, P, R> {
    const fn from_inner(inner: CountedKernel<'a, LoggedKernel<Microkernel<P, R>>>) -> Self {
        Self { inner }
    }

    const fn new(tally: &'a mut usize, platform: P, reaction: R) -> Self {
        Self::from_inner(CountedKernel::new(
            tally,
            LoggedKernel::new(Microkernel::with_reaction(platform, reaction)),
        ))
    }
}

impl<'a, P: badger_core::Platform, R: badger_core::Reaction> Kernel
    for ObservedSimKernel<'a, P, R>
{
    type Live = CountedLiveKernel<'a, ActiveMicrokernel<P, R>>;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        self.inner.boot(console)
    }
}

/// Named envelope encapsulating banner + boot verification over a simulated kernel (`R15`).
struct HostedSimKernel<K> {
    inner: BannerKernel<SimBootKernel<K>>,
}

impl<K> HostedSimKernel<K> {
    const fn from_inner(inner: BannerKernel<SimBootKernel<K>>) -> Self {
        Self { inner }
    }

    const fn new(banner: &'static str, cycles: usize, origin: K) -> Self {
        Self::from_inner(BannerKernel::new(
            banner,
            SimBootKernel::new(cycles, origin),
        ))
    }
}

impl<K: Kernel> Kernel for HostedSimKernel<K> {
    type Live = <BannerKernel<SimBootKernel<K>> as Kernel>::Live;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        self.inner.boot(console)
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
        let mut rr = RoundRobinSchedule::<32>::new();
        let mut safe_schedule = SafeSchedule::new(
            MAX_SIM_DOMAINS,
            MAX_SIM_TASKS,
            SIM_SLICE_WINDOW,
            MAX_SIM_SLICE,
            &mut rr as &mut dyn badger_core::Schedule,
        );
        let mut schedule = MinBudgetSchedule::new(
            MIN_SIM_SLICE,
            &mut safe_schedule as &mut dyn badger_core::Schedule,
        );
        let mut scheduled = ScheduledReaction::new(
            &mut schedule as &mut dyn badger_core::Schedule,
            CoreReaction::new(),
        );
        let mut clamped = ClampedTickReaction::new(
            MAX_SIM_SLICE,
            &mut scheduled as &mut dyn badger_core::Reaction,
        );
        let reaction: &mut dyn badger_core::Reaction = &mut clamped;

        let mut raw_platform = LinuxSimPlatform::new();
        let mut asid_platform =
            AsidCompensatedPlatform::new(&mut raw_platform as &mut dyn badger_core::Platform);
        let mut mmu_platform =
            CheckedMmuPlatform::<_, 64>::new(&mut asid_platform as &mut dyn badger_core::Platform);
        let platform = PeriodicTimerPlatform::new(
            SIM_TICK_QUANTUM,
            &mut mmu_platform as &mut dyn badger_core::Platform,
        );

        let observed = ObservedSimKernel::new(&mut completed_steps, platform, reaction);
        let hosted =
            HostedSimKernel::new("Badger OS - Linux Host Simulator", self.cycles, observed);
        let mut console = BoundedSystem::new(hosted, self.console, self.cycles).run();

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
