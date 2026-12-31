#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

use core::panic::PanicInfo;

use badger_abi::{
    CapSlot, CapTransfer, Channel, ChannelHandle, CountedGate, EnvelopePage, ExclusivePage,
    FrozenEnvelope, IpcVerb, MappedPage, NativeGate, PageCourier, SafeGate, SyscallGate, WireFrame,
};

const OP_FILTER_PAGE: u64 = 0x0020_0000;
const OP_FILTER_REPLY: u64 = 0x0020_0001;
const ECHO_DONE_TAG: u64 = 0x0000_ec40_0001;
const ECHO_PANIC_TAG: u64 = 0x0000_dead_ec40;
const MAX_LINE_BYTES: usize = 128;

/// Unpacked `EL0` bootstrap descriptor passed in `x0`.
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

/// Polymorphic byte-stream filter contract composed exclusively through decorators.
trait ByteTransform {
    fn apply(&self, input: &[u8], out: &mut [u8]) -> usize;
}

/// Base identity filter copying bytes verbatim up to output capacity.
struct IdentityTransform;

impl ByteTransform for IdentityTransform {
    fn apply(&self, input: &[u8], out: &mut [u8]) -> usize {
        let n = input.len().min(out.len());
        out[..n].copy_from_slice(&input[..n]);
        n
    }
}

/// Decorator stripping leading and trailing ASCII whitespace before delegating.
struct TrimmedTransform<F> {
    origin: F,
}

impl<F> TrimmedTransform<F> {
    const fn new(origin: F) -> Self {
        Self { origin }
    }
}

impl<F: ByteTransform> ByteTransform for TrimmedTransform<F> {
    fn apply(&self, input: &[u8], out: &mut [u8]) -> usize {
        let mut start = 0;
        while start < input.len() && input[start].is_ascii_whitespace() {
            start += 1;
        }
        let mut end = input.len();
        while end > start && input[end - 1].is_ascii_whitespace() {
            end -= 1;
        }
        self.origin.apply(&input[start..end], out)
    }
}

/// Decorator converting ASCII lowercase bytes to uppercase after delegating.
struct UppercaseTransform<F> {
    origin: F,
}

impl<F> UppercaseTransform<F> {
    const fn new(origin: F) -> Self {
        Self { origin }
    }
}

impl<F: ByteTransform> ByteTransform for UppercaseTransform<F> {
    fn apply(&self, input: &[u8], out: &mut [u8]) -> usize {
        let n = self.origin.apply(input, out);
        for byte in &mut out[..n] {
            *byte = byte.to_ascii_uppercase();
        }
        n
    }
}

/// Decorator prepending an immutable ASCII banner prefix ahead of the wrapped filter's output.
struct PrefixedTransform<'a, F> {
    prefix: &'a [u8],
    origin: F,
}

impl<'a, F> PrefixedTransform<'a, F> {
    const fn new(prefix: &'a [u8], origin: F) -> Self {
        Self { prefix, origin }
    }
}

impl<F: ByteTransform> ByteTransform for PrefixedTransform<'_, F> {
    fn apply(&self, input: &[u8], out: &mut [u8]) -> usize {
        let p = self.prefix.len().min(out.len());
        out[..p].copy_from_slice(&self.prefix[..p]);
        let rest = self.origin.apply(input, &mut out[p..]);
        p + rest
    }
}

/// Zero-copy `EnvelopePage` echo/transform service running at `EL0`.
struct Echo<G, F> {
    bootstrap: BootstrapDescriptor,
    gate: G,
    filter: F,
}

impl<G, F> Echo<G, F> {
    const fn new(bootstrap: BootstrapDescriptor, gate: G, filter: F) -> Self {
        Self {
            bootstrap,
            gate,
            filter,
        }
    }
}

impl<G: SyscallGate, F: ByteTransform> Echo<G, F> {
    fn serve_once(mut self) -> ! {
        let received = {
            let mut channel = Channel::new(self.bootstrap.channel, &mut self.gate);
            match channel.receive() {
                Ok(msg) => msg,
                Err(_) => self.finish(0),
            }
        };
        let slot = match received.transfer() {
            CapTransfer::Move(s) => s,
            CapTransfer::Freeze(_) | CapTransfer::None => self.finish(0),
        };

        let mut scratch = [0u8; MAX_LINE_BYTES];
        let out_len = {
            // SAFETY: The kernel mapped the transferred Exclusive 4 KiB page at `envelope_page`
            // upon `receive`; this mutable borrow ends before `reply_moving` unmaps the page.
            let buf = unsafe { self.bootstrap.envelope_page.as_buffer_mut() }
                .expect("invalid envelope page address");
            let input_len = match FrozenEnvelope::parse(buf) {
                Ok(parsed) => match parsed.raw_payload() {
                    Ok(payload) => self.filter.apply(payload, &mut scratch),
                    Err(_) => 0,
                },
                Err(_) => 0,
            };
            let _ = EnvelopePage::from_buffer(buf)
                .format_raw(OP_FILTER_REPLY as u32, &scratch[..input_len]);
            input_len
        };

        let page = ExclusivePage::new(slot);
        let mut courier = PageCourier::open(self.bootstrap.channel, &mut self.gate);
        let _ = courier.reply_moving(
            [OP_FILTER_REPLY, out_len as u64, OP_FILTER_PAGE, 0, 0, 0],
            page,
        );
        self.finish(out_len as u64);
    }

    fn finish(mut self, bytes_written: u64) -> ! {
        let done = WireFrame::request(
            IpcVerb::Raw,
            CapSlot::new(0),
            [ECHO_DONE_TAG, bytes_written, 0, 0, 0, 0],
            CapTransfer::None,
        );
        let _ = self.gate.invoke(done);
        loop {
            core::hint::spin_loop();
        }
    }
}

/// `EL0` entry point receiving the bootstrap descriptor in `x0`.
#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start(bootstrap_raw: u64) -> ! {
    let bootstrap = BootstrapDescriptor::decode(bootstrap_raw);
    let gate = SafeGate::new(CountedGate::new(NativeGate::new()));
    let filter = PrefixedTransform::new(
        b"BADGER-ECHO:",
        UppercaseTransform::new(TrimmedTransform::new(IdentityTransform)),
    );
    Echo::new(bootstrap, gate, filter).serve_once()
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    let mut gate = NativeGate::new();
    let frame = WireFrame::request(
        IpcVerb::Raw,
        CapSlot::new(0),
        [ECHO_PANIC_TAG, 0, 0, 0, 0, 0],
        CapTransfer::None,
    );
    let _ = gate.invoke(frame);
    loop {
        core::hint::spin_loop();
    }
}
