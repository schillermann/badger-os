#![forbid(unsafe_code)]

use badger_core::{
    CapSlot, Capability, ChannelCap, ChannelRights, Console, ContiguousFramePool, CoreReaction,
    CpuQuota, DomainId, DriverReaction, ElfImage, ElfMachine, EndpointBank, EndpointId,
    EventTarget, ExitReason, FrameAddress, IpcVerb, IrqLine, KernelEvent, KernelIntent,
    MinBudgetSchedule, MmioCap, OwnedPageSpace, PageFaultRecord, Platform, ProcessCapOp,
    ProcessCapOutcome, ProcessQuota, ProcessSpace, ProcessTable, QuantumWindow, RamQuota, Reaction,
    RendezvousEndpointBank, RoundRobinSchedule, SafeEndpointBank, SafeIrqLines, SafeProcessSpace,
    SafeSchedule, SandboxProfile, ScheduleDecision, Scribe, SyscallPayload, TableIrqLines,
    TaggedConsole, TimerQuantum, VirtualPage,
};

use crate::boot::LiveInterrupts;
use crate::context::{El0Blueprint, LiveEl0Bank};
use crate::cpu::Aarch64Cpu;
use crate::fdt::UartDevice;
use crate::mmu::{AddressProbe, FreeRamWindow, LiveAarch64Mmu};
use crate::user_ipc::ElfProcessSeed;
use crate::vectors::LiveTrapChannel;

static PL011_DRIVER_ELF: &[u8] = include_bytes!(env!("BADGER_DRIVER_PL011_ELF"));

const MAX_KERNEL_DOMAINS: u16 = 64;
const DRIVER_STACK_VPAGE: u64 = 0x0000_0000_0050_0000;
const DRIVER_MMIO_VPAGE: u64 = 0x0000_0000_0070_0000;

const DRIVER_DONE_TAG: u64 = 0x0000_cafe_0003;
const DRIVER_PANIC_TAG: u64 = 0x0000_dead_0003;
const EXPECTED_BANNER_BYTES: u64 = 66;
const EXPECTED_IRQ_COUNT: u64 = 1;

const MIN_SLICE: TimerQuantum = match TimerQuantum::from_micros(50) {
    Some(q) => q,
    None => unreachable!(),
};
const PROBE_SLICE: TimerQuantum = match TimerQuantum::from_millis(1) {
    Some(q) => q,
    None => unreachable!(),
};
const PROBE_TICK_CLAMP: TimerQuantum = match TimerQuantum::from_micros(1_500) {
    Some(q) => q,
    None => unreachable!(),
};
const PROBE_CPU_PERIOD: TimerQuantum = match TimerQuantum::from_millis(4) {
    Some(q) => q,
    None => unreachable!(),
};
const MAX_SLICE: TimerQuantum = match TimerQuantum::from_millis(250) {
    Some(q) => q,
    None => unreachable!(),
};
const SLICE_WINDOW: QuantumWindow = match QuantumWindow::new(MIN_SLICE, MAX_SLICE) {
    Some(w) => w,
    None => unreachable!(),
};

/// Deterministic `CapTable` slot assignment for the isolated `EL0` PL011 UART driver.
#[derive(Clone, Copy)]
struct DriverSlotPlan {
    channel_slot: CapSlot,
    mmio_slot: CapSlot,
    irq_slot: CapSlot,
}

impl DriverSlotPlan {
    fn from_image(image: ElfImage<'_>) -> Self {
        let base = (image.total_pages() + 1) as u16;
        Self {
            channel_slot: CapSlot::new(base),
            mmio_slot: CapSlot::new(base + 1),
            irq_slot: CapSlot::new(base + 2),
        }
    }

    const fn channel_slot(self) -> CapSlot {
        self.channel_slot
    }

    const fn mmio_slot(self) -> CapSlot {
        self.mmio_slot
    }

    const fn irq_slot(self) -> CapSlot {
        self.irq_slot
    }
}

/// Packed 64-bit `arg0` (`x0`) bootstrap descriptor passed to `badger-driver-pl011`.
#[derive(Clone, Copy)]
struct DriverBootstrapArg {
    channel_slot: CapSlot,
    mmio_slot: CapSlot,
    irq_slot: CapSlot,
    mmio_vpage: VirtualPage,
}

impl DriverBootstrapArg {
    const fn new(
        channel_slot: CapSlot,
        mmio_slot: CapSlot,
        irq_slot: CapSlot,
        mmio_vpage: VirtualPage,
    ) -> Self {
        Self {
            channel_slot,
            mmio_slot,
            irq_slot,
            mmio_vpage,
        }
    }

    const fn encode(self) -> u64 {
        let ch = (self.channel_slot.index() as u64) & 0x0fff;
        let mmio = ((self.mmio_slot.index() as u64) & 0x0fff) << 12;
        let irq = ((self.irq_slot.index() as u64) & 0x0fff) << 24;
        let va = (self.mmio_vpage.raw() >> 12) << 36;
        va | irq | mmio | ch
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DriverProbeStage {
    Running,
    RevokedAwaitingDone,
    Verified,
}

/// Cohesive verification target driving the isolated `EL0` PL011 driver through live
/// `MmioCap` mapping, real GICv2 SPI 33 delivery, `AT S1E0W` translation verification,
/// session revocation, and zero-leak cleanup.
struct Pl011DriverTarget<'a, R, B, Q, Next> {
    reaction: &'a mut DriverReaction<R, B, Q, Next>,
    driver_domain: DomainId,
    mmio_vpage: VirtualPage,
    mmio_frame: FrameAddress,
    uart_irq: IrqLine,
    endpoint: EndpointId,
    mmio_mapped: bool,
    spi_delivered: bool,
    stage: DriverProbeStage,
}

impl<'a, R, B, Q, Next> Pl011DriverTarget<'a, R, B, Q, Next> {
    const fn new(
        reaction: &'a mut DriverReaction<R, B, Q, Next>,
        driver_domain: DomainId,
        mmio_vpage: VirtualPage,
        mmio_frame: FrameAddress,
        uart_irq: IrqLine,
        endpoint: EndpointId,
    ) -> Self {
        Self {
            reaction,
            driver_domain,
            mmio_vpage,
            mmio_frame,
            uart_irq,
            endpoint,
            mmio_mapped: false,
            spi_delivered: false,
            stage: DriverProbeStage::Running,
        }
    }
}

impl<P: Platform, R: ProcessSpace, B: EndpointBank, Q: badger_core::IrqLines, Next: Reaction>
    EventTarget<P> for Pl011DriverTarget<'_, R, B, Q, Next>
{
    fn on_syscall(&mut self, payload: SyscallPayload, platform: &mut P) {
        let verb = payload.control().verb();
        if verb == IpcVerb::Raw {
            let tag = payload.words()[0];
            assert_ne!(tag, DRIVER_PANIC_TAG, "EL0 PL011 driver panicked");
            assert_eq!(
                tag, DRIVER_DONE_TAG,
                "unexpected Raw syscall tag {tag:#x} from EL0 PL011 driver"
            );
            assert_eq!(
                payload.words()[1],
                EXPECTED_BANNER_BYTES,
                "EL0 PL011 driver byte count mismatch"
            );
            assert_eq!(
                payload.words()[2],
                EXPECTED_IRQ_COUNT,
                "EL0 PL011 driver IRQ count mismatch"
            );
            assert_eq!(
                payload.words()[3],
                1,
                "EL0 PL011 driver did not observe UARTMIS.TXMIS"
            );

            self.reaction
                .terminate_process(self.driver_domain, ExitReason::Normal(0), platform)
                .expect("failed to terminate EL0 PL011 driver");

            // Confirm the MMIO page was unmapped from the driver's TTBR0 on termination.
            platform
                .apply(KernelIntent::ActivateDomain(self.driver_domain))
                .expect("failed to activate driver domain for post-exit AT probe");
            assert_eq!(
                AddressProbe::new(self.mmio_vpage.raw()).el0_read(),
                None,
                "PL011 MMIO vpage remained mapped in EL0 after driver termination"
            );
            platform
                .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
                .expect("failed to restore KERNEL domain after post-exit AT probe");

            self.stage = DriverProbeStage::Verified;
            return;
        }

        self.reaction.react(KernelEvent::Syscall(payload), platform);

        if verb == IpcVerb::MapMmio && payload.words()[0] == 0 {
            // Confirm hardware VMSAv8-64 EL0 writable DeviceMmio translation to 0x0900_0000.
            assert_eq!(
                AddressProbe::new(self.mmio_vpage.raw()).el0_write(),
                Some(self.mmio_frame),
                "EL0 AT S1E0W on PL011 MMIO vpage did not resolve to 0x0900_0000"
            );
            self.mmio_mapped = true;
        }

        if verb == IpcVerb::Receive
            && self.stage == DriverProbeStage::Running
            && self.reaction.active_domain() == DomainId::KERNEL
        {
            assert!(
                self.mmio_mapped && self.spi_delivered,
                "EL0 PL011 driver entered Receive before verifying MmioCap and UART IrqCap"
            );
            self.reaction
                .revoke_session(self.endpoint, platform)
                .expect("failed to revoke PL011 driver session endpoint");
            self.stage = DriverProbeStage::RevokedAwaitingDone;
        }
    }

    fn on_page_fault(&mut self, fault: PageFaultRecord, _platform: &mut P) {
        panic!("unexpected EL0 page fault during PL011 driver probe: {fault}");
    }

    fn on_interrupt(&mut self, irq: IrqLine, platform: &mut P) {
        if irq == self.uart_irq {
            self.spi_delivered = true;
        }
        self.reaction.react(KernelEvent::Interrupt(irq), platform);
    }

    fn on_timer_tick(&mut self, delta_ns: u64, platform: &mut P) {
        self.reaction
            .react(KernelEvent::TimerTick { delta_ns }, platform);
    }
}

/// Live `EL0` PL011 driver verification harness proving user-space `MmioCap` mapping,
/// real GICv2 UART `IrqCap` delivery, hardware `AT S1E0W` isolation, and zero-leak cleanup.
struct Pl011DriverProbe<'a> {
    uart: UartDevice,
    mmu: &'a mut LiveAarch64Mmu,
    interrupts: &'a mut LiveInterrupts,
    el0: &'a mut LiveEl0Bank,
    traps: &'a mut LiveTrapChannel,
}

impl<'a> Pl011DriverProbe<'a> {
    fn new(
        uart: UartDevice,
        mmu: &'a mut LiveAarch64Mmu,
        interrupts: &'a mut LiveInterrupts,
        el0: &'a mut LiveEl0Bank,
        traps: &'a mut LiveTrapChannel,
    ) -> Self {
        Self {
            uart,
            mmu,
            interrupts,
            el0,
            traps,
        }
    }

    fn verify(self, cpu: Aarch64Cpu) {
        let driver_elf = ElfImage::parse(PL011_DRIVER_ELF, ElfMachine::Aarch64)
            .expect("embedded EL0 PL011 driver ELF must pass strict W^X validation");
        assert!(
            driver_elf.total_pages() <= 6,
            "EL0 PL011 driver image exceeds 6-page probe budget"
        );

        let stack_vpage =
            VirtualPage::from_aligned(DRIVER_STACK_VPAGE).expect("aligned DRIVER_STACK_VPAGE");
        let mmio_vpage =
            VirtualPage::from_aligned(DRIVER_MMIO_VPAGE).expect("aligned DRIVER_MMIO_VPAGE");
        let mmio_span = self
            .uart
            .phys()
            .to_frame_span()
            .expect("FDT PL011 MMIO span must be 4 KiB-aligned");
        let pl011_frame = mmio_span.frame_at(0).expect("non-empty FDT PL011 MMIO");
        let uart_irq = self.uart.irq();

        let probe_span = FreeRamWindow::new(16).span();
        let mut pool = ContiguousFramePool::<1>::new(probe_span);

        self.interrupts.with_probe_platform::<32, _>(
            cpu,
            self.traps,
            self.mmu,
            self.el0,
            |mut platform| {
                let mut rr = RoundRobinSchedule::<4>::new();
                let mut min_sched =
                    MinBudgetSchedule::new(MIN_SLICE, &mut rr as &mut dyn badger_core::Schedule);
                let mut schedule = SafeSchedule::new(
                    MAX_KERNEL_DOMAINS,
                    4,
                    SLICE_WINDOW,
                    PROBE_TICK_CLAMP,
                    &mut min_sched as &mut dyn badger_core::Schedule,
                );
                let mut pages = OwnedPageSpace::<_, 16>::new(&mut pool);
                let mut table = ProcessTable::<_, _, 4, 12>::new(
                    &mut schedule as &mut dyn badger_core::Schedule,
                    &mut pages as &mut dyn badger_core::PageSpace,
                );
                let mut processes = SafeProcessSpace::new(MAX_KERNEL_DOMAINS, 4, &mut table);
                let mut raw_endpoints = RendezvousEndpointBank::<4, 4>::new();
                let mut endpoints = SafeEndpointBank::new(
                    8,
                    4,
                    &mut raw_endpoints as &mut dyn badger_core::EndpointBank,
                );
                let mut raw_irqs = TableIrqLines::<4>::new();
                let irqs =
                    SafeIrqLines::new(1020, 4, &mut raw_irqs as &mut dyn badger_core::IrqLines);

                let endpoint = EndpointId::new(1);
                let epoch0 = endpoints
                    .open_endpoint(endpoint)
                    .expect("failed to open PL011 driver IPC endpoint");

                let dom1 = DomainId::new(1);
                let quota = ProcessQuota::new(
                    PROBE_SLICE,
                    CpuQuota::unbounded(PROBE_CPU_PERIOD),
                    RamQuota::from_pages(8).expect("8-page RamQuota"),
                )
                .expect("valid ProcessQuota");

                let slots = DriverSlotPlan::from_image(driver_elf);
                let arg0 = DriverBootstrapArg::new(
                    slots.channel_slot(),
                    slots.mmio_slot(),
                    slots.irq_slot(),
                    mmio_vpage,
                )
                .encode();

                assert_eq!(
                    ElfProcessSeed::with_profile(
                        dom1,
                        driver_elf,
                        SandboxProfile::MMIO_DRIVER,
                        12,
                        quota,
                        stack_vpage,
                        arg0,
                    )
                    .spawn_and_load(&mut processes, &mut platform),
                    ScheduleDecision::SwitchTo(dom1)
                );

                let mut reaction = DriverReaction::with_active(
                    processes,
                    endpoints,
                    irqs,
                    dom1,
                    CoreReaction::new(),
                );

                assert_eq!(
                    reaction.apply_capability(
                        ProcessCapOp::Grant {
                            domain: dom1,
                            cap: Capability::Channel(ChannelCap::with_epoch(
                                endpoint,
                                ChannelRights::Bidirectional,
                                epoch0,
                            )),
                        },
                        &mut platform,
                    ),
                    Ok(ProcessCapOutcome::Granted(slots.channel_slot()))
                );
                let mmio_cap = MmioCap::new(mmio_span).expect("valid FDT PL011 MmioCap");
                assert_eq!(
                    reaction.apply_capability(
                        ProcessCapOp::Grant {
                            domain: dom1,
                            cap: Capability::Mmio(mmio_cap),
                        },
                        &mut platform,
                    ),
                    Ok(ProcessCapOutcome::Granted(slots.mmio_slot()))
                );
                assert_eq!(
                    reaction.bind_driver_irq(dom1, uart_irq, &mut platform),
                    Ok(slots.irq_slot())
                );

                platform
                    .apply(KernelIntent::ActivateDomain(dom1))
                    .expect("failed to activate dom1 before entering EL0 PL011 driver");

                let mut target = Pl011DriverTarget::new(
                    &mut reaction,
                    dom1,
                    mmio_vpage,
                    pl011_frame,
                    uart_irq,
                    endpoint,
                );
                for _ in 0..32 {
                    platform.next_event().deliver(&mut platform, &mut target);
                    if target.stage == DriverProbeStage::Verified {
                        break;
                    }
                }
                assert_eq!(
                    target.stage,
                    DriverProbeStage::Verified,
                    "EL0 PL011 driver did not complete MmioCap + SPI 33 IrqCap verification"
                );

                platform
                    .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
                    .expect("failed to restore KERNEL domain after EL0 PL011 driver probe");
            },
        );

        assert_eq!(
            pool.available(),
            16,
            "EL0 PL011 driver probe leaked physical RAM frames"
        );
    }
}

/// Decorator around [`El0Blueprint`] executing the Phase 3 milestone: running the isolated `EL0`
/// PL011 UART driver (`drivers/pl011`) confined strictly by FDT-discovered `MmioCap` and `IrqCap`.
pub struct VerifiedUserImage<E> {
    uart: UartDevice,
    origin: E,
}

impl<E> VerifiedUserImage<E> {
    /// Code-free constructor wrapping `origin` with live `EL0` PL011 driver verification for `uart`.
    pub const fn new(uart: UartDevice, origin: E) -> Self {
        Self { uart, origin }
    }
}

impl<E: El0Blueprint> El0Blueprint for VerifiedUserImage<E> {
    fn initialize(
        self,
        console: &mut dyn Console,
        cpu: Aarch64Cpu,
        mmu: &mut LiveAarch64Mmu,
        interrupts: &mut LiveInterrupts,
        traps: &mut LiveTrapChannel,
    ) -> LiveEl0Bank {
        let mut live_el0 = self.origin.initialize(console, cpu, mmu, interrupts, traps);
        Pl011DriverProbe::new(self.uart, mmu, interrupts, &mut live_el0, traps).verify(cpu);
        Scribe::new(TaggedConsole::new(console, "[DRV  ] ")).println(
            "Self-test ok: EL0 PL011 driver MmioCap mapping, SPI 33 IrqCap delivery & cleanup verified",
        );
        live_el0
    }
}
