//! RISC-V QEMU `virt` board discovery over `badger-core`'s Flattened DeviceTree parser.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use core::fmt;

use badger_core::fdt::{
    BoardInventory, DeviceKind, DeviceTree, FdtDeviceTree, FdtFault, PhysicalSpan,
};
use badger_core::IrqLine;

/// Default QEMU RISC-V `virt` NS16550A UART physical address (`0x1000_0000`).
pub const VIRT_UART_PHYS: u64 = 0x1000_0000;
/// Default QEMU RISC-V `virt` PLIC physical address (`0x0c00_0000`).
pub const VIRT_PLIC_PHYS: u64 = 0x0c00_0000;
/// Default QEMU RISC-V `virt` CLINT physical address (`0x0200_0000`).
pub const VIRT_CLINT_PHYS: u64 = 0x0200_0000;
/// Default QEMU RISC-V `virt` UART PLIC IRQ line (`10`).
pub const VIRT_UART_IRQ: IrqLine = IrqLine::new(10);

/// Typed failure during RISC-V `virt` Devicetree board discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardDiscoveryFault {
    /// Underlying FDT blob validation failed.
    Fdt(FdtFault),
    /// Required NS16550A UART node missing from FDT.
    MissingUart,
    /// Required PLIC interrupt controller node missing from FDT.
    MissingPlic,
}

impl fmt::Display for BoardDiscoveryFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fdt(err) => write!(f, "fdt parse error: {err}"),
            Self::MissingUart => f.write_str("ns16550a uart missing from riscv64 fdt"),
            Self::MissingPlic => f.write_str("riscv plic missing from riscv64 fdt"),
        }
    }
}

/// Discovered RISC-V QEMU `virt` hardware topology extracted from the OpenSBI boot FDT.
#[derive(Clone, Debug)]
pub struct RiscvVirtBoard {
    inventory: BoardInventory,
    uart_mmio: PhysicalSpan,
    uart_irq: IrqLine,
    plic_mmio: PhysicalSpan,
    clint_mmio: Option<PhysicalSpan>,
}

impl RiscvVirtBoard {
    /// Parses a raw Flattened DeviceTree byte slice into a validated [`RiscvVirtBoard`].
    pub fn from_fdt(dtb_bytes: &[u8]) -> Result<Self, BoardDiscoveryFault> {
        let inventory = FdtDeviceTree::new(dtb_bytes)
            .discover()
            .map_err(BoardDiscoveryFault::Fdt)?;
        Self::from_inventory(inventory)
    }

    /// Extracts RISC-V `virt` peripherals from an already-parsed [`BoardInventory`].
    pub fn from_inventory(inventory: BoardInventory) -> Result<Self, BoardDiscoveryFault> {
        let uart = inventory
            .first_device(DeviceKind::Ns16550Uart)
            .ok_or(BoardDiscoveryFault::MissingUart)?;
        let uart_mmio = uart.mmio().ok_or(BoardDiscoveryFault::MissingUart)?;
        let uart_irq = uart.irq().unwrap_or(VIRT_UART_IRQ);

        let plic = inventory
            .first_device(DeviceKind::RiscvPlic)
            .ok_or(BoardDiscoveryFault::MissingPlic)?;
        let plic_mmio = plic.mmio().ok_or(BoardDiscoveryFault::MissingPlic)?;

        let clint_mmio = inventory
            .first_device(DeviceKind::RiscvClint)
            .and_then(|dev| dev.mmio());

        Ok(Self {
            inventory,
            uart_mmio,
            uart_irq,
            plic_mmio,
            clint_mmio,
        })
    }

    /// Returns the full architecture-independent [`BoardInventory`].
    #[must_use]
    pub const fn inventory(&self) -> &BoardInventory {
        &self.inventory
    }

    /// Physical MMIO span of the NS16550A console UART.
    #[must_use]
    pub const fn uart_mmio(&self) -> PhysicalSpan {
        self.uart_mmio
    }

    /// PLIC IRQ line assigned to the NS16550A console UART.
    #[must_use]
    pub const fn uart_irq(&self) -> IrqLine {
        self.uart_irq
    }

    /// Physical MMIO span of the RISC-V PLIC interrupt controller.
    #[must_use]
    pub const fn plic_mmio(&self) -> PhysicalSpan {
        self.plic_mmio
    }

    /// Optional physical MMIO span of the RISC-V CLINT.
    #[must_use]
    pub const fn clint_mmio(&self) -> Option<PhysicalSpan> {
        self.clint_mmio
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use badger_core::fdt::{BoardLabel, PeripheralEntry, PeripheralList, SpanList};

    fn make_inventory(peripherals: PeripheralList<8>) -> BoardInventory {
        let mut ram = SpanList::new();
        ram.push(PhysicalSpan::new(0x8000_0000, 0x0800_0000).unwrap())
            .unwrap();
        BoardInventory::new(
            BoardLabel::from_str_truncating("riscv-virtio,qemu"),
            2,
            ram,
            SpanList::new(),
            peripherals,
        )
    }

    #[test]
    fn riscv_virt_board_extracts_uart_plic_and_clint_from_inventory() {
        let mut devs = PeripheralList::new();
        devs.record(PeripheralEntry::new(
            DeviceKind::Ns16550Uart,
            PhysicalSpan::new(VIRT_UART_PHYS, 0x100),
            None,
            Some(VIRT_UART_IRQ),
        ))
        .unwrap();
        devs.record(PeripheralEntry::new(
            DeviceKind::RiscvPlic,
            PhysicalSpan::new(VIRT_PLIC_PHYS, 0x0060_0000),
            None,
            None,
        ))
        .unwrap();
        devs.record(PeripheralEntry::new(
            DeviceKind::RiscvClint,
            PhysicalSpan::new(VIRT_CLINT_PHYS, 0x1_0000),
            None,
            None,
        ))
        .unwrap();

        let board = RiscvVirtBoard::from_inventory(make_inventory(devs)).unwrap();
        assert_eq!(board.uart_mmio().base(), VIRT_UART_PHYS);
        assert_eq!(board.uart_irq(), VIRT_UART_IRQ);
        assert_eq!(board.plic_mmio().base(), VIRT_PLIC_PHYS);
        assert_eq!(board.clint_mmio().unwrap().base(), VIRT_CLINT_PHYS);
    }

    #[test]
    fn riscv_virt_board_fails_fast_when_uart_or_plic_missing() {
        assert_eq!(
            RiscvVirtBoard::from_inventory(make_inventory(PeripheralList::new())).unwrap_err(),
            BoardDiscoveryFault::MissingUart
        );

        let mut uart_only = PeripheralList::new();
        uart_only
            .record(PeripheralEntry::new(
                DeviceKind::Ns16550Uart,
                PhysicalSpan::new(VIRT_UART_PHYS, 0x100),
                None,
                Some(VIRT_UART_IRQ),
            ))
            .unwrap();
        assert_eq!(
            RiscvVirtBoard::from_inventory(make_inventory(uart_only)).unwrap_err(),
            BoardDiscoveryFault::MissingPlic
        );
    }
}
