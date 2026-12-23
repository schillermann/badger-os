//! External import/export projections bridging content-addressed [`ProjectTreePortal`]s with
//! `ContainerArchive` (web/bundle exchange), Store-mode PKZIP (`.zip`), and FAT32/USB volumes.
//!
//! Built around the polymorphic [`ProjectionSource`] and [`ProjectionSink`] contracts with
//! composable Elegant Objects decorators ([`Fat32SafeProjectionSink`], [`MaxSizeBoundedSink`],
//! [`PrefixFilteredSink`], [`AuditedProjectionSink`]).

use core::fmt;

use crate::container::{ArchiveFault, ContainerArchive};
use crate::path::{PathFault, ScopedPath};
use crate::project::{ProjectFault, ProjectTreePortal};
use crate::tree::{AuditSink, EntryKind, RingAuditLog};

/// Default maximum entries written into a single [`ZipProjectionSink`] (`32`).
pub const DEFAULT_ZIP_MAX_ENTRIES: usize = 32;

/// Default capacity of [`RingProjectionLog`].
pub const DEFAULT_PROJECTION_AUDIT_CAP: usize = 32;

const ZIP_LOCAL_MAGIC: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];
const ZIP_CENTRAL_MAGIC: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const ZIP_EOCD_MAGIC: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const ZIP_LOCAL_HEADER_LEN: usize = 30;
const ZIP_CENTRAL_HEADER_LEN: usize = 46;
const ZIP_EOCD_LEN: usize = 22;

/// Typed failure raised by import/export projections and decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectionFault {
    /// Path validation failed (e.g. `..` traversal or absolute path in ZIP/USB).
    InvalidPath(PathFault),
    /// Underlying project portal failed.
    Project(ProjectFault),
    /// Underlying [`ContainerArchive`] failed.
    Archive(ArchiveFault),
    /// ZIP payload is malformed, truncated, or uses an unsupported compression method.
    CorruptZip,
    /// ZIP entry CRC-32 checksum did not match its uncompressed data.
    ChecksumMismatch,
    /// Output buffer was too small.
    BufferTooSmall { required: usize, provided: usize },
    /// Fixed-capacity entry table was full.
    CapacityExceeded,
    /// Path violates FAT32/USB portability constraints (reserved name, forbidden char, trailing dot/space).
    Fat32Incompatible,
    /// Import/export exceeded [`MaxSizeBoundedSink`] limits (zip-bomb / upload guard).
    BudgetExceeded,
}

impl From<PathFault> for ProjectionFault {
    fn from(fault: PathFault) -> Self {
        Self::InvalidPath(fault)
    }
}

impl From<ProjectFault> for ProjectionFault {
    fn from(fault: ProjectFault) -> Self {
        match fault {
            ProjectFault::InvalidPath(p) => Self::InvalidPath(p),
            ProjectFault::BufferTooSmall { required, provided } => {
                Self::BufferTooSmall { required, provided }
            }
            other => Self::Project(other),
        }
    }
}

impl From<ArchiveFault> for ProjectionFault {
    fn from(fault: ArchiveFault) -> Self {
        match fault {
            ArchiveFault::InvalidPath(p) => Self::InvalidPath(p),
            ArchiveFault::BufferTooSmall { required, provided } => {
                Self::BufferTooSmall { required, provided }
            }
            ArchiveFault::TableFull | ArchiveFault::ArchiveFull => Self::CapacityExceeded,
            other => Self::Archive(other),
        }
    }
}

impl fmt::Display for ProjectionFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(p) => write!(f, "projection path rejected: {p}"),
            Self::Project(p) => write!(f, "projection portal fault: {p}"),
            Self::Archive(a) => write!(f, "projection archive fault: {a}"),
            Self::CorruptZip => f.write_str("corrupt or unsupported ZIP archive"),
            Self::ChecksumMismatch => f.write_str("ZIP CRC-32 checksum mismatch"),
            Self::BufferTooSmall { required, provided } => {
                write!(
                    f,
                    "projection buffer too small: need {required}, got {provided}"
                )
            }
            Self::CapacityExceeded => f.write_str("projection entry capacity exceeded"),
            Self::Fat32Incompatible => f.write_str("path is incompatible with FAT32/USB volumes"),
            Self::BudgetExceeded => f.write_str("projection byte or entry budget exceeded"),
        }
    }
}

/// Polymorphic consumer receiving `(ScopedPath, EntryKind, &[u8])` entries during projection.
pub trait ProjectionSink {
    /// Accepts a single validated entry into the target projection.
    fn accept(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<(), ProjectionFault>;

    /// Finalizes the target projection (e.g. writing ZIP central directory / committing portal).
    fn finish(&mut self) -> Result<(), ProjectionFault>;
}

impl<S: ProjectionSink + ?Sized> ProjectionSink for &mut S {
    fn accept(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<(), ProjectionFault> {
        (**self).accept(path, kind, data)
    }

    fn finish(&mut self) -> Result<(), ProjectionFault> {
        (**self).finish()
    }
}

/// Polymorphic producer streaming entries into any [`ProjectionSink`].
pub trait ProjectionSource {
    /// Streams all entries into `sink`, returning the number of entries transferred.
    fn drive(&mut self, sink: &mut dyn ProjectionSink) -> Result<usize, ProjectionFault>;
}

/// IEEE 802.3 CRC-32 (zero lookup table, `#![no_std]`, `#![forbid(unsafe_code)]`).
#[must_use]
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

/// [`ProjectionSource`] reading a flattened path-tree from any [`ProjectTreePortal`].
pub struct PortalProjectionSource<'a, P, const MAX_ENTRIES: usize = 64, const SCRATCH: usize = 2048>
{
    portal: &'a mut P,
}

impl<'a, P, const MAX_ENTRIES: usize, const SCRATCH: usize>
    PortalProjectionSource<'a, P, MAX_ENTRIES, SCRATCH>
{
    /// Code-free primary constructor.
    #[must_use]
    pub fn new(portal: &'a mut P) -> Self {
        Self { portal }
    }
}

impl<P: ProjectTreePortal, const MAX_ENTRIES: usize, const SCRATCH: usize> ProjectionSource
    for PortalProjectionSource<'_, P, MAX_ENTRIES, SCRATCH>
{
    fn drive(&mut self, sink: &mut dyn ProjectionSink) -> Result<usize, ProjectionFault> {
        let mut entries = [None; MAX_ENTRIES];
        let count = self.portal.list_entries(&mut entries)?;
        let mut buf = [0u8; SCRATCH];
        for entry in entries.iter().take(count).flatten() {
            let n = self.portal.read_file(entry.path(), &mut buf)?;
            sink.accept(entry.path(), entry.kind(), &buf[..n])?;
        }
        sink.finish()?;
        Ok(count)
    }
}

/// [`ProjectionSink`] importing entries into any [`ProjectTreePortal`].
pub struct PortalProjectionSink<'a, P> {
    portal: &'a mut P,
    commit_snapshot: bool,
}

impl<'a, P> PortalProjectionSink<'a, P> {
    /// Code-free primary constructor.
    #[must_use]
    pub fn new(portal: &'a mut P, commit_snapshot: bool) -> Self {
        Self {
            portal,
            commit_snapshot,
        }
    }
}

impl<P: ProjectTreePortal> ProjectionSink for PortalProjectionSink<'_, P> {
    fn accept(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<(), ProjectionFault> {
        let _ = self.portal.write_file(path, kind, data)?;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ProjectionFault> {
        if self.commit_snapshot {
            let _ = self.portal.snapshot()?;
        }
        Ok(())
    }
}

/// [`ProjectionSource`] streaming entries from a [`ContainerArchive`] (bundles / web payloads).
pub struct ArchiveProjectionSource<'a, const MAX_ENTRIES: usize, const MAX_BYTES: usize> {
    archive: &'a ContainerArchive<MAX_ENTRIES, MAX_BYTES>,
}

impl<'a, const MAX_ENTRIES: usize, const MAX_BYTES: usize>
    ArchiveProjectionSource<'a, MAX_ENTRIES, MAX_BYTES>
{
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(archive: &'a ContainerArchive<MAX_ENTRIES, MAX_BYTES>) -> Self {
        Self { archive }
    }
}

impl<const MAX_ENTRIES: usize, const MAX_BYTES: usize> ProjectionSource
    for ArchiveProjectionSource<'_, MAX_ENTRIES, MAX_BYTES>
{
    fn drive(&mut self, sink: &mut dyn ProjectionSink) -> Result<usize, ProjectionFault> {
        for (path, bytes) in self.archive.entries() {
            sink.accept(&path, EntryKind::Blob, bytes)?;
        }
        sink.finish()?;
        Ok(self.archive.entry_count())
    }
}

/// [`ProjectionSink`] packing entries into a [`ContainerArchive`].
pub struct ArchiveProjectionSink<'a, const MAX_ENTRIES: usize, const MAX_BYTES: usize> {
    archive: &'a mut ContainerArchive<MAX_ENTRIES, MAX_BYTES>,
}

impl<'a, const MAX_ENTRIES: usize, const MAX_BYTES: usize>
    ArchiveProjectionSink<'a, MAX_ENTRIES, MAX_BYTES>
{
    /// Code-free primary constructor.
    #[must_use]
    pub fn new(archive: &'a mut ContainerArchive<MAX_ENTRIES, MAX_BYTES>) -> Self {
        Self { archive }
    }
}

impl<const MAX_ENTRIES: usize, const MAX_BYTES: usize> ProjectionSink
    for ArchiveProjectionSink<'_, MAX_ENTRIES, MAX_BYTES>
{
    fn accept(
        &mut self,
        path: &ScopedPath,
        _kind: EntryKind,
        data: &[u8],
    ) -> Result<(), ProjectionFault> {
        self.archive.put(*path, data)?;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ProjectionFault> {
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct ZipRecord {
    path: ScopedPath,
    kind: EntryKind,
    crc32: u32,
    size: u32,
    local_offset: u32,
}

/// [`ProjectionSink`] writing a standards-compliant Store-mode (method 0, IEEE CRC-32) PKZIP
/// archive directly into `out` with zero heap allocation.
pub struct ZipProjectionSink<'a, const MAX_ENTRIES: usize = DEFAULT_ZIP_MAX_ENTRIES> {
    out: &'a mut [u8],
    cursor: usize,
    records: [Option<ZipRecord>; MAX_ENTRIES],
    count: usize,
    finished: bool,
}

impl<'a, const MAX_ENTRIES: usize> ZipProjectionSink<'a, MAX_ENTRIES> {
    /// Code-free primary constructor.
    #[must_use]
    pub fn new(out: &'a mut [u8]) -> Self {
        Self {
            out,
            cursor: 0,
            records: [None; MAX_ENTRIES],
            count: 0,
            finished: false,
        }
    }

    /// Total encoded `.zip` byte length after [`ProjectionSink::finish`].
    #[must_use]
    pub const fn bytes_written(&self) -> usize {
        self.cursor
    }

    fn ensure_space(&self, extra: usize) -> Result<(), ProjectionFault> {
        let needed = self.cursor.saturating_add(extra);
        if needed > self.out.len() {
            return Err(ProjectionFault::BufferTooSmall {
                required: needed,
                provided: self.out.len(),
            });
        }
        Ok(())
    }
}

impl<const MAX_ENTRIES: usize> ProjectionSink for ZipProjectionSink<'_, MAX_ENTRIES> {
    fn accept(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<(), ProjectionFault> {
        if kind.is_tree() || self.finished {
            return Err(ProjectionFault::CorruptZip);
        }
        if self.count >= MAX_ENTRIES {
            return Err(ProjectionFault::CapacityExceeded);
        }
        let name = path.as_bytes();
        let entry_len = ZIP_LOCAL_HEADER_LEN + name.len() + data.len();
        self.ensure_space(entry_len)?;

        let local_offset = self.cursor as u32;
        let crc = crc32_ieee(data);
        let size = data.len() as u32;
        let name_len = name.len() as u16;

        let hdr = &mut self.out[self.cursor..self.cursor + ZIP_LOCAL_HEADER_LEN];
        hdr.fill(0);
        hdr[0..4].copy_from_slice(&ZIP_LOCAL_MAGIC);
        hdr[4..6].copy_from_slice(&20u16.to_le_bytes()); // version needed
        hdr[14..18].copy_from_slice(&crc.to_le_bytes());
        hdr[18..22].copy_from_slice(&size.to_le_bytes());
        hdr[22..26].copy_from_slice(&size.to_le_bytes());
        hdr[26..28].copy_from_slice(&name_len.to_le_bytes());
        self.cursor += ZIP_LOCAL_HEADER_LEN;

        self.out[self.cursor..self.cursor + name.len()].copy_from_slice(name);
        self.cursor += name.len();
        self.out[self.cursor..self.cursor + data.len()].copy_from_slice(data);
        self.cursor += data.len();

        self.records[self.count] = Some(ZipRecord {
            path: *path,
            kind,
            crc32: crc,
            size,
            local_offset,
        });
        self.count += 1;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ProjectionFault> {
        if self.finished {
            return Ok(());
        }
        let cd_offset = self.cursor as u32;
        for rec in self.records[..self.count].iter().flatten() {
            let name = rec.path.as_bytes();
            self.ensure_space(ZIP_CENTRAL_HEADER_LEN + name.len())?;

            let ext_attrs: u32 = match rec.kind {
                EntryKind::Executable => 0o100755u32 << 16,
                EntryKind::Blob | EntryKind::Tree => 0o100644u32 << 16,
            };
            let hdr = &mut self.out[self.cursor..self.cursor + ZIP_CENTRAL_HEADER_LEN];
            hdr.fill(0);
            hdr[0..4].copy_from_slice(&ZIP_CENTRAL_MAGIC);
            hdr[4..6].copy_from_slice(&((3u16 << 8) | 20u16).to_le_bytes()); // UNIX + v2.0
            hdr[6..8].copy_from_slice(&20u16.to_le_bytes());
            hdr[16..20].copy_from_slice(&rec.crc32.to_le_bytes());
            hdr[20..24].copy_from_slice(&rec.size.to_le_bytes());
            hdr[24..28].copy_from_slice(&rec.size.to_le_bytes());
            hdr[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
            hdr[38..42].copy_from_slice(&ext_attrs.to_le_bytes());
            hdr[42..46].copy_from_slice(&rec.local_offset.to_le_bytes());
            self.cursor += ZIP_CENTRAL_HEADER_LEN;

            self.out[self.cursor..self.cursor + name.len()].copy_from_slice(name);
            self.cursor += name.len();
        }
        let cd_size = (self.cursor as u32) - cd_offset;
        self.ensure_space(ZIP_EOCD_LEN)?;
        let eocd = &mut self.out[self.cursor..self.cursor + ZIP_EOCD_LEN];
        eocd.fill(0);
        eocd[0..4].copy_from_slice(&ZIP_EOCD_MAGIC);
        eocd[8..10].copy_from_slice(&(self.count as u16).to_le_bytes());
        eocd[10..12].copy_from_slice(&(self.count as u16).to_le_bytes());
        eocd[12..16].copy_from_slice(&cd_size.to_le_bytes());
        eocd[16..20].copy_from_slice(&cd_offset.to_le_bytes());
        self.cursor += ZIP_EOCD_LEN;
        self.finished = true;
        Ok(())
    }
}

/// [`ProjectionSource`] reading and verifying a Store-mode PKZIP archive (`PK\x03\x04`..`PK\x05\x06`),
/// rejecting Zip-Slip (`../`) paths and CRC-32 mismatches.
pub struct ZipProjectionSource<'a> {
    raw: &'a [u8],
}

impl<'a> ZipProjectionSource<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(raw: &'a [u8]) -> Self {
        Self { raw }
    }
}

impl ProjectionSource for ZipProjectionSource<'_> {
    fn drive(&mut self, sink: &mut dyn ProjectionSink) -> Result<usize, ProjectionFault> {
        if self.raw.len() < ZIP_EOCD_LEN {
            return Err(ProjectionFault::CorruptZip);
        }
        let eocd_off = self.raw.len() - ZIP_EOCD_LEN;
        let eocd = &self.raw[eocd_off..];
        if eocd[0..4] != ZIP_EOCD_MAGIC {
            return Err(ProjectionFault::CorruptZip);
        }
        let entries = usize::from(u16::from_le_bytes([eocd[10], eocd[11]]));
        let cd_size = u32::from_le_bytes([eocd[12], eocd[13], eocd[14], eocd[15]]) as usize;
        let cd_offset = u32::from_le_bytes([eocd[16], eocd[17], eocd[18], eocd[19]]) as usize;
        if cd_offset.checked_add(cd_size) != Some(eocd_off) {
            return Err(ProjectionFault::CorruptZip);
        }

        let mut cd_cursor = cd_offset;
        for _ in 0..entries {
            if cd_cursor + ZIP_CENTRAL_HEADER_LEN > eocd_off {
                return Err(ProjectionFault::CorruptZip);
            }
            let ch = &self.raw[cd_cursor..cd_cursor + ZIP_CENTRAL_HEADER_LEN];
            if ch[0..4] != ZIP_CENTRAL_MAGIC {
                return Err(ProjectionFault::CorruptZip);
            }
            let method = u16::from_le_bytes([ch[10], ch[11]]);
            if method != 0 {
                return Err(ProjectionFault::CorruptZip);
            }
            let crc = u32::from_le_bytes([ch[16], ch[17], ch[18], ch[19]]);
            let comp_size = u32::from_le_bytes([ch[20], ch[21], ch[22], ch[23]]) as usize;
            let uncomp_size = u32::from_le_bytes([ch[24], ch[25], ch[26], ch[27]]) as usize;
            if comp_size != uncomp_size {
                return Err(ProjectionFault::CorruptZip);
            }
            let name_len = usize::from(u16::from_le_bytes([ch[28], ch[29]]));
            let extra_len = usize::from(u16::from_le_bytes([ch[30], ch[31]]));
            let comment_len = usize::from(u16::from_le_bytes([ch[32], ch[33]]));
            let ext_attrs = u32::from_le_bytes([ch[38], ch[39], ch[40], ch[41]]);
            let local_off = u32::from_le_bytes([ch[42], ch[43], ch[44], ch[45]]) as usize;

            cd_cursor += ZIP_CENTRAL_HEADER_LEN;
            if cd_cursor + name_len + extra_len + comment_len > eocd_off {
                return Err(ProjectionFault::CorruptZip);
            }
            let name_bytes = &self.raw[cd_cursor..cd_cursor + name_len];
            let name_str =
                core::str::from_utf8(name_bytes).map_err(|_| ProjectionFault::CorruptZip)?;
            let path = ScopedPath::parse(name_str)?;
            cd_cursor += name_len + extra_len + comment_len;

            if local_off + ZIP_LOCAL_HEADER_LEN > cd_offset {
                return Err(ProjectionFault::CorruptZip);
            }
            let lh = &self.raw[local_off..local_off + ZIP_LOCAL_HEADER_LEN];
            if lh[0..4] != ZIP_LOCAL_MAGIC {
                return Err(ProjectionFault::CorruptZip);
            }
            let l_name_len = usize::from(u16::from_le_bytes([lh[26], lh[27]]));
            let l_extra_len = usize::from(u16::from_le_bytes([lh[28], lh[29]]));
            let lh_name_start = local_off
                .checked_add(ZIP_LOCAL_HEADER_LEN)
                .ok_or(ProjectionFault::CorruptZip)?;
            let lh_name_end = lh_name_start
                .checked_add(l_name_len)
                .ok_or(ProjectionFault::CorruptZip)?;
            let data_start = lh_name_end
                .checked_add(l_extra_len)
                .ok_or(ProjectionFault::CorruptZip)?;
            let data_end = data_start
                .checked_add(uncomp_size)
                .ok_or(ProjectionFault::CorruptZip)?;
            if data_end > cd_offset || &self.raw[lh_name_start..lh_name_end] != name_bytes {
                return Err(ProjectionFault::CorruptZip);
            }
            let data = &self.raw[data_start..data_end];
            if crc32_ieee(data) != crc {
                return Err(ProjectionFault::ChecksumMismatch);
            }
            let kind = if ((ext_attrs >> 16) & 0o111) != 0 {
                EntryKind::Executable
            } else {
                EntryKind::Blob
            };
            sink.accept(&path, kind, data)?;
        }
        if cd_cursor != eocd_off {
            return Err(ProjectionFault::CorruptZip);
        }
        sink.finish()?;
        Ok(entries)
    }
}

/// Decorator enforcing FAT32/USB portability rules on every projected path.
pub struct Fat32SafeProjectionSink<S> {
    inner: S,
}

impl<S> Fat32SafeProjectionSink<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: S) -> Self {
        Self { inner }
    }

    /// Borrows the wrapped sink.
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.inner
    }

    fn validate_fat32(path: &ScopedPath) -> Result<(), ProjectionFault> {
        for seg in path.as_str().split('/') {
            if seg.is_empty() || seg.ends_with(' ') || seg.ends_with('.') {
                return Err(ProjectionFault::Fat32Incompatible);
            }
            for b in seg.bytes() {
                if matches!(b, b'<' | b'>' | b':' | b'"' | b'|' | b'?' | b'*') {
                    return Err(ProjectionFault::Fat32Incompatible);
                }
            }
            let stem = seg.split('.').next().unwrap_or(seg);
            if is_fat32_reserved_name(stem) {
                return Err(ProjectionFault::Fat32Incompatible);
            }
        }
        Ok(())
    }
}

fn is_fat32_reserved_name(stem: &str) -> bool {
    let mut upper = [0u8; 4];
    let bytes = stem.as_bytes();
    if bytes.len() < 3 || bytes.len() > 4 {
        return false;
    }
    for (i, &b) in bytes.iter().enumerate() {
        upper[i] = b.to_ascii_uppercase();
    }
    match &upper[..bytes.len()] {
        b"CON" | b"PRN" | b"AUX" | b"NUL" => true,
        [b'C', b'O', b'M', n] | [b'L', b'P', b'T', n] if (b'1'..=b'9').contains(n) => true,
        _ => false,
    }
}

impl<S: ProjectionSink> ProjectionSink for Fat32SafeProjectionSink<S> {
    fn accept(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<(), ProjectionFault> {
        Self::validate_fat32(path)?;
        self.inner.accept(path, kind, data)
    }

    fn finish(&mut self) -> Result<(), ProjectionFault> {
        self.inner.finish()
    }
}

/// Decorator bounding total entry count and payload bytes accepted by a [`ProjectionSink`]
/// (protects against zip-bombs and oversized web uploads).
pub struct MaxSizeBoundedSink<S> {
    inner: S,
    max_entries: usize,
    max_total_bytes: usize,
    seen_entries: usize,
    seen_bytes: usize,
}

impl<S> MaxSizeBoundedSink<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: S, max_entries: usize, max_total_bytes: usize) -> Self {
        Self {
            inner,
            max_entries,
            max_total_bytes,
            seen_entries: 0,
            seen_bytes: 0,
        }
    }

    /// Borrows the wrapped sink.
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.inner
    }

    /// Entries accepted so far.
    #[must_use]
    pub const fn seen_entries(&self) -> usize {
        self.seen_entries
    }

    /// Total payload bytes accepted so far.
    #[must_use]
    pub const fn seen_bytes(&self) -> usize {
        self.seen_bytes
    }
}

impl<S: ProjectionSink> ProjectionSink for MaxSizeBoundedSink<S> {
    fn accept(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<(), ProjectionFault> {
        let next_entries = self.seen_entries + 1;
        let next_bytes = self
            .seen_bytes
            .checked_add(data.len())
            .ok_or(ProjectionFault::BudgetExceeded)?;
        if next_entries > self.max_entries || next_bytes > self.max_total_bytes {
            return Err(ProjectionFault::BudgetExceeded);
        }
        self.inner.accept(path, kind, data)?;
        self.seen_entries = next_entries;
        self.seen_bytes = next_bytes;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ProjectionFault> {
        self.inner.finish()
    }
}

/// Filter mode for [`PrefixFilteredSink`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefixFilterMode {
    /// Forward only entries whose path starts with `prefix/` (or equals `prefix`).
    Include,
    /// Skip entries whose path starts with `prefix/` (e.g. skip `.git` on release export).
    Exclude,
}

/// Decorator filtering entries by path prefix before forwarding to `inner`.
pub struct PrefixFilteredSink<'a, S> {
    inner: S,
    prefix: &'a str,
    mode: PrefixFilterMode,
}

impl<'a, S> PrefixFilteredSink<'a, S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: S, prefix: &'a str, mode: PrefixFilterMode) -> Self {
        Self {
            inner,
            prefix,
            mode,
        }
    }

    /// Borrows the wrapped sink.
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.inner
    }

    fn matches_prefix(&self, path: &ScopedPath) -> bool {
        let s = path.as_str();
        s == self.prefix
            || s.strip_prefix(self.prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    }
}

impl<S: ProjectionSink> ProjectionSink for PrefixFilteredSink<'_, S> {
    fn accept(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<(), ProjectionFault> {
        let matched = self.matches_prefix(path);
        let forward = match self.mode {
            PrefixFilterMode::Include => matched,
            PrefixFilterMode::Exclude => !matched,
        };
        if forward {
            self.inner.accept(path, kind, data)?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ProjectionFault> {
        self.inner.finish()
    }
}

/// Immutable audit event emitted by [`AuditedProjectionSink`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectionAuditEvent {
    path: ScopedPath,
    bytes: usize,
}

impl ProjectionAuditEvent {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(path: ScopedPath, bytes: usize) -> Self {
        Self { path, bytes }
    }

    /// Projected file path.
    #[must_use]
    pub const fn path(&self) -> &ScopedPath {
        &self.path
    }

    /// Payload byte length.
    #[must_use]
    pub const fn bytes(&self) -> usize {
        self.bytes
    }
}

/// Ring log specialization for [`ProjectionAuditEvent`].
pub type RingProjectionLog<const CAP: usize = DEFAULT_PROJECTION_AUDIT_CAP> =
    RingAuditLog<ProjectionAuditEvent, CAP>;

/// Decorator auditing all projected entries into an [`AuditSink<ProjectionAuditEvent>`].
pub struct AuditedProjectionSink<S, L> {
    inner: S,
    log: L,
}

impl<S, L> AuditedProjectionSink<S, L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: S, log: L) -> Self {
        Self { inner, log }
    }

    /// Borrows the wrapped sink.
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.inner
    }

    /// Borrows the audit log.
    #[must_use]
    pub const fn log(&self) -> &L {
        &self.log
    }
}

impl<S: ProjectionSink, L: AuditSink<ProjectionAuditEvent>> ProjectionSink
    for AuditedProjectionSink<S, L>
{
    fn accept(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<(), ProjectionFault> {
        self.inner.accept(path, kind, data)?;
        self.log
            .record(ProjectionAuditEvent::new(*path, data.len()));
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ProjectionFault> {
        self.inner.finish()
    }
}

#[derive(Clone, Copy)]
struct VolumeEntry<const MAX_BYTES: usize> {
    path: ScopedPath,
    kind: EntryKind,
    data: [u8; MAX_BYTES],
    len: usize,
}

/// Pure in-memory fake [`ProjectionSink`] / [`ProjectionSource`] representing an external
/// USB/FAT32 volume in deterministic unit tests.
pub struct FakeVolume<const MAX_FILES: usize = 16, const MAX_BYTES: usize = 512> {
    entries: [Option<VolumeEntry<MAX_BYTES>>; MAX_FILES],
    count: usize,
    finished: bool,
}

impl<const MAX_FILES: usize, const MAX_BYTES: usize> FakeVolume<MAX_FILES, MAX_BYTES> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; MAX_FILES],
            count: 0,
            finished: false,
        }
    }

    /// Number of files stored in the fake external volume.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Returns `true` when empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Whether [`ProjectionSink::finish`] has been called.
    #[must_use]
    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    /// Looks up a file's bytes on the fake volume.
    #[must_use]
    pub fn get(&self, path: &ScopedPath) -> Option<&[u8]> {
        let entry = self.entries[..self.count]
            .iter()
            .flatten()
            .find(|e| &e.path == path)?;
        Some(&entry.data[..entry.len])
    }
}

impl<const MAX_FILES: usize, const MAX_BYTES: usize> Default for FakeVolume<MAX_FILES, MAX_BYTES> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_FILES: usize, const MAX_BYTES: usize> ProjectionSink
    for FakeVolume<MAX_FILES, MAX_BYTES>
{
    fn accept(
        &mut self,
        path: &ScopedPath,
        kind: EntryKind,
        data: &[u8],
    ) -> Result<(), ProjectionFault> {
        if data.len() > MAX_BYTES {
            return Err(ProjectionFault::BufferTooSmall {
                required: data.len(),
                provided: MAX_BYTES,
            });
        }
        if self.count >= MAX_FILES {
            return Err(ProjectionFault::CapacityExceeded);
        }
        let mut buf = [0u8; MAX_BYTES];
        buf[..data.len()].copy_from_slice(data);
        self.entries[self.count] = Some(VolumeEntry {
            path: *path,
            kind,
            data: buf,
            len: data.len(),
        });
        self.count += 1;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ProjectionFault> {
        self.finished = true;
        Ok(())
    }
}

impl<const MAX_FILES: usize, const MAX_BYTES: usize> ProjectionSource
    for FakeVolume<MAX_FILES, MAX_BYTES>
{
    fn drive(&mut self, sink: &mut dyn ProjectionSink) -> Result<usize, ProjectionFault> {
        for entry in self.entries[..self.count].iter().flatten() {
            sink.accept(&entry.path, entry.kind, &entry.data[..entry.len])?;
        }
        sink.finish()?;
        Ok(self.count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{ProjectId, VaultProjectPortal};
    use crate::tree::FakeContentVault;

    #[test]
    fn project_exports_to_real_zip_and_reimports_with_crc_and_zip_slip_protection() {
        let vault = FakeContentVault::<64, 2122>::new(64);
        let pid = ProjectId::new(10).unwrap();
        let mut src_portal = VaultProjectPortal::create_empty(vault, pid).unwrap();

        src_portal
            .write_file(
                &ScopedPath::parse("Cargo.toml").unwrap(),
                EntryKind::Blob,
                b"[package]\nname = \"badger-app\"\n",
            )
            .unwrap();
        src_portal
            .write_file(
                &ScopedPath::parse("src/main.rs").unwrap(),
                EntryKind::Executable,
                b"fn main() {}\n",
            )
            .unwrap();
        src_portal
            .write_file(
                &ScopedPath::parse(".git/HEAD").unwrap(),
                EntryKind::Blob,
                b"ref: refs/heads/main\n",
            )
            .unwrap();

        // Export excluding .git/ into a Store-mode PKZIP archive
        let mut zip_buf = [0u8; 2048];
        let zip_len = {
            let zip_sink = ZipProjectionSink::<8>::new(&mut zip_buf);
            let mut filtered = PrefixFilteredSink::new(zip_sink, ".git", PrefixFilterMode::Exclude);
            PortalProjectionSource::<_, 16, 512>::new(&mut src_portal)
                .drive(&mut filtered)
                .unwrap();
            filtered.inner().bytes_written()
        };
        assert!(zip_buf[..zip_len].starts_with(&ZIP_LOCAL_MAGIC));

        // Import ZIP into a fresh ProjectTreePortal via MaxSizeBounded + Fat32Safe + Audited decorators
        let dst_vault = FakeContentVault::<64, 2122>::new(64);
        let mut dst_portal = VaultProjectPortal::create_empty(dst_vault, pid).unwrap();
        {
            let mut p_sink = PortalProjectionSink::new(&mut dst_portal, true);
            let mut bounded =
                MaxSizeBoundedSink::new(&mut p_sink as &mut dyn ProjectionSink, 8, 1024);
            let mut fat_safe =
                Fat32SafeProjectionSink::new(&mut bounded as &mut dyn ProjectionSink);
            let mut audited = AuditedProjectionSink::new(
                &mut fat_safe as &mut dyn ProjectionSink,
                RingProjectionLog::<8>::new(),
            );
            let transferred = ZipProjectionSource::new(&zip_buf[..zip_len])
                .drive(&mut audited)
                .unwrap();
            assert_eq!(transferred, 2);
            assert_eq!(audited.log().total(), 2);
        }

        let mut out = [0u8; 64];
        let n = dst_portal
            .read_file(&ScopedPath::parse("src/main.rs").unwrap(), &mut out)
            .unwrap();
        assert_eq!(&out[..n], b"fn main() {}\n");
        assert_eq!(
            dst_portal
                .stat(&ScopedPath::parse("src/main.rs").unwrap())
                .unwrap()
                .kind(),
            EntryKind::Executable
        );

        // Corrupt a payload byte -> CRC-32 mismatch detected on import
        zip_buf[45] ^= 0xFF;
        let mut dummy = FakeVolume::<8, 256>::new();
        assert_eq!(
            ZipProjectionSource::new(&zip_buf[..zip_len]).drive(&mut dummy),
            Err(ProjectionFault::ChecksumMismatch)
        );
    }

    #[test]
    fn fat32_and_archive_projections_enforce_portability_and_budgets() {
        let mut fk_vol = FakeVolume::<8, 256>::new();
        let mut guarded =
            MaxSizeBoundedSink::new(Fat32SafeProjectionSink::new(&mut fk_vol), 4, 256);

        // Reserved DOS/FAT32 device name rejected
        assert_eq!(
            guarded.accept(
                &ScopedPath::parse("docs/CON.txt").unwrap(),
                EntryKind::Blob,
                b"hello",
            ),
            Err(ProjectionFault::Fat32Incompatible)
        );

        // Valid file succeeds and roundtrips through ContainerArchive
        let p = ScopedPath::parse("notes/todo.txt").unwrap();
        guarded.accept(&p, EntryKind::Blob, b"buy milk").unwrap();
        guarded.finish().unwrap();

        let mut archive = ContainerArchive::<4, 256>::new();
        ArchiveProjectionSink::new(&mut archive)
            .accept(&p, EntryKind::Blob, fk_vol.get(&p).unwrap())
            .unwrap();
        assert_eq!(archive.get(&p), Some(b"buy milk".as_slice()));
    }
}
