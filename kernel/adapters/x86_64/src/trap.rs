//! Live `x86_64` Interrupt Descriptor Table ([`LiveIdt`]), assembly trap/IRQ stubs,
//! lock-free PS/2 IRQ byte ring, and Local APIC EOI dispatcher.
//!
//! Uses `extern "sysv64"` and portable GAS directives so the same assembly stubs assemble
//! cleanly across `x86_64-unknown-none` (Limine ELF64) and `x86_64-unknown-uefi` (PE32+).

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use badger_core::{EventSource, KernelEvent};
use badger_x86_64::{
    IdtEntry, IdtTable, PageFaultCode, RingTrapQueue, X86TrapFrame, X86TrapVector,
    APIC_TIMER_IRQ_LINE, IDT_INTERRUPT_GATE, IRQ_VECTOR_BASE, LAPIC_REG_EOI,
};

/// Exception vectors installed in the live IDT.
const VEC_DIVIDE_ERROR: u8 = 0;
const VEC_INVALID_OPCODE: u8 = 6;
const VEC_DOUBLE_FAULT: u8 = 8;
const VEC_GENERAL_PROTECTION: u8 = 13;
const VEC_PAGE_FAULT: u8 = 14;
/// Local APIC spurious interrupt vector (must NOT send EOI).
const VEC_SPURIOUS: u8 = 0xFF;

/// PS/2 keyboard IRQ line (`IRQ 1` -> IDT vector `33`).
const IRQ_LINE_KEYBOARD: u32 = 1;
/// PS/2 auxiliary mouse/touchpad IRQ line (`IRQ 12` -> IDT vector `44`).
const IRQ_LINE_AUX_MOUSE: u32 = 12;
/// i8042 data (`0x60`) and status (`0x64`) ports drained inside IRQ 1/12 ISR.
const PS2_DATA_PORT: u16 = 0x0060;
const PS2_STATUS_PORT: u16 = 0x0064;
const PS2_STATUS_OUTPUT_FULL: u8 = 1 << 0;
const PS2_STATUS_AUX_DATA: u8 = 1 << 5;

/// Capacity (power of 2) of the lock-free ISR -> desktop-loop PS/2 byte ring.
const PS2_RING_CAP: usize = 64;

/// Static IDT storage initialized once before `lidt` (no `static mut`).
struct IdtStorage(UnsafeCell<IdtTable>);

// SAFETY: Written once during single-core boot prior to enabling interrupts (`sti`).
unsafe impl Sync for IdtStorage {}

static LIVE_IDT: IdtStorage = IdtStorage(UnsafeCell::new(IdtTable::empty()));

/// Virtual address of the Local APIC EOI register (`lapic_virt + 0x0B0`).
static LAPIC_EOI_VIRT: AtomicU64 = AtomicU64::new(0);
/// Pending external IRQ line bitmask populated by IDT stubs (`bit i` = IRQ line `i`).
static PENDING_IRQ_MASK: AtomicU32 = AtomicU32::new(0);
/// Monotonic Local APIC timer tick counter (vector `32 + 24 = 56`).
static TIMER_TICKS: AtomicU64 = AtomicU64::new(0);

/// Single-producer (ISR) / single-consumer (desktop loop) lock-free ring buffer for raw PS/2 bytes.
struct Ps2IrqRing {
    slots: [AtomicU32; PS2_RING_CAP],
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl Ps2IrqRing {
    const fn new() -> Self {
        #[allow(clippy::declare_interior_mutable_const)]
        const ZERO: AtomicU32 = AtomicU32::new(0);
        Self {
            slots: [ZERO; PS2_RING_CAP],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    fn push(&self, is_aux: bool, byte: u8) {
        let head = self.head.load(Ordering::Relaxed);
        let next = (head + 1) & (PS2_RING_CAP - 1);
        if next == self.tail.load(Ordering::Acquire) {
            return;
        }
        let packed = (u32::from(is_aux) << 8) | u32::from(byte);
        self.slots[head].store(packed, Ordering::Relaxed);
        self.head.store(next, Ordering::Release);
    }

    #[cfg(feature = "profile-desktop")]
    fn pop(&self) -> Option<(bool, u8)> {
        let tail = self.tail.load(Ordering::Relaxed);
        if tail == self.head.load(Ordering::Acquire) {
            return None;
        }
        let packed = self.slots[tail].load(Ordering::Relaxed);
        self.tail
            .store((tail + 1) & (PS2_RING_CAP - 1), Ordering::Release);
        Some(((packed & 0x100) != 0, (packed & 0xFF) as u8))
    }
}

static PS2_IRQ_RING: Ps2IrqRing = Ps2IrqRing::new();

/// Interrupt-safe kernel trap queue delivering Ring-3 `KernelEvent::Syscall` and
/// `KernelEvent::PageFault` events directly to `badger-core::Microkernel`.
struct LiveTrapQueue {
    lock: AtomicBool,
    queue: UnsafeCell<RingTrapQueue<32>>,
}

// SAFETY: Access to `queue` is serialized by `lock` (compare_exchange spin) with interrupts masked.
unsafe impl Sync for LiveTrapQueue {}

impl LiveTrapQueue {
    const fn new() -> Self {
        Self {
            lock: AtomicBool::new(false),
            queue: UnsafeCell::new(RingTrapQueue::<32>::new()),
        }
    }

    fn with_locked<R>(&self, f: impl FnOnce(&mut RingTrapQueue<32>) -> R) -> R {
        while self
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        // SAFETY: Mutual exclusion is held via `self.lock`.
        let result = f(unsafe { &mut *self.queue.get() });
        self.lock.store(false, Ordering::Release);
        result
    }
}

static LIVE_TRAP_QUEUE: LiveTrapQueue = LiveTrapQueue::new();

/// Optional Ring-3 fault continuation hook invoked after delivering `KernelEvent::PageFault`
/// to `badger-core` so a live scheduler can pivot to a healthy domain instead of halting.
pub type Ring3FaultHook = fn(&mut LiveTrapFrame, KernelEvent) -> bool;

static RING3_FAULT_HOOK: AtomicUsize = AtomicUsize::new(0);

/// Enqueues a normalized [`KernelEvent`] (`Syscall`, `PageFault`, etc.) for `badger-core`.
pub(crate) fn enqueue_kernel_event(event: KernelEvent) -> bool {
    LIVE_TRAP_QUEUE.with_locked(|queue| queue.push(event))
}

/// Registers a Ring-3 fault recovery hook invoked on user-mode `#PF`/`#UD`/`#GP`/`#DE` traps.
#[allow(dead_code)]
pub fn register_ring3_fault_hook(hook: Ring3FaultHook) {
    RING3_FAULT_HOOK.store(hook as usize, Ordering::Release);
}

/// Hardware [`EventSource`] draining live Ring-3 `syscall` and `#PF` traps into `X86_64Platform`.
#[derive(Clone, Copy, Debug, Default)]
pub struct LiveTrapEventSource;

impl LiveTrapEventSource {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl EventSource for LiveTrapEventSource {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        LIVE_TRAP_QUEUE.with_locked(EventSource::poll_event)
    }
}

/// Register snapshot pushed on the stack by `badger_x86_trap_common`.
#[repr(C)]
pub struct LiveTrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

impl LiveTrapFrame {
    const fn is_ring3(&self) -> bool {
        (self.cs & 3) == 3
    }

    const fn to_x86_trap_frame(&self) -> X86TrapFrame {
        X86TrapFrame {
            rax: self.rax,
            rdi: self.rdi,
            rsi: self.rsi,
            rdx: self.rdx,
            r8: self.r8,
            r9: self.r9,
            r10: self.r10,
            r12: self.r12,
            rbx: self.rbx,
            rbp: self.rbp,
            r13: self.r13,
            r14: self.r14,
            r15: self.r15,
            rip: self.rip,
            cs: self.cs,
            rflags: self.rflags,
            rsp: self.rsp,
            ss: self.ss,
        }
    }
}

global_asm!(
    ".macro BADGER_ISR_NOERR num",
    ".globl badger_isr_\\num",
    "badger_isr_\\num:",
    "    push 0",
    "    push \\num",
    "    jmp badger_x86_trap_common",
    ".endm",
    ".macro BADGER_ISR_ERR num",
    ".globl badger_isr_\\num",
    "badger_isr_\\num:",
    "    push \\num",
    "    jmp badger_x86_trap_common",
    ".endm",
    // CPU exceptions
    "BADGER_ISR_NOERR 0",
    "BADGER_ISR_NOERR 6",
    "BADGER_ISR_ERR 8",
    "BADGER_ISR_ERR 13",
    "BADGER_ISR_ERR 14",
    // IOAPIC GSI 0..23 (vectors 32..55) + Local APIC timer (vector 56)
    "BADGER_ISR_NOERR 32",
    "BADGER_ISR_NOERR 33",
    "BADGER_ISR_NOERR 34",
    "BADGER_ISR_NOERR 35",
    "BADGER_ISR_NOERR 36",
    "BADGER_ISR_NOERR 37",
    "BADGER_ISR_NOERR 38",
    "BADGER_ISR_NOERR 39",
    "BADGER_ISR_NOERR 40",
    "BADGER_ISR_NOERR 41",
    "BADGER_ISR_NOERR 42",
    "BADGER_ISR_NOERR 43",
    "BADGER_ISR_NOERR 44",
    "BADGER_ISR_NOERR 45",
    "BADGER_ISR_NOERR 46",
    "BADGER_ISR_NOERR 47",
    "BADGER_ISR_NOERR 48",
    "BADGER_ISR_NOERR 49",
    "BADGER_ISR_NOERR 50",
    "BADGER_ISR_NOERR 51",
    "BADGER_ISR_NOERR 52",
    "BADGER_ISR_NOERR 53",
    "BADGER_ISR_NOERR 54",
    "BADGER_ISR_NOERR 55",
    "BADGER_ISR_NOERR 56",
    // Spurious APIC interrupt (vector 0xFF): return immediately with no EOI.
    ".globl badger_isr_spurious",
    "badger_isr_spurious:",
    "    iretq",
    // Common SysV-aligned trap trampoline
    ".globl badger_x86_trap_common",
    "badger_x86_trap_common:",
    "    push rax",
    "    push rbx",
    "    push rcx",
    "    push rdx",
    "    push rsi",
    "    push rdi",
    "    push rbp",
    "    push r8",
    "    push r9",
    "    push r10",
    "    push r11",
    "    push r12",
    "    push r13",
    "    push r14",
    "    push r15",
    "    test qword ptr [rsp + 0x90], 3",
    "    jz 1f",
    "    swapgs",
    "1:",
    "    mov rdi, rsp",
    "    mov rbp, rsp",
    "    and rsp, -16",
    "    call badger_x86_trap_dispatch",
    "    mov rsp, rbp",
    "    test qword ptr [rsp + 0x90], 3",
    "    jz 2f",
    "    swapgs",
    "2:",
    "    pop r15",
    "    pop r14",
    "    pop r13",
    "    pop r12",
    "    pop r11",
    "    pop r10",
    "    pop r9",
    "    pop r8",
    "    pop rbp",
    "    pop rdi",
    "    pop rsi",
    "    pop rdx",
    "    pop rcx",
    "    pop rbx",
    "    pop rax",
    "    add rsp, 16",
    "    iretq",
);

extern "C" {
    fn badger_isr_0();
    fn badger_isr_6();
    fn badger_isr_8();
    fn badger_isr_13();
    fn badger_isr_14();
    fn badger_isr_32();
    fn badger_isr_33();
    fn badger_isr_34();
    fn badger_isr_35();
    fn badger_isr_36();
    fn badger_isr_37();
    fn badger_isr_38();
    fn badger_isr_39();
    fn badger_isr_40();
    fn badger_isr_41();
    fn badger_isr_42();
    fn badger_isr_43();
    fn badger_isr_44();
    fn badger_isr_45();
    fn badger_isr_46();
    fn badger_isr_47();
    fn badger_isr_48();
    fn badger_isr_49();
    fn badger_isr_50();
    fn badger_isr_51();
    fn badger_isr_52();
    fn badger_isr_53();
    fn badger_isr_54();
    fn badger_isr_55();
    fn badger_isr_56();
    fn badger_isr_spurious();
}

#[inline]
fn read_cr2() -> u64 {
    let val: u64;
    // SAFETY: Ring-0 read of CR2 faulting linear address.
    unsafe {
        asm!("mov {}, cr2", out(reg) val, options(nomem, nostack, preserves_flags));
    }
    val
}

#[inline]
fn read_live_cs() -> u16 {
    let cs: u16;
    // SAFETY: Reading the active code segment selector is always valid in Ring 0.
    unsafe {
        asm!("mov {:x}, cs", out(reg) cs, options(nomem, nostack, preserves_flags));
    }
    cs
}

#[inline]
fn inb_raw(port: u16) -> u8 {
    let val: u8;
    // SAFETY: Called strictly for i8042 ports `0x60`/`0x64` inside PS/2 IRQ ISR.
    unsafe {
        asm!("in al, dx", out("al") val, in("dx") port, options(nomem, nostack, preserves_flags));
    }
    val
}

#[inline]
fn drain_ps2_isr() {
    for _ in 0..8 {
        let status = inb_raw(PS2_STATUS_PORT);
        if (status & PS2_STATUS_OUTPUT_FULL) == 0 {
            break;
        }
        let byte = inb_raw(PS2_DATA_PORT);
        let is_aux = (status & PS2_STATUS_AUX_DATA) != 0;
        PS2_IRQ_RING.push(is_aux, byte);
    }
}

#[inline]
fn send_lapic_eoi() {
    let eoi_addr = LAPIC_EOI_VIRT.load(Ordering::Acquire);
    if eoi_addr != 0 {
        // SAFETY: `eoi_addr` was validated as `lapic_virt + LAPIC_REG_EOI` during `LiveIdt::install`.
        unsafe {
            core::ptr::write_volatile(eoi_addr as *mut u32, 0);
        }
    }
}

/// Rust interrupt & exception dispatcher invoked by `badger_x86_trap_common`.
#[no_mangle]
pub extern "sysv64" fn badger_x86_trap_dispatch(frame_ptr: *mut LiveTrapFrame) {
    if frame_ptr.is_null() {
        return;
    }
    // SAFETY: `badger_x86_trap_common` pushed a complete `LiveTrapFrame` at `frame_ptr`.
    let frame = unsafe { &mut *frame_ptr };
    let vector = frame.vector as u8;

    if vector >= IRQ_VECTOR_BASE {
        let line = u32::from(vector - IRQ_VECTOR_BASE);
        if line < 32 {
            PENDING_IRQ_MASK.fetch_or(1u32 << line, Ordering::Release);
        }
        if line == APIC_TIMER_IRQ_LINE {
            TIMER_TICKS.fetch_add(1, Ordering::Relaxed);
        } else if line == IRQ_LINE_KEYBOARD || line == IRQ_LINE_AUX_MOUSE {
            drain_ps2_isr();
        }
        send_lapic_eoi();
        return;
    }

    let cr2 = if vector == VEC_PAGE_FAULT {
        read_cr2()
    } else {
        0
    };

    // Ring-3 exceptions (`#PF` with `U=1` or `CS.RPL=3`) translate directly into
    // `KernelEvent::PageFault` (preserving CR2 + access/permission error code) for `badger-core`
    // so only the offending user domain is isolated rather than panicking the kernel.
    let from_ring3 = frame.is_ring3()
        || (vector == VEC_PAGE_FAULT && PageFaultCode::new(frame.error_code).is_user());
    if from_ring3 {
        let x86_frame = frame.to_x86_trap_frame();
        let event =
            X86TrapVector::decode(vector, frame.error_code, cr2).to_kernel_event(&x86_frame);
        let _ = enqueue_kernel_event(event);

        let raw_hook = RING3_FAULT_HOOK.load(Ordering::Acquire);
        if raw_hook != 0 {
            // SAFETY: `RING3_FAULT_HOOK` is written exclusively with valid `Ring3FaultHook`
            // function pointers via `register_ring3_fault_hook`.
            let hook: Ring3FaultHook = unsafe { core::mem::transmute(raw_hook) };
            if hook(frame, event) {
                return;
            }
        }
    }

    crate::report_exception(vector, frame.error_code, frame.rip, cr2);
}

/// Encapsulated live x86_64 IDT installer (`lidt`).
pub struct LiveIdt;

impl LiveIdt {
    /// Populates the 256-entry IDT using the active `CS` selector, records the mapped Local APIC
    /// EOI virtual address, and loads `IDTR` via `lidt`.
    pub fn install(lapic_virt_base: u64) {
        let cs = read_live_cs();
        let gate = |handler: unsafe extern "C" fn()| {
            IdtEntry::new(
                handler as *const () as usize as u64,
                cs,
                0,
                IDT_INTERRUPT_GATE,
            )
        };

        let irq_stubs: [unsafe extern "C" fn(); 25] = [
            badger_isr_32,
            badger_isr_33,
            badger_isr_34,
            badger_isr_35,
            badger_isr_36,
            badger_isr_37,
            badger_isr_38,
            badger_isr_39,
            badger_isr_40,
            badger_isr_41,
            badger_isr_42,
            badger_isr_43,
            badger_isr_44,
            badger_isr_45,
            badger_isr_46,
            badger_isr_47,
            badger_isr_48,
            badger_isr_49,
            badger_isr_50,
            badger_isr_51,
            badger_isr_52,
            badger_isr_53,
            badger_isr_54,
            badger_isr_55,
            badger_isr_56,
        ];

        let mut table = IdtTable::empty()
            .with_gate(VEC_DIVIDE_ERROR, gate(badger_isr_0))
            .with_gate(VEC_INVALID_OPCODE, gate(badger_isr_6))
            .with_gate(VEC_DOUBLE_FAULT, gate(badger_isr_8))
            .with_gate(VEC_GENERAL_PROTECTION, gate(badger_isr_13))
            .with_gate(VEC_PAGE_FAULT, gate(badger_isr_14))
            .with_gate(VEC_SPURIOUS, gate(badger_isr_spurious));

        let mut i = 0usize;
        while i < irq_stubs.len() {
            table = table.with_gate(IRQ_VECTOR_BASE + i as u8, gate(irq_stubs[i]));
            i += 1;
        }

        if let Some(eoi_virt) = lapic_virt_base.checked_add(LAPIC_REG_EOI as u64) {
            LAPIC_EOI_VIRT.store(eoi_virt, Ordering::Release);
        }

        // SAFETY: Single-core boot initialization prior to enabling interrupts (`sti`).
        unsafe {
            *LIVE_IDT.0.get() = table;
            let base_addr = LIVE_IDT.0.get() as usize as u64;
            let idtr = (&*LIVE_IDT.0.get()).descriptor(base_addr);
            asm!("lidt [{}]", in(reg) &idtr, options(readonly, nostack, preserves_flags));
        }
    }
}

/// Atomically drains and returns the bitmask of external IRQ lines observed since the last call.
#[cfg(feature = "profile-desktop")]
#[must_use]
pub fn take_pending_irq_mask() -> u32 {
    PENDING_IRQ_MASK.swap(0, Ordering::AcqRel)
}

/// Returns the monotonic count of Local APIC timer ticks delivered on vector 56.
#[cfg(feature = "profile-desktop")]
#[must_use]
pub fn timer_ticks() -> u64 {
    TIMER_TICKS.load(Ordering::Relaxed)
}

/// Pops one raw `(is_aux, byte)` entry captured by the PS/2 IRQ 1/12 ISR, if available.
#[cfg(feature = "profile-desktop")]
#[must_use]
pub fn pop_ps2_irq_byte() -> Option<(bool, u8)> {
    PS2_IRQ_RING.pop()
}
