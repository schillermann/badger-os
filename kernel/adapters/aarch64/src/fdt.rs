use core::sync::atomic::{AtomicUsize, Ordering};

#[cfg(feature = "profile-desktop")]
use badger_core::PsciConduit;
use badger_core::{
    BoardInventory, Console, DeviceKind, DeviceTree, FdtFault, FdtHeader, IrqLine, PhysicalSpan,
    SafeDeviceTree, Scribe, TaggedConsole,
};

use crate::mmio::MmioRegion;

const KERNEL_VA_OFFSET: u64 = 0xffff_0000_0000_0000;
const BOOT_RAM_WINDOW_BASE: u64 = 0x4000_0000;
const BOOT_RAM_WINDOW_END: u64 = 0x8000_0000;
const QEMU_VIRT_DEFAULT_DTB_PHYS: u64 = 0x4000_0000;
const FDT_HEADER_BYTES: usize = 40;
const MAX_FDT_BYTES: usize = 2 * 1024 * 1024;
const MIN_BOARD_RAM_BYTES: u64 = 16 * 1024 * 1024;

const FALLBACK_UART_BASE: usize = (KERNEL_VA_OFFSET as usize) + 0x0900_0000;
const FALLBACK_UART_SIZE: usize = 0x1000;

static PANIC_UART_BASE: AtomicUsize = AtomicUsize::new(FALLBACK_UART_BASE);
static PANIC_UART_SIZE: AtomicUsize = AtomicUsize::new(FALLBACK_UART_SIZE);

/// Process-wide panic-console aperture updated once FDT discovers the board's live PL011 UART.
#[derive(Clone, Copy)]
pub struct PanicUartSlot;

impl PanicUartSlot {
    /// Code-free constructor for the panic UART slot handle.
    pub const fn new() -> Self {
        Self
    }

    /// Records the higher-half aperture corresponding to physical `span`.
    pub fn record_phys(self, span: PhysicalSpan) {
        PANIC_UART_BASE.store((KERNEL_VA_OFFSET + span.base()) as usize, Ordering::Release);
        PANIC_UART_SIZE.store(span.size() as usize, Ordering::Release);
    }

    /// Returns the discovered UART aperture (or early fallback if panic occurred before FDT).
    #[must_use]
    pub fn current(self) -> MmioRegion {
        MmioRegion::new(
            PANIC_UART_BASE.load(Ordering::Acquire),
            PANIC_UART_SIZE.load(Ordering::Acquire),
        )
    }
}

/// Discovered PL011 UART physical aperture and GIC SPI line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UartDevice {
    mmio: PhysicalSpan,
    irq: IrqLine,
}

impl UartDevice {
    const fn new(mmio: PhysicalSpan, irq: IrqLine) -> Self {
        Self { mmio, irq }
    }

    /// Physical MMIO register span.
    #[must_use]
    pub const fn phys(self) -> PhysicalSpan {
        self.mmio
    }

    /// Higher-half `TTBR1_EL1` [`MmioRegion`] for early kernel serial output.
    #[must_use]
    pub const fn higher_half(self) -> MmioRegion {
        MmioRegion::new(
            (KERNEL_VA_OFFSET + self.mmio.base()) as usize,
            self.mmio.size() as usize,
        )
    }

    /// Discovered GIC SPI interrupt line.
    #[must_use]
    pub const fn irq(self) -> IrqLine {
        self.irq
    }
}

/// Discovered ARM GICv2 Distributor (`GICD`) and CPU Interface (`GICC`) physical apertures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GicV2Device {
    dist: PhysicalSpan,
    cpu_if: PhysicalSpan,
}

impl GicV2Device {
    const fn new(dist: PhysicalSpan, cpu_if: PhysicalSpan) -> Self {
        Self { dist, cpu_if }
    }

    /// Higher-half `TTBR1_EL1` [`MmioRegion`] for `GICD`.
    #[must_use]
    pub const fn dist_region(self) -> MmioRegion {
        MmioRegion::new(
            (KERNEL_VA_OFFSET + self.dist.base()) as usize,
            self.dist.size() as usize,
        )
    }

    /// Higher-half `TTBR1_EL1` [`MmioRegion`] for `GICC`.
    #[must_use]
    pub const fn cpu_if_region(self) -> MmioRegion {
        MmioRegion::new(
            (KERNEL_VA_OFFSET + self.cpu_if.base()) as usize,
            self.cpu_if.size() as usize,
        )
    }
}

/// Discovered VirtIO MMIO transport bus spanning `slots` uniform registers from FDT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtioBusDevice {
    mmio: PhysicalSpan,
    slots: usize,
    irq_base: Option<IrqLine>,
}

impl VirtioBusDevice {
    const fn new(mmio: PhysicalSpan, slots: usize, irq_base: Option<IrqLine>) -> Self {
        Self {
            mmio,
            slots,
            irq_base,
        }
    }

    /// Higher-half `TTBR1_EL1` [`MmioRegion`] covering all discovered VirtIO MMIO pages.
    #[must_use]
    pub const fn higher_half(self) -> MmioRegion {
        let aligned_size = ((self.mmio.size() as usize) + 4095) & !4095;
        MmioRegion::new((KERNEL_VA_OFFSET + self.mmio.base()) as usize, aligned_size)
    }

    /// Number of discovered VirtIO MMIO slots.
    #[must_use]
    pub const fn slot_count(self) -> usize {
        self.slots
    }

    /// Higher-half [`MmioRegion`] for the single VirtIO MMIO slot at `index`.
    #[must_use]
    pub fn slot_region(self, index: usize) -> MmioRegion {
        assert!(index < self.slots, "VirtIO MMIO slot index out of bounds");
        let stride = (self.mmio.size() as usize) / self.slots;
        let base = (KERNEL_VA_OFFSET + self.mmio.base()) as usize + index * stride;
        MmioRegion::new(base, stride)
    }

    /// Discovered GIC SPI [`IrqLine`] for the VirtIO MMIO slot at `index`, if advertised by FDT.
    #[cfg(feature = "profile-desktop")]
    #[must_use]
    pub fn slot_irq(self, index: usize) -> Option<IrqLine> {
        assert!(index < self.slots, "VirtIO MMIO slot index out of bounds");
        let base = self.irq_base?.raw();
        let offset = u32::try_from(index).ok()?;
        Some(IrqLine::new(base.checked_add(offset)?))
    }
}

/// Immutable AArch64 board topology resolved dynamically from the boot Flattened DeviceTree.
#[derive(Clone, Copy)]
pub struct Aarch64Board {
    inventory: BoardInventory,
    uart: UartDevice,
    gic: GicV2Device,
    virtio: VirtioBusDevice,
    timer_ppi: IrqLine,
}

impl Aarch64Board {
    const fn new(
        inventory: BoardInventory,
        uart: UartDevice,
        gic: GicV2Device,
        virtio: VirtioBusDevice,
        timer_ppi: IrqLine,
    ) -> Self {
        Self {
            inventory,
            uart,
            gic,
            virtio,
            timer_ppi,
        }
    }

    /// Discovered hardware-blind [`BoardInventory`].
    #[must_use]
    pub const fn inventory(&self) -> &BoardInventory {
        &self.inventory
    }

    /// Discovered PL011 UART descriptor.
    #[must_use]
    pub const fn uart(&self) -> UartDevice {
        self.uart
    }

    /// Discovered GICv2 descriptor.
    #[must_use]
    pub const fn gic(&self) -> GicV2Device {
        self.gic
    }

    /// Discovered VirtIO MMIO bus descriptor.
    #[must_use]
    pub const fn virtio(&self) -> VirtioBusDevice {
        self.virtio
    }

    /// Discovered ARM Generic Timer non-secure physical timer PPI line.
    #[must_use]
    pub const fn timer_ppi(&self) -> IrqLine {
        self.timer_ppi
    }

    /// Discovered ARM PSCI v0.2+ firmware conduit (`hvc` or `smc`), if advertised by FDT.
    #[cfg(feature = "profile-desktop")]
    #[must_use]
    pub const fn psci_conduit(&self) -> Option<PsciConduit> {
        self.inventory.psci_conduit()
    }

    /// Reports the discovered FDT board topology and core peripheral bindings onto `console`.
    pub fn announce(&self, console: &mut dyn Console) {
        let mut tagged = TaggedConsole::new(console, "[FDT  ] ");
        self.inventory.announce(&mut tagged);
        Scribe::new(&mut tagged).inscribe_line(format_args!(
            "Peripherals: UART={} (IRQ {}), GICD={}, GICC={}, Timer=PPI {}",
            self.uart.phys(),
            self.uart.irq().raw(),
            self.gic.dist,
            self.gic.cpu_if,
            self.timer_ppi.raw(),
        ));
    }
}

/// Early-boot Flattened DeviceTree locator reading the DTB through the bootstrap `TTBR1_EL1`
/// linear RAM window (`0x4000_0000 .. 0x8000_0000`) prior to 4-level `W^X` MMU activation.
#[derive(Clone, Copy)]
pub struct BootFdt {
    dtb_phys: u64,
}

impl BootFdt {
    /// Code-free primary constructor binding the physical DTB address passed by `_start`.
    pub const fn new(dtb_phys: u64) -> Self {
        Self { dtb_phys }
    }

    /// Resolves the physical DTB address, falling back to QEMU `virt`'s RAM base when `x0 == 0`.
    const fn resolved_phys(self) -> u64 {
        if self.dtb_phys != 0 {
            self.dtb_phys
        } else {
            QEMU_VIRT_DEFAULT_DTB_PHYS
        }
    }

    /// Parses the boot FDT blob and returns the validated [`Aarch64Board`] topology.
    pub fn discover(self) -> Result<Aarch64Board, FdtFault> {
        let phys = self.resolved_phys();
        if !phys.is_multiple_of(4)
            || phys < BOOT_RAM_WINDOW_BASE
            || phys
                .checked_add(FDT_HEADER_BYTES as u64)
                .is_none_or(|end| end > BOOT_RAM_WINDOW_END)
        {
            return Err(FdtFault::UnalignedBlock);
        }

        let virt_ptr = (KERNEL_VA_OFFSET + phys) as *const u8;
        // SAFETY: `_start` mapped physical `[0x4000_0000 .. 0x8000_0000)` as 1 GiB Normal WBWA
        // at `KERNEL_VA_OFFSET + phys`, and `phys + 40 <= BOOT_RAM_WINDOW_END` was verified above.
        let header_bytes = unsafe { core::slice::from_raw_parts(virt_ptr, FDT_HEADER_BYTES) };
        let header = FdtHeader::parse_prefix(header_bytes)?;
        let total = header.totalsize();
        if total > MAX_FDT_BYTES
            || phys
                .checked_add(total as u64)
                .is_none_or(|end| end > BOOT_RAM_WINDOW_END)
        {
            return Err(FdtFault::Truncated);
        }

        // SAFETY: `total <= MAX_FDT_BYTES` and `phys + total <= BOOT_RAM_WINDOW_END` lie strictly
        // inside the immutable boot-time DTB region mapped in `TTBR1_EL1` prior to `UnarmedMmu`.
        let blob_bytes = unsafe { core::slice::from_raw_parts(virt_ptr, total) };
        let blob_span = PhysicalSpan::new(phys, total as u64).ok_or(FdtFault::InvalidHeader)?;
        let inventory =
            SafeDeviceTree::new(blob_span, MIN_BOARD_RAM_BYTES, blob_bytes).discover()?;

        let uart_entry = inventory
            .first_device(DeviceKind::Pl011Uart)
            .ok_or(FdtFault::MalformedProperty)?;
        let uart = UartDevice::new(
            uart_entry.mmio().ok_or(FdtFault::MalformedProperty)?,
            uart_entry.irq().ok_or(FdtFault::MalformedProperty)?,
        );

        let gic_entry = inventory
            .first_device(DeviceKind::GicV2)
            .ok_or(FdtFault::MalformedProperty)?;
        let gic = GicV2Device::new(
            gic_entry.mmio().ok_or(FdtFault::MalformedProperty)?,
            gic_entry
                .secondary_mmio()
                .ok_or(FdtFault::MalformedProperty)?,
        );

        let virtio_span = inventory.virtio_span().ok_or(FdtFault::MalformedProperty)?;
        let virtio_slots = usize::from(inventory.peripherals().virtio_total());
        if virtio_slots == 0 || !virtio_span.size().is_multiple_of(virtio_slots as u64) {
            return Err(FdtFault::MalformedProperty);
        }
        let virtio = VirtioBusDevice::new(
            virtio_span,
            virtio_slots,
            inventory.peripherals().virtio_irq_base(),
        );

        let timer_ppi = inventory
            .first_device(DeviceKind::ArmGenericTimer)
            .and_then(|entry| entry.irq())
            .ok_or(FdtFault::MalformedProperty)?;

        PanicUartSlot::new().record_phys(uart.phys());
        Ok(Aarch64Board::new(inventory, uart, gic, virtio, timer_ppi))
    }
}
