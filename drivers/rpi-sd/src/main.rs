#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

use core::panic::PanicInfo;

use badger_abi::{
    Aarch64Gate, CapSlot, CapTransfer, Channel, ChannelHandle, IpcError, IpcMessage, IpcVerb,
    IrqHandle, MappedMmio, MmioHandle, MmioPortal, SafeGate, SyscallGate, WireFrame,
};
use badger_rpi::{
    BcmEmmcDriver, BoundedMmioBus, RpiMmioBus, SafeSd, SdBlockDevice, SD_SECTOR_BYTES,
};

const OP_SD_INFO: u64 = 0x0005_0001;
const OP_SD_READ_HEAD: u64 = 0x0005_0002;
const OP_SD_WRITE_HEAD: u64 = 0x0005_0003;
const OP_SD_FLUSH: u64 = 0x0005_0004;
const OP_SD_REPLY_OK: u64 = 0x0005_8000;
const OP_SD_REPLY_ERR: u64 = 0x0005_8001;
const DRIVER_DONE_TAG: u64 = 0x0000_cafe_0005;
const DRIVER_PANIC_TAG: u64 = 0x0000_dead_0005;

const EMMC_APERTURE_BYTES: usize = 0x100;
const EMMC_POLL_BUDGET: u32 = 100_000;
const DEFAULT_PARTITION_SECTORS: u64 = 2048;

/// Unpacked `EL0` Raspberry Pi SD/EMMC2 driver bootstrap descriptor passed in `x0`.
#[derive(Clone, Copy)]
struct DriverDescriptor {
    channel: ChannelHandle,
    mmio: MmioHandle,
    _irq: IrqHandle,
    mmio_vpage: usize,
}

impl DriverDescriptor {
    const fn decode(raw: u64) -> Self {
        let channel_idx = (raw & 0x0fff) as u16;
        let mmio_idx = ((raw >> 12) & 0x0fff) as u16;
        let irq_idx = ((raw >> 24) & 0x0fff) as u16;
        let mmio_vpage = ((raw >> 36) as usize) << 12;
        Self {
            channel: ChannelHandle::from_index(channel_idx),
            mmio: MmioHandle::from_index(mmio_idx),
            _irq: IrqHandle::from_index(irq_idx),
            mmio_vpage,
        }
    }
}

/// Thin hardware adapter implementing [`RpiMmioBus`] over an EL0 `MmioCap`-mapped EMMC2 frame.
struct MappedRpiBus {
    mmio: MappedMmio,
}

impl MappedRpiBus {
    const fn new(mmio: MappedMmio) -> Self {
        Self { mmio }
    }
}

impl RpiMmioBus for MappedRpiBus {
    fn read_u32(&self, offset: usize) -> u32 {
        assert!(
            offset.saturating_add(4) <= EMMC_APERTURE_BYTES,
            "RPi SD MMIO read escaped EMMC2 aperture"
        );
        // SAFETY: `self.mmio` is mapped from this driver's `MmioCap` (4 KiB aperture);
        // `offset + 4 <= 0x100` confines access strictly to the EMMC2 register window.
        unsafe { self.mmio.read_u32(offset) }
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        assert!(
            offset.saturating_add(4) <= EMMC_APERTURE_BYTES,
            "RPi SD MMIO write escaped EMMC2 aperture"
        );
        // SAFETY: `self.mmio` is mapped from this driver's `MmioCap`; aperture-bounded write.
        unsafe { self.mmio.write_u32(offset, value) }
    }

    fn aperture_bytes(&self) -> usize {
        EMMC_APERTURE_BYTES
    }
}

/// Isolated `EL0` Raspberry Pi SD/EMMC2 block service loop confined by `MmioCap` & `ChannelCap`.
struct RpiSdService<G> {
    desc: DriverDescriptor,
    gate: G,
}

impl<G: SyscallGate> RpiSdService<G> {
    const fn new(desc: DriverDescriptor, gate: G) -> Self {
        Self { desc, gate }
    }

    fn run(mut self) -> ! {
        let mapped = MmioPortal::new(self.desc.mmio, &mut self.gate)
            .map_page(0, self.desc.mmio_vpage)
            .expect("EMMC2 MmioCap map failed");
        let bus = BoundedMmioBus::new(MappedRpiBus::new(mapped), EMMC_APERTURE_BYTES);
        let emmc = BcmEmmcDriver::init(bus, DEFAULT_PARTITION_SECTORS, EMMC_POLL_BUDGET)
            .expect("Raspberry Pi SD/EMMC2 init failed");
        let mut sd = SafeSd::new(emmc, 0, DEFAULT_PARTITION_SECTORS);

        let mut ops_served: u64 = 0;
        let mut sector_buf = [0_u8; SD_SECTOR_BYTES];

        loop {
            let msg = match Channel::new(self.desc.channel, &mut self.gate).receive() {
                Ok(msg) => msg,
                Err(IpcError::EndpointClosed) => break,
                Err(_) => panic!("rpi-sd IPC receive failed"),
            };

            let w = msg.words();
            let reply = match w[0] {
                OP_SD_INFO => IpcMessage::words_only([
                    OP_SD_REPLY_OK,
                    sd.sector_count(),
                    SD_SECTOR_BYTES as u64,
                    0,
                    0,
                    0,
                ]),
                OP_SD_READ_HEAD => match sd.read_sector(w[1], &mut sector_buf) {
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
                        IpcMessage::words_only([OP_SD_REPLY_OK, first_word, 0, 0, 0, 0])
                    }
                    Err(_) => IpcMessage::words_only([OP_SD_REPLY_ERR, w[1], 0, 0, 0, 0]),
                },
                OP_SD_WRITE_HEAD => {
                    sector_buf.fill(0);
                    sector_buf[..8].copy_from_slice(&w[2].to_le_bytes());
                    match sd.write_sector(w[1], &sector_buf) {
                        Ok(()) => IpcMessage::words_only([OP_SD_REPLY_OK, w[1], 0, 0, 0, 0]),
                        Err(_) => IpcMessage::words_only([OP_SD_REPLY_ERR, w[1], 0, 0, 0, 0]),
                    }
                }
                OP_SD_FLUSH => match sd.flush() {
                    Ok(()) => IpcMessage::words_only([OP_SD_REPLY_OK, 0, 0, 0, 0, 0]),
                    Err(_) => IpcMessage::words_only([OP_SD_REPLY_ERR, 0, 0, 0, 0, 0]),
                },
                _ => IpcMessage::words_only([OP_SD_REPLY_ERR, 0, 0, 0, 0, 0]),
            };

            ops_served = ops_served.saturating_add(1);
            Channel::new(self.desc.channel, &mut self.gate)
                .reply(reply)
                .expect("rpi-sd IPC reply failed");
        }

        let _ = self.gate.invoke(WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [DRIVER_DONE_TAG, ops_served, sd.sector_count(), 0, 0, 0],
            CapTransfer::None,
        ));
        loop {
            core::hint::spin_loop();
        }
    }
}

/// Bare-metal `EL0` entry point for the isolated Raspberry Pi SD/EMMC2 user-space driver.
#[no_mangle]
pub extern "C" fn _start(raw_descriptor: u64) -> ! {
    let desc = DriverDescriptor::decode(raw_descriptor);
    let gate = SafeGate::new(Aarch64Gate::new());
    RpiSdService::new(desc, gate).run()
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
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
