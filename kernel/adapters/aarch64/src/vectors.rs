use core::arch::global_asm;
use core::cell::UnsafeCell;
use core::fmt;
use core::sync::atomic::{AtomicUsize, Ordering};

use badger_core::{
    CapTransfer, Console, EventQueue, EventSource, KernelEvent, Scribe, SyscallPayload,
    TaggedConsole,
};

use crate::syndrome::{ExceptionClass, TrapSyndrome};

/// `SPSR_EL1.I` (`bit 7`) masking physical IRQs upon `EL1h` exception return.
const SPSR_IRQ_MASK_BIT: u64 = 1 << 7;

/// Encapsulated exception-return state (`ELR_EL1` + `SPSR_EL1`) at `TrapFrame` offset `0x100`.
#[repr(C)]
#[derive(Clone, Copy)]
struct ExceptionReturn {
    elr: u64,
    spsr: u64,
}

/// Encapsulated ARMv8-A `EL1` general-purpose and system register trap frame (`288` bytes).
///
/// Contains strictly 4 private fields with compile-time layout verification (`offset_of!`),
/// exposing cohesive behavior (*Tell, Don't Ask*) rather than naked `pub` struct attributes.
#[repr(C)]
pub struct TrapFrame {
    regs: [u64; 31],
    sp_el0: u64,
    ret: ExceptionReturn,
    syndrome: TrapSyndrome,
}

const _: () = {
    assert!(core::mem::size_of::<TrapFrame>() == 0x120);
    assert!(core::mem::offset_of!(TrapFrame, regs) == 0x000);
    assert!(core::mem::offset_of!(TrapFrame, sp_el0) == 0x0f8);
    assert!(core::mem::offset_of!(TrapFrame, ret) == 0x100);
    assert!(core::mem::offset_of!(TrapFrame, syndrome) == 0x110);
};

impl TrapFrame {
    const fn syndrome(&self) -> TrapSyndrome {
        self.syndrome
    }

    const fn to_kernel_event(&self) -> Option<KernelEvent> {
        self.syndrome.to_kernel_event(&self.regs)
    }

    fn mask_irq_on_return(&mut self) {
        self.ret.spsr |= SPSR_IRQ_MASK_BIT;
    }
}

impl fmt::Display for TrapFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} elr={:#018x} spsr={:#010x} sp_el0={:#018x}",
            self.syndrome, self.ret.elr, self.ret.spsr, self.sp_el0
        )
    }
}

/// Architectural slot within the 16-entry ARMv8-A `VBAR_EL1` vector table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VectorSlot {
    El1tSync,
    El1tIrq,
    El1tFiq,
    El1tSerror,
    El1hSync,
    El1hIrq,
    El1hFiq,
    El1hSerror,
    El0A64Sync,
    El0A64Irq,
    El0A64Fiq,
    El0A64Serror,
    El0A32Sync,
    El0A32Irq,
    El0A32Fiq,
    El0A32Serror,
}

impl VectorSlot {
    pub(crate) const fn from_raw(slot: u64) -> Self {
        match slot {
            0 => Self::El1tSync,
            1 => Self::El1tIrq,
            2 => Self::El1tFiq,
            3 => Self::El1tSerror,
            4 => Self::El1hSync,
            5 => Self::El1hIrq,
            6 => Self::El1hFiq,
            7 => Self::El1hSerror,
            8 => Self::El0A64Sync,
            9 => Self::El0A64Irq,
            10 => Self::El0A64Fiq,
            11 => Self::El0A64Serror,
            12 => Self::El0A32Sync,
            13 => Self::El0A32Irq,
            14 => Self::El0A32Fiq,
            _ => Self::El0A32Serror,
        }
    }
}

/// Private single-core, IRQ-masked staging mailbox inside `vectors`.
///
/// Hidden behind [`LiveTrapChannel`] so external modules never touch a global singleton.
struct TrapMailbox {
    sync_events: UnsafeCell<EventQueue<32>>,
    irq_traps: AtomicUsize,
}

// SAFETY: Secondary cores are parked in `_start` and `PSTATE.I == 1` serializes single-core access.
unsafe impl Sync for TrapMailbox {}

impl TrapMailbox {
    const fn new() -> Self {
        Self {
            sync_events: UnsafeCell::new(EventQueue::new()),
            irq_traps: AtomicUsize::new(0),
        }
    }

    fn push_in_trap(&self, event: KernelEvent) {
        // SAFETY: Called exclusively inside `aarch64_trap_dispatch` on core 0 while `PSTATE.I == 1`;
        // no outer reference to `sync_events` can exist during `El1IrqWindow::pulse` or `SvcProbe`.
        let queue = unsafe { &mut *self.sync_events.get() };
        queue
            .push(event)
            .expect("TrapMailbox synchronous event queue exhausted");
    }

    fn pop_masked(&self) -> Option<KernelEvent> {
        // SAFETY: Masks `DAIF.I` on core 0 before creating a short-lived `&mut EventQueue`
        // that is dropped before returning, preventing re-entrant trap aliasing.
        unsafe {
            core::arch::asm!("msr daifset, #2", options(nomem, nostack, preserves_flags));
            (*self.sync_events.get()).pop()
        }
    }

    fn record_irq_trap(&self) {
        self.irq_traps.fetch_add(1, Ordering::Relaxed);
    }

    fn irq_trap_count(&self) -> usize {
        self.irq_traps.load(Ordering::Relaxed)
    }
}

static MAILBOX: TrapMailbox = TrapMailbox::new();

pub(crate) fn record_el0_irq_trap() {
    MAILBOX.record_irq_trap();
}

// 16-entry ARMv8-A exception vector table (2048 bytes, 0x80 bytes per slot):
// - Slots 0..7 (`EL1t` / `EL1h`): save transient `EL1` `TrapFrame` -> `aarch64_trap_dispatch` -> `eret`.
// - Slots 8..15 (`EL0` AArch64 / AArch32): save full `EL0` architectural state (`x0..x30`, `sp_el0`,
//   `tpidr_el0`, `elr_el1`, `spsr_el1`, `esr_el1`, `far_el1`, `fpcr`, `fpsr`, `q0..q31`) directly into
//   the active domain's `El0ArchState` (`0x340` bytes) and return the vector slot ID to `__enter_el0`.
global_asm!(
    r#"
    .macro EL1_VECTOR_SLOT id
        .balign 0x80
        sub     sp, sp, #0x120
        stp     x0, x1, [sp, #0x00]
        mov     x1, #\id
        b       __trap_common
    .endm

    .macro EL0_VECTOR_SLOT id
        .balign 0x80
        stp     x0, x1, [sp, #-16]!
        mov     x1, #\id
        b       __el0_trap_exit
    .endm

    .section .text.vectors, "ax"
    .balign 2048
    .global __exception_vectors
__exception_vectors:
    EL1_VECTOR_SLOT 0   // +0x000: EL1t Synchronous
    EL1_VECTOR_SLOT 1   // +0x080: EL1t IRQ
    EL1_VECTOR_SLOT 2   // +0x100: EL1t FIQ
    EL1_VECTOR_SLOT 3   // +0x180: EL1t SError

    EL1_VECTOR_SLOT 4   // +0x200: EL1h Synchronous
    EL1_VECTOR_SLOT 5   // +0x280: EL1h IRQ
    EL1_VECTOR_SLOT 6   // +0x300: EL1h FIQ
    EL1_VECTOR_SLOT 7   // +0x380: EL1h SError

    EL0_VECTOR_SLOT 8   // +0x400: EL0 (AArch64) Synchronous
    EL0_VECTOR_SLOT 9   // +0x480: EL0 (AArch64) IRQ
    EL0_VECTOR_SLOT 10  // +0x500: EL0 (AArch64) FIQ
    EL0_VECTOR_SLOT 11  // +0x580: EL0 (AArch64) SError

    EL0_VECTOR_SLOT 12  // +0x600: EL0 (AArch32) Synchronous
    EL0_VECTOR_SLOT 13  // +0x680: EL0 (AArch32) IRQ
    EL0_VECTOR_SLOT 14  // +0x700: EL0 (AArch32) FIQ
    EL0_VECTOR_SLOT 15  // +0x780: EL0 (AArch32) SError

    .balign 0x80
    .global __exception_vectors_end
__exception_vectors_end:

__trap_common:
    stp     x2,  x3,  [sp, #0x10]
    stp     x4,  x5,  [sp, #0x20]
    stp     x6,  x7,  [sp, #0x30]
    stp     x8,  x9,  [sp, #0x40]
    stp     x10, x11, [sp, #0x50]
    stp     x12, x13, [sp, #0x60]
    stp     x14, x15, [sp, #0x70]
    stp     x16, x17, [sp, #0x80]
    stp     x18, x19, [sp, #0x90]
    stp     x20, x21, [sp, #0xa0]
    stp     x22, x23, [sp, #0xb0]
    stp     x24, x25, [sp, #0xc0]
    stp     x26, x27, [sp, #0xd0]
    stp     x28, x29, [sp, #0xe0]

    mrs     x2, sp_el0
    stp     x30, x2,  [sp, #0xf0]

    mrs     x3, elr_el1
    mrs     x4, spsr_el1
    stp     x3,  x4,  [sp, #0x100]

    mrs     x5, esr_el1
    mrs     x6, far_el1
    stp     x5,  x6,  [sp, #0x110]

    mov     x19, sp

    sub     sp, sp, #0x210
    mrs     x2, fpcr
    mrs     x3, fpsr
    stp     x2,  x3,  [sp, #0x000]
    stp     q0,  q1,  [sp, #0x010]
    stp     q2,  q3,  [sp, #0x030]
    stp     q4,  q5,  [sp, #0x050]
    stp     q6,  q7,  [sp, #0x070]
    stp     q8,  q9,  [sp, #0x090]
    stp     q10, q11, [sp, #0x0b0]
    stp     q12, q13, [sp, #0x0d0]
    stp     q14, q15, [sp, #0x0f0]
    stp     q16, q17, [sp, #0x110]
    stp     q18, q19, [sp, #0x130]
    stp     q20, q21, [sp, #0x150]
    stp     q22, q23, [sp, #0x170]
    stp     q24, q25, [sp, #0x190]
    stp     q26, q27, [sp, #0x1b0]
    stp     q28, q29, [sp, #0x1d0]
    stp     q30, q31, [sp, #0x1f0]

    mov     x0, x19
    bl      aarch64_trap_dispatch

    ldp     x2,  x3,  [sp, #0x000]
    msr     fpcr, x2
    msr     fpsr, x3
    ldp     q0,  q1,  [sp, #0x010]
    ldp     q2,  q3,  [sp, #0x030]
    ldp     q4,  q5,  [sp, #0x050]
    ldp     q6,  q7,  [sp, #0x070]
    ldp     q8,  q9,  [sp, #0x090]
    ldp     q10, q11, [sp, #0x0b0]
    ldp     q12, q13, [sp, #0x0d0]
    ldp     q14, q15, [sp, #0x0f0]
    ldp     q16, q17, [sp, #0x110]
    ldp     q18, q19, [sp, #0x130]
    ldp     q20, q21, [sp, #0x150]
    ldp     q22, q23, [sp, #0x170]
    ldp     q24, q25, [sp, #0x190]
    ldp     q26, q27, [sp, #0x1b0]
    ldp     q28, q29, [sp, #0x1d0]
    ldp     q30, q31, [sp, #0x1f0]
    add     sp, sp, #0x210

    ldp     x3,  x4,  [sp, #0x100]
    msr     elr_el1, x3
    msr     spsr_el1, x4

    ldp     x30, x2,  [sp, #0xf0]
    msr     sp_el0, x2

    ldp     x28, x29, [sp, #0xe0]
    ldp     x26, x27, [sp, #0xd0]
    ldp     x24, x25, [sp, #0xc0]
    ldp     x22, x23, [sp, #0xb0]
    ldp     x20, x21, [sp, #0xa0]
    ldp     x18, x19, [sp, #0x90]
    ldp     x16, x17, [sp, #0x80]
    ldp     x14, x15, [sp, #0x70]
    ldp     x12, x13, [sp, #0x60]
    ldp     x10, x11, [sp, #0x50]
    ldp     x8,  x9,  [sp, #0x40]
    ldp     x6,  x7,  [sp, #0x30]
    ldp     x4,  x5,  [sp, #0x20]
    ldp     x2,  x3,  [sp, #0x10]
    ldp     x0,  x1,  [sp, #0x00]
    add     sp, sp, #0x120
    eret

    .global __enter_el0
    .type __enter_el0, @function
__enter_el0:
    msr     daifset, #0xf

    // Push 176-byte (0xb0) EL1 kernel resume frame onto SP_EL1:
    //   [sp, #0x00]: ctx_ptr (*mut El0ArchState), x18
    //   [sp, #0x10..#0x70]: callee-saved x19..x30
    //   [sp, #0x70..#0xb0]: callee-saved d8..d15
    sub     sp, sp, #0xb0
    stp     x0,  x18, [sp, #0x00]
    stp     x19, x20, [sp, #0x10]
    stp     x21, x22, [sp, #0x20]
    stp     x23, x24, [sp, #0x30]
    stp     x25, x26, [sp, #0x40]
    stp     x27, x28, [sp, #0x50]
    stp     x29, x30, [sp, #0x60]
    stp     d8,  d9,  [sp, #0x70]
    stp     d10, d11, [sp, #0x80]
    stp     d12, d13, [sp, #0x90]
    stp     d14, d15, [sp, #0xa0]

    // Restore EL0 SIMD state (fpcr @ 0x130, fpsr @ 0x138, q0..q31 @ 0x140..0x340)
    ldp     x2,  x3,  [x0, #0x130]
    msr     fpcr, x2
    msr     fpsr, x3
    ldp     q0,  q1,  [x0, #0x140]
    ldp     q2,  q3,  [x0, #0x160]
    ldp     q4,  q5,  [x0, #0x180]
    ldp     q6,  q7,  [x0, #0x1a0]
    ldp     q8,  q9,  [x0, #0x1c0]
    ldp     q10, q11, [x0, #0x1e0]
    ldp     q12, q13, [x0, #0x200]
    ldp     q14, q15, [x0, #0x220]
    ldp     q16, q17, [x0, #0x240]
    ldp     q18, q19, [x0, #0x260]
    ldp     q20, q21, [x0, #0x280]
    ldp     q22, q23, [x0, #0x2a0]
    ldp     q24, q25, [x0, #0x2c0]
    ldp     q26, q27, [x0, #0x2e0]
    ldp     q28, q29, [x0, #0x300]
    ldp     q30, q31, [x0, #0x320]

    // Restore EL0 control registers (elr @ 0x100, spsr @ 0x108, tpidr_el0 @ 0x110)
    ldp     x2,  x3,  [x0, #0x100]
    ldr     x4,       [x0, #0x110]
    msr     elr_el1, x2
    msr     spsr_el1, x3
    msr     tpidr_el0, x4

    // Restore EL0 x30 (@ 0x0f0) and sp_el0 (@ 0x0f8)
    ldp     x30, x2,  [x0, #0x0f0]
    msr     sp_el0, x2

    // Restore EL0 general-purpose registers x2..x29, then x0..x1 last
    ldp     x28, x29, [x0, #0x0e0]
    ldp     x26, x27, [x0, #0x0d0]
    ldp     x24, x25, [x0, #0x0c0]
    ldp     x22, x23, [x0, #0x0b0]
    ldp     x20, x21, [x0, #0x0a0]
    ldp     x18, x19, [x0, #0x090]
    ldp     x16, x17, [x0, #0x080]
    ldp     x14, x15, [x0, #0x070]
    ldp     x12, x13, [x0, #0x060]
    ldp     x10, x11, [x0, #0x050]
    ldp     x8,  x9,  [x0, #0x040]
    ldp     x6,  x7,  [x0, #0x030]
    ldp     x4,  x5,  [x0, #0x020]
    ldp     x2,  x3,  [x0, #0x010]
    ldp     x0,  x1,  [x0, #0x000]
    eret

__el0_trap_exit:
    // Load ctx_ptr (*mut El0ArchState) from the kernel resume frame at [sp, #0x10]
    ldr     x0, [sp, #0x10]

    // Save EL0 x2..x29 directly into El0ArchState
    stp     x2,  x3,  [x0, #0x010]
    stp     x4,  x5,  [x0, #0x020]
    stp     x6,  x7,  [x0, #0x030]
    stp     x8,  x9,  [x0, #0x040]
    stp     x10, x11, [x0, #0x050]
    stp     x12, x13, [x0, #0x060]
    stp     x14, x15, [x0, #0x070]
    stp     x16, x17, [x0, #0x080]
    stp     x18, x19, [x0, #0x090]
    stp     x20, x21, [x0, #0x0a0]
    stp     x22, x23, [x0, #0x0b0]
    stp     x24, x25, [x0, #0x0c0]
    stp     x26, x27, [x0, #0x0d0]
    stp     x28, x29, [x0, #0x0e0]

    // Pop EL0's original (x0, x1) off SP_EL1 and store into [x0, #0x000]
    ldp     x2,  x3,  [sp], #16
    stp     x2,  x3,  [x0, #0x000]

    // Save EL0 x30 and sp_el0
    mrs     x2, sp_el0
    stp     x30, x2,  [x0, #0x0f0]

    // Save elr_el1, spsr_el1, and tpidr_el0
    mrs     x2, elr_el1
    mrs     x3, spsr_el1
    mrs     x4, tpidr_el0
    stp     x2,  x3,  [x0, #0x100]
    stp     x4,  xzr, [x0, #0x110]

    // Save TrapSyndrome (esr_el1 @ 0x120, far_el1 @ 0x128)
    mrs     x2, esr_el1
    mrs     x3, far_el1
    stp     x2,  x3,  [x0, #0x120]

    // Save EL0 SIMD state (fpcr @ 0x130, fpsr @ 0x138, q0..q31 @ 0x140..0x340)
    mrs     x2, fpcr
    mrs     x3, fpsr
    stp     x2,  x3,  [x0, #0x130]
    stp     q0,  q1,  [x0, #0x140]
    stp     q2,  q3,  [x0, #0x160]
    stp     q4,  q5,  [x0, #0x180]
    stp     q6,  q7,  [x0, #0x1a0]
    stp     q8,  q9,  [x0, #0x1c0]
    stp     q10, q11, [x0, #0x1e0]
    stp     q12, q13, [x0, #0x200]
    stp     q14, q15, [x0, #0x220]
    stp     q16, q17, [x0, #0x240]
    stp     q18, q19, [x0, #0x260]
    stp     q20, q21, [x0, #0x280]
    stp     q22, q23, [x0, #0x2a0]
    stp     q24, q25, [x0, #0x2c0]
    stp     q26, q27, [x0, #0x2e0]
    stp     q28, q29, [x0, #0x300]
    stp     q30, q31, [x0, #0x320]

    // Scrub EL1 FPCR/FPSR so untrusted EL0 rounding/exception flags never affect EL1 SIMD
    msr     fpcr, xzr
    msr     fpsr, xzr

    // Return raw_slot (in x1) as x0 return value of __enter_el0
    mov     x0, x1

    // Restore EL1 callee-saved registers from the 176-byte kernel resume frame on SP_EL1
    ldr     x18,      [sp, #0x08]
    ldp     x19, x20, [sp, #0x10]
    ldp     x21, x22, [sp, #0x20]
    ldp     x23, x24, [sp, #0x30]
    ldp     x25, x26, [sp, #0x40]
    ldp     x27, x28, [sp, #0x50]
    ldp     x29, x30, [sp, #0x60]
    ldp     d8,  d9,  [sp, #0x70]
    ldp     d10, d11, [sp, #0x80]
    ldp     d12, d13, [sp, #0x90]
    ldp     d14, d15, [sp, #0xa0]
    add     sp, sp, #0xb0
    ret
"#
);

extern "C" {
    static __exception_vectors: u8;
    static __exception_vectors_end: u8;
}

#[no_mangle]
extern "C" fn aarch64_trap_dispatch(frame: &mut TrapFrame, raw_slot: u64) {
    match VectorSlot::from_raw(raw_slot) {
        VectorSlot::El1hSync => match frame.syndrome().class() {
            ExceptionClass::Svc64 => {
                let event = frame
                    .to_kernel_event()
                    .expect("Svc64 maps to Syscall event");
                MAILBOX.push_in_trap(event);
            }
            _ => panic!("fatal EL1 kernel synchronous fault: {frame}"),
        },
        VectorSlot::El1hIrq => {
            MAILBOX.record_irq_trap();
            frame.mask_irq_on_return();
        }
        other => panic!("unexpected AArch64 EL1 vector {other:?}: {frame}"),
    }
}

/// Active synchronous trap [`EventSource`] produced strictly by [`VectorBlueprint::install`].
///
/// Private `vbar_base` field ensures `LiveTrapChannel` cannot be forged before `VBAR_EL1`
/// is installed, eliminating temporal coupling at compile time.
pub struct LiveTrapChannel {
    vbar_base: usize,
}

impl LiveTrapChannel {
    /// Returns the installed 2 KiB-aligned `VBAR_EL1` vector table base address.
    #[must_use]
    pub const fn vbar_base(&self) -> usize {
        self.vbar_base
    }

    /// Returns the cumulative count of hardware IRQ vector entries observed through `VBAR_EL1`.
    #[must_use]
    pub fn irq_trap_count(&self) -> usize {
        MAILBOX.irq_trap_count()
    }
}

impl EventSource for LiveTrapChannel {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        MAILBOX.pop_masked()
    }
}

/// Bootstrap contract installing an exception vector table and returning [`LiveTrapChannel`].
pub trait VectorBlueprint {
    /// Installs the vector table, announces readiness onto `console`, and returns [`LiveTrapChannel`].
    fn install(self, console: &mut dyn Console) -> LiveTrapChannel;
}

/// Uninstalled ARMv8-A `VBAR_EL1` exception vector table blueprint.
#[derive(Clone, Copy)]
pub struct UnarmedVectors {
    expected_bytes: usize,
}

impl UnarmedVectors {
    /// Primary code-free constructor binding `expected_bytes` (`16 * 128 = 2048` on ARMv8-A).
    pub const fn with_expected_size(expected_bytes: usize) -> Self {
        Self { expected_bytes }
    }

    /// Secondary constructor for the standard 2048-byte ARMv8-A vector table.
    pub const fn new() -> Self {
        Self::with_expected_size(2048)
    }
}

impl Default for UnarmedVectors {
    fn default() -> Self {
        Self::new()
    }
}

impl VectorBlueprint for UnarmedVectors {
    fn install(self, console: &mut dyn Console) -> LiveTrapChannel {
        let base = core::ptr::addr_of!(__exception_vectors) as usize;
        let end = core::ptr::addr_of!(__exception_vectors_end) as usize;
        assert_eq!(
            base & 0x7ff,
            0,
            "VBAR_EL1 vector table must be 2048-byte aligned"
        );
        assert_eq!(
            end - base,
            self.expected_bytes,
            "ARMv8-A vector table must span exactly 16 x 128B (2048B) entries"
        );

        let installed_vbar: usize;
        // SAFETY: `base` points to the 2048-byte aligned `.text.vectors` table verified above;
        // writing `VBAR_EL1` followed by `isb` activates the `EL1` exception vector base.
        unsafe {
            core::arch::asm!(
                "msr vbar_el1, {0}",
                "isb",
                "mrs {1}, vbar_el1",
                in(reg) base,
                out(reg) installed_vbar,
                options(nomem, nostack, preserves_flags),
            );
        }

        Scribe::new(TaggedConsole::new(console, "[TRAP ] ")).inscribe_line(format_args!(
            "VBAR_EL1 installed at {installed_vbar:#010x} (16 vectors, EL1/EL0 sync + IRQ)"
        ));

        LiveTrapChannel {
            vbar_base: installed_vbar,
        }
    }
}

/// Focused synchronous `svc #0` trap probe carrying a typed [`SyscallPayload`].
///
/// Extracted from `Aarch64Cpu` so `Aarch64Cpu` remains strictly within *Elegant Objects*
/// method-count bounds while eliminating primitive register-encoding arguments.
#[derive(Clone, Copy)]
pub struct SvcProbe {
    payload: SyscallPayload,
}

impl SvcProbe {
    /// Code-free constructor binding the [`SyscallPayload`] to transmit via `svc #0`.
    pub const fn new(payload: SyscallPayload) -> Self {
        Self { payload }
    }

    /// Emits `svc #0` using Badger OS's AArch64 register ABI (`x0..x7`).
    pub fn fire(self) {
        let words = self.payload.words();
        let (kind, slot): (u64, u64) = match self.payload.transfer() {
            CapTransfer::None => (0, 0),
            CapTransfer::Move(cap) => (1, u64::from(cap.index())),
            CapTransfer::Freeze(cap) => (2, u64::from(cap.index())),
        };
        // SAFETY: `VBAR_EL1` is installed prior to `SvcProbe::fire`, and `__trap_common`
        // preserves all general-purpose (`x0..x30`) and SIMD (`q0..q31`) registers across `eret`.
        unsafe {
            core::arch::asm!(
                "svc #0",
                in("x0") words[0],
                in("x1") words[1],
                in("x2") words[2],
                in("x3") words[3],
                in("x4") words[4],
                in("x5") words[5],
                in("x6") kind,
                in("x7") slot,
                options(nostack, preserves_flags),
            );
        }
    }
}
