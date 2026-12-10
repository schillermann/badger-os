//! Self-contained, zero-heap [`ContainerArchive`] value object encoding either an immutable
//! `bundle/` or mutable `data/` namespace for encrypted persistence as a single `badger-store`
//! Merkle root.

use core::fmt;

use crate::path::{PathFault, ScopedPath, MAX_PATH_LEN};

/// Magic header identifying a serialized Badger OS container archive (`v1`).
pub const ARCHIVE_MAGIC: [u8; 8] = *b"BDGRARC1";

/// Fixed archive header size (`8` magic + `2` entry count = `10` bytes).
pub const ARCHIVE_HEADER_LEN: usize = 10;

/// Per-entry framing overhead (`1` path_len + `4` data_len = `5` bytes).
pub const ENTRY_FRAMING_LEN: usize = 5;

/// Default maximum distinct files per container archive (`16`).
pub const DEFAULT_MAX_ENTRIES: usize = 16;

/// Default maximum plaintext payload bytes per container archive (`4096`).
pub const DEFAULT_MAX_ARCHIVE_BYTES: usize = 4096;

/// Typed failure raised by [`ContainerArchive`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFault {
    /// Entry directory reached `MAX_ENTRIES`.
    TableFull,
    /// Contiguous plaintext payload buffer reached `MAX_BYTES`.
    ArchiveFull,
    /// Requested path does not exist in this container.
    EntryNotFound,
    /// Caller's output buffer is smaller than the entry or encoded archive.
    BufferTooSmall { required: usize, provided: usize },
    /// Encoded archive bytes are malformed, truncated, or contain duplicate/invalid paths.
    CorruptArchive,
    /// Underlying path validation failed during decoding.
    InvalidPath(PathFault),
}

impl From<PathFault> for ArchiveFault {
    fn from(fault: PathFault) -> Self {
        Self::InvalidPath(fault)
    }
}

impl fmt::Display for ArchiveFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TableFull => write!(f, "container archive entry table is full"),
            Self::ArchiveFull => write!(f, "container archive payload capacity exceeded"),
            Self::EntryNotFound => write!(f, "entry not found in container archive"),
            Self::BufferTooSmall { required, provided } => {
                write!(
                    f,
                    "archive buffer too small: need {required} bytes, got {provided}"
                )
            }
            Self::CorruptArchive => write!(f, "corrupt container archive framing"),
            Self::InvalidPath(p) => write!(f, "invalid archive path: {p}"),
        }
    }
}

#[derive(Clone, Copy)]
struct EntrySlot {
    path: ScopedPath,
    offset: usize,
    len: usize,
}

/// Zero-heap, compact, deterministic container archive storing confined `(ScopedPath -> &[u8])`
/// entries for a single `bundle/` or `data/` root.
#[derive(Clone)]
pub struct ContainerArchive<const MAX_ENTRIES: usize, const MAX_BYTES: usize> {
    entries: [Option<EntrySlot>; MAX_ENTRIES],
    entry_count: usize,
    payload: [u8; MAX_BYTES],
    used_bytes: usize,
}

impl<const MAX_ENTRIES: usize, const MAX_BYTES: usize> ContainerArchive<MAX_ENTRIES, MAX_BYTES> {
    /// Code-free primary constructor creating an empty container archive.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; MAX_ENTRIES],
            entry_count: 0,
            payload: [0u8; MAX_BYTES],
            used_bytes: 0,
        }
    }

    /// Upper bound on encoded byte length for this archive's const parameters.
    #[must_use]
    pub const fn max_encoded_len() -> usize {
        ARCHIVE_HEADER_LEN + MAX_ENTRIES * (ENTRY_FRAMING_LEN + MAX_PATH_LEN) + MAX_BYTES
    }

    /// Number of stored file entries.
    #[must_use]
    pub const fn entry_count(&self) -> usize {
        self.entry_count
    }

    /// Total plaintext payload bytes stored across all entries.
    #[must_use]
    pub const fn total_bytes(&self) -> usize {
        self.used_bytes
    }

    fn find_index(&self, path: &ScopedPath) -> Option<usize> {
        self.entries[..self.entry_count]
            .iter()
            .position(|slot| matches!(slot, Some(s) if &s.path == path))
    }

    /// Returns the plaintext bytes of `path` if present.
    #[must_use]
    pub fn get(&self, path: &ScopedPath) -> Option<&[u8]> {
        let idx = self.find_index(path)?;
        let slot = self.entries[idx]?;
        Some(&self.payload[slot.offset..slot.offset + slot.len])
    }

    /// Returns the byte length of `path` if present.
    #[must_use]
    pub fn entry_len(&self, path: &ScopedPath) -> Option<usize> {
        let idx = self.find_index(path)?;
        self.entries[idx].map(|s| s.len)
    }

    /// Inserts or atomically replaces `path` with `data`, compacting payload storage in place.
    pub fn put(&mut self, path: ScopedPath, data: &[u8]) -> Result<(), ArchiveFault> {
        if let Some(idx) = self.find_index(&path) {
            let old_slot = self.entries[idx].ok_or(ArchiveFault::EntryNotFound)?;
            let projected = self
                .used_bytes
                .saturating_sub(old_slot.len)
                .checked_add(data.len())
                .ok_or(ArchiveFault::ArchiveFull)?;
            if projected > MAX_BYTES {
                return Err(ArchiveFault::ArchiveFull);
            }
            self.remove_at(idx)?;
            self.append_new(path, data)
        } else {
            if self.entry_count >= MAX_ENTRIES {
                return Err(ArchiveFault::TableFull);
            }
            let projected = self
                .used_bytes
                .checked_add(data.len())
                .ok_or(ArchiveFault::ArchiveFull)?;
            if projected > MAX_BYTES {
                return Err(ArchiveFault::ArchiveFull);
            }
            self.append_new(path, data)
        }
    }

    fn append_new(&mut self, path: ScopedPath, data: &[u8]) -> Result<(), ArchiveFault> {
        let start = self.used_bytes;
        let end = start + data.len();
        self.payload[start..end].copy_from_slice(data);
        self.entries[self.entry_count] = Some(EntrySlot {
            path,
            offset: start,
            len: data.len(),
        });
        self.entry_count += 1;
        self.used_bytes = end;
        Ok(())
    }

    fn remove_at(&mut self, idx: usize) -> Result<usize, ArchiveFault> {
        let removed = self
            .entries
            .get(idx)
            .copied()
            .flatten()
            .ok_or(ArchiveFault::EntryNotFound)?;
        let rm_start = removed.offset;
        let rm_end = rm_start + removed.len;
        let tail_len = self.used_bytes - rm_end;
        if tail_len > 0 {
            self.payload.copy_within(rm_end..self.used_bytes, rm_start);
        }
        // Scrub vacated tail bytes so deleted secrets do not linger in RAM
        for b in &mut self.payload[self.used_bytes - removed.len..self.used_bytes] {
            *b = 0;
        }
        self.used_bytes -= removed.len;

        // Shift entry metadata left and adjust offsets of entries located after rm_start
        for i in idx + 1..self.entry_count {
            self.entries[i - 1] = self.entries[i];
        }
        self.entry_count -= 1;
        self.entries[self.entry_count] = None;

        for slot in self.entries[..self.entry_count].iter_mut().flatten() {
            if slot.offset >= rm_end {
                slot.offset -= removed.len;
            }
        }
        Ok(removed.len)
    }

    /// Removes `path` from the archive, returning its former byte length.
    pub fn remove(&mut self, path: &ScopedPath) -> Result<usize, ArchiveFault> {
        let idx = self.find_index(path).ok_or(ArchiveFault::EntryNotFound)?;
        self.remove_at(idx)
    }

    /// Iterates over all stored `(ScopedPath, &[u8])` entries without allocation.
    pub fn entries(&self) -> impl Iterator<Item = (ScopedPath, &[u8])> + '_ {
        self.entries[..self.entry_count]
            .iter()
            .flatten()
            .map(|slot| {
                (
                    slot.path,
                    &self.payload[slot.offset..slot.offset + slot.len],
                )
            })
    }

    /// Writes all stored entry paths into `out` and returns the count written.
    pub fn list(&self, out: &mut [ScopedPath]) -> Result<usize, ArchiveFault> {
        if out.len() < self.entry_count {
            return Err(ArchiveFault::BufferTooSmall {
                required: self.entry_count,
                provided: out.len(),
            });
        }
        for i in 0..self.entry_count {
            if let Some(slot) = self.entries[i] {
                out[i] = slot.path;
            }
        }
        Ok(self.entry_count)
    }

    /// Computes the exact serialized byte length of this archive.
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        let mut total = ARCHIVE_HEADER_LEN;
        for slot in self.entries[..self.entry_count].iter().flatten() {
            total += ENTRY_FRAMING_LEN + slot.path.len() + slot.len;
        }
        total
    }

    /// Serializes this archive deterministically into `out`.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, ArchiveFault> {
        let required = self.encoded_len();
        if out.len() < required {
            return Err(ArchiveFault::BufferTooSmall {
                required,
                provided: out.len(),
            });
        }
        out[..8].copy_from_slice(&ARCHIVE_MAGIC);
        out[8..10].copy_from_slice(&(self.entry_count as u16).to_le_bytes());

        let mut cursor = ARCHIVE_HEADER_LEN;
        for i in 0..self.entry_count {
            let slot = self.entries[i].ok_or(ArchiveFault::CorruptArchive)?;
            let p_bytes = slot.path.as_bytes();
            out[cursor] = p_bytes.len() as u8;
            cursor += 1;
            out[cursor..cursor + p_bytes.len()].copy_from_slice(p_bytes);
            cursor += p_bytes.len();
            out[cursor..cursor + 4].copy_from_slice(&(slot.len as u32).to_le_bytes());
            cursor += 4;
            out[cursor..cursor + slot.len()]
                .copy_from_slice(&self.payload[slot.offset..slot.offset + slot.len]);
            cursor += slot.len;
        }
        Ok(cursor)
    }

    /// Decodes a deterministically serialized archive, rejecting malformed or duplicate entries.
    pub fn decode(raw: &[u8]) -> Result<Self, ArchiveFault> {
        if raw.len() < ARCHIVE_HEADER_LEN || raw[..8] != ARCHIVE_MAGIC {
            return Err(ArchiveFault::CorruptArchive);
        }
        let count = usize::from(u16::from_le_bytes([raw[8], raw[9]]));
        if count > MAX_ENTRIES {
            return Err(ArchiveFault::TableFull);
        }
        let mut archive = Self::new();
        let mut cursor = ARCHIVE_HEADER_LEN;
        for _ in 0..count {
            if cursor >= raw.len() {
                return Err(ArchiveFault::CorruptArchive);
            }
            let p_len = usize::from(raw[cursor]);
            cursor += 1;
            if cursor + p_len + 4 > raw.len() {
                return Err(ArchiveFault::CorruptArchive);
            }
            let path_str = core::str::from_utf8(&raw[cursor..cursor + p_len])
                .map_err(|_| ArchiveFault::CorruptArchive)?;
            let path = ScopedPath::parse(path_str)?;
            cursor += p_len;

            if archive.find_index(&path).is_some() {
                return Err(ArchiveFault::CorruptArchive);
            }
            let d_len = u32::from_le_bytes([
                raw[cursor],
                raw[cursor + 1],
                raw[cursor + 2],
                raw[cursor + 3],
            ]) as usize;
            cursor += 4;
            if cursor + d_len > raw.len() {
                return Err(ArchiveFault::CorruptArchive);
            }
            let data = &raw[cursor..cursor + d_len];
            cursor += d_len;
            archive.put(path, data)?;
        }
        if cursor != raw.len() {
            return Err(ArchiveFault::CorruptArchive);
        }
        Ok(archive)
    }
}

impl EntrySlot {
    const fn len(self) -> usize {
        self.len
    }
}

impl<const MAX_ENTRIES: usize, const MAX_BYTES: usize> Default
    for ContainerArchive<MAX_ENTRIES, MAX_BYTES>
{
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_archive_roundtrips_replaces_and_compacts_without_leaks() {
        let mut arc = ContainerArchive::<4, 128>::new();
        let p1 = ScopedPath::parse("bin/app.elf").unwrap();
        let p2 = ScopedPath::parse("assets/icon.raw").unwrap();

        arc.put(p1, b"ELF-BINARY-V1").unwrap();
        arc.put(p2, b"ICON-BYTES").unwrap();
        assert_eq!(arc.entry_count(), 2);
        assert_eq!(arc.total_bytes(), 23);

        // Replace p1 with longer payload -> compacts cleanly
        arc.put(p1, b"ELF-BINARY-V2-LONGER").unwrap();
        assert_eq!(arc.get(&p1), Some(b"ELF-BINARY-V2-LONGER".as_slice()));
        assert_eq!(arc.get(&p2), Some(b"ICON-BYTES".as_slice()));
        assert_eq!(arc.total_bytes(), 30);

        let mut buf = [0u8; 256];
        let n = arc.encode(&mut buf).unwrap();
        let decoded = ContainerArchive::<4, 128>::decode(&buf[..n]).unwrap();
        assert_eq!(decoded.get(&p1), Some(b"ELF-BINARY-V2-LONGER".as_slice()));
        assert_eq!(decoded.get(&p2), Some(b"ICON-BYTES".as_slice()));

        assert_eq!(arc.remove(&p2).unwrap(), 10);
        assert_eq!(arc.entry_count(), 1);
        assert_eq!(arc.get(&p2), None);
    }
}
