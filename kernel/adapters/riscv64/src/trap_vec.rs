//! RISC-V 64 S-mode `stvec` direct-mode trap vector assembly and trap installer.

use core::arch::{asm, global_asm};

use badger_riscv64::{TrapCause, TrapFrame};

global_asm!(
    r#"
    .section .text.trap_vector, "ax"
    .align 4
    .global __riscv_trap_vector
    .type __riscv_trap_vector, @function
__riscv_trap_vector:
    // Allocate a TrapFrame on the active supervisor stack (37 * 8 = 296 bytes, 16-byte aligned = 304)
    addi    sp, sp, -304
    sd      x1,   8(sp)
    sd      x3,  24(sp)
    sd      x4,  32(sp)
    sd      x5,  40(sp)
    sd      x6,  48(sp)
    sd      x7,  56(sp)
    sd      x8,  64(sp)
    sd      x9,  72(sp)
    sd      x10, 80(sp)
    sd      x11, 88(sp)
    sd      x12, 96(sp)
    sd      x13, 104(sp)
    sd      x14, 112(sp)
    sd      x15, 120(sp)
    sd      x16, 128(sp)
    sd      x17, 136(sp)
    sd      x18, 144(sp)
    sd      x19, 152(sp)
    sd      x20, 160(sp)
    sd      x21, 168(sp)
    sd      x22, 176(sp)
    sd      x23, 184(sp)
    sd      x24, 192(sp)
    sd      x25, 200(sp)
    sd      x26, 208(sp)
    sd      x27, 216(sp)
    sd      x28, 224(sp)
    sd      x29, 232(sp)
    sd      x30, 240(sp)
    sd      x31, 248(sp)

    csrr    t0, sepc
    csrr    t1, sstatus
    csrr    t2, scause
    csrr    t3, stval
    sd      t0, 256(sp)
    sd      t1, 264(sp)
    sd      t2, 272(sp)
    sd      t3, 280(sp)

    mv      a0, sp
    call    riscv_trap_dispatch

    ld      t0, 256(sp)
    ld      t1, 264(sp)
    csrw    sepc, t0
    csrw    sstatus, t1

    ld      x1,   8(sp)
    ld      x3,  24(sp)
    ld      x4,  32(sp)
    ld      x5,  40(sp)
    ld      x6,  48(sp)
    ld      x7,  56(sp)
    ld      x8,  64(sp)
    ld      x9,  72(sp)
    ld      x10, 80(sp)
    ld      x11, 88(sp)
    ld      x12, 96(sp)
    ld      x13, 104(sp)
    ld      x14, 112(sp)
    ld      x15, 120(sp)
    ld      x16, 128(sp)
    ld      x17, 136(sp)
    ld      x18, 144(sp)
    ld      x19, 152(sp)
    ld      x20, 160(sp)
    ld      x21, 168(sp)
    ld      x22, 176(sp)
    ld      x23, 184(sp)
    ld      x24, 192(sp)
    ld      x25, 200(sp)
    ld      x26, 208(sp)
    ld      x27, 216(sp)
    ld      x28, 224(sp)
    ld      x29, 232(sp)
    ld      x30, 240(sp)
    ld      x31, 248(sp)
    addi    sp, sp, 304
    sret
"#
);

extern "C" {
    fn __riscv_trap_vector();
}

/// Installs `__riscv_trap_vector` into `stvec` in Direct mode (`bits[1:0] == 0`).
pub fn install_trap_vector() {
    let addr = (__riscv_trap_vector as *const () as usize) & !0x3;
    // SAFETY: `__riscv_trap_vector` is 4-byte aligned in `.text.trap_vector` and saves/restores
    // all volatile and callee-saved registers before executing `sret`.
    unsafe {
        asm!("csrw stvec, {}", in(reg) addr, options(nomem, nostack));
    }
}

/// Rust S-mode trap dispatcher invoked from `__riscv_trap_vector`.
#[no_mangle]
pub extern "C" fn riscv_trap_dispatch(frame: &mut TrapFrame) {
    match TrapCause::decode(frame.scause()) {
        TrapCause::SupervisorTimerIrq => {
            // Mask `sie.STIE` so S-mode does not re-enter until `RiscvTimer::harvest_tick`
            // re-arms the SBI comparator.
            // SAFETY: Clearing `sie.STIE` (bit 5) silences level-triggered timer re-entry.
            unsafe {
                asm!("csrc sie, {}", in(reg) (1_u64 << 5), options(nomem, nostack));
            }
        }
        TrapCause::UserEnvCall => {
            frame.advance_ecall_pc();
        }
        _ => {}
    }
}
