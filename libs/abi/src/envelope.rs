#![forbid(unsafe_code)]

use core::fmt;

/// Architectural 4 KiB page size (`4096` bytes) shared across Badger OS ISAs.
pub const PAGE_SIZE: usize = 4096;

/// Size in bytes of the fixed self-describing [`EnvelopeHeader`] at offset `0` of an envelope page.
pub const ENVELOPE_HEADER_BYTES: usize = 16;

/// Maximum payload capacity (`4080` bytes) available inside a single 4 KiB envelope page.
pub const ENVELOPE_CAPACITY: usize = PAGE_SIZE - ENVELOPE_HEADER_BYTES;

/// Four-byte ASCII magic (`"BDGR"`) identifying a formatted Badger OS envelope page.
pub const ENVELOPE_MAGIC: u32 = 0x4244_4752;

/// Current binary wire version of the 4 KiB envelope page header.
pub const ENVELOPE_VERSION: u8 = 1;

const RECORD_LEN_PREFIX_BYTES: usize = 2;

/// Failure returned when formatting, parsing, or pooling 4 KiB envelope pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeFault {
    /// Bytes `0..4` did not match [`ENVELOPE_MAGIC`].
    InvalidMagic,
    /// Header version byte is unsupported by this `badger-abi` build.
    UnsupportedVersion(u8),
    /// Header mode byte is neither `Raw` (`0`) nor `Batched` (`1`).
    InvalidMode(u8),
    /// Header `used_bytes` exceeded [`ENVELOPE_CAPACITY`].
    LengthOutOfBounds,
    /// Raw envelope header had a `record_count` other than `1`.
    InvalidRecordCount,
    /// Batched record framing did not match `record_count` / `used_bytes`.
    TruncatedBatch,
    /// Requested operation conflicted with the envelope's active [`EnvelopeMode`].
    ModeMismatch,
    /// Payload or batched record did not fit in the remaining envelope bytes.
    CapacityExceeded,
    /// Batched record count reached `u16::MAX`.
    RecordCountOverflow,
    /// [`EnvelopePool`] had no free 4 KiB page slots available.
    PoolExhausted,
    /// Supplied [`PoolLease`] does not correspond to an active lease in this [`EnvelopePool`].
    InvalidLease,
    /// Raw page pointer was null or not 4 KiB aligned.
    UnalignedPageAddress,
}

impl fmt::Display for EnvelopeFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => f.write_str("invalid envelope magic"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported envelope version {v}"),
            Self::InvalidMode(m) => write!(f, "invalid envelope mode {m}"),
            Self::LengthOutOfBounds => f.write_str("envelope payload length exceeds 4080 bytes"),
            Self::InvalidRecordCount => f.write_str("raw envelope must declare record_count == 1"),
            Self::TruncatedBatch => f.write_str("truncated or inconsistent batched envelope"),
            Self::ModeMismatch => f.write_str("envelope mode mismatch"),
            Self::CapacityExceeded => f.write_str("envelope capacity exceeded"),
            Self::RecordCountOverflow => f.write_str("envelope record count overflow"),
            Self::PoolExhausted => f.write_str("envelope pool exhausted"),
            Self::InvalidLease => f.write_str("invalid envelope pool lease"),
            Self::UnalignedPageAddress => f.write_str("unaligned or null 4 KiB page address"),
        }
    }
}

/// Payload organization mode inside a 4 KiB envelope page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeMode {
    /// Single contiguous byte payload (`0..used_bytes`).
    Raw,
    /// Sequence of `[len: u16 LE][bytes...]` records batched into one 4 KiB page.
    Batched,
}

impl EnvelopeMode {
    const fn to_byte(self) -> u8 {
        match self {
            Self::Raw => 0,
            Self::Batched => 1,
        }
    }

    const fn from_byte(raw: u8) -> Result<Self, EnvelopeFault> {
        match raw {
            0 => Ok(Self::Raw),
            1 => Ok(Self::Batched),
            other => Err(EnvelopeFault::InvalidMode(other)),
        }
    }
}

/// 4 KiB page-aligned raw byte storage backing a reusable user-space envelope page.
#[repr(C, align(4096))]
pub struct PageBuffer {
    bytes: [u8; PAGE_SIZE],
}

impl PageBuffer {
    /// Primary code-free constructor allocating a zeroed 4 KiB aligned page buffer.
    #[must_use]
    pub const fn zeroed() -> Self {
        Self {
            bytes: [0; PAGE_SIZE],
        }
    }

    /// Zeroes all 4096 bytes before recycling so prior payloads cannot leak across transfers.
    pub fn scrub(&mut self) {
        self.bytes.fill(0);
    }

    /// Borrows the underlying 4096-byte page slice immutably.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; PAGE_SIZE] {
        &self.bytes
    }

    /// Borrows the underlying 4096-byte page slice mutably.
    #[must_use]
    pub fn as_bytes_mut(&mut self) -> &mut [u8; PAGE_SIZE] {
        &mut self.bytes
    }
}

impl Default for PageBuffer {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl fmt::Debug for PageBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PageBuffer(4096B)")
    }
}

/// Validated 16-byte header at the start of every Badger OS 4 KiB envelope page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvelopeHeader {
    mode: EnvelopeMode,
    record_count: u16,
    used_bytes: u32,
    tag: u32,
}

impl EnvelopeHeader {
    /// Primary code-free constructor binding `mode`, `record_count`, `used_bytes`, and `tag`.
    #[must_use]
    pub const fn new(mode: EnvelopeMode, record_count: u16, used_bytes: u32, tag: u32) -> Self {
        Self {
            mode,
            record_count,
            used_bytes,
            tag,
        }
    }

    /// Serializes this header into bytes `0..16` of `page` in little-endian wire order.
    fn encode_into(self, page: &mut [u8; PAGE_SIZE]) {
        page[0..4].copy_from_slice(&ENVELOPE_MAGIC.to_le_bytes());
        page[4] = ENVELOPE_VERSION;
        page[5] = self.mode.to_byte();
        page[6..8].copy_from_slice(&self.record_count.to_le_bytes());
        page[8..12].copy_from_slice(&self.used_bytes.to_le_bytes());
        page[12..16].copy_from_slice(&self.tag.to_le_bytes());
    }

    /// Parses and validates bytes `0..16` of `page` fail-fast.
    fn decode_from(page: &[u8; PAGE_SIZE]) -> Result<Self, EnvelopeFault> {
        let magic = u32::from_le_bytes([page[0], page[1], page[2], page[3]]);
        if magic != ENVELOPE_MAGIC {
            return Err(EnvelopeFault::InvalidMagic);
        }
        let version = page[4];
        if version != ENVELOPE_VERSION {
            return Err(EnvelopeFault::UnsupportedVersion(version));
        }
        let mode = EnvelopeMode::from_byte(page[5])?;
        let record_count = u16::from_le_bytes([page[6], page[7]]);
        let used_bytes = u32::from_le_bytes([page[8], page[9], page[10], page[11]]);
        if (used_bytes as usize) > ENVELOPE_CAPACITY {
            return Err(EnvelopeFault::LengthOutOfBounds);
        }
        let tag = u32::from_le_bytes([page[12], page[13], page[14], page[15]]);
        Ok(Self::new(mode, record_count, used_bytes, tag))
    }

    /// Returns the payload [`EnvelopeMode`].
    #[must_use]
    pub const fn mode(self) -> EnvelopeMode {
        self.mode
    }

    /// Returns the number of records (`1` for raw payloads, `0..=N` for batched streams).
    #[must_use]
    pub const fn record_count(self) -> u16 {
        self.record_count
    }

    /// Returns the number of payload bytes stored after the 16-byte header (`<= 4080`).
    #[must_use]
    pub const fn used_bytes(self) -> usize {
        self.used_bytes as usize
    }

    /// Returns the application/protocol message tag.
    #[must_use]
    pub const fn tag(self) -> u32 {
        self.tag
    }
}

/// Exclusive mutable view over a reusable 4 KiB [`PageBuffer`] for composing single payloads
/// or batching high-rate small events prior to zero-copy `move` / `freeze` IPC transfer.
pub struct EnvelopePage<'a> {
    buffer: &'a mut PageBuffer,
}

impl<'a> EnvelopePage<'a> {
    /// Primary code-free constructor wrapping a mutable 4 KiB [`PageBuffer`].
    #[must_use]
    pub const fn from_buffer(buffer: &'a mut PageBuffer) -> Self {
        Self { buffer }
    }

    /// Scrubs all 4096 bytes of this envelope page for clean reuse.
    pub fn reset(&mut self) {
        self.buffer.scrub();
    }

    /// Formats this page with a single contiguous [`EnvelopeMode::Raw`] payload (`<= 4080` bytes).
    pub fn format_raw(&mut self, tag: u32, payload: &[u8]) -> Result<(), EnvelopeFault> {
        if payload.len() > ENVELOPE_CAPACITY {
            return Err(EnvelopeFault::CapacityExceeded);
        }
        self.buffer.scrub();
        let header = EnvelopeHeader::new(EnvelopeMode::Raw, 1, payload.len() as u32, tag);
        let bytes = self.buffer.as_bytes_mut();
        header.encode_into(bytes);
        bytes[ENVELOPE_HEADER_BYTES..ENVELOPE_HEADER_BYTES + payload.len()]
            .copy_from_slice(payload);
        Ok(())
    }

    /// Initializes this page as an empty [`EnvelopeMode::Batched`] event container.
    pub fn begin_batch(&mut self, tag: u32) {
        self.buffer.scrub();
        let header = EnvelopeHeader::new(EnvelopeMode::Batched, 0, 0, tag);
        header.encode_into(self.buffer.as_bytes_mut());
    }

    /// Appends one length-prefixed record (`[len: u16 LE][record]`) into a batched envelope.
    pub fn push_record(&mut self, record: &[u8]) -> Result<(), EnvelopeFault> {
        let header = EnvelopeHeader::decode_from(self.buffer.as_bytes())?;
        if header.mode() != EnvelopeMode::Batched {
            return Err(EnvelopeFault::ModeMismatch);
        }
        let next_count = header
            .record_count()
            .checked_add(1)
            .ok_or(EnvelopeFault::RecordCountOverflow)?;
        let record_len =
            u16::try_from(record.len()).map_err(|_| EnvelopeFault::CapacityExceeded)?;
        let needed = RECORD_LEN_PREFIX_BYTES
            .checked_add(record.len())
            .ok_or(EnvelopeFault::CapacityExceeded)?;
        let used = header.used_bytes();
        let next_used = used
            .checked_add(needed)
            .ok_or(EnvelopeFault::CapacityExceeded)?;
        if next_used > ENVELOPE_CAPACITY {
            return Err(EnvelopeFault::CapacityExceeded);
        }

        let offset = ENVELOPE_HEADER_BYTES + used;
        let bytes = self.buffer.as_bytes_mut();
        bytes[offset..offset + RECORD_LEN_PREFIX_BYTES].copy_from_slice(&record_len.to_le_bytes());
        bytes[offset + RECORD_LEN_PREFIX_BYTES..offset + needed].copy_from_slice(record);

        let updated = EnvelopeHeader::new(
            EnvelopeMode::Batched,
            next_count,
            next_used as u32,
            header.tag(),
        );
        updated.encode_into(bytes);
        Ok(())
    }

    /// Returns remaining free payload bytes in the current formatted envelope (`0` if unformatted).
    #[must_use]
    pub fn remaining_bytes(&self) -> usize {
        match EnvelopeHeader::decode_from(self.buffer.as_bytes()) {
            Ok(header) => ENVELOPE_CAPACITY.saturating_sub(header.used_bytes()),
            Err(_) => 0,
        }
    }

    /// Validates and borrows this envelope as an immutable [`FrozenEnvelope`].
    pub fn freeze(&self) -> Result<FrozenEnvelope<'_>, EnvelopeFault> {
        FrozenEnvelope::parse(self.buffer)
    }
}

/// Validated immutable view over a received or frozen 4 KiB [`PageBuffer`].
#[derive(Clone, Copy, Debug)]
pub struct FrozenEnvelope<'a> {
    header: EnvelopeHeader,
    payload: &'a [u8],
}

impl<'a> FrozenEnvelope<'a> {
    const fn from_parts(header: EnvelopeHeader, payload: &'a [u8]) -> Self {
        Self { header, payload }
    }

    /// Parses and structurally validates a 4 KiB [`PageBuffer`] fail-fast.
    ///
    /// For [`EnvelopeMode::Batched`] pages, every length-prefixed record boundary is verified
    /// upfront so malformed or hostile peer pages are rejected before iteration begins.
    pub fn parse(buffer: &'a PageBuffer) -> Result<Self, EnvelopeFault> {
        let bytes = buffer.as_bytes();
        let header = EnvelopeHeader::decode_from(bytes)?;
        let payload = &bytes[ENVELOPE_HEADER_BYTES..ENVELOPE_HEADER_BYTES + header.used_bytes()];

        match header.mode() {
            EnvelopeMode::Raw => {
                if header.record_count() != 1 {
                    return Err(EnvelopeFault::InvalidRecordCount);
                }
            }
            EnvelopeMode::Batched => {
                let mut cursor = 0_usize;
                for _ in 0..header.record_count() {
                    if cursor + RECORD_LEN_PREFIX_BYTES > payload.len() {
                        return Err(EnvelopeFault::TruncatedBatch);
                    }
                    let rec_len =
                        u16::from_le_bytes([payload[cursor], payload[cursor + 1]]) as usize;
                    cursor += RECORD_LEN_PREFIX_BYTES;
                    if cursor + rec_len > payload.len() {
                        return Err(EnvelopeFault::TruncatedBatch);
                    }
                    cursor += rec_len;
                }
                if cursor != payload.len() {
                    return Err(EnvelopeFault::TruncatedBatch);
                }
            }
        }

        Ok(Self::from_parts(header, payload))
    }

    /// Returns the validated [`EnvelopeHeader`].
    #[must_use]
    pub const fn header(&self) -> EnvelopeHeader {
        self.header
    }

    /// Returns the application/protocol tag.
    #[must_use]
    pub const fn tag(&self) -> u32 {
        self.header.tag()
    }

    /// Returns the [`EnvelopeMode`].
    #[must_use]
    pub const fn mode(&self) -> EnvelopeMode {
        self.header.mode()
    }

    /// Returns the total payload byte count (`<= 4080`).
    #[must_use]
    pub const fn used_bytes(&self) -> usize {
        self.header.used_bytes()
    }

    /// Returns the number of records in the envelope.
    #[must_use]
    pub const fn record_count(&self) -> u16 {
        self.header.record_count()
    }

    /// Returns the contiguous byte slice for [`EnvelopeMode::Raw`] envelopes.
    pub const fn raw_payload(&self) -> Result<&'a [u8], EnvelopeFault> {
        match self.header.mode() {
            EnvelopeMode::Raw => Ok(self.payload),
            EnvelopeMode::Batched => Err(EnvelopeFault::ModeMismatch),
        }
    }

    /// Returns a zero-copy iterator over all length-prefixed records in a [`EnvelopeMode::Batched`] page.
    pub const fn records(&self) -> Result<EnvelopeRecords<'a>, EnvelopeFault> {
        match self.header.mode() {
            EnvelopeMode::Batched => Ok(EnvelopeRecords::new(
                self.payload,
                0,
                self.header.record_count(),
            )),
            EnvelopeMode::Raw => Err(EnvelopeFault::ModeMismatch),
        }
    }
}

/// Zero-copy iterator yielding `&'a [u8]` records from a validated [`FrozenEnvelope`].
#[derive(Clone, Copy, Debug)]
pub struct EnvelopeRecords<'a> {
    payload: &'a [u8],
    cursor: usize,
    remaining: u16,
}

impl<'a> EnvelopeRecords<'a> {
    const fn new(payload: &'a [u8], cursor: usize, remaining: u16) -> Self {
        Self {
            payload,
            cursor,
            remaining,
        }
    }
}

impl<'a> Iterator for EnvelopeRecords<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 || self.cursor + RECORD_LEN_PREFIX_BYTES > self.payload.len() {
            return None;
        }
        let rec_len =
            u16::from_le_bytes([self.payload[self.cursor], self.payload[self.cursor + 1]]) as usize;
        let start = self.cursor + RECORD_LEN_PREFIX_BYTES;
        let end = start + rec_len;
        if end > self.payload.len() {
            return None;
        }
        self.cursor = end;
        self.remaining -= 1;
        Some(&self.payload[start..end])
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.remaining as usize;
        (rem, Some(rem))
    }
}

impl ExactSizeIterator for EnvelopeRecords<'_> {}

/// Linear (non-`Copy`) lease token identifying a checked-out slot inside [`EnvelopePool`].
#[derive(Debug, PartialEq, Eq)]
pub struct PoolLease {
    slot: usize,
}

impl PoolLease {
    const fn new(slot: usize) -> Self {
        Self { slot }
    }

    /// Returns the pool slot index held by this lease.
    #[must_use]
    pub const fn slot(&self) -> usize {
        self.slot
    }
}

/// Fixed-capacity reusable pool of 4 KiB [`PageBuffer`]s requiring zero heap allocation.
///
/// Automatically scrubs every page upon acquisition and release to eliminate cross-message
/// information residue.
pub struct EnvelopePool<const N: usize> {
    pages: [PageBuffer; N],
    in_use: [bool; N],
}

impl<const N: usize> EnvelopePool<N> {
    /// Primary code-free constructor initializing `N` zeroed, available 4 KiB envelope pages.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pages: [const { PageBuffer::zeroed() }; N],
            in_use: [false; N],
        }
    }

    /// Claims a free 4 KiB envelope page, scrubs it, and returns its linear [`PoolLease`].
    pub fn acquire(&mut self) -> Result<PoolLease, EnvelopeFault> {
        for index in 0..N {
            if !self.in_use[index] {
                self.in_use[index] = true;
                self.pages[index].scrub();
                return Ok(PoolLease::new(index));
            }
        }
        Err(EnvelopeFault::PoolExhausted)
    }

    /// Opens an active [`PoolLease`] as a mutable [`EnvelopePage`] writer.
    pub fn envelope_mut(
        &mut self,
        lease: &mut PoolLease,
    ) -> Result<EnvelopePage<'_>, EnvelopeFault> {
        let index = lease.slot();
        if index >= N || !self.in_use[index] {
            return Err(EnvelopeFault::InvalidLease);
        }
        Ok(EnvelopePage::from_buffer(&mut self.pages[index]))
    }

    /// Borrows the underlying [`PageBuffer`] of an active [`PoolLease`] immutably.
    pub fn buffer(&self, lease: &PoolLease) -> Result<&PageBuffer, EnvelopeFault> {
        let index = lease.slot();
        if index >= N || !self.in_use[index] {
            return Err(EnvelopeFault::InvalidLease);
        }
        Ok(&self.pages[index])
    }

    /// Consumes `lease`, scrubs its 4 KiB buffer, and returns the page to the pool for reuse.
    pub fn release(&mut self, lease: PoolLease) -> Result<(), EnvelopeFault> {
        let index = lease.slot();
        if index >= N || !self.in_use[index] {
            return Err(EnvelopeFault::InvalidLease);
        }
        self.pages[index].scrub();
        self.in_use[index] = false;
        Ok(())
    }

    /// Returns the number of currently free 4 KiB envelope pages in the pool.
    #[must_use]
    pub fn available(&self) -> usize {
        self.in_use.iter().filter(|&&busy| !busy).count()
    }
}

impl<const N: usize> Default for EnvelopePool<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_envelope_formats_parses_and_rejects_oversized_payloads() {
        let mut page = PageBuffer::zeroed();
        assert_eq!(core::mem::size_of::<PageBuffer>(), PAGE_SIZE);
        assert_eq!(core::mem::align_of::<PageBuffer>(), PAGE_SIZE);

        let mut env = EnvelopePage::from_buffer(&mut page);
        env.format_raw(0x1234_5678, b"hello badger ipc").unwrap();
        assert_eq!(env.remaining_bytes(), ENVELOPE_CAPACITY - 16);

        let frozen = env.freeze().unwrap();
        assert_eq!(frozen.tag(), 0x1234_5678);
        assert_eq!(frozen.mode(), EnvelopeMode::Raw);
        assert_eq!(frozen.record_count(), 1);
        assert_eq!(frozen.raw_payload().unwrap(), b"hello badger ipc");
        assert_eq!(frozen.records().unwrap_err(), EnvelopeFault::ModeMismatch);

        let too_big = [0xaa_u8; ENVELOPE_CAPACITY + 1];
        assert_eq!(
            env.format_raw(1, &too_big).unwrap_err(),
            EnvelopeFault::CapacityExceeded
        );

        // Corrupt record_count on a Raw envelope -> fail-fast InvalidRecordCount.
        page.as_bytes_mut()[6] = 2;
        assert_eq!(
            FrozenEnvelope::parse(&page).unwrap_err(),
            EnvelopeFault::InvalidRecordCount
        );
    }

    #[test]
    fn batched_envelope_packs_iterates_and_detects_corrupted_framing() {
        let mut page = PageBuffer::zeroed();
        {
            let mut env = EnvelopePage::from_buffer(&mut page);
            env.begin_batch(77);
            env.push_record(b"evt-1").unwrap();
            env.push_record(b"").unwrap();
            env.push_record(b"evt-three").unwrap();

            let frozen = env.freeze().unwrap();
            assert_eq!(frozen.tag(), 77);
            assert_eq!(frozen.mode(), EnvelopeMode::Batched);
            assert_eq!(frozen.record_count(), 3);
            assert_eq!(
                frozen.raw_payload().unwrap_err(),
                EnvelopeFault::ModeMismatch
            );

            let mut iter = frozen.records().unwrap();
            assert_eq!(iter.len(), 3);
            assert_eq!(iter.next(), Some(&b"evt-1"[..]));
            assert_eq!(iter.next(), Some(&b""[..]));
            assert_eq!(iter.next(), Some(&b"evt-three"[..]));
            assert_eq!(iter.next(), None);
        }

        // Corrupt first record length beyond used_bytes -> fail-fast TruncatedBatch.
        page.as_bytes_mut()[ENVELOPE_HEADER_BYTES] = 0xff;
        page.as_bytes_mut()[ENVELOPE_HEADER_BYTES + 1] = 0x0f;
        assert_eq!(
            FrozenEnvelope::parse(&page).unwrap_err(),
            EnvelopeFault::TruncatedBatch
        );

        // Corrupt magic -> fail-fast InvalidMagic.
        page.as_bytes_mut()[0] = 0x00;
        assert_eq!(
            FrozenEnvelope::parse(&page).unwrap_err(),
            EnvelopeFault::InvalidMagic
        );
    }

    #[test]
    fn envelope_pool_acquires_scrubs_and_recycles_4kib_pages_without_heap() {
        let mut pool = EnvelopePool::<2>::new();
        assert_eq!(pool.available(), 2);

        let mut lease_a = pool.acquire().unwrap();
        let lease_b = pool.acquire().unwrap();
        assert_eq!(pool.available(), 0);
        assert_eq!(pool.acquire().unwrap_err(), EnvelopeFault::PoolExhausted);

        {
            let mut env = pool.envelope_mut(&mut lease_a).unwrap();
            env.format_raw(9, b"secret-token").unwrap();
        }
        assert_eq!(
            FrozenEnvelope::parse(pool.buffer(&lease_a).unwrap())
                .unwrap()
                .raw_payload()
                .unwrap(),
            b"secret-token"
        );

        // Releasing scrubs the 4 KiB page and makes it available again.
        pool.release(lease_a).unwrap();
        assert_eq!(pool.available(), 1);

        let reused = pool.acquire().unwrap();
        assert!(pool
            .buffer(&reused)
            .unwrap()
            .as_bytes()
            .iter()
            .all(|&b| b == 0));

        pool.release(reused).unwrap();
        pool.release(lease_b).unwrap();
        assert_eq!(pool.available(), 2);
    }
}
