//! OS-wide Plan 9 / Venti-inspired versioned object storage ([`VersionedObjects`]), crash-safe
//! [`StoreVersionedObjects`] backed by `badger-store`, deterministic [`FakeVersionedObjects`],
//! and composable Elegant Objects decorators:
//! - [`DeduplicatedObjects`]: skips redundant commits when content hash already matches head.
//! - [`RetainedObjects`]: bounds rolling [`VersionKind::AutoSave`] history while keeping user-pinned
//!   [`VersionKind::Checkpoint`] milestones intact and unpinning evicted blobs for GC reclamation.
//! - [`MaxBytesObjects`]: enforces a strict payload byte ceiling on commit.
//! - [`ReadOnlyObjects`]: enforces read-only access while permitting loads and history inspection.
//! - [`AuditedObjects`]: records immutable [`VersionAuditEvent`]s into any [`AuditSink`].
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

use core::fmt;

use badger_store::{ContentHash, ObjectStore, RootId, StoreFault};

use crate::tree::{AuditSink, RingAuditLog};

/// Default maximum logical versioned objects tracked by [`StoreVersionedObjects`] (`32`).
pub const DEFAULT_MAX_VERSIONED_OBJECTS: usize = 32;

/// Default maximum retained versions per logical object (`6`).
pub const DEFAULT_MAX_VERSIONS: usize = 6;

/// Default capacity of [`RingVersionLog`] (`32`).
pub const DEFAULT_VERSION_AUDIT_CAP: usize = 32;

/// Canonical wire magic for serialized version registries (`v1`).
pub const VERSION_REGISTRY_MAGIC: [u8; 8] = *b"BDGRVR1\0";

/// Wire format version for serialized version registries.
pub const VERSION_REGISTRY_FORMAT_VERSION: u16 = 1;

/// Fixed registry header size (`8` magic + `2` version + `8` next_id + `2` object_count = `20`).
pub const VERSION_REGISTRY_HEADER_LEN: usize = 20;

/// Worst-case encoded byte length of one version entry (`32` hash + `1` parent_tag + `32` parent +
/// `4` revision + `8` timestamp_ms + `1` kind = `78`).
const MAX_VERSION_ENTRY_WIRE_BYTES: usize = 78;

/// Maximum encoded byte length for a default [`StoreVersionedObjects`] registry.
pub const VERSION_REGISTRY_MAX_ENCODED_BYTES: usize = VERSION_REGISTRY_HEADER_LEN
    + DEFAULT_MAX_VERSIONED_OBJECTS * (9 + DEFAULT_MAX_VERSIONS * MAX_VERSION_ENTRY_WIRE_BYTES);

/// Parent encoding tags inside the serialized registry.
const PARENT_NONE: u8 = 0;
const PARENT_PREVIOUS: u8 = 1;
const PARENT_EXPLICIT: u8 = 2;

/// Typed failure raised by [`VersionedObjects`] implementations and decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionFault {
    /// Underlying `badger-store` error.
    Store(StoreFault),
    /// Requested [`ObjectId`] has no recorded versions.
    ObjectNotFound,
    /// Object has no distinct prior version (or requested target hash is not in its history).
    NoPreviousVersion,
    /// Fixed-capacity object registry is full.
    RegistryFull,
    /// Object's retained version history reached capacity.
    HistoryFull,
    /// Mutation rejected by [`ReadOnlyObjects`].
    ReadOnly,
    /// Payload exceeded the byte limit enforced by [`MaxBytesObjects`].
    LimitExceeded { bytes: usize, limit: usize },
    /// Persisted registry bytes are malformed, truncated, or have an unsupported format version.
    CorruptRegistry,
    /// Output buffer was too small for the requested payload or encoded registry.
    BufferTooSmall { required: usize, provided: usize },
}

impl From<StoreFault> for VersionFault {
    fn from(fault: StoreFault) -> Self {
        Self::Store(fault)
    }
}

impl fmt::Display for VersionFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(err) => write!(f, "version store error: {err}"),
            Self::ObjectNotFound => f.write_str("versioned object not found"),
            Self::NoPreviousVersion => f.write_str("no previous version available"),
            Self::RegistryFull => f.write_str("version registry is full"),
            Self::HistoryFull => f.write_str("object version history is full"),
            Self::ReadOnly => f.write_str("versioned objects are read-only"),
            Self::LimitExceeded { bytes, limit } => {
                write!(f, "payload {bytes} bytes exceeds limit {limit}")
            }
            Self::CorruptRegistry => f.write_str("corrupt version registry encoding"),
            Self::BufferTooSmall { required, provided } => {
                write!(f, "buffer too small: need {required}, got {provided}")
            }
        }
    }
}

/// Stable, non-zero logical identity of a versioned object across edits (independent of its
/// changing [`ContentHash`] and free of folder paths or filenames).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId(u64);

impl ObjectId {
    /// Code-free primary constructor from a pre-validated non-zero raw identifier.
    const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Secondary constructor rejecting the zero sentinel.
    #[must_use]
    pub const fn new(raw: u64) -> Option<Self> {
        if raw == 0 {
            None
        } else {
            Some(Self::from_raw(raw))
        }
    }

    /// Raw 64-bit identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "obj#{}", self.0)
    }
}

/// Semantic durability class of an immutable [`ObjectVersion`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VersionKind {
    /// Rolling automatic snapshot eligible for bounded retention pruning.
    AutoSave,
    /// User-pinned milestone snapshot protected from rolling auto-save eviction.
    Checkpoint,
}

impl VersionKind {
    /// Binary wire tag (`1` = `AutoSave`, `2` = `Checkpoint`).
    #[must_use]
    pub const fn to_tag(self) -> u8 {
        match self {
            Self::AutoSave => 1,
            Self::Checkpoint => 2,
        }
    }

    /// Parses a binary wire tag.
    #[must_use]
    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::AutoSave),
            2 => Some(Self::Checkpoint),
            _ => None,
        }
    }
}

/// Immutable Merkle-linked version record for one revision of an [`ObjectId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectVersion {
    hash: ContentHash,
    parent: Option<ContentHash>,
    revision: u32,
    timestamp_ms: u64,
    kind: VersionKind,
}

impl ObjectVersion {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        hash: ContentHash,
        parent: Option<ContentHash>,
        revision: u32,
        timestamp_ms: u64,
        kind: VersionKind,
    ) -> Self {
        Self {
            hash,
            parent,
            revision,
            timestamp_ms,
            kind,
        }
    }

    /// Content-addressed SHA-256 hash of this version's immutable bytes.
    #[must_use]
    pub const fn hash(self) -> ContentHash {
        self.hash
    }

    /// Previous version's [`ContentHash`] (`None` for the initial revision).
    #[must_use]
    pub const fn parent(self) -> Option<ContentHash> {
        self.parent
    }

    /// Monotonic revision number (`1`, `2`, …).
    #[must_use]
    pub const fn revision(self) -> u32 {
        self.revision
    }

    /// Monotonic OS clock timestamp in milliseconds when this version was committed.
    #[must_use]
    pub const fn timestamp_ms(self) -> u64 {
        self.timestamp_ms
    }

    /// Whether this version is a rolling [`VersionKind::AutoSave`] or pinned
    /// [`VersionKind::Checkpoint`].
    #[must_use]
    pub const fn kind(self) -> VersionKind {
        self.kind
    }

    /// Returns a promoted [`ObjectVersion`] marked as [`VersionKind::Checkpoint`] at `timestamp_ms`.
    #[must_use]
    pub const fn as_checkpoint(self, timestamp_ms: u64) -> Self {
        Self::new(
            self.hash,
            self.parent,
            self.revision,
            timestamp_ms,
            VersionKind::Checkpoint,
        )
    }
}

/// Immutable, bounded, oldest-to-newest list of retained [`ObjectVersion`]s for one [`ObjectId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VersionHistory<const MAX: usize = DEFAULT_MAX_VERSIONS> {
    versions: [Option<ObjectVersion>; MAX],
    len: usize,
}

impl<const MAX: usize> VersionHistory<MAX> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(versions: [Option<ObjectVersion>; MAX], len: usize) -> Self {
        Self { versions, len }
    }

    /// Secondary constructor creating an empty history.
    #[must_use]
    pub const fn empty() -> Self {
        Self::from_parts([None; MAX], 0)
    }

    /// Number of retained versions.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no versions are recorded.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Latest (head) [`ObjectVersion`], if any.
    #[must_use]
    pub const fn head(&self) -> Option<ObjectVersion> {
        if self.len == 0 {
            None
        } else {
            self.versions[self.len - 1]
        }
    }

    /// Immediately preceding retained [`ObjectVersion`] before [`Self::head`], if any.
    #[must_use]
    pub const fn previous(&self) -> Option<ObjectVersion> {
        if self.len < 2 {
            None
        } else {
            self.versions[self.len - 2]
        }
    }

    /// Most recent retained version before [`Self::head`] whose content hash differs from head.
    #[must_use]
    pub fn previous_distinct(&self) -> Option<ObjectVersion> {
        let head = self.head()?;
        let mut idx = self.len.saturating_sub(1);
        while idx > 0 {
            idx -= 1;
            if let Some(candidate) = self.versions[idx] {
                if candidate.hash() != head.hash() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    /// Fetches the `index`-th oldest version (`0` = oldest, `len - 1` = head).
    #[must_use]
    pub const fn get(&self, index: usize) -> Option<ObjectVersion> {
        if index >= self.len {
            None
        } else {
            self.versions[index]
        }
    }

    /// Iterates over retained versions from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = ObjectVersion> + '_ {
        self.versions[..self.len].iter().flatten().copied()
    }

    /// Returns `true` if `hash` is referenced by any retained version in this history.
    #[must_use]
    pub fn contains_hash(&self, hash: ContentHash) -> bool {
        self.iter().any(|v| v.hash() == hash)
    }

    /// Counts non-head rolling [`VersionKind::AutoSave`] versions eligible for pruning.
    #[must_use]
    pub fn prunable_autosaves(&self) -> usize {
        if self.len <= 1 {
            return 0;
        }
        self.versions[..self.len - 1]
            .iter()
            .flatten()
            .filter(|v| v.kind() == VersionKind::AutoSave)
            .count()
    }

    /// Returns a new history with `version` appended at the head.
    pub fn with_appended(&self, version: ObjectVersion) -> Result<Self, VersionFault> {
        if self.len >= MAX {
            return Err(VersionFault::HistoryFull);
        }
        let mut next = self.versions;
        next[self.len] = Some(version);
        Ok(Self::from_parts(next, self.len + 1))
    }

    /// Returns a new history with the head replaced in place (used to promote `AutoSave` to
    /// `Checkpoint` without creating a duplicate-content version).
    pub fn with_replaced_head(&self, version: ObjectVersion) -> Result<Self, VersionFault> {
        if self.len == 0 {
            return Err(VersionFault::ObjectNotFound);
        }
        let mut next = self.versions;
        next[self.len - 1] = Some(version);
        Ok(Self::from_parts(next, self.len))
    }

    /// Removes the oldest non-head [`VersionKind::AutoSave`], returning `(updated, evicted)`.
    #[must_use]
    pub fn without_oldest_autosave(&self) -> (Self, Option<ObjectVersion>) {
        if self.len <= 1 {
            return (*self, None);
        }
        let remove_idx = self.versions[..(self.len - 1)]
            .iter()
            .position(|slot| slot.is_some_and(|v| v.kind() == VersionKind::AutoSave));
        let Some(target) = remove_idx else {
            return (*self, None);
        };
        let evicted = self.versions[target];
        let mut next = [None; MAX];
        let mut count = 0usize;
        for (idx, &slot) in self.versions[..self.len].iter().enumerate() {
            if idx != target {
                next[count] = slot;
                count += 1;
            }
        }
        (Self::from_parts(next, count), evicted)
    }
}

impl<const MAX: usize> Default for VersionHistory<MAX> {
    fn default() -> Self {
        Self::empty()
    }
}

/// Polymorphic OS-wide contract for versioned, content-addressed logical objects.
///
/// Any application (text editor, spreadsheet, settings, drawings) can store, deduplicate,
/// retain, and time-travel its immutable snapshots through this contract without implementing
/// per-app versioning logic.
pub trait VersionedObjects {
    /// Allocates the next unused non-zero [`ObjectId`].
    fn allocate_id(&mut self) -> Result<ObjectId, VersionFault>;

    /// Commits `bytes` as the new head version of `id` (`AutoSave` or `Checkpoint`).
    fn commit(
        &mut self,
        id: ObjectId,
        bytes: &[u8],
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault>;

    /// Non-destructively restores a historical `target` hash from `id`'s version history as a new
    /// head revision (zero payload copies; previous head stays in history).
    fn restore(
        &mut self,
        id: ObjectId,
        target: ContentHash,
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault>;

    /// Reads and cryptographically verifies the immutable payload at `hash` into `out`.
    fn load(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, VersionFault>;

    /// Returns the retained [`VersionHistory`] of `id` (empty when unknown).
    fn history(&self, id: ObjectId) -> VersionHistory;

    /// Finds the [`ObjectId`] whose current head matches `hash`, if any.
    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId>;

    /// Enforces a rolling retention ceiling on non-head [`VersionKind::AutoSave`] versions of
    /// `id` (preserving head and all [`VersionKind::Checkpoint`] milestones), returning how many
    /// versions were pruned.
    fn retain_autosaves(
        &mut self,
        id: ObjectId,
        max_autosaves: usize,
    ) -> Result<usize, VersionFault>;
}

impl<V: VersionedObjects + ?Sized> VersionedObjects for &mut V {
    fn allocate_id(&mut self) -> Result<ObjectId, VersionFault> {
        (**self).allocate_id()
    }

    fn commit(
        &mut self,
        id: ObjectId,
        bytes: &[u8],
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        (**self).commit(id, bytes, kind, timestamp_ms)
    }

    fn restore(
        &mut self,
        id: ObjectId,
        target: ContentHash,
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        (**self).restore(id, target, kind, timestamp_ms)
    }

    fn load(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, VersionFault> {
        (**self).load(hash, out)
    }

    fn history(&self, id: ObjectId) -> VersionHistory {
        (**self).history(id)
    }

    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId> {
        (**self).find_by_head(hash)
    }

    fn retain_autosaves(
        &mut self,
        id: ObjectId,
        max_autosaves: usize,
    ) -> Result<usize, VersionFault> {
        (**self).retain_autosaves(id, max_autosaves)
    }
}

/// Internal persisted record pairing one [`ObjectId`] with its [`VersionHistory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ObjectEntry {
    id: ObjectId,
    history: VersionHistory,
}

impl ObjectEntry {
    const fn new(id: ObjectId, history: VersionHistory) -> Self {
        Self { id, history }
    }
}

/// Deterministic, zero-heap table of versioned objects serialized atomically under one `RootId`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct VersionRegistry {
    next_id: u64,
    entries: [Option<ObjectEntry>; DEFAULT_MAX_VERSIONED_OBJECTS],
    len: usize,
}

impl VersionRegistry {
    const fn from_parts(
        next_id: u64,
        entries: [Option<ObjectEntry>; DEFAULT_MAX_VERSIONED_OBJECTS],
        len: usize,
    ) -> Self {
        Self {
            next_id,
            entries,
            len,
        }
    }

    const fn empty() -> Self {
        Self::from_parts(1, [None; DEFAULT_MAX_VERSIONED_OBJECTS], 0)
    }

    fn find_index(&self, id: ObjectId) -> Option<usize> {
        self.entries[..self.len]
            .iter()
            .position(|slot| slot.is_some_and(|e| e.id == id))
    }

    fn history(&self, id: ObjectId) -> VersionHistory {
        self.find_index(id)
            .and_then(|idx| self.entries[idx])
            .map_or_else(VersionHistory::empty, |e| e.history)
    }

    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId> {
        self.entries[..self.len].iter().flatten().find_map(|entry| {
            entry
                .history
                .head()
                .filter(|v| v.hash() == hash)
                .map(|_| entry.id)
        })
    }

    fn references_hash(&self, hash: ContentHash) -> bool {
        self.entries[..self.len]
            .iter()
            .flatten()
            .any(|entry| entry.history.contains_hash(hash))
    }

    fn collect_unique_hashes(&self, out: &mut [ContentHash]) -> usize {
        let mut count = 0usize;
        for entry in self.entries[..self.len].iter().flatten() {
            for version in entry.history.iter() {
                let hash = version.hash();
                if hash.is_zero() || out[..count].contains(&hash) {
                    continue;
                }
                if count < out.len() {
                    out[count] = hash;
                    count += 1;
                }
            }
        }
        count
    }

    fn with_updated(&self, id: ObjectId, history: VersionHistory) -> Result<Self, VersionFault> {
        let mut next = self.entries;
        let next_id = self.next_id.max(id.raw().saturating_add(1));
        if let Some(idx) = self.find_index(id) {
            next[idx] = Some(ObjectEntry::new(id, history));
            return Ok(Self::from_parts(next_id, next, self.len));
        }
        if self.len >= DEFAULT_MAX_VERSIONED_OBJECTS {
            return Err(VersionFault::RegistryFull);
        }
        next[self.len] = Some(ObjectEntry::new(id, history));
        Ok(Self::from_parts(next_id, next, self.len + 1))
    }

    #[inline(never)]
    fn encode(&self, out: &mut [u8]) -> Result<usize, VersionFault> {
        if out.len() < VERSION_REGISTRY_HEADER_LEN {
            return Err(VersionFault::BufferTooSmall {
                required: VERSION_REGISTRY_HEADER_LEN,
                provided: out.len(),
            });
        }
        out[0..8].copy_from_slice(&VERSION_REGISTRY_MAGIC);
        out[8..10].copy_from_slice(&VERSION_REGISTRY_FORMAT_VERSION.to_le_bytes());
        out[10..18].copy_from_slice(&self.next_id.to_le_bytes());
        out[18..20].copy_from_slice(&(self.len as u16).to_le_bytes());

        let mut cursor = VERSION_REGISTRY_HEADER_LEN;
        for entry in self.entries[..self.len].iter().flatten() {
            if cursor + 9 > out.len() {
                return Err(VersionFault::BufferTooSmall {
                    required: cursor + 9,
                    provided: out.len(),
                });
            }
            out[cursor..cursor + 8].copy_from_slice(&entry.id.raw().to_le_bytes());
            cursor += 8;
            out[cursor] = entry.history.len() as u8;
            cursor += 1;

            let mut prev_hash: Option<ContentHash> = None;
            for version in entry.history.iter() {
                let (tag, explicit_parent) = match version.parent() {
                    None => (PARENT_NONE, None),
                    Some(p) if prev_hash == Some(p) => (PARENT_PREVIOUS, None),
                    Some(p) => (PARENT_EXPLICIT, Some(p)),
                };
                let need = 32 + 1 + if explicit_parent.is_some() { 32 } else { 0 } + 4 + 8 + 1;
                if cursor + need > out.len() {
                    return Err(VersionFault::BufferTooSmall {
                        required: cursor + need,
                        provided: out.len(),
                    });
                }
                out[cursor..cursor + 32].copy_from_slice(version.hash().as_bytes());
                cursor += 32;
                out[cursor] = tag;
                cursor += 1;
                if let Some(parent) = explicit_parent {
                    out[cursor..cursor + 32].copy_from_slice(parent.as_bytes());
                    cursor += 32;
                }
                out[cursor..cursor + 4].copy_from_slice(&version.revision().to_le_bytes());
                cursor += 4;
                out[cursor..cursor + 8].copy_from_slice(&version.timestamp_ms().to_le_bytes());
                cursor += 8;
                out[cursor] = version.kind().to_tag();
                cursor += 1;
                prev_hash = Some(version.hash());
            }
        }
        Ok(cursor)
    }

    #[inline(never)]
    fn decode(raw: &[u8]) -> Result<Self, VersionFault> {
        if raw.len() < VERSION_REGISTRY_HEADER_LEN || raw[0..8] != VERSION_REGISTRY_MAGIC {
            return Err(VersionFault::CorruptRegistry);
        }
        let format_ver = u16::from_le_bytes([raw[8], raw[9]]);
        if format_ver != VERSION_REGISTRY_FORMAT_VERSION {
            return Err(VersionFault::CorruptRegistry);
        }
        let next_id = u64::from_le_bytes([
            raw[10], raw[11], raw[12], raw[13], raw[14], raw[15], raw[16], raw[17],
        ])
        .max(1);
        let obj_count = usize::from(u16::from_le_bytes([raw[18], raw[19]]));
        if obj_count > DEFAULT_MAX_VERSIONED_OBJECTS {
            return Err(VersionFault::RegistryFull);
        }

        let mut registry = Self::from_parts(next_id, [None; DEFAULT_MAX_VERSIONED_OBJECTS], 0);
        let mut cursor = VERSION_REGISTRY_HEADER_LEN;
        for _ in 0..obj_count {
            if cursor + 9 > raw.len() {
                return Err(VersionFault::CorruptRegistry);
            }
            let id_raw = u64::from_le_bytes([
                raw[cursor],
                raw[cursor + 1],
                raw[cursor + 2],
                raw[cursor + 3],
                raw[cursor + 4],
                raw[cursor + 5],
                raw[cursor + 6],
                raw[cursor + 7],
            ]);
            let id = ObjectId::new(id_raw).ok_or(VersionFault::CorruptRegistry)?;
            cursor += 8;
            let ver_count = usize::from(raw[cursor]);
            cursor += 1;
            if ver_count == 0 || ver_count > DEFAULT_MAX_VERSIONS {
                return Err(VersionFault::CorruptRegistry);
            }
            if registry.find_index(id).is_some() {
                return Err(VersionFault::CorruptRegistry);
            }

            let mut history = VersionHistory::empty();
            let mut prev_hash: Option<ContentHash> = None;
            for _ in 0..ver_count {
                if cursor + 33 > raw.len() {
                    return Err(VersionFault::CorruptRegistry);
                }
                let hash = ContentHash::from_slice(&raw[cursor..cursor + 32])
                    .ok_or(VersionFault::CorruptRegistry)?;
                cursor += 32;
                let parent_tag = raw[cursor];
                cursor += 1;
                let parent = match parent_tag {
                    PARENT_NONE => None,
                    PARENT_PREVIOUS => Some(prev_hash.ok_or(VersionFault::CorruptRegistry)?),
                    PARENT_EXPLICIT => {
                        if cursor + 32 > raw.len() {
                            return Err(VersionFault::CorruptRegistry);
                        }
                        let p = ContentHash::from_slice(&raw[cursor..cursor + 32])
                            .ok_or(VersionFault::CorruptRegistry)?;
                        cursor += 32;
                        Some(p)
                    }
                    _ => return Err(VersionFault::CorruptRegistry),
                };
                if cursor + 13 > raw.len() {
                    return Err(VersionFault::CorruptRegistry);
                }
                let revision = u32::from_le_bytes([
                    raw[cursor],
                    raw[cursor + 1],
                    raw[cursor + 2],
                    raw[cursor + 3],
                ]);
                cursor += 4;
                let timestamp_ms = u64::from_le_bytes([
                    raw[cursor],
                    raw[cursor + 1],
                    raw[cursor + 2],
                    raw[cursor + 3],
                    raw[cursor + 4],
                    raw[cursor + 5],
                    raw[cursor + 6],
                    raw[cursor + 7],
                ]);
                cursor += 8;
                let kind =
                    VersionKind::from_tag(raw[cursor]).ok_or(VersionFault::CorruptRegistry)?;
                cursor += 1;

                history = history.with_appended(ObjectVersion::new(
                    hash,
                    parent,
                    revision,
                    timestamp_ms,
                    kind,
                ))?;
                prev_hash = Some(hash);
            }
            registry = registry.with_updated(id, history)?;
        }
        if cursor != raw.len() {
            return Err(VersionFault::CorruptRegistry);
        }
        Ok(registry)
    }
}

/// Non-generic crash-safe ledger object executing versioned commits, restores, and retention
/// compaction against any `badger-store` [`ObjectStore`], compiled once inside `badger-storage`
/// (`opt-level = 2`) to keep bare-metal call frames minimal.
struct StoreLedger<'a> {
    store: &'a mut dyn ObjectStore,
    root: RootId,
}

impl<'a> StoreLedger<'a> {
    const fn new(store: &'a mut dyn ObjectStore, root: RootId) -> Self {
        Self { store, root }
    }

    fn maybe_collect_garbage(&mut self) {
        if self.store.stats().writable_free_blocks() <= 12 {
            let _ = self.store.collect_garbage();
        }
    }

    #[inline(never)]
    fn load_registry(&mut self) -> Result<VersionRegistry, VersionFault> {
        match self.store.resolve_root(self.root) {
            Some(reg_hash) => {
                let mut raw = [0u8; VERSION_REGISTRY_MAX_ENCODED_BYTES];
                let len = self.store.read_object(reg_hash, &mut raw)?;
                VersionRegistry::decode(&raw[..len])
            }
            None => Ok(VersionRegistry::empty()),
        }
    }

    #[inline(never)]
    fn persist_registry(
        &mut self,
        registry: &mut VersionRegistry,
        updated: VersionRegistry,
    ) -> Result<(), VersionFault> {
        let mut encoded = [0u8; VERSION_REGISTRY_MAX_ENCODED_BYTES];
        let encoded_len = updated.encode(&mut encoded)?;
        let mut refs = [ContentHash::ZERO; DEFAULT_MAX_VERSIONED_OBJECTS * DEFAULT_MAX_VERSIONS];
        let ref_len = updated.collect_unique_hashes(&mut refs);
        let reg_hash = self
            .store
            .put_linked_object(&encoded[..encoded_len], &refs[..ref_len])?;
        self.store.set_root(self.root, reg_hash)?;
        let _ = self.store.commit()?;
        *registry = updated;
        Ok(())
    }

    #[inline(never)]
    fn commit(
        &mut self,
        registry: &mut VersionRegistry,
        id: ObjectId,
        bytes: &[u8],
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        self.maybe_collect_garbage();

        let existing = registry.history(id);
        let stored_hash = match self.store.put_object(bytes) {
            Ok(h) => h,
            Err(err) => {
                self.store.discard_batch();
                return Err(VersionFault::Store(err));
            }
        };

        if let Some(head) = existing.head() {
            if head.hash() == stored_hash
                && head.kind() == VersionKind::AutoSave
                && kind == VersionKind::Checkpoint
            {
                let promoted = head.as_checkpoint(timestamp_ms);
                let next_history = existing.with_replaced_head(promoted)?;
                let updated = registry.with_updated(id, next_history)?;
                if let Err(err) = self.persist_registry(registry, updated) {
                    self.store.discard_batch();
                    return Err(err);
                }
                return Ok(promoted);
            }
        }

        let (parent, revision) = match existing.head() {
            Some(head) => (Some(head.hash()), head.revision().saturating_add(1)),
            None => (None, 1),
        };
        let next_version = ObjectVersion::new(stored_hash, parent, revision, timestamp_ms, kind);
        let next_history = existing.with_appended(next_version)?;
        let updated = registry.with_updated(id, next_history)?;

        if let Err(err) = self.persist_registry(registry, updated) {
            self.store.discard_batch();
            return Err(err);
        }
        Ok(next_version)
    }

    #[inline(never)]
    fn restore(
        &mut self,
        registry: &mut VersionRegistry,
        id: ObjectId,
        target: ContentHash,
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        self.maybe_collect_garbage();

        let existing = registry.history(id);
        let head = existing.head().ok_or(VersionFault::ObjectNotFound)?;
        if !existing.contains_hash(target) {
            return Err(VersionFault::NoPreviousVersion);
        }
        let restored = ObjectVersion::new(
            target,
            Some(head.hash()),
            head.revision().saturating_add(1),
            timestamp_ms,
            kind,
        );
        let next_history = existing.with_appended(restored)?;
        let updated = registry.with_updated(id, next_history)?;
        if let Err(err) = self.persist_registry(registry, updated) {
            self.store.discard_batch();
            return Err(err);
        }
        Ok(restored)
    }

    #[inline(never)]
    fn retain_autosaves(
        &mut self,
        registry: &mut VersionRegistry,
        id: ObjectId,
        max_autosaves: usize,
    ) -> Result<usize, VersionFault> {
        let mut current = registry.history(id);
        let mut pruned = 0usize;
        while current.prunable_autosaves() > max_autosaves {
            let (next, removed) = current.without_oldest_autosave();
            if removed.is_none() {
                break;
            }
            pruned += 1;
            current = next;
        }
        if pruned == 0 {
            return Ok(0);
        }
        let updated = registry.with_updated(id, current)?;
        if let Err(err) = self.persist_registry(registry, updated) {
            self.store.discard_batch();
            return Err(err);
        }
        Ok(pruned)
    }
}

/// Crash-safe durable [`VersionedObjects`] backed by any `badger-store` [`ObjectStore`].
///
/// Persists every immutable payload blob via content-addressed SHA-256 pinning and commits the
/// serialized version registry atomically under `registry_root` in one A/B superblock flip.
pub struct StoreVersionedObjects<S> {
    store: S,
    registry_root: RootId,
    registry: VersionRegistry,
}

impl<S> StoreVersionedObjects<S> {
    /// Code-free primary constructor from pre-hydrated components.
    const fn from_parts(store: S, registry_root: RootId, registry: VersionRegistry) -> Self {
        Self {
            store,
            registry_root,
            registry,
        }
    }
}

impl<S: ObjectStore> StoreVersionedObjects<S> {
    /// Secondary constructor hydrating any previously committed version registry from
    /// `registry_root` so every constructed instance is immediately consistent across reboots.
    pub fn open(mut store: S, registry_root: RootId) -> Result<Self, VersionFault> {
        let registry = StoreLedger::new(&mut store, registry_root).load_registry()?;
        Ok(Self::from_parts(store, registry_root, registry))
    }
}

impl<S: ObjectStore> VersionedObjects for StoreVersionedObjects<S> {
    fn allocate_id(&mut self) -> Result<ObjectId, VersionFault> {
        if self.registry.len >= DEFAULT_MAX_VERSIONED_OBJECTS {
            return Err(VersionFault::RegistryFull);
        }
        let id = ObjectId::new(self.registry.next_id).ok_or(VersionFault::RegistryFull)?;
        self.registry.next_id = self.registry.next_id.saturating_add(1).max(1);
        Ok(id)
    }

    fn commit(
        &mut self,
        id: ObjectId,
        bytes: &[u8],
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        StoreLedger::new(&mut self.store, self.registry_root).commit(
            &mut self.registry,
            id,
            bytes,
            kind,
            timestamp_ms,
        )
    }

    fn restore(
        &mut self,
        id: ObjectId,
        target: ContentHash,
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        StoreLedger::new(&mut self.store, self.registry_root).restore(
            &mut self.registry,
            id,
            target,
            kind,
            timestamp_ms,
        )
    }

    fn load(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, VersionFault> {
        self.store.read_object(hash, out).map_err(|err| match err {
            StoreFault::BufferTooSmall { required, provided } => {
                VersionFault::BufferTooSmall { required, provided }
            }
            other => VersionFault::Store(other),
        })
    }

    fn history(&self, id: ObjectId) -> VersionHistory {
        self.registry.history(id)
    }

    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId> {
        self.registry.find_by_head(hash)
    }

    fn retain_autosaves(
        &mut self,
        id: ObjectId,
        max_autosaves: usize,
    ) -> Result<usize, VersionFault> {
        StoreLedger::new(&mut self.store, self.registry_root).retain_autosaves(
            &mut self.registry,
            id,
            max_autosaves,
        )
    }
}

/// Stored blob slot inside [`FakeVersionedObjects`].
#[derive(Clone, Debug)]
struct FakeBlob<const OBJ_BYTES: usize> {
    hash: ContentHash,
    bytes: [u8; OBJ_BYTES],
    len: usize,
}

impl<const OBJ_BYTES: usize> FakeBlob<OBJ_BYTES> {
    const fn from_parts(hash: ContentHash, bytes: [u8; OBJ_BYTES], len: usize) -> Self {
        Self { hash, bytes, len }
    }
}

/// Deterministic zero-heap fake [`VersionedObjects`] for isolated unit tests.
#[derive(Clone, Debug)]
pub struct FakeVersionedObjects<const MAX_BLOBS: usize = 16, const OBJ_BYTES: usize = 1024> {
    registry: VersionRegistry,
    blobs: [Option<FakeBlob<OBJ_BYTES>>; MAX_BLOBS],
    commits: u64,
}

impl<const MAX_BLOBS: usize, const OBJ_BYTES: usize> FakeVersionedObjects<MAX_BLOBS, OBJ_BYTES> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            registry: VersionRegistry::empty(),
            blobs: [const { None }; MAX_BLOBS],
            commits: 0,
        }
    }

    /// Total write/restore commits executed against this fake.
    #[must_use]
    pub const fn commits(&self) -> u64 {
        self.commits
    }

    /// Number of currently stored unique payload blobs.
    #[must_use]
    pub fn blob_count(&self) -> usize {
        self.blobs.iter().flatten().count()
    }

    fn store_blob(&mut self, hash: ContentHash, data: &[u8]) -> Result<(), VersionFault> {
        if self.blobs.iter().flatten().any(|b| b.hash == hash) {
            return Ok(());
        }
        if data.len() > OBJ_BYTES {
            return Err(VersionFault::LimitExceeded {
                bytes: data.len(),
                limit: OBJ_BYTES,
            });
        }
        let slot = self
            .blobs
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(VersionFault::RegistryFull)?;
        let mut bytes = [0u8; OBJ_BYTES];
        bytes[..data.len()].copy_from_slice(data);
        *slot = Some(FakeBlob::from_parts(hash, bytes, data.len()));
        Ok(())
    }

    fn drop_blob(&mut self, hash: ContentHash) {
        for slot in &mut self.blobs {
            if slot.as_ref().is_some_and(|b| b.hash == hash) {
                *slot = None;
            }
        }
    }
}

impl<const MAX_BLOBS: usize, const OBJ_BYTES: usize> Default
    for FakeVersionedObjects<MAX_BLOBS, OBJ_BYTES>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_BLOBS: usize, const OBJ_BYTES: usize> VersionedObjects
    for FakeVersionedObjects<MAX_BLOBS, OBJ_BYTES>
{
    fn allocate_id(&mut self) -> Result<ObjectId, VersionFault> {
        if self.registry.len >= DEFAULT_MAX_VERSIONED_OBJECTS {
            return Err(VersionFault::RegistryFull);
        }
        let id = ObjectId::new(self.registry.next_id).ok_or(VersionFault::RegistryFull)?;
        self.registry.next_id = self.registry.next_id.saturating_add(1).max(1);
        Ok(id)
    }

    fn commit(
        &mut self,
        id: ObjectId,
        bytes: &[u8],
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        let hash = ContentHash::of(bytes);
        let existing = self.registry.history(id);
        if let Some(head) = existing.head() {
            if head.hash() == hash
                && head.kind() == VersionKind::AutoSave
                && kind == VersionKind::Checkpoint
            {
                let promoted = head.as_checkpoint(timestamp_ms);
                let next_history = existing.with_replaced_head(promoted)?;
                self.registry = self.registry.with_updated(id, next_history)?;
                self.commits = self.commits.saturating_add(1);
                return Ok(promoted);
            }
        }
        let (parent, revision) = match existing.head() {
            Some(head) => (Some(head.hash()), head.revision().saturating_add(1)),
            None => (None, 1),
        };
        let next_version = ObjectVersion::new(hash, parent, revision, timestamp_ms, kind);
        let next_history = existing.with_appended(next_version)?;
        let updated = self.registry.with_updated(id, next_history)?;
        self.store_blob(hash, bytes)?;
        self.registry = updated;
        self.commits = self.commits.saturating_add(1);
        Ok(next_version)
    }

    fn restore(
        &mut self,
        id: ObjectId,
        target: ContentHash,
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        let existing = self.registry.history(id);
        let head = existing.head().ok_or(VersionFault::ObjectNotFound)?;
        if !existing.contains_hash(target) {
            return Err(VersionFault::NoPreviousVersion);
        }
        let restored = ObjectVersion::new(
            target,
            Some(head.hash()),
            head.revision().saturating_add(1),
            timestamp_ms,
            kind,
        );
        let next_history = existing.with_appended(restored)?;
        self.registry = self.registry.with_updated(id, next_history)?;
        self.commits = self.commits.saturating_add(1);
        Ok(restored)
    }

    fn load(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, VersionFault> {
        let blob = self
            .blobs
            .iter()
            .flatten()
            .find(|b| b.hash == hash)
            .ok_or(VersionFault::Store(StoreFault::MissingChunk(hash)))?;
        if out.len() < blob.len {
            return Err(VersionFault::BufferTooSmall {
                required: blob.len,
                provided: out.len(),
            });
        }
        out[..blob.len].copy_from_slice(&blob.bytes[..blob.len]);
        Ok(blob.len)
    }

    fn history(&self, id: ObjectId) -> VersionHistory {
        self.registry.history(id)
    }

    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId> {
        self.registry.find_by_head(hash)
    }

    fn retain_autosaves(
        &mut self,
        id: ObjectId,
        max_autosaves: usize,
    ) -> Result<usize, VersionFault> {
        let mut current = self.registry.history(id);
        let mut evicted = [None; DEFAULT_MAX_VERSIONS];
        let mut pruned = 0usize;
        while current.prunable_autosaves() > max_autosaves {
            let (next, removed) = current.without_oldest_autosave();
            let Some(version) = removed else {
                break;
            };
            evicted[pruned] = Some(version.hash());
            pruned += 1;
            current = next;
        }
        if pruned == 0 {
            return Ok(0);
        }
        let updated = self.registry.with_updated(id, current)?;
        self.registry = updated;
        for hash in evicted[..pruned].iter().flatten().copied() {
            if !self.registry.references_hash(hash) {
                self.drop_blob(hash);
            }
        }
        Ok(pruned)
    }
}

/// Cached raw payload digest pairing an [`ObjectId`] with its known head [`ContentHash`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HeadDigest {
    id: ObjectId,
    raw_digest: ContentHash,
    head_hash: ContentHash,
}

impl HeadDigest {
    const fn new(id: ObjectId, raw_digest: ContentHash, head_hash: ContentHash) -> Self {
        Self {
            id,
            raw_digest,
            head_hash,
        }
    }
}

/// [`VersionedObjects`] decorator skipping redundant writes when `bytes` already matches the
/// current head (still allowing an explicit [`VersionKind::Checkpoint`] to promote an
/// [`VersionKind::AutoSave`] head).
#[derive(Clone, Debug)]
pub struct DeduplicatedObjects<V> {
    origin: V,
    digests: [Option<HeadDigest>; DEFAULT_MAX_VERSIONED_OBJECTS],
}

impl<V> DeduplicatedObjects<V> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: V) -> Self {
        Self {
            origin,
            digests: [None; DEFAULT_MAX_VERSIONED_OBJECTS],
        }
    }

    /// Borrows the wrapped [`VersionedObjects`].
    #[must_use]
    pub const fn inner(&self) -> &V {
        &self.origin
    }

    /// Mutably borrows the wrapped [`VersionedObjects`].
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut V {
        &mut self.origin
    }

    fn matches_cached_head(
        &self,
        id: ObjectId,
        raw_digest: ContentHash,
        head_hash: ContentHash,
    ) -> bool {
        if head_hash == raw_digest {
            return true;
        }
        self.digests
            .iter()
            .flatten()
            .any(|d| d.id == id && d.raw_digest == raw_digest && d.head_hash == head_hash)
    }

    fn record_head(&mut self, id: ObjectId, raw_digest: ContentHash, head_hash: ContentHash) {
        let entry = HeadDigest::new(id, raw_digest, head_hash);
        if let Some(existing) = self.digests.iter_mut().flatten().find(|d| d.id == id) {
            *existing = entry;
            return;
        }
        if let Some(empty) = self.digests.iter_mut().find(|slot| slot.is_none()) {
            *empty = Some(entry);
        }
    }

    fn invalidate(&mut self, id: ObjectId) {
        for slot in &mut self.digests {
            if slot.is_some_and(|d| d.id == id) {
                *slot = None;
            }
        }
    }
}

impl<V: VersionedObjects> VersionedObjects for DeduplicatedObjects<V> {
    fn allocate_id(&mut self) -> Result<ObjectId, VersionFault> {
        self.origin.allocate_id()
    }

    fn commit(
        &mut self,
        id: ObjectId,
        bytes: &[u8],
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        let raw_digest = ContentHash::of(bytes);
        if let Some(head) = self.origin.history(id).head() {
            if self.matches_cached_head(id, raw_digest, head.hash())
                && (kind == VersionKind::AutoSave || head.kind() == VersionKind::Checkpoint)
            {
                return Ok(head);
            }
        }
        let version = self.origin.commit(id, bytes, kind, timestamp_ms)?;
        self.record_head(id, raw_digest, version.hash());
        Ok(version)
    }

    fn restore(
        &mut self,
        id: ObjectId,
        target: ContentHash,
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        if let Some(head) = self.origin.history(id).head() {
            if head.hash() == target
                && (kind == VersionKind::AutoSave || head.kind() == VersionKind::Checkpoint)
            {
                return Ok(head);
            }
        }
        let version = self.origin.restore(id, target, kind, timestamp_ms)?;
        self.invalidate(id);
        Ok(version)
    }

    fn load(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, VersionFault> {
        let len = self.origin.load(hash, out)?;
        if let Some(id) = self.origin.find_by_head(hash) {
            self.record_head(id, ContentHash::of(&out[..len]), hash);
        }
        Ok(len)
    }

    fn history(&self, id: ObjectId) -> VersionHistory {
        self.origin.history(id)
    }

    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId> {
        self.origin.find_by_head(hash)
    }

    fn retain_autosaves(
        &mut self,
        id: ObjectId,
        max_autosaves: usize,
    ) -> Result<usize, VersionFault> {
        self.origin.retain_autosaves(id, max_autosaves)
    }
}

/// [`VersionedObjects`] decorator enforcing a bounded rolling [`VersionKind::AutoSave`] retention
/// policy while keeping user-pinned [`VersionKind::Checkpoint`] milestones intact.
#[derive(Clone, Debug)]
pub struct RetainedObjects<V> {
    origin: V,
    max_autosaves: usize,
}

impl<V> RetainedObjects<V> {
    /// Code-free primary constructor wrapping `origin` and keeping at most `max_autosaves`
    /// non-head rolling auto-save versions per object.
    #[must_use]
    pub const fn new(origin: V, max_autosaves: usize) -> Self {
        Self {
            origin,
            max_autosaves,
        }
    }

    /// Borrows the wrapped [`VersionedObjects`].
    #[must_use]
    pub const fn inner(&self) -> &V {
        &self.origin
    }
}

impl<V: VersionedObjects> VersionedObjects for RetainedObjects<V> {
    fn allocate_id(&mut self) -> Result<ObjectId, VersionFault> {
        self.origin.allocate_id()
    }

    fn commit(
        &mut self,
        id: ObjectId,
        bytes: &[u8],
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        let version = match self.origin.commit(id, bytes, kind, timestamp_ms) {
            Ok(v) => v,
            Err(VersionFault::HistoryFull) => {
                let _ = self
                    .origin
                    .retain_autosaves(id, self.max_autosaves.saturating_sub(1))?;
                self.origin.commit(id, bytes, kind, timestamp_ms)?
            }
            Err(err) => return Err(err),
        };
        let _ = self.origin.retain_autosaves(id, self.max_autosaves)?;
        Ok(version)
    }

    fn restore(
        &mut self,
        id: ObjectId,
        target: ContentHash,
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        let version = match self.origin.restore(id, target, kind, timestamp_ms) {
            Ok(v) => v,
            Err(VersionFault::HistoryFull) => {
                let _ = self
                    .origin
                    .retain_autosaves(id, self.max_autosaves.saturating_sub(1))?;
                self.origin.restore(id, target, kind, timestamp_ms)?
            }
            Err(err) => return Err(err),
        };
        let _ = self.origin.retain_autosaves(id, self.max_autosaves)?;
        Ok(version)
    }

    fn load(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, VersionFault> {
        self.origin.load(hash, out)
    }

    fn history(&self, id: ObjectId) -> VersionHistory {
        self.origin.history(id)
    }

    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId> {
        self.origin.find_by_head(hash)
    }

    fn retain_autosaves(
        &mut self,
        id: ObjectId,
        max_autosaves: usize,
    ) -> Result<usize, VersionFault> {
        self.origin
            .retain_autosaves(id, max_autosaves.min(self.max_autosaves))
    }
}

/// [`VersionedObjects`] decorator enforcing a maximum payload byte limit on [`VersionedObjects::commit`].
#[derive(Clone, Debug)]
pub struct MaxBytesObjects<V> {
    origin: V,
    max_bytes: usize,
}

impl<V> MaxBytesObjects<V> {
    /// Code-free primary constructor wrapping `origin` with a fixed `max_bytes` ceiling.
    #[must_use]
    pub const fn new(origin: V, max_bytes: usize) -> Self {
        Self { origin, max_bytes }
    }

    /// Borrows the wrapped [`VersionedObjects`].
    #[must_use]
    pub const fn inner(&self) -> &V {
        &self.origin
    }

    /// Mutably borrows the wrapped [`VersionedObjects`].
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut V {
        &mut self.origin
    }
}

impl<V: VersionedObjects> VersionedObjects for MaxBytesObjects<V> {
    fn allocate_id(&mut self) -> Result<ObjectId, VersionFault> {
        self.origin.allocate_id()
    }

    fn commit(
        &mut self,
        id: ObjectId,
        bytes: &[u8],
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        if bytes.len() > self.max_bytes {
            return Err(VersionFault::LimitExceeded {
                bytes: bytes.len(),
                limit: self.max_bytes,
            });
        }
        self.origin.commit(id, bytes, kind, timestamp_ms)
    }

    fn restore(
        &mut self,
        id: ObjectId,
        target: ContentHash,
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        self.origin.restore(id, target, kind, timestamp_ms)
    }

    fn load(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, VersionFault> {
        self.origin.load(hash, out)
    }

    fn history(&self, id: ObjectId) -> VersionHistory {
        self.origin.history(id)
    }

    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId> {
        self.origin.find_by_head(hash)
    }

    fn retain_autosaves(
        &mut self,
        id: ObjectId,
        max_autosaves: usize,
    ) -> Result<usize, VersionFault> {
        self.origin.retain_autosaves(id, max_autosaves)
    }
}

/// Named domain envelope encapsulating deduplicated, retention-bounded versioned object storage
/// (`RetainedObjects<DeduplicatedObjects<V>>`) so outer callers avoid deep generic towers (`R15`).
#[derive(Clone, Debug)]
pub struct RetainedVersionStore<V> {
    inner: RetainedObjects<DeduplicatedObjects<V>>,
}

impl<V> RetainedVersionStore<V> {
    const fn from_inner(inner: RetainedObjects<DeduplicatedObjects<V>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor layering deduplication and rolling auto-save retention over `origin`.
    #[must_use]
    pub const fn new(origin: V, max_autosaves: usize) -> Self {
        Self::from_inner(RetainedObjects::new(
            DeduplicatedObjects::new(origin),
            max_autosaves,
        ))
    }
}

impl<V: VersionedObjects> VersionedObjects for RetainedVersionStore<V> {
    fn allocate_id(&mut self) -> Result<ObjectId, VersionFault> {
        self.inner.allocate_id()
    }

    fn commit(
        &mut self,
        id: ObjectId,
        bytes: &[u8],
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        self.inner.commit(id, bytes, kind, timestamp_ms)
    }

    fn restore(
        &mut self,
        id: ObjectId,
        target: ContentHash,
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        self.inner.restore(id, target, kind, timestamp_ms)
    }

    fn load(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, VersionFault> {
        self.inner.load(hash, out)
    }

    fn history(&self, id: ObjectId) -> VersionHistory {
        self.inner.history(id)
    }

    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId> {
        self.inner.find_by_head(hash)
    }

    fn retain_autosaves(
        &mut self,
        id: ObjectId,
        max_autosaves: usize,
    ) -> Result<usize, VersionFault> {
        self.inner.retain_autosaves(id, max_autosaves)
    }
}

/// [`VersionedObjects`] decorator rejecting all mutating operations with [`VersionFault::ReadOnly`].
#[derive(Clone, Debug)]
pub struct ReadOnlyObjects<V> {
    origin: V,
}

impl<V> ReadOnlyObjects<V> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: V) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`VersionedObjects`].
    #[must_use]
    pub const fn inner(&self) -> &V {
        &self.origin
    }
}

impl<V: VersionedObjects> VersionedObjects for ReadOnlyObjects<V> {
    fn allocate_id(&mut self) -> Result<ObjectId, VersionFault> {
        Err(VersionFault::ReadOnly)
    }

    fn commit(
        &mut self,
        _id: ObjectId,
        _bytes: &[u8],
        _kind: VersionKind,
        _timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        Err(VersionFault::ReadOnly)
    }

    fn restore(
        &mut self,
        _id: ObjectId,
        _target: ContentHash,
        _kind: VersionKind,
        _timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        Err(VersionFault::ReadOnly)
    }

    fn load(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, VersionFault> {
        self.origin.load(hash, out)
    }

    fn history(&self, id: ObjectId) -> VersionHistory {
        self.origin.history(id)
    }

    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId> {
        self.origin.find_by_head(hash)
    }

    fn retain_autosaves(
        &mut self,
        _id: ObjectId,
        _max_autosaves: usize,
    ) -> Result<usize, VersionFault> {
        Err(VersionFault::ReadOnly)
    }
}

/// Immutable audit event emitted by [`AuditedObjects`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionAuditEvent {
    /// Committed a new (or deduplicated/promoted) object version.
    Commit {
        id: ObjectId,
        hash: ContentHash,
        revision: u32,
        kind: VersionKind,
    },
    /// Non-destructively restored an earlier version as a new head.
    Restore {
        id: ObjectId,
        hash: ContentHash,
        revision: u32,
    },
    /// Loaded immutable payload bytes by [`ContentHash`].
    Load { hash: ContentHash, bytes: usize },
    /// Pruned `count` evicted rolling auto-save versions.
    Prune { id: ObjectId, count: usize },
}

/// Bounded zero-heap ring log specialized for [`VersionAuditEvent`].
pub type RingVersionLog<const CAP: usize = DEFAULT_VERSION_AUDIT_CAP> =
    RingAuditLog<VersionAuditEvent, CAP>;

/// [`VersionedObjects`] decorator auditing operations into any [`AuditSink<VersionAuditEvent>`].
#[derive(Clone, Debug)]
pub struct AuditedObjects<V, L> {
    origin: V,
    log: L,
}

impl<V, L> AuditedObjects<V, L> {
    /// Code-free primary constructor wrapping `origin` and `log`.
    #[must_use]
    pub const fn new(origin: V, log: L) -> Self {
        Self { origin, log }
    }

    /// Borrows the wrapped [`VersionedObjects`].
    #[must_use]
    pub const fn inner(&self) -> &V {
        &self.origin
    }

    /// Mutably borrows the wrapped [`VersionedObjects`].
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut V {
        &mut self.origin
    }

    /// Borrows the underlying audit log.
    #[must_use]
    pub const fn log(&self) -> &L {
        &self.log
    }
}

impl<V: VersionedObjects, L: AuditSink<VersionAuditEvent>> VersionedObjects
    for AuditedObjects<V, L>
{
    fn allocate_id(&mut self) -> Result<ObjectId, VersionFault> {
        self.origin.allocate_id()
    }

    fn commit(
        &mut self,
        id: ObjectId,
        bytes: &[u8],
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        let version = self.origin.commit(id, bytes, kind, timestamp_ms)?;
        self.log.record(VersionAuditEvent::Commit {
            id,
            hash: version.hash(),
            revision: version.revision(),
            kind: version.kind(),
        });
        Ok(version)
    }

    fn restore(
        &mut self,
        id: ObjectId,
        target: ContentHash,
        kind: VersionKind,
        timestamp_ms: u64,
    ) -> Result<ObjectVersion, VersionFault> {
        let version = self.origin.restore(id, target, kind, timestamp_ms)?;
        self.log.record(VersionAuditEvent::Restore {
            id,
            hash: version.hash(),
            revision: version.revision(),
        });
        Ok(version)
    }

    fn load(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, VersionFault> {
        let bytes = self.origin.load(hash, out)?;
        self.log.record(VersionAuditEvent::Load { hash, bytes });
        Ok(bytes)
    }

    fn history(&self, id: ObjectId) -> VersionHistory {
        self.origin.history(id)
    }

    fn find_by_head(&self, hash: ContentHash) -> Option<ObjectId> {
        self.origin.find_by_head(hash)
    }

    fn retain_autosaves(
        &mut self,
        id: ObjectId,
        max_autosaves: usize,
    ) -> Result<usize, VersionFault> {
        let count = self.origin.retain_autosaves(id, max_autosaves)?;
        if count > 0 {
            self.log.record(VersionAuditEvent::Prune { id, count });
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use badger_store::{FakeRamDisk, LogStore};

    use super::*;

    #[test]
    fn deduplicated_retained_audited_fake_objects_and_time_travel_work_end_to_end() {
        let mut fake = FakeVersionedObjects::<16, 128>::new();
        let (id, v1) = {
            let mut retained = RetainedVersionStore::new(&mut fake as &mut dyn VersionedObjects, 1);
            let mut bounded = MaxBytesObjects::new(&mut retained as &mut dyn VersionedObjects, 64);
            let mut objects = AuditedObjects::new(
                &mut bounded as &mut dyn VersionedObjects,
                RingVersionLog::<16>::new(),
            );

            let id = objects.allocate_id().unwrap();
            assert_eq!(id.raw(), 1);

            // 1. Initial auto-save commits revision 1.
            let v1 = objects
                .commit(id, b"draft 1", VersionKind::AutoSave, 1000)
                .unwrap();
            assert_eq!(v1.revision(), 1);
            assert_eq!(v1.parent(), None);
            assert_eq!(v1.kind(), VersionKind::AutoSave);

            // 2. Identical auto-save is skipped completely by DeduplicatedObjects (0 extra commits).
            let v1_dup = objects
                .commit(id, b"draft 1", VersionKind::AutoSave, 2000)
                .unwrap();
            assert_eq!(v1_dup, v1);
            (id, v1)
        };
        assert_eq!(fake.commits(), 1);

        let mut retained = RetainedVersionStore::new(&mut fake as &mut dyn VersionedObjects, 1);
        let mut bounded = MaxBytesObjects::new(&mut retained as &mut dyn VersionedObjects, 64);
        let mut objects = AuditedObjects::new(
            &mut bounded as &mut dyn VersionedObjects,
            RingVersionLog::<16>::new(),
        );

        // 3. Explicit Checkpoint on identical bytes promotes v1 in-place without duplicating history.
        let v1_cp = objects
            .commit(id, b"draft 1", VersionKind::Checkpoint, 3000)
            .unwrap();
        assert_eq!(v1_cp.revision(), 1);
        assert_eq!(v1_cp.kind(), VersionKind::Checkpoint);
        assert_eq!(objects.history(id).len(), 1);

        // 4. Three rolling AutoSaves -> RetainedObjects keeps Checkpoint + 1 prunable AutoSave + head.
        let v2 = objects
            .commit(id, b"draft 2", VersionKind::AutoSave, 4000)
            .unwrap();
        let v3 = objects
            .commit(id, b"draft 3", VersionKind::AutoSave, 5000)
            .unwrap();
        let v4 = objects
            .commit(id, b"draft 4", VersionKind::AutoSave, 6000)
            .unwrap();
        assert_eq!(v2.revision(), 2);
        assert_eq!(v3.revision(), 3);
        assert_eq!(v4.revision(), 4);
        let hist = objects.history(id);
        // Checkpoint (v1) preserved, oldest rolling AutoSave (v2) pruned, v3 + head v4 kept!
        assert_eq!(hist.len(), 3);
        assert_eq!(hist.get(0).unwrap().revision(), 1);
        assert_eq!(hist.get(0).unwrap().kind(), VersionKind::Checkpoint);
        assert_eq!(hist.get(1).unwrap().revision(), 3);
        assert_eq!(hist.get(2).unwrap().revision(), 4);

        // 5. Non-destructive time-travel restores v3 as revision 5 (keeping v4 in history!).
        let prev = objects.history(id).previous_distinct().unwrap();
        assert_eq!(prev.hash(), v3.hash());
        let v5 = objects
            .restore(id, prev.hash(), VersionKind::Checkpoint, 7000)
            .unwrap();
        assert_eq!(v5.revision(), 5);
        assert_eq!(v5.hash(), v3.hash());
        assert_eq!(v5.parent(), Some(v4.hash()));
        let mut buf = [0u8; 64];
        let len = objects.load(v5.hash(), &mut buf).unwrap();
        assert_eq!(&buf[..len], b"draft 3");

        // 6. MaxBytesObjects rejects oversized payload cleanly.
        assert_eq!(
            objects
                .commit(id, &[b'x'; 65], VersionKind::AutoSave, 8000)
                .unwrap_err(),
            VersionFault::LimitExceeded {
                bytes: 65,
                limit: 64,
            }
        );

        // 7. ReadOnlyObjects permits reads/history and rejects writes.
        let mut ro = ReadOnlyObjects::new(&mut objects);
        assert_eq!(ro.history(id).head().unwrap().revision(), 5);
        assert_eq!(
            ro.commit(id, b"nope", VersionKind::AutoSave, 9000)
                .unwrap_err(),
            VersionFault::ReadOnly
        );
        assert_eq!(
            ro.restore(id, v1.hash(), VersionKind::Checkpoint, 9000)
                .unwrap_err(),
            VersionFault::ReadOnly
        );
    }

    #[test]
    fn store_versioned_objects_survives_cold_reboot_remount_with_full_history() {
        let mut disk = FakeRamDisk::<64>::new();
        let root = RootId::new(0x0003_0001);

        let (id, h1, h2, h3) = {
            let mut store = LogStore::<&mut FakeRamDisk<64>, 64, 8, 4, 16>::format(&mut disk, 6)
                .expect("format log store");
            let mut objects = RetainedObjects::new(
                DeduplicatedObjects::new(
                    StoreVersionedObjects::open(&mut store, root).expect("open registry"),
                ),
                2,
            );
            let id = objects.allocate_id().unwrap();
            let v1 = objects
                .commit(id, b"Version Eins", VersionKind::Checkpoint, 1000)
                .unwrap();
            let v2 = objects
                .commit(id, b"Version Zwei", VersionKind::AutoSave, 4000)
                .unwrap();
            let v3 = objects
                .restore(id, v1.hash(), VersionKind::Checkpoint, 7000)
                .unwrap();
            assert_eq!(v3.revision(), 3);
            assert_eq!(v3.hash(), v1.hash());
            (id, v1.hash(), v2.hash(), v3.hash())
        };

        // Cold reboot: remount LogStore from raw disk blocks and hydrate StoreVersionedObjects.
        let mut remounted =
            LogStore::<&mut FakeRamDisk<64>, 64, 8, 4, 16>::mount(&mut disk).expect("remount");
        let mut reopened = StoreVersionedObjects::open(&mut remounted, root).expect("reopen");
        assert_eq!(reopened.find_by_head(h3), Some(id));
        let hist = reopened.history(id);
        assert_eq!(hist.len(), 3);
        assert_eq!(hist.get(0).unwrap().hash(), h1);
        assert_eq!(hist.get(0).unwrap().kind(), VersionKind::Checkpoint);
        assert_eq!(hist.get(1).unwrap().hash(), h2);
        assert_eq!(hist.get(1).unwrap().kind(), VersionKind::AutoSave);
        assert_eq!(hist.get(2).unwrap().hash(), h3);
        assert_eq!(hist.get(2).unwrap().parent(), Some(h2));

        let mut buf = [0u8; 64];
        let n1 = reopened.load(h1, &mut buf).unwrap();
        assert_eq!(&buf[..n1], b"Version Eins");
        let n2 = reopened.load(h2, &mut buf).unwrap();
        assert_eq!(&buf[..n2], b"Version Zwei");
    }
}
