//! Thin bare-metal x86_64 USB xHCI + HID Boot Protocol hardware bridge (`profile-desktop`, `R3`, `R10`, `R15`).
//!
//! Discovers PCIe USB xHCI controllers (`0C:03:30`, e.g. Surface Pro 3 Intel 8 Series `8086:9c31`
//! at `00:14.0` or QEMU `qemu-xhci`) via ACPI `MCFG` + ECAM, claims non-overlapping 4 KiB DMA
//! pages via [`crate::dma_pool`], performs volatile DMA accesses with full fences, and encapsulates
//! `XhciHidDriver` behind the named [`X86UsbHidInput`] envelope implementing [`ConsoleInput`].

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

use badger_desktop::KeyboardLayout;
use badger_dma::{DmaAddress, PAGE_SIZE};
use badger_usb_xhci::{
    HidLayout, UsbHidEvent, XhciDmaPool, XhciHidDriver, XHCI_DMA_PAGES, XHCI_MMIO_SPAN,
};
use badger_x86_64::{AcpiBoardTopology, BoundedMmio, BusFault, PciEcamScanner, UefiBoot};

use crate::display::{ConsoleInput, ConsoleInputEvent, KeyboardConsoleInput};
use crate::dma_pool::{claim_dma_frames, enable_bus0_device, hardware_nano_clock};
use crate::HardwareMmioBus;

/// Bare-metal volatile 4 KiB DMA pool backing `badger-usb-xhci` via HHDM physical frame addresses.
///
/// Uses `read_volatile`/`write_volatile` byte transfers instead of `&[u8]`/`&mut [u8]` references
/// because live xHCI rings and HID report buffers are concurrently mutated by the bus master.
struct HardwareXhciDmaPool {
    phys_base: u64,
    phys_offset: u64,
}

impl HardwareXhciDmaPool {
    /// Claims `XHCI_DMA_PAGES` contiguous 4 KiB physical RAM pages (zeroed once by `XhciHidDriver`).
    fn allocate(boot_info: &UefiBoot, phys_offset: u64) -> Option<Self> {
        let phys_base = claim_dma_frames(boot_info, XHCI_DMA_PAGES as u64)?;
        Some(Self {
            phys_base,
            phys_offset,
        })
    }

    fn page_ptr(&self, page: usize, offset: usize, len: usize) -> Result<*mut u8, BusFault> {
        let end = offset.checked_add(len).ok_or(BusFault::OutOfRange)?;
        if page >= XHCI_DMA_PAGES || end > PAGE_SIZE {
            return Err(BusFault::OutOfRange);
        }
        let phys = self.phys_base + (page as u64) * (PAGE_SIZE as u64) + (offset as u64);
        let virt = phys
            .checked_add(self.phys_offset)
            .ok_or(BusFault::OutOfRange)?;
        let addr = usize::try_from(virt).map_err(|_| BusFault::OutOfRange)?;
        Ok(addr as *mut u8)
    }
}

impl XhciDmaPool for HardwareXhciDmaPool {
    fn page_phys(&self, page: usize) -> Result<DmaAddress, BusFault> {
        if page >= XHCI_DMA_PAGES {
            return Err(BusFault::OutOfRange);
        }
        Ok(DmaAddress::new(
            self.phys_base + (page as u64) * (PAGE_SIZE as u64),
        ))
    }

    fn read_bytes(&self, page: usize, offset: usize, dst: &mut [u8]) -> Result<(), BusFault> {
        let ptr = self.page_ptr(page, offset, dst.len())? as *const u8;
        fence(Ordering::SeqCst);
        for (idx, slot) in dst.iter_mut().enumerate() {
            // SAFETY: `page_ptr` verified bounds inside our exclusively reserved HHDM DMA pool;
            // `read_volatile` avoids Rust aliasing UB against concurrent xHCI DMA writes.
            *slot = unsafe { read_volatile(ptr.add(idx)) };
        }
        Ok(())
    }

    fn write_bytes(&mut self, page: usize, offset: usize, src: &[u8]) -> Result<(), BusFault> {
        let ptr = self.page_ptr(page, offset, src.len())?;
        for (idx, &byte) in src.iter().enumerate() {
            // SAFETY: `page_ptr` verified bounds inside our exclusively reserved HHDM DMA pool;
            // `write_volatile` prevents elision/reordering against concurrent xHCI DMA reads.
            unsafe { write_volatile(ptr.add(idx), byte) };
        }
        fence(Ordering::SeqCst);
        Ok(())
    }

    fn zero_page(&mut self, page: usize) -> Result<(), BusFault> {
        let ptr = self.page_ptr(page, 0, PAGE_SIZE)?;
        for idx in 0..PAGE_SIZE {
            // SAFETY: `page_ptr` verified `page < XHCI_DMA_PAGES` inside our exclusively reserved pool.
            unsafe { write_volatile(ptr.add(idx), 0) };
        }
        fence(Ordering::SeqCst);
        Ok(())
    }
}

type RawX86XhciDriver = XhciHidDriver<'static, BoundedMmio<HardwareMmioBus>, HardwareXhciDmaPool>;

/// Named envelope hiding the bare-metal xHCI driver chain (`R15`) behind [`ConsoleInput`].
pub(crate) struct X86UsbHidInput {
    driver: RawX86XhciDriver,
}

impl X86UsbHidInput {
    const fn new(driver: RawX86XhciDriver) -> Self {
        Self { driver }
    }
}

impl ConsoleInput for X86UsbHidInput {
    fn next_event(&mut self) -> Option<ConsoleInputEvent> {
        self.driver.poll_event().map(|ev| match ev {
            UsbHidEvent::Input(input) => ConsoleInputEvent::Input(input),
            UsbHidEvent::PointerMoved { x, y } => ConsoleInputEvent::PointerMoved { x, y },
        })
    }

    fn cursor(&self) -> (u32, u32) {
        self.driver.cursor()
    }

    fn set_cursor(&mut self, x: u32, y: u32) {
        self.driver.set_cursor(x, y);
    }

    fn connected_gamepads(&self) -> u8 {
        self.driver.connected_gamepads()
    }
}

impl KeyboardConsoleInput for X86UsbHidInput {
    fn sync_layout(&mut self, layout: KeyboardLayout) {
        let desired = match layout {
            KeyboardLayout::UsQwerty => HidLayout::EnUs,
            KeyboardLayout::DeQwertz => HidLayout::DeQwertz,
        };
        if self.driver.layout() != desired {
            self.driver.set_layout(desired);
        }
    }
}

/// Immutable bare-metal USB xHCI + HID Boot Protocol discovery service over ACPI `MCFG` + ECAM.
pub(crate) struct UsbXhciProbe<'a> {
    boot_info: &'a UefiBoot,
    phys_offset: u64,
    topology: &'a AcpiBoardTopology,
}

impl<'a> UsbXhciProbe<'a> {
    /// Code-free primary constructor.
    pub(crate) const fn new(
        boot_info: &'a UefiBoot,
        phys_offset: u64,
        topology: &'a AcpiBoardTopology,
    ) -> Self {
        Self {
            boot_info,
            phys_offset,
            topology,
        }
    }

    /// Probes for a PCIe xHCI controller and initializes any attached Boot Keyboard/Mouse devices.
    /// Halts the controller and returns `None` cleanly if no Boot HID endpoints were found.
    pub(crate) fn probe(&self, screen_width: u32, screen_height: u32) -> Option<X86UsbHidInput> {
        let xhci_dev = enable_bus0_device(
            self.topology,
            self.phys_offset,
            PciEcamScanner::find_xhci_controller,
        )?;
        let dma = HardwareXhciDmaPool::allocate(self.boot_info, self.phys_offset)?;
        let mmio = BoundedMmio::new(
            HardwareMmioBus::with_phys_offset(xhci_dev.bar0_phys(), self.phys_offset),
            XHCI_MMIO_SPAN,
        );
        let clock = hardware_nano_clock(self.topology, self.phys_offset);
        let mut driver = XhciHidDriver::probe_and_init(
            mmio,
            dma,
            clock,
            HidLayout::EnUs,
            screen_width,
            screen_height,
        )
        .ok()?;
        if driver.active_endpoints() == 0 {
            driver.halt();
            return None;
        }
        Some(X86UsbHidInput::new(driver))
    }
}
