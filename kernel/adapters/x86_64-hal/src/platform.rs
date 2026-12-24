//! x86_64 [`Platform`] adapter ([`X86_64Platform`]) connecting `badger-core` to 4-level
//! paging + PCID, Local/IO APIC, APIC Timer, Ring-3 contexts, and Intel VT-d / AMD-Vi IOMMU,
//! with composable *Elegant Objects* decorators ([`AuditedX86Platform`], [`IommuEnforcedPlatform`]).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{
    AsidSupport, Console, ContextBank, DriverAdmissionPolicy, EventSource, FakeContextBank,
    HardwareCapabilities, HardwareSubstrate, Iommu, IommuSupport, IrqChip, KernelEvent,
    KernelIntent, Mmu, PacSupport, Platform, PlatformFault, PrioritizedEventSource, Scribe, Timer,
};

use crate::acpi::AcpiBoardTopology;
use crate::iommu::{IommuVendor, X86Iommu};
use crate::mmu::PcidMode;

/// Architectural `CPUID` feature-information leaf (`EAX = 1`).
pub const CPUID_LEAF_FEATURES: u32 = 0x0000_0001;
/// `CPUID.01H:ECX[17]` feature flag indicating 12-bit hardware PCID support.
pub const CPUID_ECX_PCID_BIT: u32 = 1 << 17;

/// Immutable 4-register snapshot returned by a single `CPUID` query leaf.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuidLeaf {
    eax: u32,
    ebx: u32,
    ecx: u32,
    edx: u32,
}

impl CpuidLeaf {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(eax: u32, ebx: u32, ecx: u32, edx: u32) -> Self {
        Self { eax, ebx, ecx, edx }
    }

    /// Raw `EAX` register output.
    #[must_use]
    pub const fn eax(self) -> u32 {
        self.eax
    }

    /// Raw `EBX` register output.
    #[must_use]
    pub const fn ebx(self) -> u32 {
        self.ebx
    }

    /// Raw `ECX` register output.
    #[must_use]
    pub const fn ecx(self) -> u32 {
        self.ecx
    }

    /// Raw `EDX` register output.
    #[must_use]
    pub const fn edx(self) -> u32 {
        self.edx
    }

    /// Returns `true` when `CPUID.01H:ECX[17]` advertises 12-bit hardware PCIDs.
    #[must_use]
    pub const fn has_pcid(self) -> bool {
        (self.ecx & CPUID_ECX_PCID_BIT) != 0
    }

    /// Derives the architectural PCID bit width (`12` when supported, `0` otherwise).
    #[must_use]
    pub const fn pcid_bits(self) -> u8 {
        if self.has_pcid() {
            12
        } else {
            0
        }
    }

    /// Derives the [`PcidMode`] matching this leaf's PCID feature bit.
    #[must_use]
    pub const fn pcid_mode(self) -> PcidMode {
        if self.has_pcid() {
            PcidMode::Enabled
        } else {
            PcidMode::Disabled
        }
    }
}

/// Hardware-blind x86_64 `CPUID` query contract (1 method, dyn-compatible).
pub trait CpuidSource {
    /// Queries `CPUID` for `leaf` (with sub-leaf `0`).
    fn leaf(&self, leaf: u32) -> CpuidLeaf;
}

impl<C: CpuidSource + ?Sized> CpuidSource for &C {
    fn leaf(&self, leaf: u32) -> CpuidLeaf {
        (**self).leaf(leaf)
    }
}

/// Deterministic fake [`CpuidSource`] for host verification of PCID-capable and PCID-less CPUs
/// (e.g. Intel Atom N570).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FakeCpuid {
    leaf1: CpuidLeaf,
}

impl FakeCpuid {
    /// Primary code-free constructor binding the `CPUID.01H` feature leaf.
    #[must_use]
    pub const fn new(leaf1: CpuidLeaf) -> Self {
        Self { leaf1 }
    }

    /// Secondary constructor modelling a modern x86_64 CPU advertising 12-bit PCIDs.
    #[must_use]
    pub const fn with_pcid() -> Self {
        Self::new(CpuidLeaf::new(0, 0, CPUID_ECX_PCID_BIT, 0))
    }

    /// Secondary constructor modelling a PCID-less x86_64 CPU (such as Intel Atom N570).
    #[must_use]
    pub const fn without_pcid() -> Self {
        Self::new(CpuidLeaf::new(0, 0, 0, 0))
    }
}

impl CpuidSource for FakeCpuid {
    fn leaf(&self, leaf: u32) -> CpuidLeaf {
        if leaf == CPUID_LEAF_FEATURES {
            self.leaf1
        } else {
            CpuidLeaf::new(0, 0, 0, 0)
        }
    }
}

/// Hardware-blind x86_64 Ring-0 CPU idle/IRQ-window control contract (`<= 2` methods).
pub trait X86CpuControl {
    /// Briefly opens maskable interrupts (`sti; nop; cli`) so pending APIC IRQs latch.
    fn pulse_irq_window(&mut self);

    /// Halts the CPU until the next external interrupt (`hlt`).
    fn halt(&mut self);
}

impl<C: X86CpuControl + ?Sized> X86CpuControl for &mut C {
    fn pulse_irq_window(&mut self) {
        (**self).pulse_irq_window();
    }

    fn halt(&mut self) {
        (**self).halt();
    }
}

/// Deterministic fake [`X86CpuControl`] counting `sti; cli` pulses and `hlt` calls for host tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeX86CpuControl {
    irq_pulses: u64,
    halts: u64,
}

impl FakeX86CpuControl {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            irq_pulses: 0,
            halts: 0,
        }
    }

    /// Number of IRQ window pulses executed.
    #[must_use]
    pub const fn irq_pulses(&self) -> u64 {
        self.irq_pulses
    }

    /// Number of `hlt` idle waits executed.
    #[must_use]
    pub const fn halts(&self) -> u64 {
        self.halts
    }
}

impl X86CpuControl for FakeX86CpuControl {
    fn pulse_irq_window(&mut self) {
        self.irq_pulses = self.irq_pulses.saturating_add(1);
    }

    fn halt(&mut self) {
        self.halts = self.halts.saturating_add(1);
    }
}

/// x86_64 Long-Mode CPU descriptor reporting negotiated PCID & VT-d/AMD-Vi silicon capabilities.
#[derive(Clone, Copy, Debug)]
pub struct X86_64Cpu<C = FakeX86CpuControl> {
    control: C,
    pcid_bits: u8,
    iommu_vendor: Option<IommuVendor>,
}

impl<C> X86_64Cpu<C> {
    /// Primary code-free constructor binding `control`, `pcid_bits` (0 or 12), and `iommu_vendor`.
    #[must_use]
    pub const fn new(control: C, pcid_bits: u8, iommu_vendor: Option<IommuVendor>) -> Self {
        Self {
            control,
            pcid_bits,
            iommu_vendor,
        }
    }

    /// Secondary constructor for a Classic PC / QEMU `q35` with 12-bit PCID and Intel VT-d.
    #[must_use]
    pub const fn classic_pc_vtd(control: C) -> Self {
        Self::new(control, 12, Some(IommuVendor::IntelVtd))
    }

    /// Secondary constructor for an AMD Classic PC with 12-bit PCID and AMD-Vi.
    #[must_use]
    pub const fn classic_pc_amdvi(control: C) -> Self {
        Self::new(control, 12, Some(IommuVendor::AmdVi))
    }

    /// Secondary constructor deriving silicon IOMMU capabilities directly from a discovered
    /// [`AcpiBoardTopology`].
    #[must_use]
    pub const fn from_acpi_topology<
        const MAX_IOAPICS: usize,
        const MAX_OVERRIDES: usize,
        const MAX_IOMMUS: usize,
    >(
        control: C,
        pcid_bits: u8,
        topology: &AcpiBoardTopology<MAX_IOAPICS, MAX_OVERRIDES, MAX_IOMMUS>,
    ) -> Self {
        Self::new(control, pcid_bits, topology.iommu_vendor())
    }

    /// Secondary constructor dynamically probing PCID support via [`CpuidSource`] (`CPUID.01H:ECX[17]`)
    /// and hardware IOMMU presence from [`AcpiBoardTopology`] (`DMAR`/`IVRS`).
    #[must_use]
    pub fn from_hardware_probe<
        P: CpuidSource + ?Sized,
        const MAX_IOAPICS: usize,
        const MAX_OVERRIDES: usize,
        const MAX_IOMMUS: usize,
    >(
        control: C,
        cpuid: &P,
        topology: &AcpiBoardTopology<MAX_IOAPICS, MAX_OVERRIDES, MAX_IOMMUS>,
    ) -> Self {
        let features = cpuid.leaf(CPUID_LEAF_FEATURES);
        Self::from_acpi_topology(control, features.pcid_bits(), topology)
    }

    /// Returns the architectural [`PcidMode`] negotiated for this CPU.
    #[must_use]
    pub const fn pcid_mode(&self) -> PcidMode {
        if self.pcid_bits == 0 {
            PcidMode::Disabled
        } else {
            PcidMode::Enabled
        }
    }

    /// Returns the discovered hardware [`IommuVendor`], or `None` when no DMAR/IVRS is present.
    #[must_use]
    pub const fn iommu_vendor(&self) -> Option<IommuVendor> {
        self.iommu_vendor
    }

    /// Reports x86_64 Long-Mode architecture and capabilities onto `console`.
    pub fn announce(&self, console: &mut dyn Console) {
        let mut scribe = Scribe::new(&mut *console);
        scribe.println(
            "[x86_64] Architecture: x86_64 Long Mode (4-Level Paging, Ring 0 Kernel / Ring 3 User)",
        );
        if let Some(vendor) = self.iommu_vendor {
            scribe.print("[x86_64] IOMMU: ");
            scribe.println(vendor.label());
        } else {
            scribe.println("[x86_64] IOMMU: absent (enforcing forbid(unsafe_code) DMA)");
        }
        self.capabilities().announce(console);
    }

    /// Returns negotiated x86_64 [`HardwareCapabilities`].
    #[must_use]
    pub const fn capabilities(&self) -> HardwareCapabilities {
        let asid = if self.pcid_bits == 0 {
            AsidSupport::Absent
        } else {
            AsidSupport::Hardware {
                bits: self.pcid_bits,
            }
        };
        let iommu = if self.iommu_vendor.is_some() {
            IommuSupport::HardwareIsolated
        } else {
            IommuSupport::Absent
        };
        HardwareCapabilities::new(asid, iommu, PacSupport::Absent)
    }

    /// Borrows the underlying [`X86CpuControl`].
    #[must_use]
    pub const fn control(&self) -> &C {
        &self.control
    }
}

impl<C: X86CpuControl> X86_64Cpu<C> {
    /// Pulses the Ring-0 interrupt window.
    pub fn pulse_irq_window(&mut self) {
        self.control.pulse_irq_window();
    }

    /// Halts the CPU until the next interrupt.
    pub fn halt(&mut self) {
        self.control.halt();
    }
}

/// x86_64 hardware [`Platform`] uniting synchronous trap delivery, `badger-core`'s 4-plane
/// [`HardwareSubstrate`] (`Mmu` + `IrqChip` + `Timer` + `ContextBank`), and hardware [`Iommu`].
pub struct X86_64Platform<
    S,
    M,
    I,
    T,
    C = FakeContextBank<16>,
    D = X86Iommu<64>,
    K = FakeX86CpuControl,
> {
    cpu: X86_64Cpu<K>,
    traps: S,
    substrate: HardwareSubstrate<M, I, T, C>,
    iommu: D,
}

impl<S, M, I, T, C, D, K> X86_64Platform<S, M, I, T, C, D, K> {
    /// Primary code-free constructor binding `cpu`, `traps`, `substrate`, and `iommu`.
    #[must_use]
    pub const fn new(
        cpu: X86_64Cpu<K>,
        traps: S,
        substrate: HardwareSubstrate<M, I, T, C>,
        iommu: D,
    ) -> Self {
        Self {
            cpu,
            traps,
            substrate,
            iommu,
        }
    }

    /// Borrows the underlying [`X86_64Cpu`].
    #[must_use]
    pub const fn cpu(&self) -> &X86_64Cpu<K> {
        &self.cpu
    }

    /// Mutably borrows the synchronous trap [`EventSource`].
    pub fn traps_mut(&mut self) -> &mut S {
        &mut self.traps
    }

    /// Borrows the underlying hardware [`Iommu`].
    #[must_use]
    pub const fn iommu(&self) -> &D {
        &self.iommu
    }
}

impl<S: EventSource, M, I: IrqChip, T: Timer, C: EventSource, D, K>
    X86_64Platform<S, M, I, T, C, D, K>
{
    fn poll_pending(&mut self) -> Option<KernelEvent> {
        PrioritizedEventSource::new(&mut self.traps, &mut self.substrate).poll_event()
    }
}

impl<S, M, I, T, C, D, K> Platform for X86_64Platform<S, M, I, T, C, D, K>
where
    S: EventSource,
    M: Mmu,
    I: IrqChip,
    T: Timer,
    C: ContextBank + EventSource,
    D: Iommu,
    K: X86CpuControl,
{
    fn announce(&self, console: &mut dyn Console) {
        self.cpu.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.cpu.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        if let Some(ev) = self.poll_pending() {
            return ev;
        }
        self.cpu.pulse_irq_window();
        if let Some(ev) = self.poll_pending() {
            return ev;
        }
        self.cpu.halt();
        self.poll_pending().unwrap_or(KernelEvent::IdleWake)
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        match intent {
            KernelIntent::MapIommu(mapping) => {
                self.iommu.map_device(mapping).map_err(PlatformFault::Iommu)
            }
            KernelIntent::UnmapIommu { stream, iova } => self
                .iommu
                .unmap_device(stream, iova)
                .map_err(PlatformFault::Iommu),
            KernelIntent::PurgeIommuStream(stream) => self
                .iommu
                .purge_stream(stream)
                .map(|_| ())
                .map_err(PlatformFault::Iommu),
            KernelIntent::FlushIotlb(stream) => {
                self.iommu.flush_iotlb(stream).map_err(PlatformFault::Iommu)
            }
            other => self.substrate.apply(other),
        }
    }
}

/// [`Platform`] decorator counting applied intents and observed events without altering behavior.
pub struct AuditedX86Platform<P> {
    origin: P,
    applied_intents: u64,
    events_polled: u64,
}

impl<P> AuditedX86Platform<P> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: P) -> Self {
        Self {
            origin,
            applied_intents: 0,
            events_polled: 0,
        }
    }

    /// Total successful [`KernelIntent`]s applied.
    #[must_use]
    pub const fn applied_intents(&self) -> u64 {
        self.applied_intents
    }

    /// Total [`KernelEvent`]s observed.
    #[must_use]
    pub const fn events_polled(&self) -> u64 {
        self.events_polled
    }

    /// Borrows the wrapped [`Platform`].
    #[must_use]
    pub const fn inner(&self) -> &P {
        &self.origin
    }

    /// Mutably borrows the wrapped [`Platform`].
    pub fn inner_mut(&mut self) -> &mut P {
        &mut self.origin
    }
}

impl<P: Platform> Platform for AuditedX86Platform<P> {
    fn announce(&self, console: &mut dyn Console) {
        self.origin.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.origin.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        let ev = self.origin.next_event();
        self.events_polled = self.events_polled.saturating_add(1);
        ev
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        self.origin.apply(intent)?;
        self.applied_intents = self.applied_intents.saturating_add(1);
        Ok(())
    }
}

/// [`Platform`] decorator enforcing that IOMMU intents are rejected immediately if the wrapped
/// platform reports [`IommuSupport::Absent`], and tracking IOMMU isolation operations.
pub struct IommuEnforcedPlatform<P> {
    origin: P,
    iommu_ops: u64,
}

impl<P> IommuEnforcedPlatform<P> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: P) -> Self {
        Self {
            origin,
            iommu_ops: 0,
        }
    }

    /// Total IOMMU intents forwarded and applied.
    #[must_use]
    pub const fn iommu_ops(&self) -> u64 {
        self.iommu_ops
    }

    /// Borrows the wrapped [`Platform`].
    #[must_use]
    pub const fn inner(&self) -> &P {
        &self.origin
    }
}

impl<P: Platform> Platform for IommuEnforcedPlatform<P> {
    fn announce(&self, console: &mut dyn Console) {
        self.origin.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.origin.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        self.origin.next_event()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        let is_iommu = matches!(
            intent,
            KernelIntent::MapIommu(_)
                | KernelIntent::UnmapIommu { .. }
                | KernelIntent::PurgeIommuStream(_)
                | KernelIntent::FlushIotlb(_)
        );
        if is_iommu
            && self.origin.capabilities().bus_master_policy()
                == DriverAdmissionPolicy::RequireVerifiedSafeRust
        {
            return Err(PlatformFault::Iommu(badger_core::IommuFault::NotPresent));
        }
        self.origin.apply(intent)?;
        if is_iommu {
            self.iommu_ops = self.iommu_ops.saturating_add(1);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use badger_core::{
        AbsentIommu, AsidCompensatedPlatform, CounterFrequency, DmaAccess, DmaStreamId, DomainId,
        FakeConsole, FrameAddress, IoVirtualPage, IommuFault, IommuMapping, TaskBootstrap,
        TlbDiscipline,
    };

    use super::*;
    use crate::acpi::IommuUnit;
    use crate::apic::{ApicIrqChip, ApicTimer, FakeTsc, LAPIC_DEFAULT_PHYS};
    use crate::context::X86ContextBank;
    use crate::idt::RingTrapQueue;
    use crate::io::FakeMmioBus;
    use crate::mmu::{FakeTlbFence, X86Mmu, X86PageTable};

    #[test]
    fn hardware_probe_detects_pcid_less_iommu_less_consumer_cpu_and_activates_compensations() {
        let topology = AcpiBoardTopology::<4, 4, 4>::new(LAPIC_DEFAULT_PHYS);
        let cpuid = FakeCpuid::without_pcid();
        let cpu = X86_64Cpu::from_hardware_probe(FakeX86CpuControl::new(), &cpuid, &topology);

        assert_eq!(cpu.pcid_mode(), PcidMode::Disabled);
        assert_eq!(cpu.iommu_vendor(), None);
        assert_eq!(
            cpu.capabilities().tlb_discipline(),
            TlbDiscipline::FlushOnDomainSwitch
        );
        assert_eq!(
            cpu.capabilities().bus_master_policy(),
            DriverAdmissionPolicy::RequireVerifiedSafeRust
        );

        let mut log = FakeConsole::<512>::new();
        cpu.announce(&mut log);
        let text = log.text().unwrap();
        assert!(text.contains("[x86_64] IOMMU: absent"));
        assert!(text.contains("ASID: absent (software flush)"));
        assert!(text.contains("DMA policy: forbid(unsafe_code)"));

        let mut pool = [X86PageTable::empty(); 8];
        let mut mmu = X86Mmu::<FakeTlbFence, 8>::with_pcid(
            FakeTlbFence::new(),
            0x0010_0000,
            cpu.pcid_mode(),
            &mut pool,
        );
        let mut irq = ApicIrqChip::new(FakeMmioBus::<256>::new(), FakeMmioBus::<64>::new());
        let freq = CounterFrequency::new(1_000_000).unwrap();
        let mut timer = ApicTimer::new(FakeMmioBus::<256>::new(), FakeTsc::new(0), freq, 0);
        let substrate = HardwareSubstrate::with_contexts(
            &mut mmu as &mut dyn Mmu,
            &mut irq as &mut dyn IrqChip,
            &mut timer as &mut dyn Timer,
            X86ContextBank::<8>::new(),
        );
        let mut raw = X86_64Platform::new(
            cpu,
            RingTrapQueue::<8>::new(),
            substrate,
            AbsentIommu::new(),
        );
        let mut enforced = IommuEnforcedPlatform::new(&mut raw as &mut dyn Platform);
        let mut compensated = AsidCompensatedPlatform::new(&mut enforced as &mut dyn Platform);

        // IOMMU operations must be rejected when no hardware IOMMU is present.
        let mapping = IommuMapping::new(
            DmaStreamId::new(1),
            IoVirtualPage::from_aligned(0x1000).unwrap(),
            FrameAddress::from_aligned(0x2000).unwrap(),
            DmaAccess::DeviceReadWrite,
        );
        assert_eq!(
            compensated.apply(KernelIntent::MapIommu(mapping)),
            Err(PlatformFault::Iommu(IommuFault::NotPresent))
        );

        // Switching domains with PCID absent must trigger a software TLB flush and keep CR3 PCID=0.
        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        compensated
            .apply(KernelIntent::SpawnTask(
                TaskBootstrap::new(dom1, 0x0040_0000, 0x0080_0000, 0).unwrap(),
            ))
            .unwrap();
        compensated
            .apply(KernelIntent::SpawnTask(
                TaskBootstrap::new(dom2, 0x0040_0000, 0x0080_0000, 0).unwrap(),
            ))
            .unwrap();
        compensated
            .apply(KernelIntent::ActivateDomain(dom1))
            .unwrap();
        compensated
            .apply(KernelIntent::ActivateDomain(dom2))
            .unwrap();
        assert_eq!(mmu.fence().last_cr3().unwrap().pcid(), 0);
        assert!(mmu.fence().full_flushes() >= 2);
    }

    #[test]
    fn hardware_probe_detects_pcid_and_intel_vtd_when_advertised_by_cpuid_and_acpi() {
        let topology = AcpiBoardTopology::<4, 4, 4>::new(LAPIC_DEFAULT_PHYS)
            .with_iommu(IommuUnit::new(IommuVendor::IntelVtd, 0xFED9_0000, 0))
            .unwrap();
        let cpuid = FakeCpuid::with_pcid();
        let cpu = X86_64Cpu::from_hardware_probe(FakeX86CpuControl::new(), &cpuid, &topology);

        assert_eq!(cpu.pcid_mode(), PcidMode::Enabled);
        assert_eq!(cpu.iommu_vendor(), Some(IommuVendor::IntelVtd));
        assert_eq!(
            cpu.capabilities().tlb_discipline(),
            TlbDiscipline::HardwareTagged
        );
        assert_eq!(
            cpu.capabilities().bus_master_policy(),
            DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
        );

        let mut log = FakeConsole::<512>::new();
        cpu.announce(&mut log);
        let text = log.text().unwrap();
        assert!(text.contains("Intel VT-d (DMAR)"));
        assert!(text.contains("ASID: 12-bit hardware"));
    }
}
