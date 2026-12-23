//! Container root directory and explicit root-pinning table serialized as a self-verifying
//! [`ChunkKind::Catalog`] block.

use core::fmt;

use crate::chunk::{ChunkBlock, ChunkFault, ChunkKind, MAX_LEAF_PAYLOAD};
use crate::hash::{ContentHash, HASH_LEN};

/// Default maximum active container roots per store catalog (`8`).
pub const DEFAULT_MAX_ROOTS: usize = 8;
/// Default maximum explicitly pinned roots per store catalog (`4`).
pub const DEFAULT_MAX_PINS: usize = 4;

const CATALOG_HEADER_LEN: usize = 4;
const ROOT_ENTRY_BYTES: usize = 8 + HASH_LEN; // 40 bytes

/// Strongly typed identifier for an active container or dataset root (e.g. `bundle/` or `data/`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RootId(u64);

impl RootId {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// Raw 64-bit identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for RootId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "root#{}", self.0)
    }
}

/// Typed failure raised by [`RootCatalog`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogFault {
    /// Target [`ContentHash`] is the zero sentinel.
    ZeroHash,
    /// Active container root table is at capacity.
    RootTableFull,
    /// Explicit pin table is at capacity.
    PinTableFull,
    /// Requested root identifier does not exist.
    RootNotFound(RootId),
    /// Requested pin hash does not exist.
    PinNotFound(ContentHash),
    /// Serialized catalog exceeds a single [`ChunkBlock`] payload (`472` bytes).
    SerializedOverflow,
    /// Underlying chunk decoding or framing failed.
    CorruptCatalog,
}

impl fmt::Display for CatalogFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroHash => write!(f, "cannot bind or pin the zero content hash"),
            Self::RootTableFull => write!(f, "active root table is full"),
            Self::PinTableFull => write!(f, "pinned root table is full"),
            Self::RootNotFound(id) => write!(f, "{id} not found in catalog"),
            Self::PinNotFound(h) => write!(f, "pin {h} not found in catalog"),
            Self::SerializedOverflow => {
                write!(f, "catalog exceeds single-chunk serialization limit")
            }
            Self::CorruptCatalog => write!(f, "corrupt catalog chunk"),
        }
    }
}

impl From<ChunkFault> for CatalogFault {
    fn from(_: ChunkFault) -> Self {
        Self::CorruptCatalog
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RootSlot {
    occupied: bool,
    id: RootId,
    hash: ContentHash,
}

impl RootSlot {
    const EMPTY: Self = Self {
        occupied: false,
        id: RootId::new(0),
        hash: ContentHash::ZERO,
    };
}

/// Fixed-capacity directory of active container roots and explicitly pinned hashes.
///
/// Updating an existing [`RootId`] replaces its hash immediately (no automatic user-data history),
/// while [`Self::pin`] retains an arbitrary hash across commits and GC until [`Self::unpin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootCatalog<
    const MAX_ROOTS: usize = DEFAULT_MAX_ROOTS,
    const MAX_PINS: usize = DEFAULT_MAX_PINS,
> {
    roots: [RootSlot; MAX_ROOTS],
    pins: [Option<ContentHash>; MAX_PINS],
}

impl<const MAX_ROOTS: usize, const MAX_PINS: usize> RootCatalog<MAX_ROOTS, MAX_PINS> {
    /// Code-free primary constructor for an empty catalog.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            roots: [RootSlot::EMPTY; MAX_ROOTS],
            pins: [None; MAX_PINS],
        }
    }

    /// Binds `id` to `hash`, replacing any prior root for `id` (no implicit history).
    pub fn set_root(&mut self, id: RootId, hash: ContentHash) -> Result<(), CatalogFault> {
        if hash.is_zero() {
            return Err(CatalogFault::ZeroHash);
        }
        for slot in &mut self.roots {
            if slot.occupied && slot.id == id {
                slot.hash = hash;
                return Ok(());
            }
        }
        for slot in &mut self.roots {
            if !slot.occupied {
                slot.occupied = true;
                slot.id = id;
                slot.hash = hash;
                return Ok(());
            }
        }
        Err(CatalogFault::RootTableFull)
    }

    /// Removes container root `id`, making its unpinned chunks eligible for garbage collection.
    pub fn remove_root(&mut self, id: RootId) -> Result<ContentHash, CatalogFault> {
        for slot in &mut self.roots {
            if slot.occupied && slot.id == id {
                let old = slot.hash;
                *slot = RootSlot::EMPTY;
                return Ok(old);
            }
        }
        Err(CatalogFault::RootNotFound(id))
    }

    /// Resolves the current [`ContentHash`] bound to `id`, if any.
    #[must_use]
    pub fn resolve(&self, id: RootId) -> Option<ContentHash> {
        self.roots
            .iter()
            .find(|s| s.occupied && s.id == id)
            .map(|s| s.hash)
    }

    /// Explicitly pins `hash` so garbage collection retains its Merkle tree even if no active
    /// container root references it. Idempotent if already pinned.
    pub fn pin(&mut self, hash: ContentHash) -> Result<(), CatalogFault> {
        if hash.is_zero() {
            return Err(CatalogFault::ZeroHash);
        }
        if self.is_pinned(hash) {
            return Ok(());
        }
        for slot in &mut self.pins {
            if slot.is_none() {
                *slot = Some(hash);
                return Ok(());
            }
        }
        Err(CatalogFault::PinTableFull)
    }

    /// Releases an explicit pin on `hash`, allowing garbage collection to reclaim unreferenced chunks.
    pub fn unpin(&mut self, hash: ContentHash) -> Result<(), CatalogFault> {
        for slot in &mut self.pins {
            if *slot == Some(hash) {
                *slot = None;
                return Ok(());
            }
        }
        Err(CatalogFault::PinNotFound(hash))
    }

    /// Returns `true` if `hash` is currently pinned.
    #[must_use]
    pub fn is_pinned(&self, hash: ContentHash) -> bool {
        self.pins.contains(&Some(hash))
    }

    /// Number of active container roots.
    #[must_use]
    pub fn root_count(&self) -> usize {
        self.roots.iter().filter(|s| s.occupied).count()
    }

    /// Number of explicitly pinned roots.
    #[must_use]
    pub fn pin_count(&self) -> usize {
        self.pins.iter().filter(|p| p.is_some()).count()
    }

    /// Returns `true` if both active roots and pins are empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.root_count() == 0 && self.pin_count() == 0
    }

    /// Iterates over all active `(RootId, ContentHash)` pairs.
    pub fn roots(&self) -> impl Iterator<Item = (RootId, ContentHash)> + '_ {
        self.roots
            .iter()
            .filter(|s| s.occupied)
            .map(|s| (s.id, s.hash))
    }

    /// Iterates over all explicitly pinned [`ContentHash`] entries.
    pub fn pins(&self) -> impl Iterator<Item = ContentHash> + '_ {
        self.pins.iter().copied().flatten()
    }

    /// Exact serialized byte length of this catalog (`4 + roots*40 + pins*32`).
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        CATALOG_HEADER_LEN + self.root_count() * ROOT_ENTRY_BYTES + self.pin_count() * HASH_LEN
    }

    /// Serializes this catalog into `out`, returning the number of bytes written.
    pub fn encode_bytes(&self, out: &mut [u8]) -> Result<usize, CatalogFault> {
        let rc = self.root_count();
        let pc = self.pin_count();
        let total = CATALOG_HEADER_LEN + rc * ROOT_ENTRY_BYTES + pc * HASH_LEN;
        if total > out.len() {
            return Err(CatalogFault::SerializedOverflow);
        }

        out[0..2].copy_from_slice(&(rc as u16).to_le_bytes());
        out[2..4].copy_from_slice(&(pc as u16).to_le_bytes());

        let mut cursor = CATALOG_HEADER_LEN;
        for (id, hash) in self.roots() {
            out[cursor..cursor + 8].copy_from_slice(&id.raw().to_le_bytes());
            out[cursor + 8..cursor + ROOT_ENTRY_BYTES].copy_from_slice(hash.as_bytes());
            cursor += ROOT_ENTRY_BYTES;
        }
        for hash in self.pins() {
            out[cursor..cursor + HASH_LEN].copy_from_slice(hash.as_bytes());
            cursor += HASH_LEN;
        }

        Ok(cursor)
    }

    /// Serializes this catalog into a single content-hashed [`ChunkKind::Catalog`] block
    /// (succeeds whenever [`Self::encoded_len`] `<= MAX_LEAF_PAYLOAD`).
    pub fn encode_chunk(&self) -> Result<ChunkBlock, CatalogFault> {
        let mut buf = [0u8; MAX_LEAF_PAYLOAD];
        let len = self.encode_bytes(&mut buf)?;
        Ok(ChunkBlock::catalog(&buf[..len])?)
    }

    /// Deserializes raw catalog bytes back into a [`RootCatalog`].
    pub fn decode_bytes(data: &[u8]) -> Result<Self, CatalogFault> {
        if data.len() < CATALOG_HEADER_LEN {
            return Err(CatalogFault::CorruptCatalog);
        }
        let rc = usize::from(u16::from_le_bytes([data[0], data[1]]));
        let pc = usize::from(u16::from_le_bytes([data[2], data[3]]));
        let expected = CATALOG_HEADER_LEN + rc * ROOT_ENTRY_BYTES + pc * HASH_LEN;
        if data.len() != expected || rc > MAX_ROOTS || pc > MAX_PINS {
            return Err(CatalogFault::CorruptCatalog);
        }

        let mut catalog = Self::new();
        let mut cursor = CATALOG_HEADER_LEN;
        for _ in 0..rc {
            let id = RootId::new(u64::from_le_bytes([
                data[cursor],
                data[cursor + 1],
                data[cursor + 2],
                data[cursor + 3],
                data[cursor + 4],
                data[cursor + 5],
                data[cursor + 6],
                data[cursor + 7],
            ]));
            let hash = ContentHash::from_slice(&data[cursor + 8..cursor + ROOT_ENTRY_BYTES])
                .ok_or(CatalogFault::CorruptCatalog)?;
            catalog.set_root(id, hash)?;
            cursor += ROOT_ENTRY_BYTES;
        }
        for _ in 0..pc {
            let hash = ContentHash::from_slice(&data[cursor..cursor + HASH_LEN])
                .ok_or(CatalogFault::CorruptCatalog)?;
            catalog.pin(hash)?;
            cursor += HASH_LEN;
        }

        Ok(catalog)
    }

    /// Deserializes a verified [`ChunkKind::Catalog`] block back into a [`RootCatalog`].
    pub fn decode_chunk(chunk: &ChunkBlock) -> Result<Self, CatalogFault> {
        if chunk.kind() != ChunkKind::Catalog {
            return Err(CatalogFault::CorruptCatalog);
        }
        Self::decode_bytes(chunk.payload())
    }
}

impl<const MAX_ROOTS: usize, const MAX_PINS: usize> Default for RootCatalog<MAX_ROOTS, MAX_PINS> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_encodes_decodes_replaces_roots_and_tracks_pins() {
        let mut cat = RootCatalog::<8, 4>::new();
        let h1 = ContentHash::of(b"bundle-v1");
        let h2 = ContentHash::of(b"bundle-v2");
        let pin = ContentHash::of(b"pinned-snapshot");

        cat.set_root(RootId::new(1), h1).unwrap();
        cat.set_root(RootId::new(1), h2).unwrap();
        assert_eq!(cat.resolve(RootId::new(1)), Some(h2));
        assert_eq!(cat.root_count(), 1);

        cat.pin(pin).unwrap();
        cat.pin(pin).unwrap(); // idempotent
        assert_eq!(cat.pin_count(), 1);

        let chunk = cat.encode_chunk().unwrap();
        let decoded = RootCatalog::<8, 4>::decode_chunk(&chunk).unwrap();
        assert_eq!(decoded, cat);

        cat.remove_root(RootId::new(1)).unwrap();
        cat.unpin(pin).unwrap();
        assert!(cat.is_empty());
    }
}
