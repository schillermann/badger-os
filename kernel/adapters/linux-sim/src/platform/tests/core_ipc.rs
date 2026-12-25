use super::super::*;
use badger_core::{
    AccessAttempt, AsidCompensatedPlatform, BoundedPageSpace, CheckedMmuPlatform, CoreReaction,
    CpuQuota, ExitReason, FakeConsole, FaultKind, FrameDisposition, FrameSpan, Kernel, LiveKernel,
    Microkernel, OwnershipGuardedPlatform, OwnershipTransition, PageFaultRecord, PageSpace,
    PeriodicTimerPlatform, ProcessBlueprint, ProcessFault, ProcessMemoryOp, ProcessQuota,
    ProcessSpace, ProcessSpec, ProcessStep, ProcessTable, RamQuota, RoundRobinSchedule,
    SafeProcessSpace, SandboxProfile, ScheduledReaction, TaskTransition,
};

#[test]
fn linux_sim_platform_tracks_mappings_and_compensates_missing_asid() {
    let mut sim = LinuxSimPlatform::new();
    assert_eq!(sim.active_domain(), DomainId::KERNEL);

    let dom1 = DomainId::new(1);
    let vpage = VirtualPage::from_page_number(16);
    let frame = FrameAddress::from_frame_index(64);

    {
        let mut decorated =
            CheckedMmuPlatform::<_, 16>::new(AsidCompensatedPlatform::new(&mut sim));
        decorated.apply(KernelIntent::ActivateDomain(dom1)).unwrap();
        decorated
            .apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame,
                access: PageAccess::ReadWrite,
            })
            .unwrap();
    }

    assert_eq!(sim.active_domain(), dom1);
    assert_eq!(sim.tlb_flushes(), 1);
    assert_eq!(
        sim.mapping_at(dom1, vpage),
        Some((frame, PageAccess::ReadWrite))
    );

    sim.apply(KernelIntent::UnmapPage {
        domain: dom1,
        page: vpage,
    })
    .unwrap();
    assert_eq!(
        sim.apply(KernelIntent::UnmapPage {
            domain: dom1,
            page: vpage,
        }),
        Err(PlatformFault::NotMapped)
    );
}

#[test]
fn decorated_linux_sim_enforces_zero_copy_move_and_frozen_sharing() {
    let mut sim = LinuxSimPlatform::new();
    let ram_span = FrameSpan::new(FrameAddress::from_aligned(0x4000_0000).unwrap(), 16);
    let space = BoundedPageSpace::<1, 16>::new(ram_span, 8);

    let dom1 = DomainId::new(1);
    let dom2 = DomainId::new(2);
    let vpage = VirtualPage::from_page_number(32);

    let mut stack = OwnershipGuardedPlatform::new(
        space,
        CheckedMmuPlatform::<_, 16>::new(AsidCompensatedPlatform::new(&mut sim)),
    );

    // 1. Allocate Exclusive frame to dom1 and map ReadWrite:
    let frame = stack.allocate_exclusive(dom1).unwrap();
    stack
        .apply(KernelIntent::MapPage {
            domain: dom1,
            page: vpage,
            frame,
            access: PageAccess::ReadWrite,
        })
        .unwrap();

    // 2. Zero-copy move from dom1 -> dom2 requires unmapping from dom1 first:
    stack
        .apply(KernelIntent::UnmapPage {
            domain: dom1,
            page: vpage,
        })
        .unwrap();
    stack
        .transition(
            frame,
            OwnershipTransition::Move {
                from: dom1,
                to: dom2,
            },
        )
        .unwrap();
    stack
        .apply(KernelIntent::MapPage {
            domain: dom2,
            page: vpage,
            frame,
            access: PageAccess::ReadWrite,
        })
        .unwrap();

    // 3. Freeze in dom2 and share read-only into dom1 simultaneously:
    stack
        .transition(frame, OwnershipTransition::Freeze { owner: dom2 })
        .unwrap();
    stack
        .apply(KernelIntent::MapPage {
            domain: dom2,
            page: vpage,
            frame,
            access: PageAccess::ReadOnly,
        })
        .unwrap();
    stack
        .transition(frame, OwnershipTransition::ShareFrozen)
        .unwrap();
    stack
        .apply(KernelIntent::MapPage {
            domain: dom1,
            page: vpage,
            frame,
            access: PageAccess::ReadOnly,
        })
        .unwrap();

    // 4. Unmap and release both reader holds:
    stack
        .apply(KernelIntent::UnmapPage {
            domain: dom1,
            page: vpage,
        })
        .unwrap();
    stack
        .apply(KernelIntent::UnmapPage {
            domain: dom2,
            page: vpage,
        })
        .unwrap();
    assert!(matches!(
        stack.release_frame(frame, dom1),
        Ok(FrameDisposition::Retained { .. })
    ));
    assert_eq!(
        stack.release_frame(frame, dom2),
        Ok(FrameDisposition::ReclaimedFrozen)
    );
}

#[test]
fn linux_sim_periodic_timer_drives_kernel_monotonic_clock() {
    let ten_ms = TimerQuantum::from_millis(10).unwrap();
    let mut sim = LinuxSimPlatform::new();

    // Disarmed by default -> IdleWake:
    assert_eq!(sim.next_event(), KernelEvent::IdleWake);

    let mut boot_log = FakeConsole::<512>::new();
    let mut live = Microkernel::new(PeriodicTimerPlatform::new(
        ten_ms,
        AsidCompensatedPlatform::new(&mut sim),
    ))
    .boot(&mut boot_log);

    for _ in 0..4 {
        live.step();
    }
    assert_eq!(live.uptime_ns(), 40_000_000);
}

#[test]
fn linux_sim_preemptive_schedule_switches_domains_compensates_tlb_and_contains_faults() {
    let ten_ms = TimerQuantum::from_millis(10).unwrap();
    let fifty_ms = TimerQuantum::from_millis(50).unwrap();
    let mut sim = LinuxSimPlatform::new();

    let dom1 = DomainId::new(1);
    let dom2 = DomainId::new(2);
    sim.enqueue_domain_trap(
        dom2,
        KernelEvent::PageFault(PageFaultRecord::new(
            0x0,
            AccessAttempt::Write,
            FaultKind::Unmapped,
        )),
    );

    let mut reaction = ScheduledReaction::new(RoundRobinSchedule::<4>::new(), CoreReaction::new());
    let spec1 = ProcessSpec::new(
        TaskBootstrap::new(dom1, 0x40_0000, 0x40_2000, 1).unwrap(),
        ProcessQuota::new(
            ten_ms,
            CpuQuota::new(ten_ms, fifty_ms).unwrap(),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap(),
    );
    let spec2 = ProcessSpec::new(
        TaskBootstrap::new(dom2, 0x40_0000, 0x40_2000, 2).unwrap(),
        ProcessQuota::new(
            ten_ms,
            CpuQuota::unbounded(fifty_ms),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap(),
    );

    let mut boot_log = FakeConsole::<512>::new();
    {
        let mut platform =
            PeriodicTimerPlatform::new(ten_ms, AsidCompensatedPlatform::new(&mut sim));
        reaction.spawn_on(spec1, &mut platform).unwrap();
        reaction.spawn_on(spec2, &mut platform).unwrap();

        let mut live = Microkernel::with_reaction(platform, reaction).boot(&mut boot_log);
        // Note: Microkernel::boot activated DomainId::KERNEL, then first 10ms tick throttles dom1 -> switches to dom2:
        live.step();
        // Next step runs dom2's queued PageFault -> retires dom2 -> drops to KERNEL (since dom1 is still throttled!):
        live.step();
    }

    assert_eq!(sim.active_domain(), DomainId::KERNEL);
    assert!(sim.tlb_flushes() >= 2);

    // Attempting to re-spawn still-alive dom1 on the same ContextBank is blocked by SafeContextBank:
    let ram_span = FrameSpan::new(FrameAddress::from_aligned(0x5000_0000).unwrap(), 4);
    let space = BoundedPageSpace::<1, 4>::new(ram_span, 4);
    let mut proc_space = SafeProcessSpace::new(
        64,
        4,
        ProcessTable::<_, _, 4, 4>::new(RoundRobinSchedule::<4>::new(), space),
    );
    assert_eq!(
        proc_space.spawn(
            ProcessBlueprint::new(SandboxProfile::APPLICATION, 4, spec1),
            &mut sim
        ),
        Err(ProcessFault::Platform(PlatformFault::Context(
            ContextFault::AlreadySpawned
        )))
    );

    // Spawning fresh dom3 allocates, maps, and cleanly tears down on termination:
    let dom3 = DomainId::new(3);
    let spec3 = ProcessSpec::new(
        TaskBootstrap::new(dom3, 0x40_0000, 0x40_2000, 3).unwrap(),
        spec1.quota(),
    );
    let vpage = VirtualPage::from_aligned(0x0080_0000).unwrap();
    proc_space
        .spawn(
            ProcessBlueprint::new(SandboxProfile::APPLICATION, 4, spec3),
            &mut sim,
        )
        .unwrap();
    proc_space
        .apply_memory(
            dom3,
            ProcessMemoryOp::AllocateAndMap {
                vpage,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap();
    assert!(sim.mapping_at(dom3, vpage).is_some());
    proc_space
        .advance(
            ProcessStep::Transition {
                domain: dom3,
                action: TaskTransition::Terminate(ExitReason::Normal(0)),
            },
            &mut sim,
        )
        .unwrap();
    assert!(sim.mapping_at(dom3, vpage).is_none());
}

#[test]
fn linux_sim_unified_ipc_routes_six_word_rpc_and_unmaps_moved_page_from_sender() {
    use badger_core::{
        CapSlot, CapTransfer, Capability, ChannelCap, ChannelRights, CoreReaction, EndpointId,
        FakeProcessSpace, IpcReaction, IpcVerb, ProcessCapOp, ProcessCapOutcome,
        ProcessMemoryOutcome, Reaction, RendezvousEndpointBank, SafeEndpointBank, SyscallPayload,
    };

    let mut sim = LinuxSimPlatform::new();
    let ten_ms = TimerQuantum::from_millis(10).unwrap();
    let fifty_ms = TimerQuantum::from_millis(50).unwrap();
    let quota = ProcessQuota::new(
        ten_ms,
        CpuQuota::unbounded(fifty_ms),
        RamQuota::from_pages(4).unwrap(),
    )
    .unwrap();

    let span = FrameSpan::new(FrameAddress::from_aligned(0x7000_0000).unwrap(), 4);
    let processes = SafeProcessSpace::new(16, 4, FakeProcessSpace::<4, 8, 4>::new(span));
    let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
    let mut ipc = IpcReaction::new(processes, endpoints, CoreReaction::new());

    let ep = EndpointId::new(1);
    let epoch = ipc.open_endpoint(ep).unwrap();

    let dom1 = DomainId::new(1);
    let dom2 = DomainId::new(2);
    let vpage = VirtualPage::from_aligned(0x0090_0000).unwrap();

    ipc.spawn(
        ProcessBlueprint::new(
            SandboxProfile::APPLICATION,
            8,
            ProcessSpec::new(
                TaskBootstrap::new(dom1, 0x40_0000, 0x40_2000, 1).unwrap(),
                quota,
            ),
        ),
        &mut sim,
    )
    .unwrap();
    ipc.spawn(
        ProcessBlueprint::new(
            SandboxProfile::APPLICATION,
            8,
            ProcessSpec::new(
                TaskBootstrap::new(dom2, 0x40_0000, 0x40_2000, 2).unwrap(),
                quota,
            ),
        ),
        &mut sim,
    )
    .unwrap();

    let ProcessCapOutcome::Granted(ch1) = ipc
        .apply_capability(
            ProcessCapOp::Grant {
                domain: dom1,
                cap: Capability::Channel(ChannelCap::with_epoch(
                    ep,
                    ChannelRights::Bidirectional,
                    epoch,
                )),
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Granted");
    };
    let ProcessCapOutcome::Granted(ch2) = ipc
        .apply_capability(
            ProcessCapOp::Grant {
                domain: dom2,
                cap: Capability::Channel(ChannelCap::with_epoch(
                    ep,
                    ChannelRights::Bidirectional,
                    epoch,
                )),
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Granted");
    };

    let ProcessMemoryOutcome::Allocated(env_page) = ipc
        .apply_memory(
            dom1,
            ProcessMemoryOp::AllocateAndMap {
                vpage,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap()
    else {
        panic!("expected Allocated");
    };
    assert!(sim.mapping_at(dom1, vpage).is_some());

    // Enqueue dom1's Call + Move(env_page) and dom2's Receive into LinuxSimPlatform's per-domain trap queues:
    sim.enqueue_domain_trap(
        dom1,
        KernelEvent::Syscall(SyscallPayload::ipc_request(
            IpcVerb::Call,
            ch1,
            [1, 2, 3, 4, 5, 6],
            CapTransfer::Move(env_page.slot()),
        )),
    );
    sim.enqueue_domain_trap(
        dom2,
        KernelEvent::Syscall(SyscallPayload::ipc_request(
            IpcVerb::Receive,
            ch2,
            [0; 6],
            CapTransfer::None,
        )),
    );

    // Step 1: dom1 calls -> blocks and activates dom2:
    let ev1 = sim.next_event();
    ipc.react(ev1, &mut sim);
    assert_eq!(sim.active_domain(), dom2);

    // Step 2: dom2 receives -> unmaps dom1's page automatically and delivers slot 1 to dom2!
    let ev2 = sim.next_event();
    ipc.react(ev2, &mut sim);
    assert!(
        sim.mapping_at(dom1, vpage).is_none(),
        "LinuxSimPlatform confirmed sender's moved page was unmapped"
    );
    ipc.apply_memory(
        dom2,
        ProcessMemoryOp::MapSlot {
            slot: CapSlot::new(1),
            vpage,
            access: PageAccess::ReadWrite,
        },
        &mut sim,
    )
    .unwrap();
    assert!(sim.mapping_at(dom2, vpage).is_some());
}

#[test]
fn badger_abi_wire_frame_and_envelope_pool_match_badger_core_ipc_abi_bit_for_bit() {
    use badger_abi::{
        ChannelHandle, EnvelopePool, ExclusivePage, FakeGate, FrozenEnvelope, IpcMessage,
        PageCourier, SafeGate, WireFrame,
    };
    use badger_core::{CapSlot, CapTransfer, IpcControl, IpcStatus, IpcVerb, SyscallPayload};

    fn decode_wire_to_core(frame: WireFrame) -> SyscallPayload {
        let x6 = frame.control_reg();
        let x7 = frame.slots_reg();
        let transfer_slot = CapSlot::new((x7 & 0xffff) as u16);
        let channel_slot = CapSlot::new(((x7 >> 16) & 0xffff) as u16);
        let transfer = match x6 & 0x3 {
            1 => CapTransfer::Move(transfer_slot),
            2 => CapTransfer::Freeze(transfer_slot),
            _ => CapTransfer::None,
        };
        let verb = IpcVerb::from_abi_byte(((x6 >> 8) & 0xff) as u8);
        let status = IpcStatus::from_abi_byte(((x6 >> 16) & 0xff) as u8);
        SyscallPayload::with_control(
            *frame.words(),
            IpcControl::new(verb, status, channel_slot, transfer),
        )
    }

    // Exhaustively verify all 14 IpcVerb and 6 IpcStatus wire encodings match badger-core:
    for (abi_verb, core_verb) in [
        (badger_abi::IpcVerb::Raw, IpcVerb::Raw),
        (badger_abi::IpcVerb::Send, IpcVerb::Send),
        (badger_abi::IpcVerb::Receive, IpcVerb::Receive),
        (badger_abi::IpcVerb::Call, IpcVerb::Call),
        (badger_abi::IpcVerb::TrySend, IpcVerb::TrySend),
        (badger_abi::IpcVerb::TryReceive, IpcVerb::TryReceive),
        (badger_abi::IpcVerb::Reply, IpcVerb::Reply),
        (badger_abi::IpcVerb::MapMmio, IpcVerb::MapMmio),
        (badger_abi::IpcVerb::IrqWait, IpcVerb::IrqWait),
        (badger_abi::IpcVerb::IrqAck, IpcVerb::IrqAck),
        (badger_abi::IpcVerb::DmaSubmit, IpcVerb::DmaSubmit),
        (badger_abi::IpcVerb::DmaComplete, IpcVerb::DmaComplete),
        (badger_abi::IpcVerb::IommuMap, IpcVerb::IommuMap),
        (badger_abi::IpcVerb::IommuUnmap, IpcVerb::IommuUnmap),
    ] {
        assert_eq!(abi_verb.to_abi_byte(), core_verb.to_abi_byte());
    }
    for (abi_status, core_status) in [
        (badger_abi::IpcStatus::Delivered, IpcStatus::Delivered),
        (badger_abi::IpcStatus::WouldBlock, IpcStatus::WouldBlock),
        (
            badger_abi::IpcStatus::InvalidCapability,
            IpcStatus::InvalidCapability,
        ),
        (
            badger_abi::IpcStatus::EndpointClosed,
            IpcStatus::EndpointClosed,
        ),
        (
            badger_abi::IpcStatus::TransferRejected,
            IpcStatus::TransferRejected,
        ),
        (badger_abi::IpcStatus::InvalidVerb, IpcStatus::InvalidVerb),
    ] {
        assert_eq!(abi_status.to_abi_byte(), core_status.to_abi_byte());
    }

    // Compose a batched 4 KiB envelope page from a reusable EnvelopePool:
    let mut pool = EnvelopePool::<2>::new();
    let mut lease = pool.acquire().unwrap();
    {
        let mut env = pool.envelope_mut(&mut lease).unwrap();
        env.begin_batch(0x4242);
        env.push_record(b"ping").unwrap();
        env.push_record(b"pong").unwrap();
    }
    let frozen_env = FrozenEnvelope::parse(pool.buffer(&lease).unwrap()).unwrap();
    assert_eq!(frozen_env.tag(), 0x4242);
    assert_eq!(frozen_env.record_count(), 2);

    // Send Call + Move through badger-abi PageCourier + SafeGate and verify exact badger-core decode:
    let mut fk = FakeGate::<2>::empty();
    fk.enqueue(WireFrame::delivery(
        [0xdead, 0xbeef, 0, 0, 0, 0],
        badger_abi::CapTransfer::Freeze(badger_abi::CapSlot::new(5)),
    ));

    let mut courier = PageCourier::open(ChannelHandle::from_index(3), SafeGate::new(&mut fk));
    let reply = courier
        .call_moving(
            [0x4242, frozen_env.used_bytes() as u64, 0, 0, 0, 0],
            ExclusivePage::from_index(9),
        )
        .unwrap();
    assert_eq!(reply.words()[0], 0xdead);
    assert_eq!(
        reply.frozen_page().unwrap().slot(),
        badger_abi::CapSlot::new(5)
    );

    let outbound = fk.recorded(0).unwrap();
    let decoded = decode_wire_to_core(outbound);
    assert_eq!(decoded.control().verb(), IpcVerb::Call);
    assert_eq!(decoded.control().status(), IpcStatus::Delivered);
    assert_eq!(decoded.control().channel(), CapSlot::new(3));
    assert_eq!(decoded.transfer(), CapTransfer::Move(CapSlot::new(9)));
    assert_eq!(decoded.words()[0], 0x4242);
    assert_eq!(decoded.words()[1], frozen_env.used_bytes() as u64);

    // Verify IpcMessage words_only round-trip too:
    let msg = IpcMessage::words_only([1, 2, 3, 4, 5, 6]);
    assert_eq!(msg.words(), &[1, 2, 3, 4, 5, 6]);
    pool.release(lease).unwrap();
    assert_eq!(pool.available(), 2);
}
