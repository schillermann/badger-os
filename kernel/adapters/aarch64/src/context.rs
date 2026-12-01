use core::arch::global_asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use badger_core::{
    AccessAttempt, Console, ContextBank, ContextFault, DomainId, EventSource, FaultKind,
    KernelEvent, PageFaultRecord, SafeContextBank, Scribe, SyscallPayload, TaggedConsole,
    TaskBootstrap, VirtualPage,
};

use crate::boot::LiveInterrupts;
use crate::cpu::Aarch64Cpu;
use crate::mmu::{AddressProbe, LiveAarch64Mmu};
use crate::syndrome::{EncodedAbi, TrapSyndrome};
use crate::vectors::{record_el0_irq_trap, LiveTrapChannel, VectorSlot};

const MAX_EL0_DOMAINS: usize = 64;
const PAGE_BYTES: usize = 4096;
const CACHE_LINE_STEP: usize = 16;
const AARCH64_INSN_ALIGN_MASK: u64 = 0x3;
const USER_VA_LIMIT: u64 = 0x0001_0000_0000_0000;

/// `SPSR_EL1` baseline for `EL0t` (`M[4:0] = 0b00000` AArch64, `F = 1`, `I = 0` IRQs enabled).
const SPSR_EL0T_IRQ_ENABLED: u64 = 1 << 6;
/// `SPSR_EL1` `NZCV` condition-flag mask (`bits [31:28]`), the only bits `EL0` may influence.
const SPSR_NZCV_MASK: u64 = 0xf000_0000;

/// Unforgeable `EL0t` processor-state value object guaranteeing at compile time and runtime
/// that user tasks execute strictly in AArch64 `EL0t` (`M[4:0] == 0`) with physical IRQs enabled (`I == 0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct El0Pstate {
    bits: u64,
}

impl El0Pstate {
    const INITIAL: Self = Self {
        bits: SPSR_EL0T_IRQ_ENABLED,
    };

    const fn sanitized(raw_spsr: u64) -> Self {
        Self {
            bits: (raw_spsr & SPSR_NZCV_MASK) | SPSR_EL0T_IRQ_ENABLED,
        }
    }

    const fn raw(self) -> u64 {
        self.bits
    }
}

// Compile-time proof that `El0Pstate` can never escalate mode bits (`M[4:0] != 0`) or mask IRQs (`I == 1`):
const _: () = {
    assert!((El0Pstate::INITIAL.raw() & 0x1f) == 0);
    assert!((El0Pstate::INITIAL.raw() & (1 << 7)) == 0);
    let hostile = El0Pstate::sanitized(u64::MAX);
    assert!((hostile.raw() & 0x1f) == 0);
    assert!((hostile.raw() & (1 << 7)) == 0);
};

#[repr(C)]
#[derive(Clone, Copy)]
struct El0GeneralRegs {
    regs: [u64; 31],
    sp_el0: u64,
}

impl El0GeneralRegs {
    const SCRUBBED: Self = Self {
        regs: [0; 31],
        sp_el0: 0,
    };
}

#[repr(C)]
#[derive(Clone, Copy)]
struct El0ControlRegs {
    elr: u64,
    spsr: u64,
    tpidr_el0: u64,
    reserved: u64,
}

impl El0ControlRegs {
    const SCRUBBED: Self = Self {
        elr: 0,
        spsr: El0Pstate::INITIAL.raw(),
        tpidr_el0: 0,
        reserved: 0,
    };
}

#[repr(C)]
#[derive(Clone, Copy)]
struct El0SimdState {
    fpcr: u64,
    fpsr: u64,
    vregs: [[u64; 2]; 32],
}

impl El0SimdState {
    const SCRUBBED: Self = Self {
        fpcr: 0,
        fpsr: 0,
        vregs: [[0; 2]; 32],
    };
}

/// Complete 832-byte (`0x340`) AArch64 `EL0` architectural register context (`x0..x30`, `sp_el0`,
/// `tpidr_el0`, `elr_el1`, `spsr_el1`, `esr_el1`, `far_el1`, `fpcr`, `fpsr`, `q0..q31`).
///
/// Contains strictly 4 cohesive private fields verified at compile time against `__enter_el0`
/// and `__el0_trap_exit` offsets in `vectors.rs`.
#[repr(C, align(16))]
pub(crate) struct El0ArchState {
    gprs: El0GeneralRegs,
    control: El0ControlRegs,
    syndrome: TrapSyndrome,
    simd: El0SimdState,
}

const _: () = {
    assert!(core::mem::size_of::<El0ArchState>() == 0x340);
    assert!(core::mem::align_of::<El0ArchState>() == 16);
    assert!(core::mem::offset_of!(El0ArchState, gprs.regs) == 0x000);
    assert!(core::mem::offset_of!(El0ArchState, gprs.sp_el0) == 0x0f8);
    assert!(core::mem::offset_of!(El0ArchState, control.elr) == 0x100);
    assert!(core::mem::offset_of!(El0ArchState, control.spsr) == 0x108);
    assert!(core::mem::offset_of!(El0ArchState, control.tpidr_el0) == 0x110);
    assert!(core::mem::offset_of!(El0ArchState, syndrome) == 0x120);
    assert!(core::mem::offset_of!(El0ArchState, simd.fpcr) == 0x130);
    assert!(core::mem::offset_of!(El0ArchState, simd.fpsr) == 0x138);
    assert!(core::mem::offset_of!(El0ArchState, simd.vregs) == 0x140);
};

impl El0ArchState {
    const SCRUBBED: Self = Self {
        gprs: El0GeneralRegs::SCRUBBED,
        control: El0ControlRegs::SCRUBBED,
        syndrome: TrapSyndrome::new(0, 0),
        simd: El0SimdState::SCRUBBED,
    };

    fn seed_into(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        let pc = bootstrap.entry_pc();
        let sp = bootstrap.stack_top();
        if (pc & AARCH64_INSN_ALIGN_MASK) != 0 || pc >= USER_VA_LIMIT || sp > USER_VA_LIMIT {
            return Err(ContextFault::InvalidBootstrap);
        }

        *self = Self::SCRUBBED;
        self.gprs.regs[0] = bootstrap.arg0();
        self.gprs.sp_el0 = sp;
        self.control.elr = pc;
        self.control.spsr = El0Pstate::INITIAL.raw();
        Ok(())
    }

    fn sanitize_for_entry(&mut self) {
        self.control.spsr = El0Pstate::sanitized(self.control.spsr).raw();
    }

    const fn trapped_event(&self) -> KernelEvent {
        self.syndrome
            .to_el0_event(&self.gprs.regs, self.control.elr)
    }

    const fn elr(&self) -> u64 {
        self.control.elr
    }
}

/// Cohesive resolved arena slot index and 64-bit occupancy mask, avoiding anonymous tuples.
#[derive(Clone, Copy)]
struct DomainSlotBit {
    index: usize,
    mask: u64,
}

impl DomainSlotBit {
    const fn resolve(domain: DomainId) -> Result<Self, ContextFault> {
        let index = domain.raw() as usize;
        if index >= MAX_EL0_DOMAINS {
            Err(ContextFault::InvalidDomain)
        } else {
            Ok(Self {
                index,
                mask: 1_u64 << index,
            })
        }
    }
}

/// Encapsulated `.bss` slice pairing a 64-domain occupancy bitmask with its `El0ArchState` frames
/// so unspawned `El0ArchState` slots can never be accessed (*No Temporal Coupling*).
struct ClaimedContextArena {
    spawned_bits: u64,
    frames: &'static mut [El0ArchState; MAX_EL0_DOMAINS],
}

impl ClaimedContextArena {
    fn verify_selectable(&self, domain: DomainId) -> Result<(), ContextFault> {
        let _ = self.spawned_bits;
        DomainSlotBit::resolve(domain).map(|_| ())
    }

    fn allocate(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        let domain = bootstrap.domain();
        if domain == DomainId::KERNEL {
            return Err(ContextFault::KernelDomainForbidden);
        }
        let slot = DomainSlotBit::resolve(domain)?;
        if (self.spawned_bits & slot.mask) != 0 {
            return Err(ContextFault::AlreadySpawned);
        }
        self.frames[slot.index].seed_into(bootstrap)?;
        self.spawned_bits |= slot.mask;
        Ok(())
    }

    fn occupied_mut(&mut self, domain: DomainId) -> Result<&mut El0ArchState, ContextFault> {
        if domain == DomainId::KERNEL {
            return Err(ContextFault::KernelDomainForbidden);
        }
        let slot = DomainSlotBit::resolve(domain)?;
        if (self.spawned_bits & slot.mask) == 0 {
            return Err(ContextFault::NotSpawned);
        }
        Ok(&mut self.frames[slot.index])
    }

    fn release(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        if domain == DomainId::KERNEL {
            return Err(ContextFault::KernelDomainForbidden);
        }
        let slot = DomainSlotBit::resolve(domain)?;
        if (self.spawned_bits & slot.mask) == 0 {
            return Err(ContextFault::NotSpawned);
        }
        self.frames[slot.index] = El0ArchState::SCRUBBED;
        self.spawned_bits &= !slot.mask;
        Ok(())
    }
}

/// `.bss`-resident 64-domain `EL0` register arena (`52 KiB`), claimed once during bootstrap
/// so large `El0ArchState` arrays never consume `EL1` kernel stack space.
struct El0ContextArena {
    claimed: AtomicBool,
    frames: UnsafeCell<[El0ArchState; MAX_EL0_DOMAINS]>,
}

// SAFETY: Secondary cores are parked in `_start`, and `claimed.swap(true, AcqRel)` grants
// exclusive `&'static mut` ownership to at most one `LiveEl0Bank` instance.
unsafe impl Sync for El0ContextArena {}

impl El0ContextArena {
    const fn new() -> Self {
        Self {
            claimed: AtomicBool::new(false),
            frames: UnsafeCell::new([const { El0ArchState::SCRUBBED }; MAX_EL0_DOMAINS]),
        }
    }

    fn claim_once(&'static self) -> ClaimedContextArena {
        assert!(
            !self.claimed.swap(true, Ordering::AcqRel),
            "El0ContextArena may only be initialized once"
        );
        // SAFETY: `swap(true, AcqRel)` succeeded above for the sole caller in the system,
        // guaranteeing unique mutable access for the lifetime of `LiveEl0Bank`.
        let frames = unsafe { &mut *self.frames.get() };
        ClaimedContextArena {
            spawned_bits: 0,
            frames,
        }
    }
}

static ARENA: El0ContextArena = El0ContextArena::new();

extern "C" {
    fn __enter_el0(ctx: *mut El0ArchState) -> u64;
}

/// Active bare-metal AArch64 `EL0` context bank implementing [`ContextBank`] and [`EventSource`].
///
/// Can only be constructed via [`El0Blueprint::initialize`], eliminating temporal coupling before
/// `VBAR_EL1` and 4-level `TTBR0`/`TTBR1` page tables are installed.
pub struct LiveEl0Bank {
    arena: ClaimedContextArena,
    active: DomainId,
}

impl ContextBank for LiveEl0Bank {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        self.arena.allocate(bootstrap)
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.arena.verify_selectable(domain)?;
        self.active = domain;
        Ok(())
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        let arch = self.arena.occupied_mut(domain)?;
        EncodedAbi::from_payload(payload).imbue_into(&mut arch.gprs.regs);
        Ok(())
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.arena.release(domain)?;
        if self.active == domain {
            self.active = DomainId::KERNEL;
        }
        Ok(())
    }
}

impl EventSource for LiveEl0Bank {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        let arch = self.arena.occupied_mut(self.active).ok()?;

        arch.sanitize_for_entry();
        let ctx_ptr: *mut El0ArchState = arch;

        // SAFETY: `VBAR_EL1` is installed with `EL0_VECTOR_SLOT 8..15 -> __el0_trap_exit`,
        // `self.active` holds an active `TTBR0_EL1` domain, `arch` is 16-byte aligned and
        // `El0Pstate::sanitized` enforces `EL0t` with `I == 0` (IRQs enabled). `__enter_el0`
        // preserves all `EL1` AAPCS64 callee-saved GPR + SIMD registers and `SP_EL1`.
        let raw_vector = unsafe { __enter_el0(ctx_ptr) };

        match VectorSlot::from_raw(raw_vector) {
            VectorSlot::El0A64Sync | VectorSlot::El0A32Sync => Some(arch.trapped_event()),
            VectorSlot::El0A64Irq | VectorSlot::El0A32Irq => {
                record_el0_irq_trap();
                None
            }
            VectorSlot::El0A64Fiq
            | VectorSlot::El0A64Serror
            | VectorSlot::El0A32Fiq
            | VectorSlot::El0A32Serror => Some(KernelEvent::PageFault(PageFaultRecord::new(
                arch.elr(),
                AccessAttempt::InstructionFetch,
                FaultKind::IllegalInstruction,
            ))),
            other => unreachable!("EL1 vector {other:?} cannot return through __el0_trap_exit"),
        }
    }
}

/// Envelope wrapping a [`ContextBank`] inside [`SafeContextBank`] with AArch64's 64-domain ceiling.
pub struct SafeAarch64ContextBank<C> {
    inner: SafeContextBank<C, 1>,
}

impl<C> SafeAarch64ContextBank<C> {
    const fn from_inner(inner: SafeContextBank<C, 1>) -> Self {
        Self { inner }
    }

    /// Secondary code-free constructor wrapping `raw` with AArch64 domain bounds and discipline.
    #[must_use]
    pub const fn new(raw: C) -> Self {
        Self::from_inner(SafeContextBank::new(MAX_EL0_DOMAINS as u16, raw))
    }
}

impl<C: ContextBank> ContextBank for SafeAarch64ContextBank<C> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        self.inner.spawn(bootstrap)
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.inner.select(domain)
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        self.inner.imbue_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.inner.retire(domain)
    }
}

impl<C: EventSource> EventSource for SafeAarch64ContextBank<C> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.inner.poll_event()
    }
}

/// Bootstrap contract initializing the bare-metal `EL0` context bank.
pub trait El0Blueprint {
    /// Claims the `.bss` `EL0` context arena, announces readiness, and returns [`LiveEl0Bank`].
    fn initialize(
        self,
        console: &mut dyn Console,
        cpu: Aarch64Cpu,
        mmu: &mut LiveAarch64Mmu,
        interrupts: &mut LiveInterrupts,
        traps: &mut LiveTrapChannel,
    ) -> LiveEl0Bank;
}

/// Uninitialized bare-metal AArch64 `EL0` context bank blueprint.
#[derive(Clone, Copy, Default)]
pub struct UnarmedEl0Bank {
    max_domains: u16,
}

impl UnarmedEl0Bank {
    /// Primary code-free constructor binding `max_domains`.
    #[must_use]
    pub const fn with_capacity(max_domains: u16) -> Self {
        Self { max_domains }
    }

    /// Secondary constructor targeting all `64` AArch64 `TTBR0_EL1` domains.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_capacity(MAX_EL0_DOMAINS as u16)
    }
}

impl El0Blueprint for UnarmedEl0Bank {
    fn initialize(
        self,
        console: &mut dyn Console,
        _cpu: Aarch64Cpu,
        _mmu: &mut LiveAarch64Mmu,
        _interrupts: &mut LiveInterrupts,
        _traps: &mut LiveTrapChannel,
    ) -> LiveEl0Bank {
        assert_eq!(usize::from(self.max_domains), MAX_EL0_DOMAINS);
        let arena = ARENA.claim_once();
        Scribe::new(TaggedConsole::new(console, "[SCHED] ")).inscribe_line(format_args!(
            "EL0 context bank active ({} domains, {}B GPR+SIMD frames, IRQs unmasked in EL0t)",
            self.max_domains,
            core::mem::size_of::<El0ArchState>()
        ));
        LiveEl0Bank {
            arena,
            active: DomainId::KERNEL,
        }
    }
}

// Position-independent AArch64 `EL0` test snippets copied into isolated `TTBR0_EL1` `ReadExecute`
// user frames during `VerifiedEl0` hardware bring-up:
global_asm!(
    r#"
    .section .rodata.el0_programs, "a"

    // 1. Preemptible pure-compute loop (zero `svc` instructions — exits strictly via hardware IRQ!):
    //    Seeds GPRs (`x19..x21`), NEON (`d0`, `d15`), and `tpidr_el0`, verifies all of them on every
    //    iteration after preemptive context switches, and increments `[x0, #0]`.
    .balign 16
    .global __el0_compute_loop_start
    .global __el0_compute_loop_end
__el0_compute_loop_start:
    movz    x19, #0x111
    movz    x20, #0x222
    movz    x21, #0x333
    fmov    d0,  x19
    fmov    d15, x21
    msr     tpidr_el0, x20
1:
    cmp     x19, #0x111
    b.ne    2f
    cmp     x20, #0x222
    b.ne    2f
    cmp     x21, #0x333
    b.ne    2f
    fmov    x2, d0
    cmp     x2, #0x111
    b.ne    2f
    fmov    x3, d15
    cmp     x3, #0x333
    b.ne    2f
    mrs     x4, tpidr_el0
    cmp     x4, #0x222
    b.ne    2f

    ldr     x5, [x0, #0]
    add     x5, x5, #1
    str     x5, [x0, #0]
    movz    x6, #0x0001
    movk    x6, #0xcafe, lsl #16
    str     x6, [x0, #8]
    b       1b
2:
    movz    x6, #0xbeef
    movk    x6, #0xdead, lsl #16
    str     x6, [x0, #8]
    udf     #0
__el0_compute_loop_end:

    // 2. Peer `EL0` task exercising `SP_EL0`, clobbering GPR + SIMD + `tpidr_el0` registers,
    //    writing to the same virtual address `0x0040_1000` in its own `ASID`, invoking `svc #0`,
    //    and storing the kernel's imbued `x0` reply into `[0x0040_1000 + 8]`:
    .balign 16
    .global __el0_syscall_task_start
    .global __el0_syscall_task_end
__el0_syscall_task_start:
    mov     x28, x0
    movz    x19, #0x9999
    movz    x20, #0x8888
    movz    x21, #0x7777
    fmov    d0,  x19
    fmov    d15, x21
    msr     tpidr_el0, x20

    movz    x2, #0x0002
    movk    x2, #0xbad6, lsl #16
    str     x2, [x28, #0]

    stp     x19, x20, [sp, #-16]!
    ldp     x3,  x4,  [sp], #16
    eor     x1, x3, x4

    movz    x0, #0x0001
    movk    x0, #0xee10, lsl #16
    mov     x2, #22
    mov     x3, #33
    mov     x4, #44
    mov     x5, #55
    mov     x6, #0
    mov     x7, #0
    svc     #0

    str     x0, [x28, #8]
    movz    x0, #0x0002
    movk    x0, #0xee10, lsl #16
    mov     x1, #0
    mov     x2, #0
    mov     x3, #0
    mov     x4, #0
    mov     x5, #0
    mov     x6, #0
    mov     x7, #0
    svc     #0
1:
    b       1b
__el0_syscall_task_end:

    // 3. Unauthorized `PURE_COMPUTATION` `EL0` probe attempting a direct `CNTPCT_EL0` read
    //    without `TimerCap` (`CNTKCTL_EL1 == 0` traps immediately with `EC = 0x18`):
    .balign 16
    .global __el0_timer_trap_start
    .global __el0_timer_trap_end
__el0_timer_trap_start:
    mrs     x0, cntpct_el0
    udf     #0
__el0_timer_trap_end:

    // 4. Unified IPC `EL0` client writing a 64-bit magic payload into its `Exclusive` envelope page
    //    `[x0 + 0x1000]`, invoking synchronous 6-word `Call` + zero-copy `CapTransfer::Move(slot 3)`
    //    on `ChannelCap` `slot 2`, storing the server's `Reply` + `Freeze` slot into `[x0, #0..24]`,
    //    and emitting completion sentinel `0x7777`:
    .balign 16
    .global __el0_ipc_client_start
    .global __el0_ipc_client_end
__el0_ipc_client_start:
    mov     x28, x0
    add     x27, x28, #0x1000
    movz    x9,  #0x0001
    movk    x9,  #0xcafe, lsl #16
    movk    x9,  #0xbad6, lsl #32
    str     x9,  [x27, #0]

    mov     x0, #0x10
    mov     x1, #0x20
    mov     x2, #0x30
    mov     x3, #0x40
    mov     x4, #0x50
    mov     x5, #0x60
    movz    x6, #0x0301
    movz    x7, #0x0003
    movk    x7, #0x0002, lsl #16
    svc     #0

    str     x0, [x28, #0]
    str     x1, [x28, #8]
    str     x6, [x28, #16]
    str     x7, [x28, #24]

    movz    x0, #0x7777
    mov     x1, #0
    mov     x2, #0
    mov     x3, #0
    mov     x4, #0
    mov     x5, #0
    mov     x6, #0
    mov     x7, #0
    svc     #0
1:
    b       1b
__el0_ipc_client_end:

    // 5. Unified IPC `EL0` server receiving a 6-word + `Move`d envelope page on `ChannelCap` `slot 2`,
    //    summing all 6 register words, mutating the zero-copy envelope page in `EL0`, replying via
    //    `IpcVerb::Reply` + `CapTransfer::Freeze`, and then parking in `Receive` to verify live
    //    `RevocationEpoch` `EndpointClosed` wakeup:
    .balign 16
    .global __el0_ipc_server_start
    .global __el0_ipc_server_end
__el0_ipc_server_start:
    mov     x28, x0
    add     x27, x28, #0x1000

    mov     x0, #0
    mov     x1, #0
    mov     x2, #0
    mov     x3, #0
    mov     x4, #0
    mov     x5, #0
    movz    x6, #0x0200
    movz    x7, #0x0002, lsl #16
    svc     #0

    add     x10, x0, x1
    add     x10, x10, x2
    add     x10, x10, x3
    add     x10, x10, x4
    add     x10, x10, x5
    str     x10, [x28, #0]
    str     x7,  [x28, #8]

    ldr     x11, [x27, #0]
    add     x11, x11, #0x99
    str     x11, [x27, #0]

    mov     x0, x10
    mov     x1, x11
    mov     x2, #0xaa
    mov     x3, #0xbb
    mov     x4, #0xcc
    mov     x5, #0xdd
    movz    x6, #0x0602
    and     x7, x7, #0xffff
    movk    x7, #0x0002, lsl #16
    svc     #0

    mov     x0, #0
    mov     x1, #0
    mov     x2, #0
    mov     x3, #0
    mov     x4, #0
    mov     x5, #0
    movz    x6, #0x0200
    movz    x7, #0x0002, lsl #16
    svc     #0

    str     x6, [x28, #16]
    movz    x0, #0x8888
    mov     x1, #0
    mov     x2, #0
    mov     x3, #0
    mov     x4, #0
    mov     x5, #0
    mov     x6, #0
    mov     x7, #0
    svc     #0
1:
    b       1b
__el0_ipc_server_end:
"#
);

extern "C" {
    static __el0_compute_loop_start: u8;
    static __el0_compute_loop_end: u8;
    static __el0_syscall_task_start: u8;
    static __el0_syscall_task_end: u8;
    static __el0_timer_trap_start: u8;
    static __el0_timer_trap_end: u8;
    static __el0_ipc_client_start: u8;
    static __el0_ipc_client_end: u8;
    static __el0_ipc_server_start: u8;
    static __el0_ipc_server_end: u8;
}

/// Self-contained position-independent `EL0` machine-code image for live hardware bring-up probes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum El0Program {
    /// Infinite compute loop verifying GPR + NEON + `TPIDR_EL0` preservation across IRQ preemption.
    ComputeLoop,
    /// `EL0` task clobbering registers, testing `SP_EL0` + `ASID` isolation, and round-tripping `svc #0`.
    SyscallTask,
    /// `PURE_COMPUTATION` probe attempting `mrs x0, cntpct_el0` without `TimerCap`.
    TimerTrapProbe,
    /// `EL0` IPC client invoking 6-word `Call` + zero-copy `CapTransfer::Move` and verifying `Freeze` reply.
    IpcClient,
    /// `EL0` IPC server receiving `Move`d page, mutating in place, replying with `Freeze`, and testing revocation.
    IpcServer,
}

struct ProgramBounds {
    start: usize,
    end: usize,
}

impl El0Program {
    fn bytes(self) -> &'static [u8] {
        let bounds = match self {
            Self::ComputeLoop => ProgramBounds {
                start: core::ptr::addr_of!(__el0_compute_loop_start) as usize,
                end: core::ptr::addr_of!(__el0_compute_loop_end) as usize,
            },
            Self::SyscallTask => ProgramBounds {
                start: core::ptr::addr_of!(__el0_syscall_task_start) as usize,
                end: core::ptr::addr_of!(__el0_syscall_task_end) as usize,
            },
            Self::TimerTrapProbe => ProgramBounds {
                start: core::ptr::addr_of!(__el0_timer_trap_start) as usize,
                end: core::ptr::addr_of!(__el0_timer_trap_end) as usize,
            },
            Self::IpcClient => ProgramBounds {
                start: core::ptr::addr_of!(__el0_ipc_client_start) as usize,
                end: core::ptr::addr_of!(__el0_ipc_client_end) as usize,
            },
            Self::IpcServer => ProgramBounds {
                start: core::ptr::addr_of!(__el0_ipc_server_start) as usize,
                end: core::ptr::addr_of!(__el0_ipc_server_end) as usize,
            },
        };
        let len = bounds.end.saturating_sub(bounds.start);
        assert!(
            len > 0 && len <= PAGE_BYTES,
            "El0Program image must fit inside one 4 KiB page"
        );
        // SAFETY: `[start..end)` spans immutable linker-emitted `.rodata.el0_programs` bytes.
        unsafe { core::slice::from_raw_parts(bounds.start as *const u8, len) }
    }

    /// Zeroes `vpage`, copies this `EL0` program's machine instructions into `vpage`, cleans the
    /// D-cache to PoU (`dc cvau`), and invalidates the I-cache (`ic ialluis`) for Harvard coherency.
    pub fn install_into(self, vpage: VirtualPage) {
        PagePayload::new(0, self.bytes(), true).install_into(vpage);
    }
}

/// Safe boundary object installing a zero-filled 4 KiB page slice into a mapped writable `EL0`
/// page, optionally synchronizing Harvard D-cache/I-cache (`dc cvau` + `ic ialluis`) for executable
/// code pages.
#[derive(Clone, Copy)]
pub struct PagePayload<'a> {
    page_offset: usize,
    bytes: &'a [u8],
    executable: bool,
}

impl<'a> PagePayload<'a> {
    /// Primary code-free constructor binding `page_offset`, `bytes`, and `executable` cache-sync mode.
    #[must_use]
    pub const fn new(page_offset: usize, bytes: &'a [u8], executable: bool) -> Self {
        Self {
            page_offset,
            bytes,
            executable,
        }
    }

    /// Zeroes `vpage`, copies `self.bytes` at `self.page_offset`, and flushes I-cache when executable.
    pub fn install_into(self, vpage: VirtualPage) {
        assert!(
            !vpage.is_null(),
            "refusing to install page payload into null page"
        );
        assert!(
            self.page_offset
                .checked_add(self.bytes.len())
                .is_some_and(|end| end <= PAGE_BYTES),
            "page payload slice exceeds 4 KiB page boundary"
        );
        assert!(
            AddressProbe::new(vpage.raw()).el1_write().is_some(),
            "target EL0 page must be mapped writable in EL1 prior to installation"
        );

        let dst = vpage.raw() as *mut u8;
        // SAFETY: `AddressProbe::el1_write` confirmed `[vpage, vpage + 4096)` is mapped writable
        // in the active translation tables; zeroing all 4096 bytes prevents residual RAM leakage
        // before copying `self.bytes` within `[page_offset..page_offset + bytes.len()] <= 4096`.
        unsafe {
            core::ptr::write_bytes(dst, 0, PAGE_BYTES);
            if !self.bytes.is_empty() {
                core::ptr::copy_nonoverlapping(
                    self.bytes.as_ptr(),
                    dst.add(self.page_offset),
                    self.bytes.len(),
                );
            }
        }

        if !self.executable {
            return;
        }

        let base = vpage.raw() as usize;
        let mut cursor = 0;
        while cursor < PAGE_BYTES {
            let line = base + cursor;
            // SAFETY: `dc cvau` cleans dirty D-cache lines for `[base, base + 4096)` to the Point
            // of Unification without mutating memory.
            unsafe {
                core::arch::asm!(
                    "dc cvau, {}",
                    in(reg) line,
                    options(nostack, preserves_flags),
                );
            }
            cursor += CACHE_LINE_STEP;
        }

        // SAFETY: `dsb ish` completes D-cache cleans before `ic ialluis` invalidates Inner
        // Shareable instruction caches to PoU; final `dsb ish; isb` synchronizes instruction fetch.
        unsafe {
            core::arch::asm!(
                "dsb ish",
                "ic ialluis",
                "dsb ish",
                "isb",
                options(nostack, preserves_flags),
            );
        }
    }
}
