use super::super::*;
use badger_core::{
    AccessAttempt, CoreReaction, CpuQuota, ExitReason, FaultKind, FrameSpan, PageFaultRecord,
    ProcessBlueprint, ProcessFault, ProcessMemoryOp, ProcessQuota, ProcessSpace, ProcessSpec,
    ProcessStep, ProcessTable, RamQuota, RoundRobinSchedule, SafeProcessSpace, SandboxProfile,
    TaskTransition,
};

#[test]
fn linux_sim_driver_reaction_maps_mmio_delivers_irq_and_unmaps_on_crash() {
    use badger_core::{
        CapSlot, CapTransfer, Capability, ContiguousFramePool, CoreReaction, CpuQuota, DomainId,
        DriverReaction, FrameAddress, FrameSpan, IpcVerb, IrqLine, KernelEvent, MmioCap,
        OwnedPageSpace, PageAccess, PageFaultRecord, ProcessBlueprint, ProcessCapOp,
        ProcessCapOutcome, ProcessQuota, ProcessSpec, ProcessTable, QuantumWindow, RamQuota,
        Reaction, RendezvousEndpointBank, RoundRobinSchedule, SafeEndpointBank, SafeIrqLines,
        SafeProcessSpace, SafeSchedule, SandboxProfile, SyscallPayload, TableIrqLines,
        TaskBootstrap, TimerQuantum, VirtualPage,
    };

    let mut sim = LinuxSimPlatform::new();

    let frames = ContiguousFramePool::<1>::new(FrameSpan::new(
        FrameAddress::from_aligned(0x4200_0000).unwrap(),
        16,
    ));
    let window = QuantumWindow::new(
        TimerQuantum::from_micros(50).unwrap(),
        TimerQuantum::from_millis(50).unwrap(),
    )
    .unwrap();
    let sched = SafeSchedule::new(
        8,
        4,
        window,
        TimerQuantum::from_millis(2).unwrap(),
        RoundRobinSchedule::<4>::new(),
    );
    let procs = SafeProcessSpace::new(
        8,
        4,
        ProcessTable::<_, _, 4, 8, 8>::new(sched, OwnedPageSpace::<_, 16>::new(frames)),
    );
    let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
    let irqs = SafeIrqLines::new(1020, 4, TableIrqLines::<4>::new());
    let mut driver = DriverReaction::new(procs, endpoints, irqs, CoreReaction::new());

    let dom1 = DomainId::new(1);
    let quota = ProcessQuota::new(
        TimerQuantum::from_millis(1).unwrap(),
        CpuQuota::new(
            TimerQuantum::from_millis(2).unwrap(),
            TimerQuantum::from_millis(10).unwrap(),
        )
        .unwrap(),
        RamQuota::from_pages(4).unwrap(),
    )
    .unwrap();
    driver
        .spawn(
            ProcessBlueprint::new(
                SandboxProfile::MMIO_DRIVER,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(dom1, 0x0040_0000, 0x0050_1000, 0).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();

    let pl011_frame = FrameAddress::from_aligned(0x0900_0000).unwrap();
    let mmio_vpage = VirtualPage::from_aligned(0x0070_0000).unwrap();
    let ProcessCapOutcome::Granted(mmio_slot) = driver
        .apply_capability(
            ProcessCapOp::Grant {
                domain: dom1,
                cap: Capability::Mmio(MmioCap::new(FrameSpan::new(pl011_frame, 1)).unwrap()),
            },
            &mut sim,
        )
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(mmio_slot, CapSlot::new(0));
    assert_eq!(
        driver
            .bind_driver_irq(dom1, IrqLine::new(33), &mut sim)
            .unwrap(),
        CapSlot::new(1)
    );

    sim.enqueue_domain_trap(
        dom1,
        KernelEvent::Syscall(SyscallPayload::ipc_request(
            IpcVerb::MapMmio,
            CapSlot::new(0),
            [0, 0x0070_0000, 0, 0, 0, 0],
            CapTransfer::None,
        )),
    );
    sim.enqueue_domain_trap(
        dom1,
        KernelEvent::Syscall(SyscallPayload::ipc_request(
            IpcVerb::IrqWait,
            CapSlot::new(1),
            [0; 6],
            CapTransfer::None,
        )),
    );
    sim.enqueue_domain_trap(
        dom1,
        KernelEvent::Syscall(SyscallPayload::ipc_request(
            IpcVerb::IrqAck,
            CapSlot::new(1),
            [0; 6],
            CapTransfer::None,
        )),
    );
    sim.enqueue_domain_trap(
        dom1,
        KernelEvent::PageFault(PageFaultRecord::new(
            0xbad0_0000,
            badger_core::AccessAttempt::Write,
            badger_core::FaultKind::Unmapped,
        )),
    );

    // 1. MapMmio installs DeviceMmio mapping into LinuxSimPlatform
    let ev1 = sim.next_event();
    driver.react(ev1, &mut sim);
    assert_eq!(
        sim.mapping_at(dom1, mmio_vpage),
        Some((pl011_frame, PageAccess::DeviceMmio))
    );

    // 2. IrqWait parks driver -> 3. SPI 33 wakes driver -> 4. IrqAck rearms
    let ev2 = sim.next_event();
    driver.react(ev2, &mut sim);
    assert_eq!(driver.active_domain(), DomainId::KERNEL);

    driver.react(KernelEvent::Interrupt(IrqLine::new(33)), &mut sim);
    assert_eq!(driver.active_domain(), dom1);

    let ev4 = sim.next_event();
    driver.react(ev4, &mut sim);
    assert_eq!(driver.active_domain(), dom1);

    // 5. Driver crash unmaps MMIO page cleanly from LinuxSimPlatform
    let ev5 = sim.next_event();
    driver.react(ev5, &mut sim);
    assert!(sim.mapping_at(dom1, mmio_vpage).is_none());
    assert_eq!(driver.active_domain(), DomainId::KERNEL);
}

#[test]
fn linux_sim_fdt_board_discovery_feeds_usable_ram_and_mmio_cap_bounds() {
    use badger_core::{
        BoardInventory, BoardLabel, BoundedDeviceTree, DeviceKind, DeviceTree, FakeDeviceTree,
        IrqLine, MmioCap, PeripheralEntry, PeripheralList, PhysicalSpan, ReservedBlobDeviceTree,
        SpanList,
    };

    let mut ram = SpanList::new();
    ram.push(PhysicalSpan::new(0x4000_0000, 0x0800_0000).unwrap())
        .unwrap();
    let mut peripherals = PeripheralList::new();
    peripherals
        .record(PeripheralEntry::new(
            DeviceKind::Pl011Uart,
            PhysicalSpan::new(0x0900_0000, 0x1000),
            None,
            Some(IrqLine::new(33)),
        ))
        .unwrap();
    let inventory = BoardInventory::new(
        BoardLabel::from_str_truncating("linux,dummy-virt"),
        4,
        ram,
        SpanList::new(),
        peripherals,
    );

    let dtb_span = PhysicalSpan::new(0x4000_0000, 0x2000).unwrap();
    let tree = ReservedBlobDeviceTree::new(
        dtb_span,
        BoundedDeviceTree::new(64 * 1024 * 1024, FakeDeviceTree::yielding(inventory)),
    );
    let board = tree.discover().expect("decorated DeviceTree must succeed");
    assert!(!board.is_ram_usable(PhysicalSpan::new(0x4000_0000, 0x1000).unwrap()));
    assert!(board.is_ram_usable(PhysicalSpan::new(0x4020_0000, 0x10000).unwrap()));

    let uart = board.first_device(DeviceKind::Pl011Uart).unwrap();
    let uart_frames = uart.mmio().unwrap().to_frame_span().unwrap();
    assert_eq!(uart_frames.count(), 1);
    assert!(MmioCap::new(uart_frames).is_some());
    assert_eq!(uart.irq(), Some(IrqLine::new(33)));
}

#[test]
fn linux_sim_dma_driver_typestate_ring_respects_dma_cap_and_non_coherent_cache() {
    use core::num::NonZeroU16;

    use badger_abi::{CapSlot as AbiCapSlot, DmaHandle, ExclusivePage};
    use badger_core::{
        ArrayCapTable, CapRequirement, CapTable, Capability, DmaCap, DmaStreamId, SafeCapTable,
        SandboxProfile,
    };
    use badger_dma::{
        CacheAction, CacheEvent, CoherentDma, DeviceResetProof, DmaAddress, DmaBuf, DmaDirection,
        DmaPage, DmaRange, DmaRing, FakeCache, FakeDma, RingOccupancy, SafeDma,
    };

    // Kernel grants an attenuated DmaCap (stream 0, max 2 pages) to a DMA driver sandbox:
    let mut caps = SafeCapTable::new(
        SandboxProfile::DMA_DRIVER,
        8,
        16,
        ArrayCapTable::<16>::new(),
    );
    let dma_cap = DmaCap::new(DmaStreamId::new(0), NonZeroU16::new(2).unwrap());
    let core_dma_slot = caps.grant(Capability::Dma(dma_cap)).unwrap();
    assert!(caps
        .resolve(core_dma_slot)
        .unwrap()
        .satisfies(CapRequirement::SubmitDma {
            stream: DmaStreamId::new(0),
            pages: NonZeroU16::new(1).unwrap(),
        })
        .is_ok());

    // User-space #![forbid(unsafe_code)] driver constructs a 4 KiB page-aligned typestate ring:
    let dma_handle = DmaHandle::new(AbiCapSlot::new(core_dma_slot.index()));
    let mut ring = DmaRing::<DmaPage, 2>::new(dma_handle);
    let mut channel = CoherentDma::<_, _, 4>::new(
        SafeDma::new(FakeDma::<4>::with_latency(1)),
        FakeCache::<8>::new(),
    );

    let slot0 = ring
        .insert_ready(DmaBuf::new(
            DmaPage::zeroed(),
            ExclusivePage::from_index(1),
            DmaAddress::new(0x4020_0000),
        ))
        .unwrap();
    let slot1 = ring
        .insert_ready(DmaBuf::new(
            DmaPage::zeroed(),
            ExclusivePage::from_index(2),
            DmaAddress::new(0x4020_1000),
        ))
        .unwrap();

    let mut tx = ring.take_slot(slot0).unwrap();
    let tx_range = tx.write_from(0, b"badger-virtio-blk-sector").unwrap();
    ring.put_ready(slot0, tx).unwrap();

    let _t0 = ring
        .submit_slot(slot0, &mut channel, tx_range, DmaDirection::ToDevice)
        .unwrap();
    let _t1 = ring
        .submit_slot(
            slot1,
            &mut channel,
            DmaRange::full(512),
            DmaDirection::FromDevice,
        )
        .unwrap();
    assert_eq!(ring.occupancy(), RingOccupancy::new(2, 0, 2, 0));

    // First poll ticks both Pending; next two complete slot0 and slot1:
    assert_eq!(ring.poll_any(&mut channel).unwrap(), None);
    let c0 = ring.poll_any(&mut channel).unwrap().unwrap();
    let c1 = ring.poll_any(&mut channel).unwrap().unwrap();
    assert_eq!(c0.bytes_transferred(), 24);
    assert_eq!(c1.bytes_transferred(), 512);

    // Non-coherent cache maintenance cleaned slot0 before submit, clean+invalidated slot1
    // before FromDevice submit, and invalidated slot1 on completion:
    assert_eq!(channel.cache().len(), 3);
    assert_eq!(
        channel.cache().get(0),
        Some(CacheEvent::new(
            CacheAction::Clean,
            DmaAddress::new(0x4020_0000),
            24
        ))
    );
    assert_eq!(
        channel.cache().get(1),
        Some(CacheEvent::new(
            CacheAction::CleanAndInvalidate,
            DmaAddress::new(0x4020_1000),
            512
        ))
    );
    assert_eq!(
        channel.cache().get(2),
        Some(CacheEvent::new(
            CacheAction::Invalidate,
            DmaAddress::new(0x4020_1000),
            512
        ))
    );

    // Simulate device fault -> abort in-flight transfer into quarantine and recover via reset proof:
    let _t2 = ring
        .submit_slot(
            slot0,
            &mut channel,
            DmaRange::full(64),
            DmaDirection::Bidirectional,
        )
        .unwrap();
    assert_eq!(ring.abort_all(&mut channel).unwrap(), 1);
    assert_eq!(ring.occupancy().quarantined(), 1);
    let proof = DeviceResetProof::new(dma_handle, 1);
    assert_eq!(ring.reclaim_quarantined(&proof), 1);
    assert_eq!(ring.occupancy(), RingOccupancy::new(2, 2, 0, 0));
}

#[test]
fn linux_sim_driver_crash_quarantines_dma_frames_and_emits_quiesce_intent() {
    use core::num::{NonZeroU16, NonZeroU64};

    use badger_core::{
        CapFault, Capability, ContiguousFramePool, DmaCap, DmaGuardedPageSpace, DriverReaction,
        FrameFault, MemoryFault, OwnedPageSpace, ProcessCapOp, ProcessCapOutcome, ProcessDma,
        ProcessMemoryOutcome, QuarantineFault, Reaction, RendezvousEndpointBank, SafeDmaQuarantine,
        SafeEndpointBank, SafeIrqLines, StreamResetProof, TableDmaQuarantine, TableIrqLines,
    };

    let mut sim = LinuxSimPlatform::new();
    let quota = ProcessQuota::new(
        TimerQuantum::from_millis(2).unwrap(),
        CpuQuota::new(
            TimerQuantum::from_millis(5).unwrap(),
            TimerQuantum::from_millis(20).unwrap(),
        )
        .unwrap(),
        RamQuota::from_pages(4).unwrap(),
    )
    .unwrap();

    // Tight 3-frame RAM pool: 1 normal driver frame, 1 DMA-active frame, 1 spare frame.
    let span = FrameSpan::new(FrameAddress::from_aligned(0x7400_0000).unwrap(), 3);
    let page_space = DmaGuardedPageSpace::new(
        OwnedPageSpace::<_, 4>::new(ContiguousFramePool::<1>::new(span)),
        SafeDmaQuarantine::new(4, 8, TableDmaQuarantine::<8, 8>::new()),
    );
    let processes = SafeProcessSpace::new(
        16,
        4,
        ProcessTable::<_, _, 4, 8, 8>::new(RoundRobinSchedule::<4>::new(), page_space),
    );
    let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
    let irqs = SafeIrqLines::new(64, 8, TableIrqLines::<8>::new());
    let mut driver = DriverReaction::new(processes, endpoints, irqs, CoreReaction::new());

    let drv = DomainId::new(1);
    let app = DomainId::new(2);
    let drv_v2 = DomainId::new(3);
    let stream = DmaStreamId::new(0);
    let dma_irq = IrqLine::new(40);

    driver
        .spawn(
            ProcessBlueprint::new(
                SandboxProfile::DMA_DRIVER,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(drv, 0x40_0000, 0x40_2000, 1).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();
    driver
        .spawn(
            ProcessBlueprint::new(
                SandboxProfile::APPLICATION,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(app, 0x50_0000, 0x50_2000, 2).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();

    let _irq_slot = driver.bind_driver_irq(drv, dma_irq, &mut sim).unwrap();
    let ProcessCapOutcome::Granted(dma_slot) = driver
        .apply_capability(
            ProcessCapOp::Grant {
                domain: drv,
                cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Granted DmaCap");
    };

    let v_norm = VirtualPage::from_aligned(0x0080_0000).unwrap();
    let v_dma = VirtualPage::from_aligned(0x0080_1000).unwrap();
    let ProcessMemoryOutcome::Allocated(norm_alloc) = driver
        .apply_memory(
            drv,
            ProcessMemoryOp::AllocateAndMap {
                vpage: v_norm,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Allocated normal page");
    };
    let ProcessMemoryOutcome::Allocated(dma_alloc) = driver
        .apply_memory(
            drv,
            ProcessMemoryOp::AllocateAndMap {
                vpage: v_dma,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Allocated DMA page");
    };

    // Pin dma_alloc for active hardware DMA:
    assert_eq!(
        driver.pin_dma_page(drv, dma_slot, dma_alloc.slot()),
        Ok(dma_alloc.frame())
    );

    // Simulate `panic = "abort"` crash (synchronous page fault) in DMA driver while DMA is in flight:
    driver.react(
        KernelEvent::PageFault(PageFaultRecord::new(
            0xdead_beef,
            AccessAttempt::Write,
            FaultKind::PrivilegeViolation,
        )),
        &mut sim,
    );

    // 1. Driver was contained, switched to innocent app, and Platform was ordered to QuiesceDma(stream):
    assert_eq!(driver.active_domain(), app);
    assert_eq!(sim.active_domain(), app);
    assert!(sim.mapping_at(drv, v_norm).is_none());
    assert!(sim.mapping_at(drv, v_dma).is_none());
    assert_eq!(sim.quiesced_dma_streams(), &[stream]);

    // 2. Bystander app can allocate the normal recycled frame + spare frame, NEVER the quarantined DMA frame:
    let app_v0 = VirtualPage::from_aligned(0x0090_0000).unwrap();
    let app_v1 = VirtualPage::from_aligned(0x0090_1000).unwrap();
    let app_v2 = VirtualPage::from_aligned(0x0090_2000).unwrap();
    let ProcessMemoryOutcome::Allocated(a0) = driver
        .apply_memory(
            app,
            ProcessMemoryOp::AllocateAndMap {
                vpage: app_v0,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Allocated");
    };
    let ProcessMemoryOutcome::Allocated(a1) = driver
        .apply_memory(
            app,
            ProcessMemoryOp::AllocateAndMap {
                vpage: app_v1,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Allocated");
    };
    assert_ne!(a0.frame(), dma_alloc.frame());
    assert_ne!(a1.frame(), dma_alloc.frame());
    assert_eq!(a0.frame(), norm_alloc.frame());
    assert_eq!(
        driver.apply_memory(
            app,
            ProcessMemoryOp::AllocateAndMap {
                vpage: app_v2,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        ),
        Err(ProcessFault::Capability(CapFault::Memory(
            MemoryFault::Pool(FrameFault::Exhausted)
        )))
    );

    // 3. Recovery path A: restarted driver v2 rebinds the quarantined DMA frame directly:
    driver
        .spawn(
            ProcessBlueprint::new(
                SandboxProfile::DMA_DRIVER,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(drv_v2, 0x60_0000, 0x60_2000, 3).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();
    let ProcessCapOutcome::Granted(dma_slot_v2) = driver
        .apply_capability(
            ProcessCapOp::Grant {
                domain: drv_v2,
                cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Granted DmaCap");
    };
    let rebound = driver.rebind_dma_stream(drv_v2, dma_slot_v2).unwrap();
    assert_eq!(rebound.frames(), &[dma_alloc.frame()]);

    // 4. Recovery path B: drv_v2 terminates -> frame re-quarantines -> reset proof recycles it to pool!
    driver
        .terminate_process(drv_v2, ExitReason::Killed, &mut sim)
        .unwrap();
    assert_eq!(sim.quiesced_dma_streams(), &[stream, stream]);
    let proof = StreamResetProof::new(stream, NonZeroU64::new(1).unwrap());
    let reclaimed = driver.reclaim_dma_stream(proof).unwrap();
    assert_eq!(reclaimed.frames(), &[dma_alloc.frame()]);
    assert_eq!(
        driver.reclaim_dma_stream(proof),
        Err(ProcessFault::Quarantine(QuarantineFault::StaleResetProof))
    );

    // Now app can finally allocate the reset-verified physical frame:
    let ProcessMemoryOutcome::Allocated(a2) = driver
        .apply_memory(
            app,
            ProcessMemoryOp::AllocateAndMap {
                vpage: app_v2,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Allocated");
    };
    assert_eq!(a2.frame(), dma_alloc.frame());
}

#[test]
fn linux_sim_controlled_soc_dma_validates_dma_cap_batches_transfers_and_blocks_foreign_pages() {
    use core::num::NonZeroU16;

    use badger_core::{
        CapFault, CapSlot, Capability, ContiguousFramePool, DmaByteRange, DmaCap, DmaControlFault,
        DmaDirection, DmaGuardedPageSpace, DmaPortal, OwnedPageSpace, ProcessCapOp,
        ProcessCapOutcome, ProcessMemoryOutcome, QuarantineFault, SafeDmaQuarantine, SocDmaBatch,
        SocDmaRequest, TableDmaMapLedger, TableDmaQuarantine,
    };

    let mut sim = LinuxSimPlatform::new();
    let quota = ProcessQuota::new(
        TimerQuantum::from_millis(2).unwrap(),
        CpuQuota::new(
            TimerQuantum::from_millis(5).unwrap(),
            TimerQuantum::from_millis(20).unwrap(),
        )
        .unwrap(),
        RamQuota::from_pages(4).unwrap(),
    )
    .unwrap();

    let span = FrameSpan::new(FrameAddress::from_aligned(0x7500_0000).unwrap(), 6);
    let page_space = DmaGuardedPageSpace::new(
        OwnedPageSpace::<_, 8>::new(ContiguousFramePool::<1>::new(span)),
        SafeDmaQuarantine::new(4, 8, TableDmaQuarantine::<8, 8>::new()),
    );
    let mut processes = SafeProcessSpace::new(
        16,
        4,
        ProcessTable::<_, _, 4, 8, 8>::new(RoundRobinSchedule::<4>::new(), page_space),
    );
    let mut ledger = TableDmaMapLedger::<8>::new();

    let drv = DomainId::new(1);
    let bystander = DomainId::new(2);
    let stream = DmaStreamId::new(1);
    let periph_fifo = 0x3f20_1000u64;

    processes
        .spawn(
            ProcessBlueprint::new(
                SandboxProfile::DMA_DRIVER,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(drv, 0x40_0000, 0x40_2000, 1).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();
    processes
        .spawn(
            ProcessBlueprint::new(
                SandboxProfile::APPLICATION,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(bystander, 0x50_0000, 0x50_2000, 2).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();

    let ProcessCapOutcome::Granted(dma_slot) = processes
        .apply_capability(
            ProcessCapOp::Grant {
                domain: drv,
                cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Granted DmaCap");
    };

    let mut alloc_rw = |dom: DomainId, vaddr: u64| {
        let ProcessMemoryOutcome::Allocated(alloc) = processes
            .apply_memory(
                dom,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: VirtualPage::from_aligned(vaddr).unwrap(),
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        alloc
    };

    let p0 = alloc_rw(drv, 0x0080_0000);
    let p1 = alloc_rw(drv, 0x0080_1000);
    let p2 = alloc_rw(drv, 0x0080_2000);
    let _foreign = alloc_rw(bystander, 0x0090_0000);

    // Freeze p2 so it is read-only and cannot be submitted as Exclusive DMA:
    processes
        .apply_memory(
            drv,
            ProcessMemoryOp::FreezeAndRemap {
                slot: p2.slot(),
                vpage: VirtualPage::from_aligned(0x0080_2000).unwrap(),
                access: PageAccess::ReadOnly,
            },
            &mut sim,
        )
        .unwrap();

    let range = DmaByteRange::new(64, 512).unwrap();

    // 1. Bystander app without DmaCap cannot submit SoC DMA:
    assert_eq!(
        DmaPortal::new(&mut processes, &mut ledger).submit_soc_dma(
            bystander,
            SocDmaRequest::new(
                CapSlot::new(0),
                CapSlot::new(0),
                range,
                DmaDirection::ToDevice,
                periph_fifo,
            ),
            &mut sim,
        ),
        Err(DmaControlFault::Process(ProcessFault::Capability(
            CapFault::WrongCapabilityKind
        )))
    );

    // 2. Driver cannot submit a Frozen page for SoC DMA:
    assert_eq!(
        DmaPortal::new(&mut processes, &mut ledger).submit_soc_dma(
            drv,
            SocDmaRequest::new(
                dma_slot,
                p2.slot(),
                range,
                DmaDirection::FromDevice,
                periph_fifo,
            ),
            &mut sim,
        ),
        Err(DmaControlFault::Process(ProcessFault::Capability(
            CapFault::InsufficientRights
        )))
    );
    assert_eq!(sim.soc_dma_submitted(), 0);

    // 3. Batch exceeding DmaCap ceiling (2) fails transactionally with ZERO hardware submissions:
    let mut oversized_batch = SocDmaBatch::new();
    oversized_batch
        .push(SocDmaRequest::new(
            dma_slot,
            p0.slot(),
            range,
            DmaDirection::ToDevice,
            periph_fifo,
        ))
        .unwrap();
    oversized_batch
        .push(SocDmaRequest::new(
            dma_slot,
            p1.slot(),
            range,
            DmaDirection::ToDevice,
            periph_fifo,
        ))
        .unwrap();
    oversized_batch
        .push(SocDmaRequest::new(
            dma_slot,
            p2.slot(),
            range,
            DmaDirection::ToDevice,
            periph_fifo,
        ))
        .unwrap();
    assert!(DmaPortal::new(&mut processes, &mut ledger)
        .submit_soc_dma_batch(drv, &oversized_batch, &mut sim)
        .is_err());
    assert_eq!(sim.soc_dma_submitted(), 0);

    // 4. Valid 2-page SoC DMA batch pins both frames and programs exact physical addresses:
    let mut valid_batch = SocDmaBatch::new();
    valid_batch
        .push(SocDmaRequest::new(
            dma_slot,
            p0.slot(),
            range,
            DmaDirection::ToDevice,
            periph_fifo,
        ))
        .unwrap();
    valid_batch
        .push(SocDmaRequest::new(
            dma_slot,
            p1.slot(),
            DmaByteRange::whole_page(),
            DmaDirection::FromDevice,
            periph_fifo,
        ))
        .unwrap();
    let receipts = DmaPortal::new(&mut processes, &mut ledger)
        .submit_soc_dma_batch(drv, &valid_batch, &mut sim)
        .unwrap();
    assert_eq!(receipts.len(), 2);
    assert_eq!(sim.soc_dma_submitted(), 2);
    assert_eq!(
        sim.active_soc_dma(stream, p0.frame()).unwrap().phys_addr(),
        p0.frame().raw() + 64
    );
    assert_eq!(
        sim.active_soc_dma(stream, p1.frame()).unwrap().phys_addr(),
        p1.frame().raw()
    );

    // 5. Clean completion retires the engine descriptor and unpins p0; double-complete fails with NotPinned:
    assert_eq!(
        DmaPortal::new(&mut processes, &mut ledger).complete_soc_dma(
            drv,
            dma_slot,
            p0.slot(),
            &mut sim
        ),
        Ok(p0.frame())
    );
    assert!(sim.active_soc_dma(stream, p0.frame()).is_none());
    assert_eq!(
        DmaPortal::new(&mut processes, &mut ledger).complete_soc_dma(
            drv,
            dma_slot,
            p0.slot(),
            &mut sim
        ),
        Err(DmaControlFault::Process(ProcessFault::Quarantine(
            QuarantineFault::NotPinned
        )))
    );

    // 6. Crash while p1 is still in-flight quarantines p1 and quiesces stream in SoC DMA engine:
    processes
        .advance(
            ProcessStep::Transition {
                domain: drv,
                action: TaskTransition::Terminate(ExitReason::Fault(FaultKind::PrivilegeViolation)),
            },
            &mut sim,
        )
        .unwrap();
    assert_eq!(sim.quiesced_dma_streams(), &[stream]);
    assert!(sim.active_soc_dma(stream, p1.frame()).is_none());
}

#[test]
fn linux_sim_iommu_isolates_bus_master_driver_and_rejects_raw_map_on_iommu_less_boards() {
    use core::num::NonZeroU16;

    use badger_core::{
        Capability, ContiguousFramePool, DmaAccess, DmaCap, DmaControlFault, DmaGuardedPageSpace,
        DmaPortal, IommuMapRequest, OwnedPageSpace, ProcessCapOp, ProcessCapOutcome,
        ProcessMemoryOutcome, SafeDmaQuarantine, TableDmaMapLedger, TableDmaQuarantine,
    };

    let quota = ProcessQuota::new(
        TimerQuantum::from_millis(2).unwrap(),
        CpuQuota::new(
            TimerQuantum::from_millis(5).unwrap(),
            TimerQuantum::from_millis(20).unwrap(),
        )
        .unwrap(),
        RamQuota::from_pages(4).unwrap(),
    )
    .unwrap();

    let span = FrameSpan::new(FrameAddress::from_aligned(0x7600_0000).unwrap(), 4);
    let page_space = DmaGuardedPageSpace::new(
        OwnedPageSpace::<_, 8>::new(ContiguousFramePool::<1>::new(span)),
        SafeDmaQuarantine::new(4, 8, TableDmaQuarantine::<8, 8>::new()),
    );
    let mut processes = SafeProcessSpace::new(
        16,
        4,
        ProcessTable::<_, _, 4, 8, 8>::new(RoundRobinSchedule::<4>::new(), page_space),
    );
    let mut ledger = TableDmaMapLedger::<8>::new();

    let mut sim_no_iommu = LinuxSimPlatform::new();
    let mut sim_iommu = LinuxSimPlatform::with_iommu();

    let drv = DomainId::new(1);
    let stream = DmaStreamId::new(2);
    let iova0 = IoVirtualPage::from_aligned(0x0020_0000).unwrap();
    let iova1 = IoVirtualPage::from_aligned(0x0020_1000).unwrap();

    processes
        .spawn(
            ProcessBlueprint::new(
                SandboxProfile::DMA_DRIVER,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(drv, 0x40_0000, 0x40_2000, 1).unwrap(),
                    quota,
                ),
            ),
            &mut sim_iommu,
        )
        .unwrap();
    let ProcessCapOutcome::Granted(dma_slot) = processes
        .apply_capability(
            ProcessCapOp::Grant {
                domain: drv,
                cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
            },
            &mut sim_iommu,
        )
        .unwrap()
    else {
        panic!("expected Granted DmaCap");
    };
    let ProcessMemoryOutcome::Allocated(p0) = processes
        .apply_memory(
            drv,
            ProcessMemoryOp::AllocateAndMap {
                vpage: VirtualPage::from_aligned(0x0080_0000).unwrap(),
                access: PageAccess::ReadWrite,
            },
            &mut sim_iommu,
        )
        .unwrap()
    else {
        panic!("expected Allocated");
    };
    let ProcessMemoryOutcome::Allocated(p1) = processes
        .apply_memory(
            drv,
            ProcessMemoryOp::AllocateAndMap {
                vpage: VirtualPage::from_aligned(0x0080_1000).unwrap(),
                access: PageAccess::ReadWrite,
            },
            &mut sim_iommu,
        )
        .unwrap()
    else {
        panic!("expected Allocated");
    };

    // 1. On IOMMU-less board, raw IOMMU map is rejected with IommuAbsent (no silent downgrade):
    assert_eq!(
        DmaPortal::new(&mut processes, &mut ledger).map_iommu_page(
            drv,
            IommuMapRequest::new(dma_slot, p0.slot(), iova0, DmaAccess::DeviceReadWrite),
            &mut sim_no_iommu,
        ),
        Err(DmaControlFault::IommuAbsent)
    );

    // 2. On IOMMU-equipped board, owned Exclusive pages map cleanly into stream's device table:
    let mapped0 = DmaPortal::new(&mut processes, &mut ledger)
        .map_iommu_page(
            drv,
            IommuMapRequest::new(dma_slot, p0.slot(), iova0, DmaAccess::DeviceReadOnly),
            &mut sim_iommu,
        )
        .unwrap();
    assert_eq!(mapped0.frame(), p0.frame());
    assert_eq!(sim_iommu.iommu_mapping_at(stream, iova0), Some(mapped0));

    let mapped1 = DmaPortal::new(&mut processes, &mut ledger)
        .map_iommu_page(
            drv,
            IommuMapRequest::new(dma_slot, p1.slot(), iova1, DmaAccess::DeviceReadWrite),
            &mut sim_iommu,
        )
        .unwrap();
    assert_eq!(sim_iommu.iommu_mapping_at(stream, iova1), Some(mapped1));

    // 3. Clean unmap removes IOMMU entry, flushes IOTLB, and unpins p0:
    assert_eq!(
        DmaPortal::new(&mut processes, &mut ledger).unmap_iommu_page(
            drv,
            dma_slot,
            p0.slot(),
            iova0,
            &mut sim_iommu
        ),
        Ok(p0.frame())
    );
    assert!(sim_iommu.iommu_mapping_at(stream, iova0).is_none());
    assert_eq!(sim_iommu.iotlb_flushes(), 1);

    // 4. Crash while p1 is still IOMMU-mapped purges the stream table, flushes IOTLB, and quarantines p1:
    processes
        .advance(
            ProcessStep::Transition {
                domain: drv,
                action: TaskTransition::Terminate(ExitReason::Fault(FaultKind::PrivilegeViolation)),
            },
            &mut sim_iommu,
        )
        .unwrap();
    let purged = DmaPortal::new(&mut processes, &mut ledger)
        .purge_domain_iommu(drv, &mut sim_iommu)
        .unwrap();
    assert_eq!(purged.streams(), &[stream]);
    assert!(sim_iommu.iommu_mapping_at(stream, iova1).is_none());
    assert!(sim_iommu.iotlb_flushes() >= 2);
}

#[test]
fn linux_sim_dma_portal_executes_unified_dma_and_iommu_syscalls() {
    use core::num::NonZeroU16;

    use badger_core::{
        Capability, ContiguousFramePool, DmaAccess, DmaCap, DmaDirection, DmaGuardedPageSpace,
        DmaPortal, IpcVerb, OwnedPageSpace, ProcessCapOp, ProcessCapOutcome, ProcessMemoryOutcome,
        SafeDmaQuarantine, ScheduleDecision, TableDmaMapLedger, TableDmaQuarantine,
    };

    let mut sim = LinuxSimPlatform::with_iommu();
    let quota = ProcessQuota::new(
        TimerQuantum::from_millis(2).unwrap(),
        CpuQuota::new(
            TimerQuantum::from_millis(5).unwrap(),
            TimerQuantum::from_millis(20).unwrap(),
        )
        .unwrap(),
        RamQuota::from_pages(4).unwrap(),
    )
    .unwrap();

    let span = FrameSpan::new(FrameAddress::from_aligned(0x7700_0000).unwrap(), 4);
    let page_space = DmaGuardedPageSpace::new(
        OwnedPageSpace::<_, 8>::new(ContiguousFramePool::<1>::new(span)),
        SafeDmaQuarantine::new(4, 8, TableDmaQuarantine::<8, 8>::new()),
    );
    let mut processes = SafeProcessSpace::new(
        16,
        4,
        ProcessTable::<_, _, 4, 8, 8>::new(RoundRobinSchedule::<4>::new(), page_space),
    );
    let mut ledger = TableDmaMapLedger::<8>::new();

    let drv = DomainId::new(1);
    let stream = DmaStreamId::new(3);
    let iova = IoVirtualPage::from_aligned(0x0030_0000).unwrap();

    processes
        .spawn(
            ProcessBlueprint::new(
                SandboxProfile::DMA_DRIVER,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(drv, 0x40_0000, 0x40_2000, 1).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();
    let ProcessCapOutcome::Granted(dma_slot) = processes
        .apply_capability(
            ProcessCapOp::Grant {
                domain: drv,
                cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Granted DmaCap");
    };
    let ProcessMemoryOutcome::Allocated(page) = processes
        .apply_memory(
            drv,
            ProcessMemoryOp::AllocateAndMap {
                vpage: VirtualPage::from_aligned(0x0080_0000).unwrap(),
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Allocated");
    };

    // 1. DmaSubmit + DmaComplete via unified SyscallPayload:
    let packed_range_dir =
        64u64 | (256u64 << 16) | (u64::from(DmaDirection::ToDevice.to_abi_byte()) << 32);
    let submit_req = SyscallPayload::ipc_request(
        IpcVerb::DmaSubmit,
        dma_slot,
        [
            u64::from(page.slot().index()),
            packed_range_dir,
            0x3f20_1000,
            0,
            0,
            0,
        ],
        CapTransfer::None,
    );
    assert_eq!(
        DmaPortal::new(&mut processes, &mut ledger)
            .execute_dma_syscall(drv, submit_req, &mut sim)
            .unwrap(),
        Some(ScheduleDecision::Unchanged(drv))
    );
    assert_eq!(
        sim.active_soc_dma(stream, page.frame())
            .unwrap()
            .phys_addr(),
        page.frame().raw() + 64
    );

    let complete_req = SyscallPayload::ipc_request(
        IpcVerb::DmaComplete,
        dma_slot,
        [u64::from(page.slot().index()), 0, 0, 0, 0, 0],
        CapTransfer::None,
    );
    assert_eq!(
        DmaPortal::new(&mut processes, &mut ledger)
            .execute_dma_syscall(drv, complete_req, &mut sim)
            .unwrap(),
        Some(ScheduleDecision::Unchanged(drv))
    );
    assert!(sim.active_soc_dma(stream, page.frame()).is_none());

    // 2. IommuMap + IommuUnmap via unified SyscallPayload:
    let map_req = SyscallPayload::ipc_request(
        IpcVerb::IommuMap,
        dma_slot,
        [
            u64::from(page.slot().index()),
            iova.raw(),
            u64::from(DmaAccess::DeviceReadWrite.to_abi_byte()),
            0,
            0,
            0,
        ],
        CapTransfer::None,
    );
    assert_eq!(
        DmaPortal::new(&mut processes, &mut ledger)
            .execute_dma_syscall(drv, map_req, &mut sim)
            .unwrap(),
        Some(ScheduleDecision::Unchanged(drv))
    );
    assert_eq!(
        sim.iommu_mapping_at(stream, iova).unwrap().frame(),
        page.frame()
    );

    let unmap_req = SyscallPayload::ipc_request(
        IpcVerb::IommuUnmap,
        dma_slot,
        [u64::from(page.slot().index()), iova.raw(), 0, 0, 0, 0],
        CapTransfer::None,
    );
    assert_eq!(
        DmaPortal::new(&mut processes, &mut ledger)
            .execute_dma_syscall(drv, unmap_req, &mut sim)
            .unwrap(),
        Some(ScheduleDecision::Unchanged(drv))
    );
    assert!(sim.iommu_mapping_at(stream, iova).is_none());
    assert_eq!(sim.iotlb_flushes(), 1);
}

#[test]
fn linux_sim_init_spawns_manifest_services_enforces_least_privilege_and_routes_ipc() {
    use badger_core::{
        BoardInventory, BoardLabel, BootManifest, BootSequence, CapFault, CapGrantSpec, CapSlot,
        ChannelRights, ContiguousFramePool, DeviceKind, EndpointBank, EndpointId, InitFault,
        IpcFault, IpcPortal, IpcVerb, OwnedPageSpace, PeripheralEntry, PeripheralList,
        PhysicalSpan, ProcessFault, ProcessMemoryOutcome, RendezvousEndpointBank, RootAuthority,
        SafeEndpointBank, SafeRootAuthority, ServiceLabel, ServiceManifest, SpanList,
        TableRootAuthority,
    };

    let mut ram = SpanList::new();
    ram.push(PhysicalSpan::new(0x4000_0000, 0x0400_0000).unwrap())
        .unwrap();
    let mut peripherals = PeripheralList::new();
    peripherals
        .record(PeripheralEntry::new(
            DeviceKind::Pl011Uart,
            PhysicalSpan::new(0x0900_0000, 0x1000),
            None,
            Some(IrqLine::new(33)),
        ))
        .unwrap();
    let inventory = BoardInventory::new(
        BoardLabel::from_str_truncating("linux-sim-virt"),
        2,
        ram,
        SpanList::new(),
        peripherals,
    );

    let manifest_text = r#"
        [service]
        name = "pl011-uart"
        role = "mmio-driver"
        entry = 0x400000
        stack = 0x501000
        cpu_budget_us = 2000
        cpu_period_us = 10000
        ram_pages = 8
        cap_quota = 8
        grant = "mmio:pl011:0"
        grant = "irq:pl011:0"

        [service]
        name = "ipc-server"
        role = "application"
        entry = 0x400000
        stack = 0x501000
        cpu_budget_us = 2000
        cpu_period_us = 10000
        ram_pages = 8
        cap_quota = 8
        grant = "channel:42:recv"
        grant = "timer:read:1000"

        [service]
        name = "ipc-client"
        role = "pure-app"
        entry = 0x400000
        stack = 0x501000
        cpu_budget_us = 1000
        cpu_period_us = 10000
        ram_pages = 4
        cap_quota = 4
        grant = "channel:42:send"
    "#;

    let bundle = BootManifest::<4>::parse(manifest_text).expect("valid boot manifest");
    let mut sim = LinuxSimPlatform::new();
    let caps = sim.capabilities();
    let pool = ContiguousFramePool::<1>::new(FrameSpan::new(
        FrameAddress::from_aligned(0x4100_0000).unwrap(),
        32,
    ));
    let pages = OwnedPageSpace::<ContiguousFramePool<1>, 32>::new(pool);
    let mut processes = ProcessTable::<
        RoundRobinSchedule<8>,
        OwnedPageSpace<ContiguousFramePool<1>, 32>,
        8,
        16,
    >::new(RoundRobinSchedule::<8>::new(), pages);

    let authority = SafeRootAuthority::new(4, TableRootAuthority::<4>::new(inventory, caps));
    let mut launcher = BootSequence::new(authority);
    let receipts = launcher
        .launch(&bundle, &mut processes, &mut sim)
        .expect("init launches boot manifest");
    assert_eq!(receipts.len(), 3);

    // 1. PL011 driver maps its FDT-resolved MMIO aperture; PureApp client cannot.
    let uart = receipts
        .find(ServiceLabel::new("pl011-uart").unwrap())
        .unwrap();
    let server = receipts
        .find(ServiceLabel::new("ipc-server").unwrap())
        .unwrap();
    let client = receipts
        .find(ServiceLabel::new("ipc-client").unwrap())
        .unwrap();

    let uart_mmio_slot = uart
        .slot_for(CapGrantSpec::DeviceMmio {
            kind: DeviceKind::Pl011Uart,
            index: 0,
        })
        .unwrap();
    let mmio_vpage = VirtualPage::from_aligned(0x0070_0000).unwrap();
    assert_eq!(
        processes
            .apply_memory(
                uart.domain(),
                ProcessMemoryOp::MapMmio {
                    slot: uart_mmio_slot,
                    frame_offset: 0,
                    vpage: mmio_vpage,
                },
                &mut sim,
            )
            .unwrap(),
        ProcessMemoryOutcome::Mapped(FrameAddress::from_aligned(0x0900_0000).unwrap())
    );
    assert_eq!(
        sim.mapping_at(uart.domain(), mmio_vpage),
        Some((
            FrameAddress::from_aligned(0x0900_0000).unwrap(),
            PageAccess::DeviceMmio
        ))
    );

    // PureApp client has no MmioCap (slot 0 is its ChannelCap).
    assert!(processes
        .apply_memory(
            client.domain(),
            ProcessMemoryOp::MapMmio {
                slot: CapSlot::new(0),
                frame_offset: 0,
                vpage: mmio_vpage,
            },
            &mut sim,
        )
        .is_err());

    // 2. Live IPC exchange between init-spawned client (SendOnly) and server (ReceiveOnly).
    let server_ch = server
        .slot_for(CapGrantSpec::Channel {
            endpoint: EndpointId::new(42),
            rights: ChannelRights::ReceiveOnly,
        })
        .unwrap();
    let client_ch = client
        .slot_for(CapGrantSpec::Channel {
            endpoint: EndpointId::new(42),
            rights: ChannelRights::SendOnly,
        })
        .unwrap();
    let mut endpoints = SafeEndpointBank::new(64, 4, RendezvousEndpointBank::<4, 4>::new());
    endpoints.open_endpoint(EndpointId::new(42)).unwrap();
    let mut portal = IpcPortal::new(&mut processes, &mut endpoints);

    // Server posts blocking Receive.
    let recv_req =
        SyscallPayload::ipc_request(IpcVerb::Receive, server_ch, [0; 6], CapTransfer::None);
    portal
        .execute_syscall(server.domain(), recv_req, &mut sim)
        .expect("server blocks on receive");

    // Client sends 6-word payload on its least-privilege SendOnly channel.
    let send_req = SyscallPayload::ipc_request(
        IpcVerb::Send,
        client_ch,
        [0xbad6_e200, 1, 2, 3, 4, 5],
        CapTransfer::None,
    );
    portal
        .execute_syscall(client.domain(), send_req, &mut sim)
        .expect("client delivers message");

    // Client attempting Receive on its SendOnly channel is rejected with InsufficientRights.
    let bad_recv =
        SyscallPayload::ipc_request(IpcVerb::Receive, client_ch, [0; 6], CapTransfer::None);
    assert_eq!(
        portal.execute_syscall(client.domain(), bad_recv, &mut sim),
        Err(IpcFault::Process(ProcessFault::Capability(
            CapFault::InsufficientRights
        )))
    );

    // 3. Revoking pl011-uart unmaps its MMIO and frees hardware claim for restart; sealing blocks post-boot admits.
    let authority = launcher.inner_mut();
    authority
        .revoke(uart.domain(), &mut processes, &mut sim)
        .expect("revoke pl011-uart");
    assert_eq!(sim.mapping_at(uart.domain(), mmio_vpage), None);

    let restarted_uart = authority
        .admit(bundle.get(0).unwrap(), &mut processes, &mut sim)
        .expect("restarted pl011-uart reclaims hardware");
    assert_ne!(restarted_uart.domain(), uart.domain());

    authority.seal();
    let extra = ServiceManifest::parse(
        r#"
        [service]
        name = "late-app"
        role = "pure-app"
        entry = 0x400000
        stack = 0x501000
        cpu_budget_us = 1000
        cpu_period_us = 10000
        ram_pages = 4
        cap_quota = 4
        "#,
    )
    .unwrap();
    assert_eq!(
        authority.admit(&extra, &mut processes, &mut sim),
        Err(InitFault::AuthoritySealed)
    );
}

#[test]
fn linux_sim_virtio_drivers_and_three_tier_netcap_enforced_from_manifest() {
    use badger_core::{
        BoardInventory, BoardLabel, BootManifest, BootSequence, CapGrantSpec, ContiguousFramePool,
        DeviceKind, FrameAddress, FrameSpan, IrqLine, OwnedPageSpace, PeripheralEntry,
        PeripheralList, PhysicalSpan, ProcessTable, RoundRobinSchedule, SafeRootAuthority,
        ServiceLabel, SpanList, TableRootAuthority,
    };
    use badger_virtio::{
        BlockDevice, BlockFault, BoundedBlock, FakeBlockDevice, FakeNetDevice, IpClass, Ipv4Addr,
        MacAddress, NetCap, NetCapDevice, NetDenyReason, NetDevice, NetFault, NetScope,
        ReadOnlyBlock, SectorId, ETHERTYPE_IPV4, SECTOR_SIZE,
    };

    let mut ram = SpanList::new();
    ram.push(PhysicalSpan::new(0x4000_0000, 0x0800_0000).unwrap())
        .unwrap();
    let mut peripherals = PeripheralList::new();
    peripherals
        .record(PeripheralEntry::new(
            DeviceKind::VirtioMmio,
            PhysicalSpan::new(0x0a00_0000, 0x1000),
            None,
            Some(IrqLine::new(48)),
        ))
        .unwrap();
    peripherals
        .record(PeripheralEntry::new(
            DeviceKind::VirtioMmio,
            PhysicalSpan::new(0x0a00_1000, 0x1000),
            None,
            Some(IrqLine::new(49)),
        ))
        .unwrap();
    let inventory = BoardInventory::new(
        BoardLabel::from_str_truncating("linux,dummy-virt"),
        4,
        ram,
        SpanList::new(),
        peripherals,
    );

    let manifest = r#"
    [service]
    name = "virtio-blk"
    role = "mmio-driver"
    entry = 0x400000
    stack = 0x501000
    cpu_budget_us = 2000
    cpu_period_us = 10000
    ram_pages = 8
    cap_quota = 8
    grant = "mmio:virtio:0"
    grant = "irq:virtio:0"
    grant = "channel:10:rw"

    [service]
    name = "virtio-net"
    role = "mmio-driver"
    entry = 0x400000
    stack = 0x501000
    cpu_budget_us = 2000
    cpu_period_us = 10000
    ram_pages = 8
    cap_quota = 8
    grant = "mmio:virtio:1"
    grant = "irq:virtio:1"
    grant = "channel:11:rw"
    "#;
    let bundle = BootManifest::<4>::parse(manifest).unwrap();
    let mut sim = LinuxSimPlatform::new();
    let pool = ContiguousFramePool::<1>::new(FrameSpan::new(
        FrameAddress::from_aligned(0x4400_0000).unwrap(),
        32,
    ));
    let pages = OwnedPageSpace::<ContiguousFramePool<1>, 32>::new(pool);
    let mut processes = ProcessTable::<
        RoundRobinSchedule<8>,
        OwnedPageSpace<ContiguousFramePool<1>, 32>,
        8,
        16,
    >::new(RoundRobinSchedule::<8>::new(), pages);
    let authority = SafeRootAuthority::new(
        4,
        TableRootAuthority::<4>::new(inventory, sim.capabilities()),
    );
    let mut launcher = BootSequence::new(authority);
    let receipts = launcher
        .launch(&bundle, &mut processes, &mut sim)
        .expect("virtio drivers should launch cleanly");
    assert_eq!(receipts.len(), 2);

    let blk_receipt = receipts
        .find(ServiceLabel::new("virtio-blk").unwrap())
        .unwrap();
    assert!(blk_receipt
        .slot_for(CapGrantSpec::DeviceMmio {
            kind: DeviceKind::VirtioMmio,
            index: 0,
        })
        .is_some());
    let net_receipt = receipts
        .find(ServiceLabel::new("virtio-net").unwrap())
        .unwrap();
    assert!(net_receipt
        .slot_for(CapGrantSpec::DeviceMmio {
            kind: DeviceKind::VirtioMmio,
            index: 1,
        })
        .is_some());

    // Exercise bounded + read-only block confinement
    let mut blk = BoundedBlock::new(FakeBlockDevice::<32>::new(), 8, 4);
    let mut sector = [0_u8; SECTOR_SIZE];
    sector[..8].copy_from_slice(b"STORE-OK");
    blk.write_sector(SectorId::new(0), &sector).unwrap();
    let mut ro = ReadOnlyBlock::new(blk);
    assert_eq!(
        ro.write_sector(SectorId::new(0), &sector),
        Err(BlockFault::ReadOnly)
    );

    // Exercise 3-tier NetCap (Offline / LAN-Only / Internet-Only)
    let make_ipv4 = |src: Ipv4Addr, dst: Ipv4Addr| {
        let mut f = [0_u8; 34];
        f[12] = (ETHERTYPE_IPV4 >> 8) as u8;
        f[13] = ETHERTYPE_IPV4 as u8;
        f[14] = 0x45;
        f[26..30].copy_from_slice(&src.octets());
        f[30..34].copy_from_slice(&dst.octets());
        f
    };
    let lan_pkt = make_ipv4(Ipv4Addr::new(192, 168, 1, 5), Ipv4Addr::new(192, 168, 1, 1));
    let web_pkt = make_ipv4(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(1, 1, 1, 1));
    let mac = MacAddress::new([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);

    let mut offline = NetCapDevice::new(FakeNetDevice::<4>::new(mac), NetCap::offline());
    assert_eq!(
        offline.transmit(&lan_pkt),
        Err(NetFault::PolicyDenied(NetDenyReason::OfflineScope))
    );

    let mut lan = NetCapDevice::new(offline.into_inner(), NetCap::lan_only());
    lan.transmit(&lan_pkt).unwrap();
    assert_eq!(
        lan.transmit(&web_pkt),
        Err(NetFault::PolicyDenied(NetDenyReason::ScopeViolation {
            scope: NetScope::LanOnly,
            class: IpClass::PublicInternet,
        }))
    );

    let mut internet = NetCapDevice::new(lan.into_inner(), NetCap::internet_only());
    internet.transmit(&web_pkt).unwrap();
    assert_eq!(
        internet.transmit(&lan_pkt),
        Err(NetFault::PolicyDenied(NetDenyReason::ScopeViolation {
            scope: NetScope::InternetOnly,
            class: IpClass::PrivateLan,
        }))
    );
}
