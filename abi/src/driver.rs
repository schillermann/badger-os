#![forbid(unsafe_code)]

use crate::arch::MappedMmio;
use crate::channel::IpcError;
use crate::envelope::PAGE_SIZE;
use crate::gate::SyscallGate;
use crate::handle::{IrqHandle, MmioHandle};
use crate::wire::{CapTransfer, IpcVerb, WireFrame};

/// Safe user-space portal mapping 4 KiB peripheral register frames authorized by an [`MmioHandle`].
pub struct MmioPortal<'a, G> {
    handle: MmioHandle,
    gate: &'a mut G,
}

impl<'a, G> MmioPortal<'a, G> {
    /// Primary code-free constructor binding `handle` and `gate`.
    #[must_use]
    pub const fn new(handle: MmioHandle, gate: &'a mut G) -> Self {
        Self { handle, gate }
    }
}

impl<G: SyscallGate> MmioPortal<'_, G> {
    /// Maps the `frame_offset`-th 4 KiB MMIO frame of this peripheral at `target_vpage`
    /// (`DeviceMmio`, non-executable) and returns a bounded [`MappedMmio`] aperture.
    pub fn map_page(
        &mut self,
        frame_offset: usize,
        target_vpage: usize,
    ) -> Result<MappedMmio, IpcError> {
        if target_vpage == 0 || (target_vpage & (PAGE_SIZE - 1)) != 0 {
            return Err(IpcError::TransferRejected);
        }
        let outbound = WireFrame::request(
            IpcVerb::MapMmio,
            self.handle.slot(),
            [frame_offset as u64, target_vpage as u64, 0, 0, 0, 0],
            CapTransfer::None,
        );
        let reply = self.gate.invoke(outbound);
        IpcError::check_status(reply.status())?;
        Ok(MappedMmio::new(target_vpage))
    }
}

/// Safe user-space portal waiting for and acknowledging hardware interrupts bound to an [`IrqHandle`].
pub struct IrqLinePortal<'a, G> {
    handle: IrqHandle,
    gate: &'a mut G,
}

impl<'a, G> IrqLinePortal<'a, G> {
    /// Primary code-free constructor binding `handle` and `gate`.
    #[must_use]
    pub const fn new(handle: IrqHandle, gate: &'a mut G) -> Self {
        Self { handle, gate }
    }
}

impl<G: SyscallGate> IrqLinePortal<'_, G> {
    /// Blocks (or returns immediately if latched) until the bound hardware interrupt fires,
    /// returning the asserted hardware IRQ line number.
    pub fn wait(&mut self) -> Result<u32, IpcError> {
        let outbound = WireFrame::request(
            IpcVerb::IrqWait,
            self.handle.slot(),
            [0; 6],
            CapTransfer::None,
        );
        let reply = self.gate.invoke(outbound);
        IpcError::check_status(reply.status())?;
        Ok(reply.words()[0] as u32)
    }

    /// Signals interrupt servicing completion to the kernel so the hardware IRQ line is re-armed.
    pub fn acknowledge(&mut self) -> Result<(), IpcError> {
        let outbound = WireFrame::request(
            IpcVerb::IrqAck,
            self.handle.slot(),
            [0; 6],
            CapTransfer::None,
        );
        let reply = self.gate.invoke(outbound);
        IpcError::check_status(reply.status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::FkGate;
    use crate::wire::IpcStatus;

    #[test]
    fn mmio_and_irq_portals_encode_driver_verbs_and_map_statuses() {
        let mut gate = FkGate::<4>::scripted(
            [
                WireFrame::delivery([0x0070_0000, 0, 0, 0, 0, 0], CapTransfer::None),
                WireFrame::status_only(IpcStatus::InvalidCapability),
                WireFrame::delivery([33, 0, 0, 0, 0, 0], CapTransfer::None),
                WireFrame::delivery([33, 0, 0, 0, 0, 0], CapTransfer::None),
            ],
            4,
        );

        let mmio_handle = MmioHandle::from_index(4);
        let mapped = MmioPortal::new(mmio_handle, &mut gate)
            .map_page(0, 0x0070_0000)
            .unwrap();
        assert_eq!(mapped.base(), 0x0070_0000);

        assert_eq!(
            MmioPortal::new(mmio_handle, &mut gate).map_page(0, 0x0070_0004),
            Err(IpcError::TransferRejected)
        );
        assert_eq!(
            MmioPortal::new(mmio_handle, &mut gate).map_page(1, 0x0070_1000),
            Err(IpcError::InvalidCapability)
        );

        let irq_handle = IrqHandle::from_index(5);
        let mut irq_portal = IrqLinePortal::new(irq_handle, &mut gate);
        assert_eq!(irq_portal.wait(), Ok(33));
        assert_eq!(irq_portal.acknowledge(), Ok(()));

        assert_eq!(gate.recorded(0).unwrap().verb(), IpcVerb::MapMmio);
        assert_eq!(gate.recorded(0).unwrap().channel().index(), 4);
        assert_eq!(gate.recorded(0).unwrap().words()[0], 0);
        assert_eq!(gate.recorded(0).unwrap().words()[1], 0x0070_0000);
        assert_eq!(gate.recorded(2).unwrap().verb(), IpcVerb::IrqWait);
        assert_eq!(gate.recorded(2).unwrap().channel().index(), 5);
        assert_eq!(gate.recorded(3).unwrap().verb(), IpcVerb::IrqAck);
    }
}
