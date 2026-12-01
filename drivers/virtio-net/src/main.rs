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
    reg, IdentityTranslator, MmioRegisterBus, NetCap, NetCapDevice, NetDevice, VirtioMmioTransport,
    VirtioNetDriver, VirtioNetMemory, ETH_MAX_FRAME_LEN,
};

const OP_NET_MAC: u64 = 0x0005_0001;
const OP_NET_TX_INLINE: u64 = 0x0005_0002;
const OP_NET_RX_POLL: u64 = 0x0005_0003;
const OP_NET_REPLY_OK: u64 = 0x0005_8000;
const OP_NET_REPLY_DENIED: u64 = 0x0005_8002;
const OP_NET_REPLY_ERR: u64 = 0x0005_8001;
const DRIVER_DONE_TAG: u64 = 0x0000_cafe_0005;
const DRIVER_PANIC_TAG: u64 = 0x0000_dead_0005;
const MAX_INLINE_FRAME_BYTES: usize = 40;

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

static NET_DMA_MEMORY: OnceDmaMemory<VirtioNetMemory> = OnceDmaMemory::new(VirtioNetMemory::new());

/// Unpacked `EL0` VirtIO-Net driver bootstrap descriptor passed in `x0`.
#[derive(Clone, Copy)]
struct DriverDescriptor {
    channel: ChannelHandle,
    mmio: MmioHandle,
    _irq: IrqHandle,
    net_cap: NetCap,
    slot_offset: usize,
    mmio_vpage: usize,
}

impl DriverDescriptor {
    const fn decode(raw: u64) -> Self {
        let channel_idx = (raw & 0x0fff) as u16;
        let mmio_idx = ((raw >> 12) & 0x0fff) as u16;
        let irq_idx = ((raw >> 24) & 0x0fff) as u16;
        let slot_index = ((raw >> 36) & 0x7) as usize;
        let scope_code = (raw >> 39) & 0x3;
        let net_cap = match scope_code {
            1 => NetCap::lan_only(),
            2 => NetCap::internet_only(),
            _ => NetCap::offline(),
        };
        let mmio_vpage = ((raw >> 41) as usize) << 12;
        Self {
            channel: ChannelHandle::from_index(channel_idx),
            mmio: MmioHandle::from_index(mmio_idx),
            _irq: IrqHandle::from_index(irq_idx),
            net_cap,
            slot_offset: slot_index * 0x200,
            mmio_vpage,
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
            "VirtIO-Net MMIO read escaped 512-byte slot boundary"
        );
        // SAFETY: `self.mmio` is mapped from this driver's `MmioCap`; slot-bounded 32-bit read.
        unsafe { self.mmio.read_u32(self.slot_offset + offset) }
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        assert!(
            offset.saturating_add(4) <= VIRTIO_MMIO_SLOT_BYTES,
            "VirtIO-Net MMIO write escaped 512-byte slot boundary"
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

/// Isolated `EL0` VirtIO Network driver service enforcing 3-tier [`NetCap`] isolation.
struct VirtioNetService<G> {
    desc: DriverDescriptor,
    gate: G,
}

impl<G: SyscallGate> VirtioNetService<G> {
    const fn new(desc: DriverDescriptor, gate: G) -> Self {
        Self { desc, gate }
    }

    fn unpack_inline_frame(words: &[u64; 6], out: &mut [u8; MAX_INLINE_FRAME_BYTES]) -> usize {
        let len = ((words[0] & 0xffff) as usize).min(MAX_INLINE_FRAME_BYTES);
        let mut i = 0;
        while i < len {
            let word = words[1 + (i / 8)];
            out[i] = ((word >> ((i % 8) * 8)) & 0xff) as u8;
            i += 1;
        }
        len
    }

    fn run(mut self) -> ! {
        let mapped_mmio = MmioPortal::new(self.desc.mmio, &mut self.gate)
            .map_page(0, self.desc.mmio_vpage)
            .expect("virtio-net failed to map MmioCap frame 0");

        let oob = MmioPortal::new(self.desc.mmio, &mut self.gate)
            .map_page(1, self.desc.mmio_vpage + PAGE_SIZE);
        assert!(
            matches!(oob, Err(IpcError::InvalidCapability)),
            "out-of-bounds MmioCap frame was not rejected"
        );

        let transport =
            VirtioMmioTransport::new(MappedVirtioBus::new(mapped_mmio, self.desc.slot_offset));
        let raw_nic = VirtioNetDriver::initialize(
            transport,
            NET_DMA_MEMORY.take(),
            CoherentCache::new(),
            IdentityTranslator::new(),
        )
        .expect("virtio-net initialization failed");
        let mut nic = NetCapDevice::new(raw_nic, self.desc.net_cap);

        let mut inline_tx = [0_u8; MAX_INLINE_FRAME_BYTES];
        let mut rx_buf = [0_u8; ETH_MAX_FRAME_LEN];

        loop {
            let msg = match Channel::new(self.desc.channel, &mut self.gate).receive() {
                Ok(msg) => msg,
                Err(IpcError::EndpointClosed) => break,
                Err(_) => panic!("virtio-net IPC receive failed"),
            };

            let w = msg.words();
            let opcode = w[0] >> 32;
            let reply = match opcode {
                OP_NET_MAC => {
                    let m = nic.mac_address().octets();
                    let packed = u64::from(m[0])
                        | (u64::from(m[1]) << 8)
                        | (u64::from(m[2]) << 16)
                        | (u64::from(m[3]) << 24)
                        | (u64::from(m[4]) << 32)
                        | (u64::from(m[5]) << 40);
                    IpcMessage::words_only([OP_NET_REPLY_OK, packed, 0, 0, 0, 0])
                }
                OP_NET_TX_INLINE => {
                    let len = Self::unpack_inline_frame(w, &mut inline_tx);
                    match nic.transmit(&inline_tx[..len]) {
                        Ok(()) => IpcMessage::words_only([OP_NET_REPLY_OK, len as u64, 0, 0, 0, 0]),
                        Err(badger_virtio::NetFault::PolicyDenied(_)) => IpcMessage::words_only([
                            OP_NET_REPLY_DENIED,
                            nic.tx_denied(),
                            0,
                            0,
                            0,
                            0,
                        ]),
                        Err(_) => IpcMessage::words_only([OP_NET_REPLY_ERR, 0, 0, 0, 0, 0]),
                    }
                }
                OP_NET_RX_POLL => match nic.receive(&mut rx_buf) {
                    Ok(Some(len)) => {
                        IpcMessage::words_only([OP_NET_REPLY_OK, len as u64, 0, 0, 0, 0])
                    }
                    Ok(None) => {
                        IpcMessage::words_only([OP_NET_REPLY_OK, 0, nic.rx_dropped(), 0, 0, 0])
                    }
                    Err(_) => IpcMessage::words_only([OP_NET_REPLY_ERR, 0, 0, 0, 0, 0]),
                },
                _ => IpcMessage::words_only([OP_NET_REPLY_ERR, 0, 0, 0, 0, 0]),
            };

            Channel::new(self.desc.channel, &mut self.gate)
                .reply(reply)
                .expect("virtio-net IPC reply failed");
        }

        let _ = self.gate.invoke(WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [DRIVER_DONE_TAG, nic.tx_denied(), nic.rx_dropped(), 0, 0, 0],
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
    VirtioNetService::new(desc, gate).run()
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
