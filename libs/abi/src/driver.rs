#![forbid(unsafe_code)]

use crate::arch::MappedMmio;
use crate::channel::IpcError;
use crate::envelope::PAGE_SIZE;
use crate::gate::SyscallGate;
use crate::handle::{DmaHandle, ExclusivePage, IrqHandle, MmioHandle};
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

/// Safe user-space portal submitting and completing central SoC DMA transfers authorized by a [`DmaHandle`].
pub struct SocDmaPortal<'a, G> {
    handle: DmaHandle,
    gate: &'a mut G,
}

impl<'a, G> SocDmaPortal<'a, G> {
    /// Primary code-free constructor binding `handle` and `gate`.
    #[must_use]
    pub const fn new(handle: DmaHandle, gate: &'a mut G) -> Self {
        Self { handle, gate }
    }
}

impl<G: SyscallGate> SocDmaPortal<'_, G> {
    /// Submits a validated SoC DMA transfer for `page` (`[offset..offset + len)`), returning the
    /// verified physical start address programmed by the kernel.
    pub fn submit(
        &mut self,
        page: &ExclusivePage,
        offset: u16,
        len: u16,
        direction_abi: u8,
        peripheral_addr: u64,
    ) -> Result<u64, IpcError> {
        if len == 0
            || !offset.is_multiple_of(64)
            || usize::from(offset) + usize::from(len) > PAGE_SIZE
        {
            return Err(IpcError::TransferRejected);
        }
        let packed_range_dir =
            u64::from(offset) | (u64::from(len) << 16) | (u64::from(direction_abi) << 32);
        let outbound = WireFrame::request(
            IpcVerb::DmaSubmit,
            self.handle.slot(),
            [
                u64::from(page.slot().index()),
                packed_range_dir,
                peripheral_addr,
                0,
                0,
                0,
            ],
            CapTransfer::None,
        );
        let reply = self.gate.invoke(outbound);
        IpcError::check_status(reply.status())?;
        Ok(reply.words()[0])
    }

    /// Marks the SoC DMA transfer on `page` complete so the kernel unpins its physical frame.
    pub fn complete(&mut self, page: &ExclusivePage) -> Result<(), IpcError> {
        let outbound = WireFrame::request(
            IpcVerb::DmaComplete,
            self.handle.slot(),
            [u64::from(page.slot().index()), 0, 0, 0, 0, 0],
            CapTransfer::None,
        );
        let reply = self.gate.invoke(outbound);
        IpcError::check_status(reply.status())
    }
}

/// Safe user-space portal mapping and unmapping owned `ExclusivePage`s inside a hardware IOMMU/SMMU stream.
pub struct IommuPortal<'a, G> {
    handle: DmaHandle,
    gate: &'a mut G,
}

impl<'a, G> IommuPortal<'a, G> {
    /// Primary code-free constructor binding `handle` and `gate`.
    #[must_use]
    pub const fn new(handle: DmaHandle, gate: &'a mut G) -> Self {
        Self { handle, gate }
    }
}

impl<G: SyscallGate> IommuPortal<'_, G> {
    /// Maps `page` into this stream's IOMMU table at 4 KiB-aligned `iova` with `access_abi`.
    pub fn map_page(
        &mut self,
        page: &ExclusivePage,
        iova: u64,
        access_abi: u8,
    ) -> Result<u64, IpcError> {
        if iova == 0 || (iova & (PAGE_SIZE as u64 - 1)) != 0 {
            return Err(IpcError::TransferRejected);
        }
        let outbound = WireFrame::request(
            IpcVerb::IommuMap,
            self.handle.slot(),
            [
                u64::from(page.slot().index()),
                iova,
                u64::from(access_abi),
                0,
                0,
                0,
            ],
            CapTransfer::None,
        );
        let reply = self.gate.invoke(outbound);
        IpcError::check_status(reply.status())?;
        Ok(reply.words()[0])
    }

    /// Unmaps `iova` from this stream's IOMMU table, flushing its IOTLB and unpinning `page`.
    pub fn unmap_page(&mut self, page: &ExclusivePage, iova: u64) -> Result<(), IpcError> {
        if iova == 0 || (iova & (PAGE_SIZE as u64 - 1)) != 0 {
            return Err(IpcError::TransferRejected);
        }
        let outbound = WireFrame::request(
            IpcVerb::IommuUnmap,
            self.handle.slot(),
            [u64::from(page.slot().index()), iova, 0, 0, 0, 0],
            CapTransfer::None,
        );
        let reply = self.gate.invoke(outbound);
        IpcError::check_status(reply.status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::FakeGate;
    use crate::wire::IpcStatus;

    #[test]
    fn mmio_and_irq_portals_encode_driver_verbs_and_map_statuses() {
        let mut gate = FakeGate::<4>::scripted(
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

    #[test]
    fn soc_dma_and_iommu_portals_encode_dma_verbs_and_reject_invalid_ranges() {
        let mut gate = FakeGate::<4>::scripted(
            [
                WireFrame::delivery([0x7400_0040, 0, 0, 0, 0, 0], CapTransfer::None),
                WireFrame::delivery([0; 6], CapTransfer::None),
                WireFrame::delivery([0x0010_0000, 0, 0, 0, 0, 0], CapTransfer::None),
                WireFrame::delivery([0; 6], CapTransfer::None),
            ],
            4,
        );

        let dma_handle = DmaHandle::new(crate::wire::CapSlot::new(6));
        let page = ExclusivePage::from_index(2);

        // Unaligned offset and zero length rejected before syscall:
        assert_eq!(
            SocDmaPortal::new(dma_handle, &mut gate).submit(&page, 1, 64, 1, 0x3f20_1000),
            Err(IpcError::TransferRejected)
        );
        assert_eq!(
            SocDmaPortal::new(dma_handle, &mut gate).submit(&page, 0, 0, 1, 0x3f20_1000),
            Err(IpcError::TransferRejected)
        );
        assert_eq!(
            SocDmaPortal::new(dma_handle, &mut gate).submit(&page, 64, 512, 1, 0x3f20_1000),
            Ok(0x7400_0040)
        );
        assert_eq!(
            SocDmaPortal::new(dma_handle, &mut gate).complete(&page),
            Ok(())
        );

        // Null and misaligned IOVA rejected before syscall:
        assert_eq!(
            IommuPortal::new(dma_handle, &mut gate).map_page(&page, 0, 3),
            Err(IpcError::TransferRejected)
        );
        assert_eq!(
            IommuPortal::new(dma_handle, &mut gate).map_page(&page, 0x1004, 3),
            Err(IpcError::TransferRejected)
        );
        assert_eq!(
            IommuPortal::new(dma_handle, &mut gate).map_page(&page, 0x0010_0000, 3),
            Ok(0x0010_0000)
        );
        assert_eq!(
            IommuPortal::new(dma_handle, &mut gate).unmap_page(&page, 0x0010_0000),
            Ok(())
        );

        assert_eq!(gate.recorded(0).unwrap().verb(), IpcVerb::DmaSubmit);
        assert_eq!(gate.recorded(1).unwrap().verb(), IpcVerb::DmaComplete);
        assert_eq!(gate.recorded(2).unwrap().verb(), IpcVerb::IommuMap);
        assert_eq!(gate.recorded(3).unwrap().verb(), IpcVerb::IommuUnmap);
    }
}
