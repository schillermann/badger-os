//! Live `x86_64` Ring-3 hardware setup:
//! - Flat 64-bit GDT (`0x08` Kernel CS, `0x10` Kernel DS, `0x1B` User SS, `0x23` User CS,
//!   `0x28` 16-byte 64-bit TSS) loaded via `lgdt` + far-return `CS` reload
//! - 104-byte [`TaskStateSegment`] (`RSP0` Ring-0 trap stack + empty I/O bitmap) loaded via `ltr`
//! - `syscall` / `sysret` MSR programming (`IA32_EFER`, `IA32_STAR`, `IA32_LSTAR`, `IA32_FMASK`,
//!   `IA32_GS_BASE`, `IA32_KERNEL_GS_BASE`)
//! - Zero-copy 8-register IPC `syscall`/`sysretq` trampoline (`rdi, rsi, rdx, r8, r9, r10, rax, r12`)
//!   forwarding [`SyscallPayload`] directly to `badger-core` without memory copies
//!
//! Uses `extern "sysv64"` and portable GAS directives so the same assembly builds cleanly for
//! both `x86_64-unknown-none` (Limine ELF64) and `x86_64-unknown-uefi` (PE32+).

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicUsize, Ordering};

use badger_core::{
    CapSlot, CapTransfer, IpcControl, IpcStatus, IpcVerb, KernelEvent, SyscallPayload,
};
use badger_x86_64::{
    is_safe_sysret_rip, GdtTable, SyscallCpuState, SyscallMsrConfig, TaskStateSegment,
    X86SyscallAbi, X86TrapFrame, MSR_IA32_EFER, MSR_IA32_FMASK, MSR_IA32_GS_BASE,
    MSR_IA32_KERNEL_GS_BASE, MSR_IA32_LSTAR, MSR_IA32_STAR, TSS_SELECTOR,
};

/// Dedicated 16 KiB Ring-0 stack used on Ring-3 -> Ring-0 `syscall` and interrupt transitions.
const SYSCALL_STACK_BYTES: usize = 16 * 1024;

#[repr(C, align(16))]
struct AlignedKernelStack([u8; SYSCALL_STACK_BYTES]);

/// Static Ring-3 hardware tables initialized once on single-core boot (no `static mut`).
struct StaticCell<T>(UnsafeCell<T>);

// SAFETY: Mutated strictly during single-core boot (`Ring3Hardware::install`) or with
// interrupts masked (`cli`) inside Ring-0 kernel context switches.
unsafe impl<T> Sync for StaticCell<T> {}

static SYSCALL_STACK: StaticCell<AlignedKernelStack> = StaticCell(UnsafeCell::new(
    AlignedKernelStack([0u8; SYSCALL_STACK_BYTES]),
));
static LIVE_TSS: StaticCell<TaskStateSegment> =
    StaticCell(UnsafeCell::new(TaskStateSegment::new(0)));
static LIVE_GDT: StaticCell<GdtTable> = StaticCell(UnsafeCell::new(GdtTable::for_tss_address(0)));
static SYSCALL_CPU_STATE: StaticCell<SyscallCpuState> =
    StaticCell(UnsafeCell::new(SyscallCpuState::new(0)));

/// Optional synchronous Ring-0 IPC handler invoked directly from `badger_x86_syscall_dispatch`.
pub type SyscallReplyHandler = fn(SyscallPayload) -> SyscallPayload;

static SYSCALL_HANDLER_PTR: AtomicUsize = AtomicUsize::new(0);

global_asm!(
    ".globl badger_x86_syscall_entry",
    "badger_x86_syscall_entry:",
    "    swapgs",
    "    mov gs:[8], rsp",
    "    mov rsp, gs:[0]",
    "    sub rsp, 0x90",
    "    mov [rsp + 0x00], rax",
    "    mov [rsp + 0x08], rdi",
    "    mov [rsp + 0x10], rsi",
    "    mov [rsp + 0x18], rdx",
    "    mov [rsp + 0x20], r8",
    "    mov [rsp + 0x28], r9",
    "    mov [rsp + 0x30], r10",
    "    mov [rsp + 0x38], r12",
    "    mov [rsp + 0x40], rbx",
    "    mov [rsp + 0x48], rbp",
    "    mov [rsp + 0x50], r13",
    "    mov [rsp + 0x58], r14",
    "    mov [rsp + 0x60], r15",
    "    mov [rsp + 0x68], rcx",
    "    mov qword ptr [rsp + 0x70], 0x23",
    "    mov [rsp + 0x78], r11",
    "    mov rax, gs:[8]",
    "    mov [rsp + 0x80], rax",
    "    mov qword ptr [rsp + 0x88], 0x1B",
    "    mov rdi, rsp",
    "    call badger_x86_syscall_dispatch",
    "    mov r15, [rsp + 0x60]",
    "    mov r14, [rsp + 0x58]",
    "    mov r13, [rsp + 0x50]",
    "    mov rbp, [rsp + 0x48]",
    "    mov rbx, [rsp + 0x40]",
    "    mov r12, [rsp + 0x38]",
    "    mov r10, [rsp + 0x30]",
    "    mov r9,  [rsp + 0x28]",
    "    mov r8,  [rsp + 0x20]",
    "    mov rdx, [rsp + 0x18]",
    "    mov rsi, [rsp + 0x10]",
    "    mov rdi, [rsp + 0x08]",
    "    mov rcx, [rsp + 0x68]",
    "    mov r11, [rsp + 0x78]",
    "    mov rax, [rsp + 0x80]",
    "    mov gs:[8], rax",
    "    mov rax, [rsp + 0x00]",
    "    add rsp, 0x90",
    "    mov rsp, gs:[8]",
    "    swapgs",
    "    sysretq",
);

extern "C" {
    fn badger_x86_syscall_entry();
}

#[inline]
fn rdmsr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    // SAFETY: Caller passes a valid architectural x86_64 MSR address in Ring 0.
    unsafe {
        asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") low,
            out("edx") high,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((high as u64) << 32) | (low as u64)
}

#[inline]
fn wrmsr(msr: u32, value: u64) {
    let low = value as u32;
    let high = (value >> 32) as u32;
    // SAFETY: Caller passes a valid architectural x86_64 MSR address and value in Ring 0.
    unsafe {
        asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") low,
            in("edx") high,
            options(nomem, nostack, preserves_flags)
        );
    }
}

/// Rust `syscall` dispatcher invoked directly by `badger_x86_syscall_entry`.
///
/// Decodes the 6 payload words + 2 metadata words (`rdi, rsi, rdx, r8, r9, r10, rax, r12`)
/// straight into a [`SyscallPayload`] without copying any user memory, delivers
/// [`KernelEvent::Syscall`] to `badger-core`'s trap queue, applies any registered synchronous
/// IPC reply handler, and sanitizes `RFLAGS` + `RIP` before `sysretq`.
#[no_mangle]
pub extern "sysv64" fn badger_x86_syscall_dispatch(frame_ptr: *mut X86TrapFrame) {
    if frame_ptr.is_null() {
        return;
    }
    // SAFETY: `badger_x86_syscall_entry` built a complete, aligned `X86TrapFrame` at `frame_ptr`.
    let frame = unsafe { &mut *frame_ptr };
    let request = X86SyscallAbi::from_frame(frame).to_payload();
    let _ = crate::trap::enqueue_kernel_event(KernelEvent::Syscall(request));

    let raw_handler = SYSCALL_HANDLER_PTR.load(Ordering::Acquire);
    let reply = if raw_handler != 0 {
        // SAFETY: `SYSCALL_HANDLER_PTR` is written exclusively with valid `SyscallReplyHandler`
        // function pointers via `Ring3Hardware::register_syscall_handler`.
        let handler: SyscallReplyHandler = unsafe { core::mem::transmute(raw_handler) };
        handler(request)
    } else {
        SyscallPayload::with_control(
            [0; 6],
            IpcControl::new(
                IpcVerb::Raw,
                IpcStatus::WouldBlock,
                CapSlot::new(0),
                CapTransfer::None,
            ),
        )
    };

    X86SyscallAbi::from_payload(reply).write_into(frame);
    frame.rflags = SyscallMsrConfig::sanitize_user_rflags(frame.rflags);
    if !is_safe_sysret_rip(frame.rip) {
        crate::report_exception(13, 0, frame.rip, 0);
    }
}

/// Encapsulated Ring-3 hardware subsystem (`GDT`, `TSS.RSP0`, `syscall`/`sysret` MSRs).
pub struct Ring3Hardware;

impl Ring3Hardware {
    /// Installs Badger OS's flat 64-bit Ring-0/Ring-3 GDT (`0x08`/`0x10`/`0x1B`/`0x23`/`0x28`),
    /// loads the 104-byte TSS (`RSP0`), and programs `IA32_EFER`, `IA32_STAR`, `IA32_LSTAR`,
    /// `IA32_FMASK`, and `IA32_KERNEL_GS_BASE` for zero-copy 64-bit register IPC.
    ///
    /// Must be called before [`crate::trap::LiveIdt::install`] so IDT entries capture the new
    /// `KERNEL_CS_SELECTOR` (`0x0008`).
    pub fn install() {
        let stack_base = SYSCALL_STACK.0.get() as usize as u64;
        let rsp0 = (stack_base + SYSCALL_STACK_BYTES as u64) & !0xF;
        let tss_addr = LIVE_TSS.0.get() as usize as u64;
        let gdt_addr = LIVE_GDT.0.get() as usize as u64;
        let cpu_state_addr = SYSCALL_CPU_STATE.0.get() as usize as u64;

        let tss = TaskStateSegment::new(rsp0);
        let gdt = GdtTable::for_tss_address(tss_addr);
        let gdtr = gdt.descriptor(gdt_addr);

        // SAFETY: Single-core Ring-0 boot initialization prior to enabling interrupts (`sti`).
        // `LIVE_TSS`, `LIVE_GDT`, and `SYSCALL_CPU_STATE` have `'static` addresses.
        unsafe {
            *LIVE_TSS.0.get() = tss;
            *LIVE_GDT.0.get() = gdt;
            *SYSCALL_CPU_STATE.0.get() = SyscallCpuState::new(rsp0);

            // Load GDT, far-reload CS = 0x08, reload DS/ES/SS = 0x10, zero FS/GS, load TSS = 0x28.
            asm!(
                "lgdt [{gdtr}]",
                "push 0x08",
                "lea {tmp}, [rip + 2f]",
                "push {tmp}",
                "retfq",
                "2:",
                "mov ax, 0x10",
                "mov ds, ax",
                "mov es, ax",
                "mov ss, ax",
                "xor eax, eax",
                "mov fs, ax",
                "mov gs, ax",
                "mov ax, {tss_sel}",
                "ltr ax",
                gdtr = in(reg) &gdtr,
                tmp = lateout(reg) _,
                tss_sel = const TSS_SELECTOR,
                out("ax") _,
            );
        }

        let entry_rip = badger_x86_syscall_entry as *const () as usize as u64;
        if let Some(cfg) = SyscallMsrConfig::new(entry_rip) {
            let efer = cfg.apply_efer(rdmsr(MSR_IA32_EFER));
            wrmsr(MSR_IA32_EFER, efer);
            wrmsr(MSR_IA32_STAR, cfg.star());
            wrmsr(MSR_IA32_LSTAR, cfg.lstar());
            wrmsr(MSR_IA32_FMASK, cfg.fmask());
            wrmsr(MSR_IA32_GS_BASE, 0);
            wrmsr(MSR_IA32_KERNEL_GS_BASE, cpu_state_addr);
        }
    }

    /// Updates the active Ring-0 privilege-transition stack pointer (`TSS.RSP0` + `gs:[0]`).
    #[allow(dead_code)]
    pub fn set_kernel_rsp0(rsp0: u64) {
        let aligned = rsp0 & !0xF;
        // SAFETY: Called in Ring 0 with interrupts masked during task context switches.
        unsafe {
            (*LIVE_TSS.0.get()).set_rsp0(aligned);
            (*SYSCALL_CPU_STATE.0.get()).kernel_rsp0 = aligned;
        }
    }

    /// Registers a synchronous Ring-0 IPC reply callback invoked on every `syscall` trap.
    #[allow(dead_code)]
    pub fn register_syscall_handler(handler: SyscallReplyHandler) {
        SYSCALL_HANDLER_PTR.store(handler as usize, Ordering::Release);
    }
}
