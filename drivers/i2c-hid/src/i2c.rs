//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap I²C bus contract ([`I2cBus`]),
//! validated 7-bit address value object ([`I2cAddress`]), typed [`I2cFault`], and deterministic
//! [`FakeI2cBus`] for host unit tests (`R14`, `R16`).

#![forbid(unsafe_code)]

use core::fmt;

use badger_x86_64::{BusFault, NanoClock};

/// Crate-internal immutable monotonic nanosecond deadline & spin-wait helper (`R14`).
pub(crate) struct Deadline<'a> {
    clock: &'a dyn NanoClock,
    start_ns: u64,
    limit_ns: u64,
}

impl<'a> Deadline<'a> {
    /// Starts a bounded deadline of `limit_ns` nanoseconds measured on `clock`.
    pub(crate) fn start(clock: &'a dyn NanoClock, limit_ns: u64) -> Self {
        Self {
            clock,
            start_ns: clock.now_ns(),
            limit_ns,
        }
    }

    /// Returns `true` once `limit_ns` nanoseconds have elapsed since [`Self::start`].
    pub(crate) fn is_expired(&self) -> bool {
        self.clock.now_ns().saturating_sub(self.start_ns) >= self.limit_ns
    }

    /// Spins until `duration_ns` nanoseconds have elapsed on `clock`.
    pub(crate) fn wait(clock: &'a dyn NanoClock, duration_ns: u64) {
        let deadline = Self::start(clock, duration_ns);
        while !deadline.is_expired() {}
    }
}

/// Validated 7-bit I²C slave address (`0x03..=0x77`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct I2cAddress(u8);

impl I2cAddress {
    /// Minimum non-reserved 7-bit I²C slave address.
    pub const MIN: u8 = 0x03;
    /// Maximum non-reserved 7-bit I²C slave address.
    pub const MAX: u8 = 0x77;

    /// Validated primary constructor rejecting reserved I²C addresses outside `0x03..=0x77`.
    #[must_use]
    pub const fn new(raw: u8) -> Option<Self> {
        if raw < Self::MIN || raw > Self::MAX {
            return None;
        }
        Some(Self(raw))
    }

    /// Raw 7-bit address value (`0x03..=0x77`).
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

/// Typed fault emitted by [`I2cBus`], DesignWare I²C, and HID-over-I²C protocol operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum I2cFault {
    /// Underlying MMIO bus read/write fault.
    Bus(BusFault),
    /// Synopsys DesignWare I²C signature (`IC_COMP_TYPE == 0x4457_0140`) was not found.
    ControllerNotFound,
    /// Target device did not acknowledge address or data byte (`TX_ABRT`).
    Nack,
    /// Master lost arbitration on the I²C bus.
    ArbitrationLost,
    /// Hardware status or reset handshake exceeded its bounded nanosecond deadline.
    Timeout,
    /// Returned 30-byte HID-over-I²C descriptor failed length, version, or frame-size validation.
    InvalidDescriptor,
    /// HID Report Descriptor lacked a supported Touch Screen (`0x0D/0x04`) contact layout.
    UnsupportedReport,
}

impl From<BusFault> for I2cFault {
    fn from(fault: BusFault) -> Self {
        Self::Bus(fault)
    }
}

impl fmt::Display for I2cFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus(err) => write!(f, "I2C MMIO bus fault: {err}"),
            Self::ControllerNotFound => f.write_str("DesignWare I2C controller signature mismatch"),
            Self::Nack => f.write_str("I2C target NACK"),
            Self::ArbitrationLost => f.write_str("I2C bus arbitration lost"),
            Self::Timeout => f.write_str("I2C operation timed out"),
            Self::InvalidDescriptor => f.write_str("invalid HID-over-I2C descriptor"),
            Self::UnsupportedReport => f.write_str("unsupported HID touchscreen report descriptor"),
        }
    }
}

/// Narrow 3-method dyn-compatible I²C master contract (`R14`, `R15`).
pub trait I2cBus {
    /// Writes `data` bytes to `addr` terminated by an I²C STOP condition.
    fn write(&mut self, addr: I2cAddress, data: &[u8]) -> Result<(), I2cFault>;
    /// Reads `buf.len()` bytes from `addr` terminated by an I²C STOP condition.
    fn read(&mut self, addr: I2cAddress, buf: &mut [u8]) -> Result<(), I2cFault>;
    /// Writes `write` bytes followed by a repeated START and reads `read.len()` bytes from `addr`.
    fn write_read(
        &mut self,
        addr: I2cAddress,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), I2cFault>;
}

impl<B: I2cBus + ?Sized> I2cBus for &mut B {
    fn write(&mut self, addr: I2cAddress, data: &[u8]) -> Result<(), I2cFault> {
        (**self).write(addr, data)
    }

    fn read(&mut self, addr: I2cAddress, buf: &mut [u8]) -> Result<(), I2cFault> {
        (**self).read(addr, buf)
    }

    fn write_read(
        &mut self,
        addr: I2cAddress,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), I2cFault> {
        (**self).write_read(addr, write, read)
    }
}

/// Scripted reply entry inside [`FakeI2cBus`].
#[derive(Clone, Copy)]
#[allow(clippy::large_enum_variant)]
enum ScriptedReply {
    Data { len: usize, bytes: [u8; 256] },
    Fault(I2cFault),
}

/// Deterministic zero-heap fake [`I2cBus`] recording writes and returning scripted read /
/// write-read replies for host unit tests (`R16`).
pub struct FakeI2cBus<const MAX_REPLIES: usize = 16, const MAX_WRITES: usize = 8> {
    replies: [Option<ScriptedReply>; MAX_REPLIES],
    reply_head: usize,
    reply_tail: usize,
    writes: [([u8; 16], usize); MAX_WRITES],
    write_count: usize,
}

impl<const MAX_REPLIES: usize, const MAX_WRITES: usize> FakeI2cBus<MAX_REPLIES, MAX_WRITES> {
    /// Code-free primary constructor starting with empty reply and write logs.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            replies: [None; MAX_REPLIES],
            reply_head: 0,
            reply_tail: 0,
            writes: [([0; 16], 0); MAX_WRITES],
            write_count: 0,
        }
    }

    /// Enqueues a byte payload returned by the next `read` or `write_read` call.
    pub fn push_reply(&mut self, data: &[u8]) -> bool {
        if self.reply_tail >= MAX_REPLIES || data.len() > 256 {
            return false;
        }
        let mut bytes = [0u8; 256];
        bytes[..data.len()].copy_from_slice(data);
        self.replies[self.reply_tail] = Some(ScriptedReply::Data {
            len: data.len(),
            bytes,
        });
        self.reply_tail += 1;
        true
    }

    /// Enqueues an [`I2cFault`] returned by the next `read` or `write_read` call.
    pub fn push_fault(&mut self, fault: I2cFault) -> bool {
        if self.reply_tail >= MAX_REPLIES {
            return false;
        }
        self.replies[self.reply_tail] = Some(ScriptedReply::Fault(fault));
        self.reply_tail += 1;
        true
    }

    /// Number of recorded `write` calls.
    #[must_use]
    pub const fn write_count(&self) -> usize {
        self.write_count
    }

    /// Returns the `index`-th recorded `write` payload, if present.
    #[must_use]
    pub fn written(&self, index: usize) -> Option<&[u8]> {
        if index < self.write_count {
            let (ref buf, len) = self.writes[index];
            Some(&buf[..len])
        } else {
            None
        }
    }

    fn pop_reply(&mut self, dst: &mut [u8]) -> Result<(), I2cFault> {
        if self.reply_head >= self.reply_tail {
            return Err(I2cFault::Nack);
        }
        let reply = self.replies[self.reply_head].take();
        self.reply_head += 1;
        match reply {
            Some(ScriptedReply::Data { len, bytes }) => {
                let copy_len = dst.len().min(len);
                dst[..copy_len].copy_from_slice(&bytes[..copy_len]);
                for byte in &mut dst[copy_len..] {
                    *byte = 0;
                }
                Ok(())
            }
            Some(ScriptedReply::Fault(err)) => Err(err),
            None => Err(I2cFault::Nack),
        }
    }
}

impl<const MAX_REPLIES: usize, const MAX_WRITES: usize> Default
    for FakeI2cBus<MAX_REPLIES, MAX_WRITES>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_REPLIES: usize, const MAX_WRITES: usize> I2cBus
    for FakeI2cBus<MAX_REPLIES, MAX_WRITES>
{
    fn write(&mut self, _addr: I2cAddress, data: &[u8]) -> Result<(), I2cFault> {
        if self.write_count < MAX_WRITES {
            let len = data.len().min(16);
            self.writes[self.write_count].0[..len].copy_from_slice(&data[..len]);
            self.writes[self.write_count].1 = len;
            self.write_count += 1;
        }
        Ok(())
    }

    fn read(&mut self, _addr: I2cAddress, buf: &mut [u8]) -> Result<(), I2cFault> {
        self.pop_reply(buf)
    }

    fn write_read(
        &mut self,
        _addr: I2cAddress,
        _write: &[u8],
        read: &mut [u8],
    ) -> Result<(), I2cFault> {
        self.pop_reply(read)
    }
}
