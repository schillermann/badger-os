#![forbid(unsafe_code)]

use badger_core::{
    CapSlot, CapTransfer, Capability, ChannelCap, ChannelRights, Console, ContiguousFramePool,
    CoreReaction, CpuQuota, DomainId, ElfImage, ElfMachine, EndpointBank, EndpointId, EventTarget,
    ExitReason, FrameAddress, IpcReaction, IpcVerb, IrqLine, KernelEvent, KernelIntent,
    MinBudgetSchedule, OwnedPageSpace, PageAccess, PageFaultRecord, Platform, ProcessBlueprint,
    ProcessCapOp, ProcessCapOutcome, ProcessMemoryOp, ProcessMemoryOutcome, ProcessQuota,
    ProcessSpace, ProcessSpec, ProcessTable, QuantumWindow, RamQuota, Reaction,
    RendezvousEndpointBank, RoundRobinSchedule, SafeEndpointBank, SafeProcessSpace, SafeSchedule,
    SandboxProfile, ScheduleDecision, Scribe, SyscallPayload, TaggedConsole, TaskBootstrap,
    TimerQuantum, VirtualPage,
};

use crate::boot::LiveInterrupts;
use crate::context::{El0Blueprint, LiveEl0Bank, PagePayload};
use crate::cpu::Aarch64Cpu;
use crate::mmu::{AddressProbe, FreeRamWindow, LiveAarch64Mmu};
use crate::vectors::LiveTrapChannel;

static IPC_CLIENT_ELF: &[u8] = include_bytes!(env!("BADGER_IPC_CLIENT_ELF"));
static IPC_SERVER_ELF: &[u8] = include_bytes!(env!("BADGER_IPC_SERVER_ELF"));

const MAX_KERNEL_DOMAINS: u16 = 64;
const PAGE_BYTES: u64 = 4096;
const USER_STACK_VPAGE: u64 = 0x0000_0000_0050_0000;
const USER_ENVELOPE_VPAGE: u64 = 0x0000_0000_0060_0000;

const CLIENT_DONE_TAG: u64 = 0x0000_cafe_0001;
const SERVER_DONE_TAG: u64 = 0x0000_cafe_0002;
const CLIENT_PANIC_TAG: u64 = 0x0000_dead_0001;
const SERVER_PANIC_TAG: u64 = 0x0000_dead_0002;
const EXPECTED_RPC_SUM: u64 = 165;
const EXPECTED_ECHO_PAYLOAD: &[u8] = b"ECHO:HELLO FROM EL0 RUST CLIENT!";
const EXPECTED_SERVER_RPCS: u64 = 2;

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

/// Deterministic 64-bit FNV-1a checksum value object matching the `EL0` Rust apps' digest.
#[derive(Clone, Copy)]
struct ExpectedDigest<'a> {
    bytes: &'a [u8],
}

impl<'a> ExpectedDigest<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    const fn value(self) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut idx = 0;
        while idx < self.bytes.len() {
            hash ^= self.bytes[idx] as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            idx += 1;
        }
        hash
    }
}

/// Deterministic `CapTable` slot assignment derived from a validated [`ElfImage`]'s page count
/// plus its dedicated 4 KiB `SP_EL0` stack page.
#[derive(Clone, Copy)]
struct UserSlotPlan {
    channel_slot: CapSlot,
    envelope_slot: CapSlot,
}

impl UserSlotPlan {
    fn from_image(image: ElfImage<'_>) -> Self {
        let base = (image.total_pages() + 1) as u16;
        Self {
            channel_slot: CapSlot::new(base),
            envelope_slot: CapSlot::new(base + 1),
        }
    }

    const fn channel_slot(self) -> CapSlot {
        self.channel_slot
    }

    const fn envelope_slot(self) -> CapSlot {
        self.envelope_slot
    }
}

/// Packed 64-bit `arg0` (`x0`) bootstrap descriptor passed to an isolated `EL0` Rust process.
#[derive(Clone, Copy)]
struct UserBootstrapArg {
    channel_slot: CapSlot,
    envelope_slot: CapSlot,
    envelope_vpage: VirtualPage,
}

impl UserBootstrapArg {
    const fn new(
        channel_slot: CapSlot,
        envelope_slot: CapSlot,
        envelope_vpage: VirtualPage,
    ) -> Self {
        Self {
            channel_slot,
            envelope_slot,
            envelope_vpage,
        }
    }

    const fn encode(self) -> u64 {
        let ch = self.channel_slot.index() as u64;
        let env = (self.envelope_slot.index() as u64) << 16;
        let va_hi = (self.envelope_vpage.raw() >> 12) << 32;
        va_hi | env | ch
    }
}

/// Strict `W^X` ELF64 process installer mapping every `PT_LOAD` segment and a zeroed 4 KiB
/// `SP_EL0` stack page into an isolated `EL0` [`ProcessSpace`] domain.
#[derive(Clone, Copy)]
pub(crate) struct ElfProcessSeed<'a> {
    domain: DomainId,
    image: ElfImage<'a>,
    profile: SandboxProfile,
    cap_quota: u16,
    quota: ProcessQuota,
    stack_vpage: VirtualPage,
    arg0: u64,
}

impl<'a> ElfProcessSeed<'a> {
    /// Primary code-free constructor with explicit [`SandboxProfile`] and `cap_quota`.
    pub(crate) const fn with_profile(
        domain: DomainId,
        image: ElfImage<'a>,
        profile: SandboxProfile,
        cap_quota: u16,
        quota: ProcessQuota,
        stack_vpage: VirtualPage,
        arg0: u64,
    ) -> Self {
        Self {
            domain,
            image,
            profile,
            cap_quota,
            quota,
            stack_vpage,
            arg0,
        }
    }

    /// Secondary constructor defaulting to [`SandboxProfile::APPLICATION`] with 8 capability slots.
    const fn new(
        domain: DomainId,
        image: ElfImage<'a>,
        quota: ProcessQuota,
        stack_vpage: VirtualPage,
        arg0: u64,
    ) -> Self {
        Self::with_profile(
            domain,
            image,
            SandboxProfile::APPLICATION,
            8,
            quota,
            stack_vpage,
            arg0,
        )
    }

    pub(crate) fn spawn_and_load<R: ProcessSpace, P: Platform>(
        self,
        space: &mut R,
        platform: &mut P,
    ) -> ScheduleDecision {
        let stack_top = self
            .stack_vpage
            .raw()
            .checked_add(PAGE_BYTES)
            .expect("stack_vpage + PAGE_BYTES overflow");
        let blueprint = ProcessBlueprint::new(
            self.profile,
            self.cap_quota,
            ProcessSpec::new(
                TaskBootstrap::new(self.domain, self.image.entry_point(), stack_top, self.arg0)
                    .expect("valid EL0 ELF TaskBootstrap"),
                self.quota,
            ),
        );

        let decision = space
            .spawn(blueprint, platform)
            .expect("failed to spawn EL0 Rust ELF process");

        for segment in self.image.segments() {
            for slice in segment.pages() {
                let ProcessMemoryOutcome::Allocated(alloc) = space
                    .apply_memory(
                        self.domain,
                        ProcessMemoryOp::AllocateAndMap {
                            vpage: slice.vpage(),
                            access: PageAccess::ReadWrite,
                        },
                        platform,
                    )
                    .expect("failed to allocate ELF segment page")
                else {
                    unreachable!("AllocateAndMap yields Allocated");
                };

                platform
                    .apply(KernelIntent::ActivateDomain(self.domain))
                    .expect("failed to activate domain for ELF page seeding");
                let executable = matches!(slice.access(), PageAccess::ReadExecute);
                PagePayload::new(slice.page_offset(), slice.bytes(), executable)
                    .install_into(slice.vpage());

                if !matches!(slice.access(), PageAccess::ReadWrite) {
                    space
                        .apply_memory(
                            self.domain,
                            ProcessMemoryOp::FreezeAndRemap {
                                slot: alloc.slot(),
                                vpage: slice.vpage(),
                                access: slice.access(),
                            },
                            platform,
                        )
                        .expect("failed to W^X-freeze ELF segment page");
                }
            }
        }

        space
            .apply_memory(
                self.domain,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: self.stack_vpage,
                    access: PageAccess::ReadWrite,
                },
                platform,
            )
            .expect("failed to allocate EL0 stack page");
        platform
            .apply(KernelIntent::ActivateDomain(self.domain))
            .expect("failed to activate domain for stack zeroing");
        PagePayload::new(0, &[], false).install_into(self.stack_vpage);

        decision
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UserIpcStage {
    AwaitingClientPageMove,
    AwaitingServerPageReturn,
    AwaitingClientDone,
    AwaitingServerDone,
    Verified,
}

#[derive(Clone, Copy)]
struct UserIpcLayout {
    envelope_vpage: VirtualPage,
    envelope_frame: FrameAddress,
    client_envelope_slot: CapSlot,
    server_envelope_slot: CapSlot,
}

struct RustUserIpcTarget<'a, R, B, Next> {
    reaction: &'a mut IpcReaction<R, B, Next>,
    layout: UserIpcLayout,
    endpoint: EndpointId,
    stage: UserIpcStage,
}

impl<'a, R, B, Next> RustUserIpcTarget<'a, R, B, Next> {
    const fn new(
        reaction: &'a mut IpcReaction<R, B, Next>,
        layout: UserIpcLayout,
        endpoint: EndpointId,
    ) -> Self {
        Self {
            reaction,
            layout,
            endpoint,
            stage: UserIpcStage::AwaitingClientPageMove,
        }
    }
}

impl<P: Platform, R: ProcessSpace, B: EndpointBank, Next: Reaction> EventTarget<P>
    for RustUserIpcTarget<'_, R, B, Next>
{
    fn on_syscall(&mut self, payload: SyscallPayload, platform: &mut P) {
        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let probe = AddressProbe::new(self.layout.envelope_vpage.raw());

        if payload.control().verb() == IpcVerb::Raw {
            match payload.words()[0] {
                CLIENT_PANIC_TAG => panic!("EL0 Rust ipc-client panicked during IPC milestone"),
                SERVER_PANIC_TAG => panic!("EL0 Rust ipc-server panicked during IPC milestone"),
                CLIENT_DONE_TAG => {
                    assert_eq!(self.stage, UserIpcStage::AwaitingClientDone);
                    assert_eq!(
                        payload.words()[1],
                        EXPECTED_RPC_SUM,
                        "EL0 Rust client 6-word RPC sum mismatch"
                    );
                    assert_eq!(
                        payload.words()[2],
                        ExpectedDigest::new(EXPECTED_ECHO_PAYLOAD).value(),
                        "EL0 Rust client zero-copy echo payload digest mismatch"
                    );
                    assert_eq!(
                        payload.words()[3],
                        EXPECTED_ECHO_PAYLOAD.len() as u64,
                        "EL0 Rust client zero-copy echo payload length mismatch"
                    );
                    assert_eq!(
                        payload.words()[4],
                        u64::from(self.layout.client_envelope_slot.index()),
                        "EL0 Rust client returned ExclusivePage slot mismatch"
                    );
                    self.reaction
                        .terminate(dom1, ExitReason::Normal(0), platform)
                        .expect("failed to terminate EL0 Rust ipc-client");
                    self.reaction
                        .revoke_endpoint(self.endpoint, platform)
                        .expect("failed to revoke EL0 Rust IPC endpoint");
                    self.stage = UserIpcStage::AwaitingServerDone;
                    return;
                }
                SERVER_DONE_TAG => {
                    assert_eq!(self.stage, UserIpcStage::AwaitingServerDone);
                    assert_eq!(
                        payload.words()[1],
                        EXPECTED_SERVER_RPCS,
                        "EL0 Rust server handled RPC count mismatch"
                    );
                    self.reaction
                        .terminate(dom2, ExitReason::Normal(0), platform)
                        .expect("failed to terminate EL0 Rust ipc-server");
                    self.stage = UserIpcStage::Verified;
                    return;
                }
                other => panic!("unexpected Raw syscall tag {other:#x} from EL0 Rust process"),
            }
        }

        let verb = payload.control().verb();
        let may_complete_client_move = self.stage == UserIpcStage::AwaitingClientPageMove
            && matches!(verb, IpcVerb::Call | IpcVerb::Receive);
        let is_reply_move = self.stage == UserIpcStage::AwaitingServerPageReturn
            && verb == IpcVerb::Reply
            && matches!(payload.transfer(), CapTransfer::Move(_));

        self.reaction.react(KernelEvent::Syscall(payload), platform);
        let active_after = self.reaction.active_domain();

        if may_complete_client_move {
            platform
                .apply(KernelIntent::ActivateDomain(dom1))
                .expect("failed to inspect dom1 TTBR0 after syscall");
            if probe.el0_read().is_none() {
                assert_eq!(
                    self.reaction.apply_memory(
                        dom2,
                        ProcessMemoryOp::MapSlot {
                            slot: self.layout.server_envelope_slot,
                            vpage: self.layout.envelope_vpage,
                            access: PageAccess::ReadWrite,
                        },
                        platform,
                    ),
                    Ok(ProcessMemoryOutcome::Mapped(self.layout.envelope_frame)),
                    "server did not receive exact physical frame via zero-copy Move"
                );
                self.stage = UserIpcStage::AwaitingServerPageReturn;
            }
            platform
                .apply(KernelIntent::ActivateDomain(active_after))
                .expect("failed to restore active EL0 domain");
        } else if is_reply_move {
            platform
                .apply(KernelIntent::ActivateDomain(dom2))
                .expect("failed to inspect dom2 TTBR0 after Reply+Move");
            assert!(
                probe.el0_read().is_none(),
                "zero-copy Reply+Move failed to unmap server TTBR0 page"
            );
            assert_eq!(
                self.reaction.apply_memory(
                    dom1,
                    ProcessMemoryOp::MapSlot {
                        slot: self.layout.client_envelope_slot,
                        vpage: self.layout.envelope_vpage,
                        access: PageAccess::ReadWrite,
                    },
                    platform,
                ),
                Ok(ProcessMemoryOutcome::Mapped(self.layout.envelope_frame)),
                "client did not reclaim exact physical frame via zero-copy Reply+Move"
            );
            platform
                .apply(KernelIntent::ActivateDomain(active_after))
                .expect("failed to restore active EL0 domain after Reply+Move");
            self.stage = UserIpcStage::AwaitingClientDone;
        }
    }

    fn on_page_fault(&mut self, fault: PageFaultRecord, _platform: &mut P) {
        panic!("unexpected EL0 page fault in Rust user IPC milestone: {fault}");
    }

    fn on_interrupt(&mut self, irq: IrqLine, platform: &mut P) {
        platform
            .apply(KernelIntent::AcknowledgeIrq(irq))
            .expect("failed to acknowledge IRQ during Rust user IPC milestone");
    }

    fn on_timer_tick(&mut self, delta_ns: u64, platform: &mut P) {
        self.reaction
            .react(KernelEvent::TimerTick { delta_ns }, platform);
    }
}

/// Live bare-metal Phase 2 milestone probe loading two separately compiled `no_std` Rust ELF64
/// binaries (`badger-app-ipc-client` & `badger-app-ipc-server`) into isolated `EL0` `ASID`s and
/// verifying 6-word register RPCs plus zero-copy `CapTransfer::Move` 4 KiB `EnvelopePage` exchange.
struct RustUserIpcProbe<'a> {
    mmu: &'a mut LiveAarch64Mmu,
    interrupts: &'a mut LiveInterrupts,
    el0: &'a mut LiveEl0Bank,
    traps: &'a mut LiveTrapChannel,
}

impl<'a> RustUserIpcProbe<'a> {
    const fn new(
        mmu: &'a mut LiveAarch64Mmu,
        interrupts: &'a mut LiveInterrupts,
        el0: &'a mut LiveEl0Bank,
        traps: &'a mut LiveTrapChannel,
    ) -> Self {
        Self {
            mmu,
            interrupts,
            el0,
            traps,
        }
    }

    fn verify(self, cpu: Aarch64Cpu) {
        let client_elf =
            ElfImage::parse(IPC_CLIENT_ELF, ElfMachine::Aarch64).expect("valid EL0 client ELF64");
        let server_elf =
            ElfImage::parse(IPC_SERVER_ELF, ElfMachine::Aarch64).expect("valid EL0 server ELF64");

        let stack_vpage = VirtualPage::from_aligned(USER_STACK_VPAGE).expect("aligned stack VA");
        let envelope_vpage =
            VirtualPage::from_aligned(USER_ENVELOPE_VPAGE).expect("aligned envelope VA");
        let mut pool = ContiguousFramePool::<1>::new(FreeRamWindow::new(16).span());

        self.interrupts.with_probe_platform::<16, _>(
            cpu,
            self.traps,
            self.mmu,
            self.el0,
            |mut platform| {
                let mut rr = RoundRobinSchedule::<4>::new();
                let mut safe_sched = SafeSchedule::new(
                    MAX_KERNEL_DOMAINS,
                    4,
                    SLICE_WINDOW,
                    PROBE_TICK_CLAMP,
                    &mut rr as &mut dyn badger_core::Schedule,
                );
                let mut schedule = MinBudgetSchedule::new(
                    MIN_SLICE,
                    &mut safe_sched as &mut dyn badger_core::Schedule,
                );
                let mut pages = OwnedPageSpace::<_, 16>::new(&mut pool);
                let mut table = ProcessTable::<_, _, 4, 8>::new(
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

                let endpoint = EndpointId::new(1);
                let epoch0 = endpoints
                    .open_endpoint(endpoint)
                    .expect("failed to open Rust user IPC endpoint");

                let dom1 = DomainId::new(1);
                let dom2 = DomainId::new(2);
                let quota = ProcessQuota::new(
                    PROBE_SLICE,
                    CpuQuota::unbounded(PROBE_CPU_PERIOD),
                    RamQuota::from_pages(8).expect("8-page RamQuota"),
                )
                .expect("valid ProcessQuota");

                let client_slots = UserSlotPlan::from_image(client_elf);
                let server_slots = UserSlotPlan::from_image(server_elf);

                let client_arg0 = UserBootstrapArg::new(
                    client_slots.channel_slot(),
                    client_slots.envelope_slot(),
                    envelope_vpage,
                )
                .encode();
                let server_arg0 = UserBootstrapArg::new(
                    server_slots.channel_slot(),
                    CapSlot::new(0),
                    envelope_vpage,
                )
                .encode();

                assert_eq!(
                    ElfProcessSeed::new(dom1, client_elf, quota, stack_vpage, client_arg0)
                        .spawn_and_load(&mut processes, &mut platform),
                    ScheduleDecision::SwitchTo(dom1)
                );
                assert_eq!(
                    ElfProcessSeed::new(dom2, server_elf, quota, stack_vpage, server_arg0)
                        .spawn_and_load(&mut processes, &mut platform),
                    ScheduleDecision::Unchanged(dom1)
                );

                let mut reaction =
                    IpcReaction::with_active(processes, endpoints, dom1, CoreReaction::new());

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
                    Ok(ProcessCapOutcome::Granted(client_slots.channel_slot()))
                );
                assert_eq!(
                    reaction.apply_capability(
                        ProcessCapOp::Grant {
                            domain: dom2,
                            cap: Capability::Channel(ChannelCap::with_epoch(
                                endpoint,
                                ChannelRights::Bidirectional,
                                epoch0,
                            )),
                        },
                        &mut platform,
                    ),
                    Ok(ProcessCapOutcome::Granted(server_slots.channel_slot()))
                );

                let ProcessMemoryOutcome::Allocated(env_alloc) = reaction
                    .apply_memory(
                        dom1,
                        ProcessMemoryOp::AllocateAndMap {
                            vpage: envelope_vpage,
                            access: PageAccess::ReadWrite,
                        },
                        &mut platform,
                    )
                    .expect("failed to allocate client Exclusive envelope page")
                else {
                    unreachable!("AllocateAndMap yields Allocated");
                };
                assert_eq!(env_alloc.slot(), client_slots.envelope_slot());

                platform
                    .apply(KernelIntent::ActivateDomain(dom1))
                    .expect("failed to activate dom1 before entering EL0 Rust client");

                let layout = UserIpcLayout {
                    envelope_vpage,
                    envelope_frame: env_alloc.frame(),
                    client_envelope_slot: client_slots.envelope_slot(),
                    server_envelope_slot: server_slots.envelope_slot(),
                };
                let mut target = RustUserIpcTarget::new(&mut reaction, layout, endpoint);
                for _ in 0..32 {
                    platform.next_event().deliver(&mut platform, &mut target);
                    if target.stage == UserIpcStage::Verified {
                        break;
                    }
                }
                assert_eq!(
                    target.stage,
                    UserIpcStage::Verified,
                    "two isolated EL0 Rust processes did not complete IPC milestone"
                );

                platform
                    .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
                    .expect("failed to restore KERNEL domain after Rust user IPC milestone");
            },
        );

        assert_eq!(
            pool.available(),
            16,
            "EL0 Rust user IPC milestone leaked physical RAM frames"
        );
    }
}

/// Decorator around [`El0Blueprint`] executing the Phase 2 milestone: two isolated `EL0` Rust
/// processes exchanging 6-word register calls and zero-copy `CapTransfer::Move` 4 KiB envelope pages.
pub struct VerifiedUserIpc<E> {
    origin: E,
}

impl<E> VerifiedUserIpc<E> {
    /// Code-free constructor wrapping `origin` with live two-process `EL0` Rust IPC verification.
    pub const fn new(origin: E) -> Self {
        Self { origin }
    }
}

impl<E: El0Blueprint> El0Blueprint for VerifiedUserIpc<E> {
    fn initialize(
        self,
        console: &mut dyn Console,
        cpu: Aarch64Cpu,
        mmu: &mut LiveAarch64Mmu,
        interrupts: &mut LiveInterrupts,
        traps: &mut LiveTrapChannel,
    ) -> LiveEl0Bank {
        let mut live_el0 = self.origin.initialize(console, cpu, mmu, interrupts, traps);
        RustUserIpcProbe::new(mmu, interrupts, &mut live_el0, traps).verify(cpu);
        Scribe::new(TaggedConsole::new(console, "[APP  ] ")).println(
            "Self-test ok: 2 isolated EL0 Rust processes exchanged 6-word RPC & zero-copy Move 4 KiB EnvelopePage",
        );
        live_el0
    }
}
