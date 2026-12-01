#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

use core::panic::PanicInfo;

use badger_abi::{
    Aarch64Gate, CapSlot, CapTransfer, Channel, ChannelHandle, EnvelopePage, ExclusivePage,
    FrozenEnvelope, IpcMessage, IpcVerb, MappedPage, PageCourier, SafeGate, SyscallGate, WireFrame,
};

const OP_SUM_XOR: u64 = 0x0001_0000;
const OP_SUM_XOR_REPLY: u64 = 0x0001_0001;
const OP_ECHO_PAGE: u64 = 0x0002_0000;
const OP_ECHO_PAGE_REPLY: u64 = 0x0002_0001;
const CLIENT_DONE_TAG: u64 = 0x0000_cafe_0001;
const CLIENT_PANIC_TAG: u64 = 0x0000_dead_0001;

const REQUEST_TEXT: &[u8] = b"hello from EL0 rust client!";
const EXPECTED_ECHO: &[u8] = b"ECHO:HELLO FROM EL0 RUST CLIENT!";

/// Unpacked `EL0` bootstrap descriptor passed in `x0` by the microkernel.
#[derive(Clone, Copy)]
struct BootstrapDescriptor {
    channel: ChannelHandle,
    envelope_slot: CapSlot,
    envelope_page: MappedPage,
}

impl BootstrapDescriptor {
    const fn decode(raw: u64) -> Self {
        let channel_idx = (raw & 0xffff) as u16;
        let envelope_idx = ((raw >> 16) & 0xffff) as u16;
        let envelope_va = ((raw >> 32) as usize) << 12;
        Self {
            channel: ChannelHandle::from_index(channel_idx),
            envelope_slot: CapSlot::new(envelope_idx),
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

/// Cohesive verification outcome reported back to the kernel harness.
#[derive(Clone, Copy)]
struct ClientOutcome {
    sum: u64,
    digest: u64,
    echo_len: u64,
    returned_slot: u16,
}

/// Isolated `EL0` Rust IPC client executing a 6-word register RPC followed by a
/// zero-copy 4 KiB [`EnvelopePage`] round-trip via `CapTransfer::Move`.
struct IpcClientSession<G> {
    bootstrap: BootstrapDescriptor,
    gate: G,
}

impl<G> IpcClientSession<G> {
    const fn new(bootstrap: BootstrapDescriptor, gate: G) -> Self {
        Self { bootstrap, gate }
    }
}

impl<G: SyscallGate> IpcClientSession<G> {
    fn execute(mut self) -> ! {
        let outcome = self.run_protocol();
        self.announce_done(outcome);
        loop {
            core::hint::spin_loop();
        }
    }

    fn run_protocol(&mut self) -> ClientOutcome {
        // 1. Register-only 6-word RPC (`Channel::call`):
        let mut channel = Channel::new(self.bootstrap.channel, &mut self.gate);
        let rpc_reply = channel
            .call(IpcMessage::words_only([OP_SUM_XOR, 11, 22, 33, 44, 55]))
            .expect("register RPC call failed");
        assert_eq!(rpc_reply.words()[0], OP_SUM_XOR_REPLY);
        assert_eq!(rpc_reply.words()[1], 165);
        assert_eq!(rpc_reply.words()[2], 39);
        assert_eq!(rpc_reply.words()[3], 5);

        // 2. Populate 4 KiB Exclusive EnvelopePage and transfer zero-copy via `PageCourier::call_moving`:
        {
            // SAFETY: The kernel mapped this Exclusive 4 KiB page at `envelope_page` prior to
            // entering `_start`; this mutable reference is dropped before `call_moving` unmaps it.
            let buffer = unsafe { self.bootstrap.envelope_page.as_buffer_mut() }
                .expect("invalid envelope page address");
            EnvelopePage::from_buffer(buffer)
                .format_raw(OP_ECHO_PAGE as u32, REQUEST_TEXT)
                .expect("failed to format raw envelope");
        }

        let exclusive_page = ExclusivePage::new(self.bootstrap.envelope_slot);
        let mut courier = PageCourier::open(self.bootstrap.channel, &mut self.gate);
        let page_reply = courier
            .call_moving(
                [OP_ECHO_PAGE, REQUEST_TEXT.len() as u64, 0, 0, 0, 0],
                exclusive_page,
            )
            .expect("zero-copy Move RPC failed");

        assert_eq!(page_reply.words()[0], OP_ECHO_PAGE_REPLY);
        let returned_page = page_reply
            .moved_page()
            .expect("server reply did not move ExclusivePage back");

        // 3. Parse the returned zero-copy 4 KiB EnvelopePage and verify payload + digest:
        // SAFETY: The kernel remapped the returned Exclusive 4 KiB page at `envelope_page`
        // before resuming EL0 after `Reply + Move`.
        let buffer = unsafe { self.bootstrap.envelope_page.as_buffer() }
            .expect("invalid returned envelope page address");
        let parsed = FrozenEnvelope::parse(buffer).expect("corrupted echo envelope");
        assert_eq!(parsed.tag(), OP_ECHO_PAGE_REPLY as u32);
        let payload = parsed.raw_payload().expect("expected raw echo payload");
        assert_eq!(payload, EXPECTED_ECHO);
        let digest = PayloadDigest::new(payload).value();
        assert_eq!(page_reply.words()[1], payload.len() as u64);
        assert_eq!(page_reply.words()[2], digest);

        ClientOutcome {
            sum: rpc_reply.words()[1],
            digest,
            echo_len: payload.len() as u64,
            returned_slot: returned_page.slot().index(),
        }
    }

    fn announce_done(&mut self, outcome: ClientOutcome) {
        let sentinel = WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [
                CLIENT_DONE_TAG,
                outcome.sum,
                outcome.digest,
                outcome.echo_len,
                u64::from(outcome.returned_slot),
                0,
            ],
            CapTransfer::None,
        );
        let _ = self.gate.invoke(sentinel);
    }
}

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start(raw_bootstrap: u64) -> ! {
    IpcClientSession::new(
        BootstrapDescriptor::decode(raw_bootstrap),
        SafeGate::new(Aarch64Gate::new()),
    )
    .execute()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    let mut gate = Aarch64Gate::new();
    let _ = gate.invoke(WireFrame::request(
        IpcVerb::Raw,
        CapSlot::new(0),
        [CLIENT_PANIC_TAG, 0, 0, 0, 0, 0],
        CapTransfer::None,
    ));
    // SAFETY: Intentional unrecoverable EL0 trap after reporting panic sentinel.
    unsafe {
        core::arch::asm!("udf #0", options(noreturn));
    }
}
