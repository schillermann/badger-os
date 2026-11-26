use core::fmt;

use crate::capabilities::{HardwareCapabilities, TlbDiscipline};
use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{DomainId, FrameAddress, IrqLine, PageAccess, VirtualPage};
use crate::event::KernelEvent;

/// High-level architectural intent issued by `badger-core` to the active [`Adapter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelIntent {
    /// Switches the active MMU protection domain (`TTBR0` / `satp` / `CR3`).
    ActivateDomain(DomainId),
    /// Installs or updates a 4 KiB page translation inside `domain` with strict `W^X` `access`.
    MapPage {
        domain: DomainId,
        page: VirtualPage,
        frame: FrameAddress,
        access: PageAccess,
    },
    /// Removes the translation at `page` inside `domain` and invalidates its TLB entry.
    UnmapPage { domain: DomainId, page: VirtualPage },
    /// Flushes non-global TLB entries (emitted transparently on ASID-less silicon).
    FlushTlb,
    /// Signals end-of-interrupt (EOI) completion for `IrqLine` on the interrupt controller.
    AcknowledgeIrq(IrqLine),
}

impl fmt::Display for KernelIntent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ActivateDomain(id) => write!(f, "ActivateDomain({})", id.raw()),
            Self::MapPage {
                domain,
                page,
                frame,
                access,
            } => write!(
                f,
                "MapPage(dom={}, vpage={:#x}, frame={:#x}, {:?})",
                domain.raw(),
                page.raw(),
                frame.raw(),
                access
            ),
            Self::UnmapPage { domain, page } => {
                write!(
                    f,
                    "UnmapPage(dom={}, vpage={:#x})",
                    domain.raw(),
                    page.raw()
                )
            }
            Self::FlushTlb => f.write_str("FlushTlb"),
            Self::AcknowledgeIrq(irq) => write!(f, "AcknowledgeIrq({})", irq.raw()),
        }
    }
}

/// Failure reason returned when an [`Adapter`] cannot fulfill a [`KernelIntent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterFault {
    /// Hardware MMU page tables have not been initialized yet (early bootstrap stage).
    MmuNotReady,
    /// Adapter ran out of internal page-table descriptor frames.
    PageTableExhausted,
    /// `UnmapPage` targeted a virtual page that had no active mapping.
    NotMapped,
    /// Unknown or unroutable hardware interrupt line.
    InvalidIrq,
}

/// Hardware-inversion contract separating `badger-core` from CPU/MMU/IRQ silicon details.
///
/// Implementations (`Aarch64Adapter`, `LinuxSimAdapter`, [`FkAdapter`]) can be composed
/// with decorators such as [`AsidCompensatedAdapter`] and [`TracedAdapter`].
pub trait Adapter {
    /// Reports the active CPU architecture and execution ring onto `console` (*Tell, Don't Ask*).
    fn announce(&self, console: &mut dyn Console);

    /// Returns the negotiated silicon feature and security-enforcement profile.
    fn capabilities(&self) -> HardwareCapabilities;

    /// Awaits or polls the next normalized [`KernelEvent`] from the hardware or simulator.
    fn next_event(&mut self) -> KernelEvent;

    /// Applies a protection-domain, MMU, or interrupt [`KernelIntent`].
    fn apply(&mut self, intent: KernelIntent) -> Result<(), AdapterFault>;
}

impl<A: Adapter + ?Sized> Adapter for &mut A {
    fn announce(&self, console: &mut dyn Console) {
        (**self).announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        (**self).capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        (**self).next_event()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), AdapterFault> {
        (**self).apply(intent)
    }
}

/// Compensating [`Adapter`] decorator transparently handling missing hardware ASIDs.
///
/// Implements the fallback rule in `docs/ARCHITECTURE.md` without polluting `badger-core`:
/// - Elides redundant `ActivateDomain` calls when the target domain is already active.
/// - Automatically appends `KernelIntent::FlushTlb` on domain switches when the underlying
///   silicon reports [`TlbDiscipline::FlushOnDomainSwitch`].
pub struct AsidCompensatedAdapter<A> {
    active_domain: DomainId,
    origin: A,
}

impl<A> AsidCompensatedAdapter<A> {
    /// Wraps `origin` starting in [`DomainId::KERNEL`].
    pub const fn new(origin: A) -> Self {
        Self {
            active_domain: DomainId::KERNEL,
            origin,
        }
    }
}

impl<A: Adapter> Adapter for AsidCompensatedAdapter<A> {
    fn announce(&self, console: &mut dyn Console) {
        self.origin.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.origin.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        self.origin.next_event()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), AdapterFault> {
        match intent {
            KernelIntent::ActivateDomain(target) if target == self.active_domain => Ok(()),
            KernelIntent::ActivateDomain(target) => {
                self.origin.apply(KernelIntent::ActivateDomain(target))?;
                self.active_domain = target;
                if self.origin.capabilities().tlb_discipline() == TlbDiscipline::FlushOnDomainSwitch
                {
                    self.origin.apply(KernelIntent::FlushTlb)?;
                }
                Ok(())
            }
            other => self.origin.apply(other),
        }
    }
}

/// Diagnostic [`Adapter`] decorator logging every applied [`KernelIntent`] onto a [`Console`].
pub struct TracedAdapter<A, C> {
    origin: A,
    trace_console: C,
}

impl<A, C> TracedAdapter<A, C> {
    /// Wraps `origin` so every [`Adapter::apply`] call is recorded onto `trace_console`.
    pub const fn new(origin: A, trace_console: C) -> Self {
        Self {
            origin,
            trace_console,
        }
    }
}

impl<A: Adapter, C: Console> Adapter for TracedAdapter<A, C> {
    fn announce(&self, console: &mut dyn Console) {
        self.origin.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.origin.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        self.origin.next_event()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), AdapterFault> {
        let outcome = self.origin.apply(intent);
        Scribe::new(TaggedConsole::new(&mut self.trace_console, "[INTENT] "))
            .inscribe_line(format_args!("{intent} -> {outcome:?}"));
        outcome
    }
}

/// Scripted `no_std` queue of [`KernelEvent`]s replayed by [`FkAdapter`].
struct EventScript<const N: usize> {
    events: [KernelEvent; N],
    len: usize,
    cursor: usize,
    polls: usize,
}

impl<const N: usize> EventScript<N> {
    const fn new() -> Self {
        Self {
            events: [KernelEvent::IdleWake; N],
            len: 0,
            cursor: 0,
            polls: 0,
        }
    }

    fn push(&mut self, event: KernelEvent) {
        assert!(self.len < N, "FkAdapter scripted event queue exhausted");
        self.events[self.len] = event;
        self.len += 1;
    }

    fn next(&mut self) -> KernelEvent {
        self.polls += 1;
        if self.cursor < self.len {
            let ev = self.events[self.cursor];
            self.cursor += 1;
            ev
        } else {
            KernelEvent::IdleWake
        }
    }
}

/// Fail-fast `no_std` journal recording [`KernelIntent`]s applied to [`FkAdapter`].
struct IntentJournal<const N: usize> {
    entries: [KernelIntent; N],
    len: usize,
}

impl<const N: usize> IntentJournal<N> {
    const fn new() -> Self {
        Self {
            entries: [KernelIntent::FlushTlb; N],
            len: 0,
        }
    }

    fn record(&mut self, intent: KernelIntent) {
        assert!(self.len < N, "FkAdapter intent log exhausted");
        self.entries[self.len] = intent;
        self.len += 1;
    }

    fn as_slice(&self) -> &[KernelIntent] {
        &self.entries[..self.len]
    }
}

/// First-class fake [`Adapter`] (`FkAdapter`) for deterministic `no_std` unit testing.
///
/// Replays a scripted sequence of `KernelEvent`s (defaulting to [`KernelEvent::IdleWake`]
/// once exhausted) and records every issued [`KernelIntent`] with fail-fast capacity checks.
pub struct FkAdapter<const MAX_EVENTS: usize, const MAX_INTENTS: usize> {
    banner: (&'static str, &'static str),
    capabilities: HardwareCapabilities,
    script: EventScript<MAX_EVENTS>,
    journal: IntentJournal<MAX_INTENTS>,
}

impl<const MAX_EVENTS: usize, const MAX_INTENTS: usize> FkAdapter<MAX_EVENTS, MAX_INTENTS> {
    /// Constructs a fake adapter with the given identity labels and [`HardwareCapabilities`].
    pub const fn new(
        architecture: &'static str,
        privilege: &'static str,
        capabilities: HardwareCapabilities,
    ) -> Self {
        Self {
            banner: (architecture, privilege),
            capabilities,
            script: EventScript::new(),
            journal: IntentJournal::new(),
        }
    }

    /// Enqueues a scripted [`KernelEvent`] to be returned by [`Adapter::next_event`].
    pub fn push_event(&mut self, event: KernelEvent) {
        self.script.push(event);
    }

    /// Returns the recorded slice of [`KernelIntent`]s applied so far.
    pub fn recorded_intents(&self) -> &[KernelIntent] {
        self.journal.as_slice()
    }

    /// Returns the total number of [`Adapter::next_event`] polls performed.
    pub const fn poll_count(&self) -> usize {
        self.script.polls
    }
}

impl<const MAX_EVENTS: usize, const MAX_INTENTS: usize> Adapter
    for FkAdapter<MAX_EVENTS, MAX_INTENTS>
{
    fn announce(&self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "Architecture {} active in {}",
            self.banner.0, self.banner.1
        ));
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.capabilities
    }

    fn next_event(&mut self) -> KernelEvent {
        self.script.next()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), AdapterFault> {
        self.journal.record(intent);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{AsidSupport, IommuSupport, PacSupport};
    use crate::console::FkConsole;

    #[test]
    fn asid_compensated_decorator_injects_tlb_flush_only_when_asids_are_absent() {
        let no_asid_caps = HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut raw = FkAdapter::<4, 8>::new("riscv64", "S-Mode", no_asid_caps);
        {
            let mut decorated = AsidCompensatedAdapter::new(&mut raw);
            // Switching to already-active KERNEL domain (0) is elided:
            decorated
                .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
                .unwrap();
            // Switching to domain 1 emits ActivateDomain(1) + compensating FlushTlb:
            decorated
                .apply(KernelIntent::ActivateDomain(DomainId::new(1)))
                .unwrap();
        }
        assert_eq!(
            raw.recorded_intents(),
            &[
                KernelIntent::ActivateDomain(DomainId::new(1)),
                KernelIntent::FlushTlb,
            ]
        );
    }

    #[test]
    fn asid_compensated_decorator_skips_tlb_flush_when_hardware_asids_exist() {
        let hw_asid_caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::HardwareIsolated,
            PacSupport::Hardware,
        );
        let mut raw = FkAdapter::<4, 8>::new("aarch64", "EL1", hw_asid_caps);
        {
            let mut decorated = AsidCompensatedAdapter::new(&mut raw);
            decorated
                .apply(KernelIntent::ActivateDomain(DomainId::new(2)))
                .unwrap();
        }
        assert_eq!(
            raw.recorded_intents(),
            &[KernelIntent::ActivateDomain(DomainId::new(2))]
        );
    }

    #[test]
    fn traced_adapter_decorator_logs_applied_intents() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 8 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut raw = FkAdapter::<2, 4>::new("fake64", "EL1", caps);
        let mut trace = FkConsole::<256>::new();
        {
            let mut traced = TracedAdapter::new(&mut raw, &mut trace);
            traced
                .apply(KernelIntent::AcknowledgeIrq(IrqLine::new(27)))
                .unwrap();
        }
        assert_eq!(
            trace.text().unwrap(),
            "[INTENT] AcknowledgeIrq(27) -> Ok(())\n"
        );
    }
}
