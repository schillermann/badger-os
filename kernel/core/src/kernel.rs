use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{DomainId, MonotonicClock};
use crate::platform::{KernelIntent, Platform};
use crate::reaction::{CoreReaction, Reaction, TimeSource};

/// Active, already-booted kernel capable of advancing event/dispatch cycles.
///
/// Separating [`LiveKernel`] from [`Kernel`] eliminates temporal coupling:
/// an unbooted kernel cannot be stepped at compile time.
pub trait LiveKernel {
    /// Polls and processes one normalized [`crate::KernelEvent`] cycle.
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
///
/// Contains zero branching or event-variant `match` logic: each [`LiveKernel::step`]
/// pulls the next event from `platform` and delegates reaction strictly to `reaction`.
pub struct ActiveMicrokernel<P, R = CoreReaction> {
    platform: P,
    reaction: R,
}

impl<P, R: TimeSource> ActiveMicrokernel<P, R> {
    /// Monotonic kernel uptime clock accumulated from [`crate::KernelEvent::TimerTick`] events.
    pub fn uptime(&self) -> MonotonicClock {
        self.reaction.uptime()
    }

    /// Monotonic kernel uptime in nanoseconds.
    pub fn uptime_ns(&self) -> u64 {
        self.uptime().nanos()
    }
}

impl<P: Platform, R: Reaction> LiveKernel for ActiveMicrokernel<P, R> {
    fn step(&mut self) {
        let event = self.platform.next_event();
        self.reaction.react(event, &mut self.platform);
    }
}

/// Pure, hardware-blind microkernel blueprint bound to a [`Platform`] and [`Reaction`].
pub struct Microkernel<P, R = CoreReaction> {
    platform: P,
    reaction: R,
}

impl<P, R> Microkernel<P, R> {
    /// Primary code-free constructor binding `platform` and a custom or decorated `reaction`.
    pub const fn with_reaction(platform: P, reaction: R) -> Self {
        Self { platform, reaction }
    }
}

impl<P> Microkernel<P, CoreReaction> {
    /// Secondary constructor binding `platform` with the standard [`CoreReaction`] envelope.
    pub const fn new(platform: P) -> Self {
        Self::with_reaction(platform, CoreReaction::new())
    }
}

impl<P: Platform, R: Reaction> Kernel for Microkernel<P, R> {
    type Live = ActiveMicrokernel<P, R>;

    fn boot(mut self, console: &mut dyn Console) -> Self::Live {
        {
            let mut cpu_console = TaggedConsole::new(&mut *console, "[CPU ] ");
            self.platform.announce(&mut cpu_console);
        }
        {
            let mut caps_console = TaggedConsole::new(&mut *console, "[CAPS] ");
            self.platform.capabilities().announce(&mut caps_console);
        }
        self.platform
            .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
            .expect("bootstrap DomainId::KERNEL activation failed");

        ActiveMicrokernel {
            platform: self.platform,
            reaction: self.reaction,
        }
    }
}

/// Runtime decorator tallying executed [`LiveKernel::step`] cycles into an external `tally`.
pub struct CountedLiveKernel<'a, L> {
    tally: &'a mut usize,
    origin: L,
}

impl<'a, L> CountedLiveKernel<'a, L> {
    /// Wraps `origin` so each [`LiveKernel::step`] increments `tally`.
    pub const fn new(tally: &'a mut usize, origin: L) -> Self {
        Self { tally, origin }
    }
}

impl<L: LiveKernel> LiveKernel for CountedLiveKernel<'_, L> {
    fn step(&mut self) {
        *self.tally = self.tally.saturating_add(1);
        self.origin.step();
    }
}

/// Boot-to-runtime decorator wrapping the resulting [`Kernel::Live`] inside [`CountedLiveKernel`].
pub struct CountedKernel<'a, K> {
    tally: &'a mut usize,
    origin: K,
}

impl<'a, K> CountedKernel<'a, K> {
    /// Wraps `origin` so all runtime cycles after boot are tallied in `tally`.
    pub const fn new(tally: &'a mut usize, origin: K) -> Self {
        Self { tally, origin }
    }
}

impl<'a, K: Kernel> Kernel for CountedKernel<'a, K> {
    type Live = CountedLiveKernel<'a, K::Live>;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        CountedLiveKernel::new(self.tally, self.origin.boot(console))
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

/// Zero-sized [`LiveKernel`] performing no work on [`LiveKernel::step`], enabling pre-boot
/// [`Kernel`] decorators to run as standalone stages without nesting deep generic towers (`R15`).
#[derive(Clone, Copy, Debug, Default)]
pub struct IdleLiveKernel;

impl IdleLiveKernel {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl LiveKernel for IdleLiveKernel {
    fn step(&mut self) {}
}

/// [`Kernel`] adapter bridging an already-booted [`LiveKernel`] (such as `&mut dyn LiveKernel`)
/// into subsequent post-boot [`Kernel`] stages so multi-stage boot pipelines compose flat (`R15`).
pub struct BootedKernel<L> {
    live: L,
}

impl<L> BootedKernel<L> {
    /// Code-free primary constructor wrapping an already-booted `live` kernel.
    #[must_use]
    pub const fn new(live: L) -> Self {
        Self { live }
    }
}

impl<L: LiveKernel> Kernel for BootedKernel<L> {
    type Live = L;

    fn boot(self, _console: &mut dyn Console) -> Self::Live {
        self.live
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
    use crate::capabilities::{AsidSupport, HardwareCapabilities, IommuSupport, PacSupport};
    use crate::console::{FakeConsole, SafeSerialConsole};
    use crate::domain::IrqLine;
    use crate::event::{AccessAttempt, FaultKind, KernelEvent, PageFaultRecord};
    use crate::platform::{AsidCompensatedPlatform, FakePlatform};
    use crate::reaction::LoggedFaultReaction;

    #[test]
    fn microkernel_negotiates_capabilities_activates_domain_and_handles_events() {
        let mut output = FakeConsole::<512>::new();
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut platform = FakePlatform::<4, 8>::new("fake64", "EL1", caps);
        platform.push_event(KernelEvent::TimerTick {
            delta_ns: 1_000_000,
        });
        platform.push_event(KernelEvent::Interrupt(IrqLine::new(30)));

        let mut observed_steps = 0;

        let mut console = SafeSerialConsole::new(&mut output);
        let mut compensated = AsidCompensatedPlatform::new(&mut platform as &mut dyn Platform);
        let micro = Microkernel::new(&mut compensated as &mut dyn Platform);
        let mut live = BannerKernel::new("Badger OS - Phase 1 Test", LoggedKernel::new(micro))
            .boot(&mut console);
        BoundedSystem::new(
            CountedKernel::new(
                &mut observed_steps,
                BootedKernel::new(&mut live as &mut dyn LiveKernel),
            ),
            console,
            3,
        )
        .run();

        assert_eq!(observed_steps, 3);
        assert_eq!(platform.poll_count(), 3);
        assert_eq!(
            platform.recorded_intents(),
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
    fn active_microkernel_delegates_step_to_decorated_reaction_and_tracks_uptime() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut platform = FakePlatform::<4, 4>::new("sim64", "RING0", caps);
        platform.push_event(KernelEvent::TimerTick { delta_ns: 250_000 });
        platform.push_event(KernelEvent::PageFault(PageFaultRecord::new(
            0x0,
            AccessAttempt::Read,
            FaultKind::Unmapped,
        )));
        platform.push_event(KernelEvent::TimerTick { delta_ns: 750_000 });

        let mut boot_sink = FakeConsole::<256>::new();
        let mut fault_sink = FakeConsole::<128>::new();
        {
            let mut live = Microkernel::with_reaction(
                &mut platform,
                LoggedFaultReaction::new(&mut fault_sink, CoreReaction::new()),
            )
            .boot(&mut boot_sink);
            live.step();
            live.step();
            live.step();
            assert_eq!(live.uptime_ns(), 1_000_000);
        }

        assert_eq!(
            fault_sink.text().unwrap(),
            "[FAULT] addr=0x0000000000000000 attempt=read kind=unmapped\n"
        );
    }
}
