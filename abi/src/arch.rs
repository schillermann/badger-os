use crate::envelope::{EnvelopeFault, PageBuffer, PAGE_SIZE};
#[cfg(target_arch = "aarch64")]
use crate::gate::SyscallGate;
#[cfg(target_arch = "aarch64")]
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
}
