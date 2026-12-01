#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

use core::cell::UnsafeCell;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};

use badger_abi::{
    Aarch64Gate, CapSlot, CapTransfer, Channel, ChannelHandle, IpcError, IpcMessage, IpcVerb,
    IrqHandle, MappedMmio, MmioHandle, MmioPortal, SafeGate, SyscallGate, WireFrame, PAGE_SIZE,
};
use badger_dma::CoherentCache;
use badger_virtio::{
    reg, BlockDevice, IdentityTranslator, MmioRegisterBus, SectorId, VirtioBlkMemory,
    VirtioBlockDriver, VirtioMmioTransport, SECTOR_SIZE,
};

const OP_BLK_INFO: u64 = 0x0004_0001;
const OP_BLK_READ_HEAD: u64 = 0x0004_0002;
const OP_BLK_WRITE_HEAD: u64 = 0x0004_0003;
const OP_BLK_FLUSH: u64 = 0x0004_0004;
const OP_BLK_REPLY_OK: u64 = 0x0004_8000;
const OP_BLK_REPLY_ERR: u64 = 0x0004_8001;
const DRIVER_DONE_TAG: u64 = 0x0000_cafe_0004;
const DRIVER_PANIC_TAG: u64 = 0x0000_dead_0004;

/// Single-owner static DMA arena in `.bss` avoiding EL0 stack overflow for 4 KiB-aligned rings.
struct OnceDmaMemory<T> {
    taken: AtomicBool,
    cell: UnsafeCell<T>,
}

// SAFETY: `OnceDmaMemory::take` enforces exclusive single-borrow access via atomic `swap`.
unsafe impl<T> Sync for OnceDmaMemory<T> {}

impl<T> OnceDmaMemory<T> {
    const fn new(value: T) -> Self {
        Self {
            taken: AtomicBool::new(false),
            cell: UnsafeCell::new(value),
        }
    }

    #[allow(clippy::mut_from_ref)]
    fn take(&self) -> &'static mut T
    where
        T: 'static,
    {
        assert!(
            !self.taken.swap(true, Ordering::AcqRel),
            "OnceDmaMemory already borrowed"
        );
        // SAFETY: Atomic `swap` guarantees this static cell is mutably borrowed at most once.
        unsafe { &mut *self.cell.get() }
    }
}

static BLK_DMA_MEMORY: OnceDmaMemory<VirtioBlkMemory> = OnceDmaMemory::new(VirtioBlkMemory::new());

/// Unpacked `EL0` VirtIO-Blk driver bootstrap descriptor passed in `x0`.
#[derive(Clone, Copy)]
struct DriverDescriptor {
    channel: ChannelHandle,
    mmio: MmioHandle,
    _irq: IrqHandle,
    mmio_vpage: usize,
    slot_offset: usize,
}

impl DriverDescriptor {
    const fn decode(raw: u64) -> Self {
        let channel_idx = (raw & 0x0fff) as u16;
        let mmio_idx = ((raw >> 12) & 0x0fff) as u16;
        let irq_idx = ((raw >> 24) & 0x0fff) as u16;
        let slot_index = ((raw >> 36) & 0x7) as usize;
        let mmio_vpage = ((raw >> 39) as usize) << 12;
        Self {
            channel: ChannelHandle::from_index(channel_idx),
            mmio: MmioHandle::from_index(mmio_idx),
            _irq: IrqHandle::from_index(irq_idx),
            mmio_vpage,
            slot_offset: slot_index * 0x200,
        }
    }
}

/// Thin hardware adapter implementing [`MmioRegisterBus`] over an EL0 `MmioCap`-mapped frame.
struct MappedVirtioBus {
    mmio: MappedMmio,
    slot_offset: usize,
}

impl MappedVirtioBus {
    const fn new(mmio: MappedMmio, slot_offset: usize) -> Self {
        Self { mmio, slot_offset }
    }
}

const VIRTIO_MMIO_SLOT_BYTES: usize = 0x200;

impl MmioRegisterBus for MappedVirtioBus {
    fn read_u32(&self, offset: usize) -> u32 {
        assert!(
            offset.saturating_add(4) <= VIRTIO_MMIO_SLOT_BYTES,
            "VirtIO-Blk MMIO read escaped 512-byte slot boundary"
        );
        // SAFETY: `self.mmio` is mapped from this driver's `MmioCap` (4 KiB aperture);
        // `offset + 4 <= 0x200` confines access strictly to this device's 512-byte VirtIO slot.
        unsafe { self.mmio.read_u32(self.slot_offset + offset) }
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        assert!(
            offset.saturating_add(4) <= VIRTIO_MMIO_SLOT_BYTES,
            "VirtIO-Blk MMIO write escaped 512-byte slot boundary"
        );
        // SAFETY: `self.mmio` is mapped from this driver's `MmioCap`; slot-bounded 32-bit write.
        unsafe { self.mmio.write_u32(self.slot_offset + offset, value) }
    }

    fn read_config_u8(&self, config_offset: usize) -> u8 {
        let aligned = (reg::CONFIG_BASE + config_offset) & !3;
        let shift = ((reg::CONFIG_BASE + config_offset) & 3) * 8;
        ((self.read_u32(aligned) >> shift) & 0xff) as u8
    }

    fn read_config_u32(&self, config_offset: usize) -> u32 {
        self.read_u32(reg::CONFIG_BASE + config_offset)
    }
}

/// Isolated `EL0` VirtIO Block driver service confined to `MmioCap`, `IrqCap`, and `ChannelCap`.
struct VirtioBlkService<G> {
    desc: DriverDescriptor,
    gate: G,
}

impl<G: SyscallGate> VirtioBlkService<G> {
    const fn new(desc: DriverDescriptor, gate: G) -> Self {
        Self { desc, gate }
    }

    fn run(mut self) -> ! {
        let mapped_mmio = MmioPortal::new(self.desc.mmio, &mut self.gate)
            .map_page(0, self.desc.mmio_vpage)
            .expect("virtio-blk failed to map MmioCap frame 0");

        // Verify MmioCap aperture confinement: out-of-bounds frame offset must fail.
        let oob = MmioPortal::new(self.desc.mmio, &mut self.gate)
            .map_page(1, self.desc.mmio_vpage + PAGE_SIZE);
        assert!(
            matches!(oob, Err(IpcError::InvalidCapability)),
            "out-of-bounds MmioCap frame was not rejected"
        );

        let transport =
            VirtioMmioTransport::new(MappedVirtioBus::new(mapped_mmio, self.desc.slot_offset));
        let mut blk = VirtioBlockDriver::initialize(
            transport,
            BLK_DMA_MEMORY.take(),
            CoherentCache::new(),
            IdentityTranslator::new(),
        )
        .expect("virtio-blk initialization failed");

        let mut ops_served: u64 = 0;
        let mut sector_buf = [0_u8; SECTOR_SIZE];

        loop {
            let msg = match Channel::new(self.desc.channel, &mut self.gate).receive() {
                Ok(msg) => msg,
                Err(IpcError::EndpointClosed) => break,
                Err(_) => panic!("virtio-blk IPC receive failed"),
            };

            let w = msg.words();
            let reply = match w[0] {
                OP_BLK_INFO => IpcMessage::words_only([
                    OP_BLK_REPLY_OK,
                    blk.sector_count(),
                    u64::from(blk.is_read_only()),
                    u64::from(blk.supports_flush()),
                    0,
                    0,
                ]),
                OP_BLK_READ_HEAD => match blk.read_sector(SectorId::new(w[1]), &mut sector_buf) {
                    Ok(()) => {
                        let first_word = u64::from_le_bytes([
                            sector_buf[0],
                            sector_buf[1],
                            sector_buf[2],
                            sector_buf[3],
                            sector_buf[4],
                            sector_buf[5],
                            sector_buf[6],
                            sector_buf[7],
                        ]);
                        IpcMessage::words_only([OP_BLK_REPLY_OK, first_word, 0, 0, 0, 0])
                    }
                    Err(_) => IpcMessage::words_only([OP_BLK_REPLY_ERR, 0, 0, 0, 0, 0]),
                },
                OP_BLK_WRITE_HEAD => {
                    sector_buf.fill(0);
                    sector_buf[..8].copy_from_slice(&w[2].to_le_bytes());
                    match blk.write_sector(SectorId::new(w[1]), &sector_buf) {
                        Ok(()) => IpcMessage::words_only([OP_BLK_REPLY_OK, 0, 0, 0, 0, 0]),
                        Err(_) => IpcMessage::words_only([OP_BLK_REPLY_ERR, 0, 0, 0, 0, 0]),
                    }
                }
                OP_BLK_FLUSH => match blk.flush() {
                    Ok(()) => IpcMessage::words_only([OP_BLK_REPLY_OK, 0, 0, 0, 0, 0]),
                    Err(_) => IpcMessage::words_only([OP_BLK_REPLY_ERR, 0, 0, 0, 0, 0]),
                },
                _ => IpcMessage::words_only([OP_BLK_REPLY_ERR, 0, 0, 0, 0, 0]),
            };

            ops_served = ops_served.saturating_add(1);
            Channel::new(self.desc.channel, &mut self.gate)
                .reply(reply)
                .expect("virtio-blk IPC reply failed");
        }

        let _ = self.gate.invoke(WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [DRIVER_DONE_TAG, ops_served, blk.sector_count(), 0, 0, 0],
            CapTransfer::None,
        ));
        loop {
            core::hint::spin_loop();
        }
    }
}

#[no_mangle]
pub extern "C" fn _start(arg0: u64) -> ! {
    let desc = DriverDescriptor::decode(arg0);
    let gate = SafeGate::new(Aarch64Gate::new());
    VirtioBlkService::new(desc, gate).run()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    let mut gate = Aarch64Gate::new();
    let _ = gate.invoke(WireFrame::request(
        IpcVerb::Raw,
        CapSlot::new(0),
        [DRIVER_PANIC_TAG, 0, 0, 0, 0, 0],
        CapTransfer::None,
    ));
    loop {
        core::hint::spin_loop();
    }
}
