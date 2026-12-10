use crate::envelope::{EnvelopeFault, PageBuffer, PAGE_SIZE};
#[cfg(any(
    target_arch = "aarch64",
    target_arch = "riscv64",
    all(target_arch = "x86_64", target_os = "none")
))]
use crate::gate::SyscallGate;
#[cfg(any(
    target_arch = "aarch64",
    target_arch = "riscv64",
    all(target_arch = "x86_64", target_os = "none")
))]
use crate::wire::WireFrame;

/// Bare-metal AArch64 `EL0 -> EL1` unified IPC syscall gate (`svc #0` over `x0..x7`).
///
/// Matches Badger OS's `adapter-aarch64` `EncodedAbi` / `SyscallRegisters` layout bit-for-bit.
/// Intentionally omits `nomem` on `asm!` because `CapTransfer::Move` / `Freeze` can unmap or
/// downgrade pages across the syscall boundary, acting as a full compiler memory fence.
#[cfg(target_arch = "aarch64")]
#[derive(Clone, Copy, Debug, Default)]
pub struct Aarch64Gate;

#[cfg(target_arch = "aarch64")]
impl Aarch64Gate {
    /// Primary code-free constructor returning an AArch64 `svc #0` syscall gate.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

#[cfg(target_arch = "aarch64")]
impl SyscallGate for Aarch64Gate {
    #[inline]
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        let words = outbound.words();
        let mut w0 = words[0];
        let mut w1 = words[1];
        let mut w2 = words[2];
        let mut w3 = words[3];
        let mut w4 = words[4];
        let mut w5 = words[5];
        let mut x6 = outbound.control_reg();
        let mut x7 = outbound.slots_reg();

        // SAFETY: `svc #0` is the sole architectural EL0 -> EL1 trap in Badger OS.
        // Registers `x0..x7` carry the 6-word payload and `IpcControl` descriptor; the kernel
        // preserves all callee-saved registers (`x19..x30`, `sp_el0`, SIMD state) and imbues
        // the reply strictly into `x0..x7`. `options(nostack)` leaves memory clobberable so
        // `Move` / `Freeze` page visibility changes are never reordered across the trap.
        unsafe {
            core::arch::asm!(
                "svc #0",
                inout("x0") w0,
                inout("x1") w1,
                inout("x2") w2,
                inout("x3") w3,
                inout("x4") w4,
                inout("x5") w5,
                inout("x6") x6,
                inout("x7") x7,
                options(nostack),
            );
        }

        WireFrame::from_raw([w0, w1, w2, w3, w4, w5], x6, x7)
    }
}

/// Bare-metal RISC-V 64 (`U-mode -> S-mode`) unified IPC syscall gate (`ecall` over `a0..a7`).
///
/// Matches Badger OS's `adapter-riscv64` `RiscvSyscallAbi` / `SyscallRegisters` layout bit-for-bit.
/// Intentionally omits `nomem` on `asm!` because `CapTransfer::Move` / `Freeze` can unmap or
/// downgrade pages across the syscall boundary, acting as a full compiler memory fence.
#[cfg(target_arch = "riscv64")]
#[derive(Clone, Copy, Debug, Default)]
pub struct Riscv64Gate;

#[cfg(target_arch = "riscv64")]
impl Riscv64Gate {
    /// Primary code-free constructor returning a RISC-V 64 `ecall` syscall gate.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

#[cfg(target_arch = "riscv64")]
impl SyscallGate for Riscv64Gate {
    #[inline]
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        let words = outbound.words();
        let mut w0 = words[0];
        let mut w1 = words[1];
        let mut w2 = words[2];
        let mut w3 = words[3];
        let mut w4 = words[4];
        let mut w5 = words[5];
        let mut a6 = outbound.control_reg();
        let mut a7 = outbound.slots_reg();

        // SAFETY: `ecall` is the sole architectural U-mode -> S-mode trap in Badger OS on RV64.
        // Registers `a0..a7` carry the 6-word payload and `IpcControl` descriptor; the kernel
        // preserves all callee-saved registers (`s0..s11`, `sp`, `ra`, `gp`, `tp`) and writes
        // the reply strictly into `a0..a7`. `options(nostack)` leaves memory clobberable so
        // `Move` / `Freeze` page visibility changes are never reordered across the trap.
        unsafe {
            core::arch::asm!(
                "ecall",
                inout("a0") w0,
                inout("a1") w1,
                inout("a2") w2,
                inout("a3") w3,
                inout("a4") w4,
                inout("a5") w5,
                inout("a6") a6,
                inout("a7") a7,
                options(nostack),
            );
        }

        WireFrame::from_raw([w0, w1, w2, w3, w4, w5], a6, a7)
    }
}

/// Bare-metal x86_64 (`Ring 3 -> Ring 0`) unified IPC syscall gate (`syscall` over
/// `rdi, rsi, rdx, r8, r9, r10` + `rax` control + `r12` slots).
///
/// Matches Badger OS's `adapter-x86_64` `X86SyscallAbi` layout bit-for-bit.
/// `rcx` (saved user RIP) and `r11` (saved user RFLAGS) are hardware-clobbered by `syscall`.
/// Intentionally omits `nomem` on `asm!` because `CapTransfer::Move` / `Freeze` can unmap or
/// downgrade pages across the syscall boundary, acting as a full compiler memory fence.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct X86_64Gate;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
impl X86_64Gate {
    /// Primary code-free constructor returning an x86_64 `syscall` gate.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
impl SyscallGate for X86_64Gate {
    #[inline]
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        let words = outbound.words();
        let mut w0 = words[0];
        let mut w1 = words[1];
        let mut w2 = words[2];
        let mut w3 = words[3];
        let mut w4 = words[4];
        let mut w5 = words[5];
        let mut control = outbound.control_reg();
        let mut slots = outbound.slots_reg();

        // SAFETY: `syscall` is the sole architectural Ring 3 -> Ring 0 trap in Badger OS on x86_64.
        // `rdi, rsi, rdx, r8, r9, r10, rax, r12` carry the 6-word payload and `IpcControl`
        // descriptor; `rcx` and `r11` are clobbered by hardware. `options(nostack)` leaves memory
        // clobberable so `Move` / `Freeze` page visibility changes are never reordered.
        unsafe {
            core::arch::asm!(
                "syscall",
                inout("rdi") w0,
                inout("rsi") w1,
                inout("rdx") w2,
                inout("r8") w3,
                inout("r9") w4,
                inout("r10") w5,
                inout("rax") control,
                inout("r12") slots,
                out("rcx") _,
                out("r11") _,
                options(nostack),
            );
        }

        WireFrame::from_raw([w0, w1, w2, w3, w4, w5], control, slots)
    }
}

/// Architecture-selected native bare-metal [`SyscallGate`] (`Aarch64Gate` on ARM64,
/// `Riscv64Gate` on RISC-V 64, `X86_64Gate` on bare-metal x86_64) allowing user-space drivers
/// and apps to remain ISA-agnostic.
#[cfg(target_arch = "aarch64")]
pub type NativeGate = Aarch64Gate;

/// Architecture-selected native bare-metal [`SyscallGate`] (`Aarch64Gate` on ARM64,
/// `Riscv64Gate` on RISC-V 64, `X86_64Gate` on bare-metal x86_64) allowing user-space drivers
/// and apps to remain ISA-agnostic.
#[cfg(target_arch = "riscv64")]
pub type NativeGate = Riscv64Gate;

/// Architecture-selected native bare-metal [`SyscallGate`] (`Aarch64Gate` on ARM64,
/// `Riscv64Gate` on RISC-V 64, `X86_64Gate` on bare-metal x86_64) allowing user-space drivers
/// and apps to remain ISA-agnostic.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub type NativeGate = X86_64Gate;

/// Triggers an architectural illegal-instruction trap to terminate a faulting user process
/// deterministically (`udf #0` on AArch64, `unimp` on RISC-V 64, `ud2` on bare-metal x86_64).
#[cfg(any(
    target_arch = "aarch64",
    target_arch = "riscv64",
    all(target_arch = "x86_64", target_os = "none")
))]
#[derive(Clone, Copy, Debug, Default)]
pub struct FaultTrap;

#[cfg(any(
    target_arch = "aarch64",
    target_arch = "riscv64",
    all(target_arch = "x86_64", target_os = "none")
))]
impl FaultTrap {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Executes the architectural illegal-instruction trap and never returns.
    pub fn trigger(self) -> ! {
        #[cfg(target_arch = "aarch64")]
        // SAFETY: `udf #0` raises an immediate EL0 illegal-instruction exception to abort the process.
        unsafe {
            core::arch::asm!("udf #0", options(noreturn));
        }

        #[cfg(target_arch = "riscv64")]
        // SAFETY: `unimp` raises an immediate U-mode illegal-instruction exception to abort the process.
        unsafe {
            core::arch::asm!("unimp", options(noreturn));
        }

        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        // SAFETY: `ud2` raises an immediate Ring-3 `#UD` invalid-opcode exception to abort the process.
        unsafe {
            core::arch::asm!("ud2", options(noreturn));
        }
    }
}

/// Audited bridge binding a kernel-mapped 4 KiB-aligned virtual page address in user space
/// to a safe [`PageBuffer`] reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MappedPage {
    address: usize,
}

impl MappedPage {
    /// Primary code-free constructor wrapping a raw virtual page address.
    #[must_use]
    pub const fn new(address: usize) -> Self {
        Self { address }
    }

    /// Returns the raw virtual address held by this mapping descriptor.
    #[must_use]
    pub const fn address(self) -> usize {
        self.address
    }

    /// Validates that `self.address` is non-null and strictly 4 KiB aligned.
    const fn verify_aligned(self) -> Result<usize, EnvelopeFault> {
        if self.address == 0 || (self.address & (PAGE_SIZE - 1)) != 0 {
            Err(EnvelopeFault::UnalignedPageAddress)
        } else {
            Ok(self.address)
        }
    }

    /// Reinterprets this mapped virtual page as an immutable [`PageBuffer`] reference.
    ///
    /// # Safety
    /// Caller must guarantee that `self.address` points to a readable, kernel-mapped 4 KiB
    /// page valid for lifetime `'a` with no concurrent mutable aliases.
    pub unsafe fn as_buffer<'a>(self) -> Result<&'a PageBuffer, EnvelopeFault> {
        let addr = self.verify_aligned()?;
        let ptr = addr as *const PageBuffer;
        // SAFETY: `verify_aligned` proved `ptr` is non-null and 4 KiB aligned (`align_of::<PageBuffer>()`),
        // and caller upholds mapping validity and aliasing for `'a`.
        Ok(unsafe { &*ptr })
    }

    /// Reinterprets this mapped virtual page as an exclusive mutable [`PageBuffer`] reference.
    ///
    /// # Safety
    /// Caller must guarantee that `self.address` points to an `Exclusive` read/write kernel-mapped
    /// 4 KiB page valid for lifetime `'a` with unique mutable access.
    pub unsafe fn as_buffer_mut<'a>(self) -> Result<&'a mut PageBuffer, EnvelopeFault> {
        let addr = self.verify_aligned()?;
        let ptr = addr as *mut PageBuffer;
        // SAFETY: `verify_aligned` proved `ptr` is non-null and 4 KiB aligned (`align_of::<PageBuffer>()`),
        // and caller upholds exclusive read/write mapping validity for `'a`.
        Ok(unsafe { &mut *ptr })
    }
}

/// Audited user-space 4 KiB peripheral MMIO register aperture mapped via `MmioCap`.
///
/// Enforces non-null 4 KiB page alignment, 4-byte register alignment, and `offset + 4 <= PAGE_SIZE`
/// bounds before executing volatile 32-bit loads or stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MappedMmio {
    base: usize,
}

impl MappedMmio {
    /// Primary code-free constructor binding `base` (a 4 KiB-aligned user virtual address).
    #[must_use]
    pub const fn new(base: usize) -> Self {
        Self { base }
    }

    /// Returns the base virtual address of this mapped 4 KiB MMIO aperture.
    #[must_use]
    pub const fn base(self) -> usize {
        self.base
    }

    const fn validate_offset(self, byte_offset: usize) {
        assert!(
            self.base != 0 && (self.base & (PAGE_SIZE - 1)) == 0,
            "MappedMmio base address must be non-null and 4 KiB aligned"
        );
        assert!(
            byte_offset.is_multiple_of(4),
            "unaligned 32-bit MMIO register offset"
        );
        assert!(
            byte_offset.saturating_add(4) <= PAGE_SIZE,
            "MMIO register offset exceeds 4 KiB page aperture"
        );
    }

    /// Performs a bounds-checked volatile 32-bit read at `base + byte_offset`.
    ///
    /// # Safety
    /// Caller must guarantee that `self.base` maps a live 4 KiB `DeviceMmio` peripheral page
    /// obtained through [`crate::MmioPortal::map_page`].
    pub unsafe fn read_u32(self, byte_offset: usize) -> u32 {
        self.validate_offset(byte_offset);
        let reg = (self.base + byte_offset) as *const u32;
        // SAFETY: `validate_offset` guarantees non-null 4-byte alignment within `[base, base + 4096)`,
        // and caller upholds that the page is mapped as valid `DeviceMmio`.
        unsafe { core::ptr::read_volatile(reg) }
    }

    /// Performs a bounds-checked volatile 32-bit write at `base + byte_offset`.
    ///
    /// # Safety
    /// Caller must guarantee that `self.base` maps a live 4 KiB `DeviceMmio` peripheral page
    /// obtained through [`crate::MmioPortal::map_page`].
    pub unsafe fn write_u32(self, byte_offset: usize, value: u32) {
        self.validate_offset(byte_offset);
        let reg = (self.base + byte_offset) as *mut u32;
        // SAFETY: `validate_offset` guarantees non-null 4-byte alignment within `[base, base + 4096)`,
        // and caller upholds that the page is mapped as valid `DeviceMmio`.
        unsafe { core::ptr::write_volatile(reg, value) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapped_page_rejects_null_and_misaligned_addresses_and_accepts_aligned_buffer() {
        // SAFETY: Alignment check fails before any dereference.
        assert_eq!(
            unsafe { MappedPage::new(0).as_buffer() }.unwrap_err(),
            EnvelopeFault::UnalignedPageAddress
        );
        // SAFETY: Alignment check fails before any dereference.
        assert_eq!(
            unsafe { MappedPage::new(0x1004).as_buffer_mut() }.unwrap_err(),
            EnvelopeFault::UnalignedPageAddress
        );

        let mut backing = PageBuffer::zeroed();
        let addr = core::ptr::from_mut(&mut backing) as usize;
        // SAFETY: `backing` is a live 4 KiB-aligned `PageBuffer` with exclusive access.
        let buf_mut = unsafe { MappedPage::new(addr).as_buffer_mut() }.unwrap();
        buf_mut.as_bytes_mut()[0] = 0x5a;
        assert_eq!(backing.as_bytes()[0], 0x5a);
    }

    #[test]
    fn mapped_mmio_reads_and_writes_aligned_registers_within_page_bounds() {
        let mut backing = PageBuffer::zeroed();
        let mmio = MappedMmio::new(core::ptr::from_mut(&mut backing) as usize);
        // SAFETY: `backing` is a live 4 KiB-aligned 4096-byte buffer with exclusive access.
        unsafe {
            mmio.write_u32(0x00, 0x1234_5678);
            mmio.write_u32(PAGE_SIZE - 4, 0xdead_beef);
            assert_eq!(mmio.read_u32(0x00), 0x1234_5678);
            assert_eq!(mmio.read_u32(PAGE_SIZE - 4), 0xdead_beef);
        }
    }

    #[test]
    #[should_panic(expected = "MMIO register offset exceeds 4 KiB page aperture")]
    fn mapped_mmio_fails_fast_on_out_of_bounds_offset() {
        let mut backing = PageBuffer::zeroed();
        let mmio = MappedMmio::new(core::ptr::from_mut(&mut backing) as usize);
        // SAFETY: Offset validation panics before any pointer dereference.
        let _ = unsafe { mmio.read_u32(PAGE_SIZE) };
    }
}
