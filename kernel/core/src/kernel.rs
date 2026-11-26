use crate::adapter::{Adapter, KernelIntent};
use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::DomainId;
use crate::event::KernelEvent;

/// Active, already-booted kernel capable of advancing event/dispatch cycles.
///
/// Separating [`LiveKernel`] from [`Kernel`] eliminates temporal coupling:
/// an unbooted kernel cannot be stepped at compile time.
pub trait LiveKernel {
    /// Polls and processes one normalized [`KernelEvent`] cycle.
    fn step(&mut self);
}

impl<L: LiveKernel + ?Sized> LiveKernel for &mut L {
    fn step(&mut self) {
        (**self).step();
    }
}

/// Unbooted kernel blueprint whose [`Kernel::boot`] transitions ownership into [`Self::Live`].
pub trait Kernel {
    /// Concrete [`LiveKernel`] produced once bootstrap completes.
    type Live: LiveKernel;

    /// Performs one-time bootstrap initialization and returns the running [`Self::Live`] instance.
    fn boot(self, console: &mut dyn Console) -> Self::Live;
}

/// Booted runtime state of [`Microkernel`].
pub struct ActiveMicrokernel<A> {
    adapter: A,
    uptime_ns: u64,
}

impl<A> ActiveMicrokernel<A> {
    /// Monotonic kernel uptime accumulated from [`KernelEvent::TimerTick`] events.
    pub const fn uptime_ns(&self) -> u64 {
        self.uptime_ns
    }
}

impl<A: Adapter> LiveKernel for ActiveMicrokernel<A> {
    fn step(&mut self) {
        match self.adapter.next_event() {
            KernelEvent::TimerTick { delta_ns } => {
                self.uptime_ns = self.uptime_ns.saturating_add(delta_ns);
            }
            KernelEvent::Interrupt(irq) => {
                self.adapter
                    .apply(KernelIntent::AcknowledgeIrq(irq))
                    .expect("failed to acknowledge hardware IRQ");
            }
            KernelEvent::Syscall(_) | KernelEvent::PageFault { .. } | KernelEvent::IdleWake => {}
        }
    }
}

/// Pure, hardware-blind microkernel blueprint bound to an abstract [`Adapter`].
pub struct Microkernel<A> {
    adapter: A,
}

impl<A> Microkernel<A> {
    /// Constructs an unbooted microkernel bound to `adapter`.
    pub const fn new(adapter: A) -> Self {
        Self { adapter }
    }
}

impl<A: Adapter> Kernel for Microkernel<A> {
    type Live = ActiveMicrokernel<A>;

    fn boot(mut self, console: &mut dyn Console) -> Self::Live {
        {
            let mut cpu_console = TaggedConsole::new(&mut *console, "[CPU ] ");
            self.adapter.announce(&mut cpu_console);
        }
        {
            let mut caps_console = TaggedConsole::new(&mut *console, "[CAPS] ");
            self.adapter.capabilities().announce(&mut caps_console);
        }
        self.adapter
            .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
            .expect("bootstrap DomainId::KERNEL activation failed");

        ActiveMicrokernel {
            adapter: self.adapter,
            uptime_ns: 0,
        }
    }
}

/// Runtime decorator counting executed [`LiveKernel::step`] cycles into an external counter.
pub struct CountedLiveKernel<'a, L> {
    counter: &'a mut usize,
    origin: L,
}

impl<'a, L> CountedLiveKernel<'a, L> {
    /// Wraps `origin` so each [`LiveKernel::step`] increments `counter`.
    pub const fn new(counter: &'a mut usize, origin: L) -> Self {
        Self { counter, origin }
    }
}

impl<L: LiveKernel> LiveKernel for CountedLiveKernel<'_, L> {
    fn step(&mut self) {
        *self.counter = self.counter.saturating_add(1);
        self.origin.step();
    }
}

/// Boot-to-runtime decorator wrapping the resulting [`Kernel::Live`] inside [`CountedLiveKernel`].
pub struct CountedKernel<'a, K> {
    counter: &'a mut usize,
    origin: K,
}

impl<'a, K> CountedKernel<'a, K> {
    /// Wraps `origin` so all runtime cycles after boot are tallied in `counter`.
    pub const fn new(counter: &'a mut usize, origin: K) -> Self {
        Self { counter, origin }
    }
}

impl<'a, K: Kernel> Kernel for CountedKernel<'a, K> {
    type Live = CountedLiveKernel<'a, K::Live>;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        CountedLiveKernel::new(self.counter, self.origin.boot(console))
    }
}

/// Decorator printing an ASCII header banner to `console` prior to `origin.boot(...)`.
pub struct BannerKernel<K> {
    title: &'static str,
    origin: K,
}

impl<K> BannerKernel<K> {
    /// Wraps `origin` with a boot banner displaying `title`.
    pub const fn new(title: &'static str, origin: K) -> Self {
        Self { title, origin }
    }
}

impl<K: Kernel> Kernel for BannerKernel<K> {
    type Live = K::Live;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        let mut scribe = Scribe::new(&mut *console);
        scribe.println("");
        scribe.println("========================================");
        scribe.inscribe_line(format_args!("  {}", self.title));
        scribe.println("========================================");
        self.origin.boot(console)
    }
}

/// Decorator recording `badger-core` bootstrap entry and idle-loop readiness around `origin`.
pub struct LoggedKernel<K> {
    origin: K,
}

impl<K> LoggedKernel<K> {
    /// Wraps `origin` with structured `[CORE]` and `[OK  ]` lifecycle milestones.
    pub const fn new(origin: K) -> Self {
        Self { origin }
    }
}

impl<K: Kernel> Kernel for LoggedKernel<K> {
    type Live = K::Live;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        Scribe::new(TaggedConsole::new(&mut *console, "[CORE] "))
            .println("Hardware-blind badger-core initialized");
        let live = self.origin.boot(console);
        Scribe::new(TaggedConsole::new(&mut *console, "[OK  ] "))
            .println("Kernel up and running (idle loop).");
        live
    }
}

/// Bare-metal operating-system appliance running [`Kernel`] in an eternal loop.
pub struct EternalSystem<K, C> {
    kernel: K,
    console: C,
}

impl<K, C> EternalSystem<K, C> {
    /// Binds `kernel` and `console` into a non-returning bare-metal appliance.
    pub const fn new(kernel: K, console: C) -> Self {
        Self { kernel, console }
    }
}

impl<K: Kernel, C: Console> EternalSystem<K, C> {
    /// Boots the kernel and enters the non-returning execution loop.
    pub fn run(mut self) -> ! {
        let mut live = self.kernel.boot(&mut self.console);
        loop {
            live.step();
        }
    }
}

/// Deterministic operating-system appliance executing a fixed cycle budget before halting.
pub struct BoundedSystem<K, C> {
    kernel: K,
    console: C,
    cycles: usize,
}

impl<K, C> BoundedSystem<K, C> {
    /// Binds `kernel`, `console`, and a finite `cycles` budget without side effects.
    pub const fn new(kernel: K, console: C, cycles: usize) -> Self {
        Self {
            kernel,
            console,
            cycles,
        }
    }
}

impl<K: Kernel, C: Console> BoundedSystem<K, C> {
    /// Boots the kernel, executes `cycles` steps, and returns `console` for inspection.
    pub fn run(mut self) -> C {
        let mut live = self.kernel.boot(&mut self.console);
        for _ in 0..self.cycles {
            live.step();
        }
        self.console
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{AsidCompensatedAdapter, FkAdapter};
    use crate::capabilities::{AsidSupport, HardwareCapabilities, IommuSupport, PacSupport};
    use crate::console::{FkConsole, SafeSerialConsole};
    use crate::domain::IrqLine;

    #[test]
    fn microkernel_negotiates_capabilities_activates_domain_and_handles_events() {
        let mut output = FkConsole::<512>::new();
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut adapter = FkAdapter::<4, 8>::new("fake64", "EL1", caps);
        adapter.push_event(KernelEvent::TimerTick {
            delta_ns: 1_000_000,
        });
        adapter.push_event(KernelEvent::Interrupt(IrqLine::new(30)));

        let mut observed_steps = 0;

        BoundedSystem::new(
            BannerKernel::new(
                "Badger OS - Phase 1 Test",
                CountedKernel::new(
                    &mut observed_steps,
                    LoggedKernel::new(Microkernel::new(AsidCompensatedAdapter::new(&mut adapter))),
                ),
            ),
            SafeSerialConsole::new(&mut output),
            3,
        )
        .run();

        assert_eq!(observed_steps, 3);
        assert_eq!(adapter.poll_count(), 3);
        assert_eq!(
            adapter.recorded_intents(),
            &[KernelIntent::AcknowledgeIrq(IrqLine::new(30))]
        );

        let rendered = output.text().unwrap();
        assert!(rendered.contains("Badger OS - Phase 1 Test\r\n"));
        assert!(rendered.contains("[CPU ] Architecture fake64 active in EL1\r\n"));
        assert!(rendered.contains(
            "[CAPS] ASID: 16-bit hardware | IOMMU: absent (DMA policy: forbid(unsafe_code)) | PAC: absent\r\n"
        ));
        assert!(rendered.contains("[OK  ] Kernel up and running (idle loop).\r\n"));
    }

    #[test]
    fn active_microkernel_accumulates_monotonic_uptime_from_timer_ticks() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut adapter = FkAdapter::<4, 4>::new("sim64", "RING0", caps);
        adapter.push_event(KernelEvent::TimerTick { delta_ns: 250_000 });
        adapter.push_event(KernelEvent::TimerTick { delta_ns: 750_000 });

        let mut sink = FkConsole::<256>::new();
        let mut live = Microkernel::new(&mut adapter).boot(&mut sink);
        live.step();
        live.step();
        assert_eq!(live.uptime_ns(), 1_000_000);
    }
}
