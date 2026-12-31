//! Self-verifying content-hashed chunk blocks (`Leaf`, `Branch`, `Catalog`) for the Merkle log.

use core::fmt;

use crate::device::BLOCK_SIZE;
use crate::hash::{ContentHash, HASH_LEN};

const CHUNK_MAGIC: [u8; 4] = *b"BCHK";
const CHUNK_HEADER_LEN: usize = 8 + HASH_LEN; // 40 bytes

/// Maximum opaque payload bytes stored in a single chunk block (`472`).
pub const MAX_LEAF_PAYLOAD: usize = BLOCK_SIZE - CHUNK_HEADER_LEN;

/// Maximum child [`ContentHash`] references stored in a single `Branch` Merkle node (`14`).
pub const BRANCH_FANOUT: usize = (MAX_LEAF_PAYLOAD - 8) / HASH_LEN;

/// Domain-separated chunk classification preventing Merkle type-confusion attacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkKind {
    /// Raw opaque user/system object bytes.
    Leaf,
    /// Internal Merkle tree node (`total_bytes: u64` + `1..=14` child hashes).
    Branch,
    /// Serialized container-root and pin catalog snapshot.
    Catalog,
    /// Merkle reference node anchoring `1..=14` child [`ContentHash`] references so GC traces
    /// linked object graphs under a single root without per-object pins.
    RefNode,
}

impl ChunkKind {
    const fn to_byte(self) -> u8 {
        match self {
            Self::Leaf => 1,
            Self::Branch => 2,
            Self::Catalog => 3,
            Self::RefNode => 4,
        }
    }

    const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            1 => Some(Self::Leaf),
            2 => Some(Self::Branch),
            3 => Some(Self::Catalog),
            4 => Some(Self::RefNode),
            _ => None,
        }
    }
}

/// Typed failure while constructing or decoding a [`ChunkBlock`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkFault {
    /// Chunk magic header does not match `BCHK`.
    InvalidMagic,
    /// Chunk kind byte is unrecognized or does not match expected kind.
    InvalidKind,
    /// Payload exceeds [`MAX_LEAF_PAYLOAD`] or violates branch framing.
    InvalidPayloadLength,
    /// Stored SHA-256 content hash does not match computed digest (corruption / torn write).
    HashMismatch,
}

impl fmt::Display for ChunkFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => write!(f, "invalid chunk block magic"),
            Self::InvalidKind => write!(f, "invalid or unexpected chunk kind"),
            Self::InvalidPayloadLength => write!(f, "invalid chunk payload length"),
            Self::HashMismatch => write!(f, "chunk content hash mismatch"),
        }
    }
}

/// Immutable, self-verifying 512-byte chunk record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkBlock {
    kind: ChunkKind,
    hash: ContentHash,
    payload_len: u16,
    payload: [u8; MAX_LEAF_PAYLOAD],
}

impl ChunkBlock {
    /// Constructs a [`ChunkKind::Leaf`] chunk from `data` (`<= 472` bytes).
    pub fn leaf(data: &[u8]) -> Result<Self, ChunkFault> {
        Self::from_raw(ChunkKind::Leaf, data)
    }

    /// Constructs a [`ChunkKind::Catalog`] chunk from serialized catalog bytes (`<= 472` bytes).
    pub fn catalog(data: &[u8]) -> Result<Self, ChunkFault> {
        Self::from_raw(ChunkKind::Catalog, data)
    }

    /// Constructs a [`ChunkKind::Branch`] Merkle node referencing `children` (`1..=14` hashes).
    pub fn branch(total_bytes: u64, children: &[ContentHash]) -> Result<Self, ChunkFault> {
        if children.is_empty() || children.len() > BRANCH_FANOUT {
            return Err(ChunkFault::InvalidPayloadLength);
        }
        let mut payload = [0u8; MAX_LEAF_PAYLOAD];
        payload[0..8].copy_from_slice(&total_bytes.to_le_bytes());
        for (idx, child) in children.iter().enumerate() {
            let start = 8 + idx * HASH_LEN;
            payload[start..start + HASH_LEN].copy_from_slice(child.as_bytes());
        }
        let len = 8 + children.len() * HASH_LEN;
        Self::from_raw(ChunkKind::Branch, &payload[..len])
    }

    /// Constructs a [`ChunkKind::RefNode`] anchoring `children` (`1..=14` hashes).
    pub fn ref_node(children: &[ContentHash]) -> Result<Self, ChunkFault> {
        if children.is_empty() || children.len() > BRANCH_FANOUT {
            return Err(ChunkFault::InvalidPayloadLength);
        }
        let mut payload = [0u8; MAX_LEAF_PAYLOAD];
        for (idx, child) in children.iter().enumerate() {
            let start = idx * HASH_LEN;
            payload[start..start + HASH_LEN].copy_from_slice(child.as_bytes());
        }
        let len = children.len() * HASH_LEN;
        Self::from_raw(ChunkKind::RefNode, &payload[..len])
    }

    fn from_raw(kind: ChunkKind, data: &[u8]) -> Result<Self, ChunkFault> {
        if data.len() > MAX_LEAF_PAYLOAD {
            return Err(ChunkFault::InvalidPayloadLength);
        }
        let payload_len = data.len() as u16;
        let hash = compute_chunk_hash(kind, payload_len, data);
        let mut payload = [0u8; MAX_LEAF_PAYLOAD];
        payload[..data.len()].copy_from_slice(data);
        Ok(Self {
            kind,
            hash,
            payload_len,
            payload,
        })
    }

    /// Returns this chunk's domain-separated [`ChunkKind`].
    #[must_use]
    pub const fn kind(&self) -> ChunkKind {
        self.kind
    }

    /// Returns this chunk's cryptographic [`ContentHash`].
    #[must_use]
    pub const fn hash(&self) -> ContentHash {
        self.hash
    }

    /// Returns the active payload slice (`len <= MAX_LEAF_PAYLOAD`).
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload[..usize::from(self.payload_len)]
    }

    /// Returns total logical byte length recorded in a `Branch` node.
    pub fn branch_total_bytes(&self) -> Result<u64, ChunkFault> {
        if self.kind != ChunkKind::Branch {
            return Err(ChunkFault::InvalidKind);
        }
        let payload = self.payload();
        if payload.len() < 8 + HASH_LEN || !(payload.len() - 8).is_multiple_of(HASH_LEN) {
            return Err(ChunkFault::InvalidPayloadLength);
        }
        Ok(u64::from_le_bytes([
            payload[0], payload[1], payload[2], payload[3], payload[4], payload[5], payload[6],
            payload[7],
        ]))
    }

    /// Returns the number of child hashes stored in a `Branch` node.
    pub fn branch_child_count(&self) -> Result<usize, ChunkFault> {
        if self.kind != ChunkKind::Branch {
            return Err(ChunkFault::InvalidKind);
        }
        let payload = self.payload();
        if payload.len() < 8 + HASH_LEN || !(payload.len() - 8).is_multiple_of(HASH_LEN) {
            return Err(ChunkFault::InvalidPayloadLength);
        }
        Ok((payload.len() - 8) / HASH_LEN)
    }

    /// Returns the `index`-th child [`ContentHash`] of a `Branch` node.
    pub fn branch_child(&self, index: usize) -> Result<ContentHash, ChunkFault> {
        let count = self.branch_child_count()?;
        if index >= count {
            return Err(ChunkFault::InvalidPayloadLength);
        }
        let start = 8 + index * HASH_LEN;
        ContentHash::from_slice(&self.payload()[start..start + HASH_LEN])
            .ok_or(ChunkFault::InvalidPayloadLength)
    }

    /// Returns the number of child hashes stored in a `RefNode`.
    pub fn ref_child_count(&self) -> Result<usize, ChunkFault> {
        if self.kind != ChunkKind::RefNode {
            return Err(ChunkFault::InvalidKind);
        }
        let payload = self.payload();
        if payload.is_empty() || !payload.len().is_multiple_of(HASH_LEN) {
            return Err(ChunkFault::InvalidPayloadLength);
        }
        Ok(payload.len() / HASH_LEN)
    }

    /// Returns the `index`-th child [`ContentHash`] of a `RefNode`.
    pub fn ref_child(&self, index: usize) -> Result<ContentHash, ChunkFault> {
        let count = self.ref_child_count()?;
        if index >= count {
            return Err(ChunkFault::InvalidPayloadLength);
        }
        let start = index * HASH_LEN;
        ContentHash::from_slice(&self.payload()[start..start + HASH_LEN])
            .ok_or(ChunkFault::InvalidPayloadLength)
    }

    /// Serializes this chunk into a 512-byte on-disk block.
    #[must_use]
    pub fn encode(&self) -> [u8; BLOCK_SIZE] {
        let mut buf = [0u8; BLOCK_SIZE];
        buf[0..4].copy_from_slice(&CHUNK_MAGIC);
        buf[4] = self.kind.to_byte();
        buf[5] = 0;
        buf[6..8].copy_from_slice(&self.payload_len.to_le_bytes());
        buf[8..CHUNK_HEADER_LEN].copy_from_slice(self.hash.as_bytes());
        buf[CHUNK_HEADER_LEN..CHUNK_HEADER_LEN + usize::from(self.payload_len)]
            .copy_from_slice(self.payload());
        buf
    }

    /// Decodes and cryptographically verifies a 512-byte on-disk chunk block.
    pub fn decode(buf: &[u8; BLOCK_SIZE]) -> Result<Self, ChunkFault> {
        if buf[0..4] != CHUNK_MAGIC {
            return Err(ChunkFault::InvalidMagic);
        }
        let kind = ChunkKind::from_byte(buf[4]).ok_or(ChunkFault::InvalidKind)?;
        let payload_len = u16::from_le_bytes([buf[6], buf[7]]);
        if usize::from(payload_len) > MAX_LEAF_PAYLOAD {
            return Err(ChunkFault::InvalidPayloadLength);
        }
        let stored_hash =
            ContentHash::from_slice(&buf[8..CHUNK_HEADER_LEN]).ok_or(ChunkFault::HashMismatch)?;
        let payload_slice = &buf[CHUNK_HEADER_LEN..CHUNK_HEADER_LEN + usize::from(payload_len)];
        let computed = compute_chunk_hash(kind, payload_len, payload_slice);
        if stored_hash != computed {
            return Err(ChunkFault::HashMismatch);
        }
        if kind == ChunkKind::Branch {
            let plen = usize::from(payload_len);
            if plen < 8 + HASH_LEN || !(plen - 8).is_multiple_of(HASH_LEN) {
                return Err(ChunkFault::InvalidPayloadLength);
            }
        } else if kind == ChunkKind::RefNode {
            let plen = usize::from(payload_len);
            if plen == 0 || !plen.is_multiple_of(HASH_LEN) {
                return Err(ChunkFault::InvalidPayloadLength);
            }
        }
        let mut payload = [0u8; MAX_LEAF_PAYLOAD];
        payload[..usize::from(payload_len)].copy_from_slice(payload_slice);
        Ok(Self {
            kind,
            hash: stored_hash,
            payload_len,
            payload,
        })
    }
}

fn compute_chunk_hash(kind: ChunkKind, payload_len: u16, payload: &[u8]) -> ContentHash {
    let kind_byte = [kind.to_byte()];
    let len_bytes = payload_len.to_le_bytes();
    ContentHash::of_parts(&[&kind_byte, &len_bytes, payload])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaf_and_branch_chunks_roundtrip_and_detect_bitrot_and_domain_separation() {
        let leaf = ChunkBlock::leaf(b"badger-chunk").unwrap();
        let catalog = ChunkBlock::catalog(b"badger-chunk").unwrap();
        assert_ne!(leaf.hash(), catalog.hash());

        let mut encoded = leaf.encode();
        assert_eq!(ChunkBlock::decode(&encoded).unwrap(), leaf);

        // Single bit flip in payload is rejected
        encoded[CHUNK_HEADER_LEN + 2] ^= 0x01;
        assert_eq!(ChunkBlock::decode(&encoded), Err(ChunkFault::HashMismatch));

        let branch = ChunkBlock::branch(944, &[leaf.hash(), catalog.hash()]).unwrap();
        let decoded_branch = ChunkBlock::decode(&branch.encode()).unwrap();
        assert_eq!(decoded_branch.branch_total_bytes().unwrap(), 944);
        assert_eq!(decoded_branch.branch_child_count().unwrap(), 2);
        assert_eq!(decoded_branch.branch_child(0).unwrap(), leaf.hash());
        assert_eq!(decoded_branch.branch_child(1).unwrap(), catalog.hash());
    }
}
