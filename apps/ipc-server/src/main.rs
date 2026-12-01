#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

use core::panic::PanicInfo;

use badger_abi::{
    Aarch64Gate, CapSlot, CapTransfer, Channel, ChannelHandle, EnvelopePage, ExclusivePage,
    FrozenEnvelope, IpcError, IpcMessage, IpcVerb, MappedPage, PageCourier, SafeGate, SyscallGate,
    WireFrame,
};

const OP_SUM_XOR: u64 = 0x0001_0000;
const OP_SUM_XOR_REPLY: u64 = 0x0001_0001;
const OP_ECHO_PAGE: u64 = 0x0002_0000;
const OP_ECHO_PAGE_REPLY: u64 = 0x0002_0001;
const SERVER_DONE_TAG: u64 = 0x0000_cafe_0002;
const SERVER_PANIC_TAG: u64 = 0x0000_dead_0002;
const ECHO_PREFIX: &[u8] = b"ECHO:";
const MAX_ECHO_BYTES: usize = 64;

/// Unpacked `EL0` bootstrap descriptor passed in `x0` by the microkernel.
#[derive(Clone, Copy)]
struct BootstrapDescriptor {
    channel: ChannelHandle,
    envelope_page: MappedPage,
}

impl BootstrapDescriptor {
    const fn decode(raw: u64) -> Self {
        let channel_idx = (raw & 0xffff) as u16;
        let envelope_va = ((raw >> 32) as usize) << 12;
        Self {
            channel: ChannelHandle::from_index(channel_idx),
            envelope_page: MappedPage::new(envelope_va),
        }
    }
}

/// Deterministic 64-bit FNV-1a checksum value object over a byte slice.
#[derive(Clone, Copy)]
struct PayloadDigest<'a> {
    bytes: &'a [u8],
}

impl<'a> PayloadDigest<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    fn value(self) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut idx = 0;
        while idx < self.bytes.len() {
            hash ^= u64::from(self.bytes[idx]);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            idx += 1;
        }
        hash
    }
}

/// Bounded stack-resident ASCII uppercase echo formatter without heap allocation.
struct EchoTransform {
    buf: [u8; MAX_ECHO_BYTES],
    len: usize,
}

impl EchoTransform {
    fn from_input(input: &[u8]) -> Self {
        let mut buf = [0_u8; MAX_ECHO_BYTES];
        let mut len = 0;

        let mut p = 0;
        while p < ECHO_PREFIX.len() && len < MAX_ECHO_BYTES {
            buf[len] = ECHO_PREFIX[p];
            len += 1;
            p += 1;
        }

        let mut i = 0;
        while i < input.len() && len < MAX_ECHO_BYTES {
            buf[len] = input[i].to_ascii_uppercase();
            len += 1;
            i += 1;
        }

        Self { buf, len }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// Cohesive receipt summarizing an in-place 4 KiB echo transformation without anonymous tuples.
#[derive(Clone, Copy)]
struct EchoReceipt {
    len: u64,
    digest: u64,
}

/// Isolated `EL0` Rust IPC echo service handling 6-word register RPCs and zero-copy
/// `CapTransfer::Move` 4 KiB [`EnvelopePage`] transformations until endpoint revocation.
struct EchoService<G> {
    bootstrap: BootstrapDescriptor,
    gate: G,
    served: u64,
}

impl<G> EchoService<G> {
    const fn new(bootstrap: BootstrapDescriptor, gate: G) -> Self {
        Self {
            bootstrap,
            gate,
            served: 0,
        }
    }
}

impl<G: SyscallGate> EchoService<G> {
    fn serve_until_closed(mut self) -> ! {
        loop {
            let incoming = {
                let mut channel = Channel::new(self.bootstrap.channel, &mut self.gate);
                channel.receive()
            };

            match incoming {
                Ok(msg) => {
                    self.dispatch(msg);
                    self.served = self.served.saturating_add(1);
                }
                Err(IpcError::EndpointClosed) => {
                    self.announce_done();
                    loop {
                        core::hint::spin_loop();
                    }
                }
                Err(_) => panic!("unexpected IPC receive error"),
            }
        }
    }

    fn dispatch(&mut self, msg: IpcMessage) {
        let words = *msg.words();
        match words[0] {
            OP_SUM_XOR => self.handle_sum_xor(words),
            OP_ECHO_PAGE => {
                let moved = msg
                    .moved_page()
                    .expect("OP_ECHO_PAGE missing moved ExclusivePage");
                self.handle_echo_page(words[1], moved);
            }
            _ => panic!("unknown RPC opcode"),
        }
    }

    fn handle_sum_xor(&mut self, words: [u64; 6]) {
        let sum = words[1]
            .wrapping_add(words[2])
            .wrapping_add(words[3])
            .wrapping_add(words[4])
            .wrapping_add(words[5]);
        let xor = words[1] ^ words[2] ^ words[3] ^ words[4] ^ words[5];

        let mut channel = Channel::new(self.bootstrap.channel, &mut self.gate);
        channel
            .reply(IpcMessage::words_only([
                OP_SUM_XOR_REPLY,
                sum,
                xor,
                5,
                0,
                0,
            ]))
            .expect("register RPC reply failed");
    }

    fn handle_echo_page(&mut self, expected_len: u64, page: ExclusivePage) {
        let receipt = {
            // SAFETY: The kernel mapped the received Exclusive 4 KiB page at `envelope_page`
            // prior to resuming EL0; this mutable reference is dropped before `reply_moving` unmaps it.
            let buffer = unsafe { self.bootstrap.envelope_page.as_buffer_mut() }
                .expect("invalid server envelope page address");
            let transformed = {
                let parsed = FrozenEnvelope::parse(buffer).expect("corrupted incoming envelope");
                assert_eq!(parsed.tag(), OP_ECHO_PAGE as u32);
                let payload = parsed.raw_payload().expect("expected raw request payload");
                assert_eq!(payload.len() as u64, expected_len);
                EchoTransform::from_input(payload)
            };
            let out = transformed.as_bytes();
            let digest = PayloadDigest::new(out).value();
            EnvelopePage::from_buffer(buffer)
                .format_raw(OP_ECHO_PAGE_REPLY as u32, out)
                .expect("failed to format echo response");
            EchoReceipt {
                len: out.len() as u64,
                digest,
            }
        };

        let mut courier = PageCourier::open(self.bootstrap.channel, &mut self.gate);
        courier
            .reply_moving(
                [OP_ECHO_PAGE_REPLY, receipt.len, receipt.digest, 0, 0, 0],
                page,
            )
            .expect("zero-copy Move reply failed");
    }

    fn announce_done(&mut self) {
        let sentinel = WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [SERVER_DONE_TAG, self.served, 0, 0, 0, 0],
            CapTransfer::None,
        );
        let _ = self.gate.invoke(sentinel);
    }
}

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start(raw_bootstrap: u64) -> ! {
    EchoService::new(
        BootstrapDescriptor::decode(raw_bootstrap),
        SafeGate::new(Aarch64Gate::new()),
    )
    .serve_until_closed()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    let mut gate = Aarch64Gate::new();
    let _ = gate.invoke(WireFrame::request(
        IpcVerb::Raw,
        CapSlot::new(0),
        [SERVER_PANIC_TAG, 0, 0, 0, 0, 0],
        CapTransfer::None,
    ));
    // SAFETY: Intentional unrecoverable EL0 trap after reporting panic sentinel.
    unsafe {
        core::arch::asm!("udf #0", options(noreturn));
    }
}
