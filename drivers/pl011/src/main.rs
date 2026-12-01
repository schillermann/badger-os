#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

use core::panic::PanicInfo;

use badger_abi::{
    Aarch64Gate, CapSlot, CapTransfer, Channel, ChannelHandle, IpcError, IpcMessage, IpcVerb,
    IrqHandle, IrqLinePortal, MappedMmio, MmioHandle, MmioPortal, SafeGate, SyscallGate, WireFrame,
    PAGE_SIZE,
};

const UART_DR: usize = 0x00;
const UART_FR: usize = 0x18;
const UART_IMSC: usize = 0x38;
const UART_MIS: usize = 0x40;
const UART_ICR: usize = 0x44;

const UART_FR_TXFF: u32 = 1 << 5;
const UART_INT_TX: u32 = 1 << 5;
const UART_ICR_ALL: u32 = 0x7ff;

const EXPECTED_PL011_IRQ: u32 = 33;
const OP_UART_WRITE: u64 = 0x0003_0000;
const OP_UART_WRITE_REPLY: u64 = 0x0003_0001;
const DRIVER_DONE_TAG: u64 = 0x0000_cafe_0003;
const DRIVER_PANIC_TAG: u64 = 0x0000_dead_0003;
const MAX_INLINE_BYTES: usize = 40;
const DRIVER_BANNER: &[u8] = b"[DRV  ] PL011 EL0 driver active: MmioCap + SPI 33 IrqCap verified\n";

/// Unpacked `EL0` driver bootstrap descriptor passed in `x0` by the microkernel.
#[derive(Clone, Copy)]
struct DriverDescriptor {
    channel: ChannelHandle,
    mmio: MmioHandle,
    irq: IrqHandle,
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
            irq: IrqHandle::from_index(irq_idx),
            mmio_vpage,
        }
    }
}

/// Isolated unprivileged `EL0` ARM PrimeCell PL011 UART hardware controller over [`MappedMmio`].
struct Pl011Device {
    mmio: MappedMmio,
    prev_was_cr: bool,
}

impl Pl011Device {
    const fn new(mmio: MappedMmio) -> Self {
        Self {
            mmio,
            prev_was_cr: false,
        }
    }

    fn put_raw(&mut self, byte: u8) {
        // SAFETY: `self.mmio` was mapped strictly via `MmioPortal::map_page` from this driver's
        // `MmioCap`, granting bounded non-cacheable `DeviceMmio` access to the PL011 4 KiB frame.
        unsafe {
            while (self.mmio.read_u32(UART_FR) & UART_FR_TXFF) != 0 {
                core::hint::spin_loop();
            }
            self.mmio.write_u32(UART_DR, u32::from(byte));
        }
    }

    fn write_sanitized(&mut self, bytes: &[u8]) -> usize {
        let mut written = 0;
        let mut idx = 0;
        while idx < bytes.len() {
            let b = bytes[idx];
            if b == b'\n' {
                if !self.prev_was_cr {
                    self.put_raw(b'\r');
                }
                self.put_raw(b'\n');
                self.prev_was_cr = false;
                written += 1;
            } else if b == b'\r' {
                self.put_raw(b'\r');
                self.prev_was_cr = true;
                written += 1;
            } else if (0x20..=0x7e).contains(&b) || b == b'\t' {
                self.put_raw(b);
                self.prev_was_cr = false;
                written += 1;
            }
            idx += 1;
        }
        written
    }

    fn arm_tx_interrupt(&mut self) {
        // SAFETY: `self.mmio` maps the PL011 peripheral registers; `UART_ICR` and `UART_IMSC` are
        // 32-bit aligned registers within the 4 KiB MMIO aperture.
        unsafe {
            self.mmio.write_u32(UART_ICR, UART_ICR_ALL);
            self.mmio.write_u32(UART_IMSC, UART_INT_TX);
        }
    }

    fn acknowledge_tx_interrupt(&mut self) -> bool {
        // SAFETY: `self.mmio` maps the PL011 peripheral registers; reading `UART_MIS` and clearing
        // `UART_IMSC`/`UART_ICR` quells the level-triggered TX interrupt before `IrqAck`.
        unsafe {
            let mis = self.mmio.read_u32(UART_MIS);
            self.mmio.write_u32(UART_IMSC, 0);
            self.mmio.write_u32(UART_ICR, UART_INT_TX);
            (mis & UART_INT_TX) != 0
        }
    }
}

/// Stack-resident byte buffer unpacked from 5 IPC register words (`words[1..=5]`).
struct PackedText {
    buf: [u8; MAX_INLINE_BYTES],
    len: usize,
}

impl PackedText {
    fn from_words(words: &[u64; 6]) -> Self {
        let requested = (words[0] & 0xffff_ffff) as usize;
        let len = if requested > MAX_INLINE_BYTES {
            MAX_INLINE_BYTES
        } else {
            requested
        };
        let mut buf = [0_u8; MAX_INLINE_BYTES];
        let mut i = 0;
        while i < len {
            let word = words[1 + (i / 8)];
            buf[i] = ((word >> ((i % 8) * 8)) & 0xff) as u8;
            i += 1;
        }
        Self { buf, len }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// Cohesive completion summary emitted by [`Pl011Service::run`].
#[derive(Clone, Copy)]
struct DriverReceipt {
    total_bytes: u64,
    irq_count: u64,
    txmis_observed: u64,
}

impl DriverReceipt {
    const fn new(total_bytes: u64, irq_count: u64, txmis_observed: u64) -> Self {
        Self {
            total_bytes,
            irq_count,
            txmis_observed,
        }
    }
}

/// Isolated `EL0` PL011 UART driver service enforcing `MmioCap` confinement, real `IrqCap`
/// interrupt delivery, and IPC serial output requests.
struct Pl011Service<G> {
    desc: DriverDescriptor,
    gate: G,
}

impl<G: SyscallGate> Pl011Service<G> {
    const fn new(desc: DriverDescriptor, gate: G) -> Self {
        Self { desc, gate }
    }

    fn run(mut self) -> ! {
        // 1. Map the single authorized 4 KiB PL011 MMIO frame via `MmioCap`.
        let mapped_mmio = MmioPortal::new(self.desc.mmio, &mut self.gate)
            .map_page(0, self.desc.mmio_vpage)
            .expect("PL011 driver failed to map MmioCap frame 0");

        // 2. Prove `MmioCap` aperture confinement: frame offset 1 must be rejected.
        let oob = MmioPortal::new(self.desc.mmio, &mut self.gate)
            .map_page(1, self.desc.mmio_vpage + PAGE_SIZE);
        assert!(
            matches!(oob, Err(IpcError::InvalidCapability)),
            "out-of-bounds MmioCap frame offset was not rejected"
        );

        let mut uart = Pl011Device::new(mapped_mmio);

        // 3. Arm PL011 TX interrupt, emit live EL0 banner directly to hardware UART,
        //    receive SPI 33 through `IrqCap`, verify `UARTMIS.TXMIS`, and acknowledge IRQ.
        uart.arm_tx_interrupt();
        let mut total_bytes = uart.write_sanitized(DRIVER_BANNER) as u64;

        let asserted_irq = IrqLinePortal::new(self.desc.irq, &mut self.gate)
            .wait()
            .expect("PL011 driver IrqWait failed");
        assert!(
            asserted_irq == EXPECTED_PL011_IRQ,
            "unexpected IRQ line delivered to PL011 driver"
        );
        let txmis = uart.acknowledge_tx_interrupt();
        assert!(txmis, "PL011 UARTMIS did not report TXMIS on SPI 33");
        IrqLinePortal::new(self.desc.irq, &mut self.gate)
            .acknowledge()
            .expect("PL011 driver IrqAck failed");

        let irq_count: u64 = 1;

        // 4. Serve IPC serial write RPCs until the session endpoint is closed.
        loop {
            let msg = match Channel::new(self.desc.channel, &mut self.gate).receive() {
                Ok(msg) => msg,
                Err(IpcError::EndpointClosed) => break,
                Err(_) => panic!("PL011 driver IPC receive failed"),
            };

            let opcode = msg.words()[0] >> 32;
            assert!(opcode == OP_UART_WRITE, "unexpected PL011 IPC opcode");
            let text = PackedText::from_words(msg.words());
            let written = uart.write_sanitized(text.as_bytes()) as u64;
            total_bytes += written;

            Channel::new(self.desc.channel, &mut self.gate)
                .reply(IpcMessage::words_only([
                    OP_UART_WRITE_REPLY,
                    written,
                    total_bytes,
                    irq_count,
                    0,
                    0,
                ]))
                .expect("PL011 driver IPC reply failed");
        }

        let receipt = DriverReceipt::new(total_bytes, irq_count, u64::from(txmis));
        self.signal_done(receipt)
    }

    fn signal_done(mut self, receipt: DriverReceipt) -> ! {
        let _ = self.gate.invoke(WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [
                DRIVER_DONE_TAG,
                receipt.total_bytes,
                receipt.irq_count,
                receipt.txmis_observed,
                0,
                0,
            ],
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
    Pl011Service::new(desc, gate).run()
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
