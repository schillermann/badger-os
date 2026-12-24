//! Tag- and intent-indexed content catalog ([`ContentCatalog`]) and [`ContentIndex`] contract
//! for folder-free end-user discovery (ADR-002), persisted encrypted inside user realms.

use core::fmt;

use badger_store::{ContentHash, ObjectStore, RootId, StoreFault};

use crate::container::ArchiveFault;
use crate::path::ScopedPath;
use crate::service::{DataCap, Storage, StorageFault};
use crate::tree::{AuditSink, RingAuditLog};
use crate::version::ObjectId;

/// Maximum UTF-8 byte length of a cataloged object's display title (`32`).
pub const MAX_CONTENT_TITLE_LEN: usize = 32;

/// Maximum ASCII byte length of a single discovery tag (`16`).
pub const MAX_CONTENT_TAG_LEN: usize = 16;

/// Maximum user-assigned tags attached to a single [`ContentRecord`] (`8`).
pub const MAX_RECORD_TAGS: usize = 8;

/// Default maximum records in a [`ContentCatalog`] (`32`).
pub const DEFAULT_MAX_CATALOG_RECORDS: usize = 32;

/// Default relative path inside the desktop/storage app's confined `data/` container.
pub const DEFAULT_CATALOG_PATH: &str = "content/catalog.bin";

/// Wire magic identifying a serialized [`ContentCatalog`].
pub const CATALOG_MAGIC: [u8; 8] = *b"BDGRCT1\0";

/// Wire format version for [`ContentCatalog`] (`v3` includes [`TitleBinding`] alongside optional
/// stable [`ObjectId`]; decoder remains compatible with `v1` and `v2`).
pub const CATALOG_FORMAT_VERSION: u16 = 3;

/// Fixed catalog header size (`8` magic + `2` version + `2` count = `12` bytes).
pub const CATALOG_HEADER_LEN: usize = 12;

/// Maximum encoded byte length for a default 16-record [`ContentCatalog`].
pub const CATALOG_MAX_ENCODED_BYTES: usize = CATALOG_HEADER_LEN
    + DEFAULT_MAX_CATALOG_RECORDS
        * (32
            + 8
            + 1
            + 1
            + 1
            + MAX_CONTENT_TITLE_LEN
            + 1
            + MAX_RECORD_TAGS * (1 + MAX_CONTENT_TAG_LEN)
            + 4);

/// Default capacity of [`RingCatalogLog`].
pub const DEFAULT_CATALOG_AUDIT_CAP: usize = 32;

/// Typed failure raised by [`ContentCatalog`] and [`ContentIndex`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogFault {
    /// Title is empty, contains control bytes, or exceeds [`MAX_CONTENT_TITLE_LEN`].
    InvalidTitle,
    /// Tag is empty, exceeds [`MAX_CONTENT_TAG_LEN`], or contains non-tag bytes.
    InvalidTag,
    /// Record already has [`MAX_RECORD_TAGS`] tags.
    TooManyTags,
    /// Catalog capacity is full.
    CatalogFull,
    /// Output buffer was too small.
    BufferTooSmall { required: usize, provided: usize },
    /// Encoded catalog bytes are malformed, truncated, or have an unsupported version.
    CorruptCatalog,
    /// Mutation rejected by [`ReadOnlyContentIndex`].
    ReadOnly,
    /// Target [`ContentHash`] does not exist in the catalog.
    NotFound,
    /// Underlying `badger-storage` fault.
    Storage(StorageFault),
}

impl From<StorageFault> for CatalogFault {
    fn from(fault: StorageFault) -> Self {
        Self::Storage(fault)
    }
}

impl fmt::Display for CatalogFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTitle => f.write_str("invalid content title"),
            Self::InvalidTag => f.write_str("invalid content tag"),
            Self::TooManyTags => f.write_str("record exceeds max tag count"),
            Self::CatalogFull => f.write_str("content catalog is full"),
            Self::BufferTooSmall { required, provided } => {
                write!(
                    f,
                    "catalog buffer too small: need {required}, got {provided}"
                )
            }
            Self::CorruptCatalog => f.write_str("corrupt content catalog encoding"),
            Self::ReadOnly => f.write_str("content index is read-only"),
            Self::NotFound => f.write_str("content record not found"),
            Self::Storage(err) => write!(f, "content index storage error: {err}"),
        }
    }
}

/// High-level semantic category of a content-addressed object (no folder paths).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContentKind {
    /// Text note or document.
    Note,
    /// Spreadsheet / table.
    Spreadsheet,
    /// Image or photo.
    Photo,
    /// Git-compatible source project tree.
    Project,
    /// General document or exported artifact.
    Document,
}

impl ContentKind {
    /// All semantic content kinds in canonical display order.
    pub const ALL: [Self; 5] = [
        Self::Note,
        Self::Spreadsheet,
        Self::Photo,
        Self::Project,
        Self::Document,
    ];

    /// Binary wire tag.
    #[must_use]
    pub const fn to_tag(self) -> u8 {
        match self {
            Self::Note => 1,
            Self::Spreadsheet => 2,
            Self::Photo => 3,
            Self::Project => 4,
            Self::Document => 5,
        }
    }

    /// Parses a binary wire tag.
    #[must_use]
    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::Note),
            2 => Some(Self::Spreadsheet),
            3 => Some(Self::Photo),
            4 => Some(Self::Project),
            5 => Some(Self::Document),
            _ => None,
        }
    }

    /// Human-readable category label used for display and intent matching.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Spreadsheet => "Spreadsheet",
            Self::Photo => "Photo",
            Self::Project => "Project",
            Self::Document => "Document",
        }
    }

    /// Multilingual search terms matching this semantic kind without consuming a user tag slot.
    #[must_use]
    pub const fn search_terms(self) -> &'static [&'static str] {
        match self {
            Self::Note => &["note", "notes", "notiz", "notizen", "text"],
            Self::Spreadsheet => &["spreadsheet", "sheet", "tabelle", "tabellen"],
            Self::Photo => &["photo", "image", "foto", "bild", "bilder"],
            Self::Project => &["project", "repo", "projekt", "code"],
            Self::Document => &["document", "doc", "dokument", "dokumente"],
        }
    }
}

/// Immutable, validated lowercase ASCII discovery tag (`[a-z0-9_-]`, `1..=16` bytes).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ContentTag {
    bytes: [u8; MAX_CONTENT_TAG_LEN],
    len: u8,
}

impl ContentTag {
    /// Code-free primary constructor from validated bytes.
    const fn from_parts(bytes: [u8; MAX_CONTENT_TAG_LEN], len: u8) -> Self {
        Self { bytes, len }
    }

    /// Secondary constructor validating and normalizing ASCII tag characters.
    pub fn parse(raw: &str) -> Result<Self, CatalogFault> {
        let trimmed = raw.trim();
        let src = trimmed.as_bytes();
        if src.is_empty() || src.len() > MAX_CONTENT_TAG_LEN {
            return Err(CatalogFault::InvalidTag);
        }
        let mut bytes = [0u8; MAX_CONTENT_TAG_LEN];
        for (i, &b) in src.iter().enumerate() {
            let lower = b.to_ascii_lowercase();
            if !(lower.is_ascii_lowercase()
                || lower.is_ascii_digit()
                || lower == b'-'
                || lower == b'_')
            {
                return Err(CatalogFault::InvalidTag);
            }
            bytes[i] = lower;
        }
        Ok(Self::from_parts(bytes, src.len() as u8))
    }

    /// Secondary constructor normalizing human-entered tags (strips optional leading `#`, folds
    /// German umlauts `ä/ö/ü/ß` to `ae/oe/ue/ss`, and lowercases ASCII `[a-z0-9_-]`).
    pub fn parse_normalized(raw: &str) -> Result<Self, CatalogFault> {
        let trimmed = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
        if trimmed.is_empty() {
            return Err(CatalogFault::InvalidTag);
        }
        let mut bytes = [0u8; MAX_CONTENT_TAG_LEN];
        let mut len = 0usize;
        for ch in trimmed.chars() {
            let folded: &[u8] = match ch {
                'ä' | 'Ä' => b"ae",
                'ö' | 'Ö' => b"oe",
                'ü' | 'Ü' => b"ue",
                'ß' => b"ss",
                c if c.is_ascii() => {
                    let lower = (c as u8).to_ascii_lowercase();
                    if !(lower.is_ascii_lowercase()
                        || lower.is_ascii_digit()
                        || lower == b'-'
                        || lower == b'_')
                    {
                        return Err(CatalogFault::InvalidTag);
                    }
                    if len >= MAX_CONTENT_TAG_LEN {
                        return Err(CatalogFault::InvalidTag);
                    }
                    bytes[len] = lower;
                    len += 1;
                    continue;
                }
                _ => return Err(CatalogFault::InvalidTag),
            };
            if len + folded.len() > MAX_CONTENT_TAG_LEN {
                return Err(CatalogFault::InvalidTag);
            }
            bytes[len..len + folded.len()].copy_from_slice(folded);
            len += folded.len();
        }
        if len == 0 {
            return Err(CatalogFault::InvalidTag);
        }
        Ok(Self::from_parts(bytes, len as u8))
    }

    /// Validated tag string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("")
    }
}

impl Ord for ContentTag {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl PartialOrd for ContentTag {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Debug for ContentTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentTag({:?})", self.as_str())
    }
}

/// Immutable, validated display title (`1..=32` UTF-8 bytes, no control chars).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ContentTitle {
    bytes: [u8; MAX_CONTENT_TITLE_LEN],
    len: u8,
}

impl ContentTitle {
    /// Code-free primary constructor from pre-validated bytes.
    const fn from_parts(bytes: [u8; MAX_CONTENT_TITLE_LEN], len: u8) -> Self {
        Self { bytes, len }
    }

    /// Secondary constructor validating a UTF-8 title string.
    pub fn parse(raw: &str) -> Result<Self, CatalogFault> {
        let trimmed = raw.trim();
        let src = trimmed.as_bytes();
        if src.is_empty() || src.len() > MAX_CONTENT_TITLE_LEN {
            return Err(CatalogFault::InvalidTitle);
        }
        if trimmed.chars().any(char::is_control) {
            return Err(CatalogFault::InvalidTitle);
        }
        let mut bytes = [0u8; MAX_CONTENT_TITLE_LEN];
        bytes[..src.len()].copy_from_slice(src);
        Ok(Self::from_parts(bytes, src.len() as u8))
    }

    /// Title as a UTF-8 string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("")
    }
}

impl fmt::Debug for ContentTitle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentTitle({:?})", self.as_str())
    }
}

/// Ownership policy for a [`ContentRecord`]'s display title (eliminating `custom_title: bool`
/// flags): derived titles may track content edits (e.g. line 1 of a note), while pinned titles
/// chosen explicitly by the user survive later saves and auto-saves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TitleBinding {
    /// Derived automatically from document content (e.g. first line of a note).
    #[default]
    Derived,
    /// Explicitly chosen by the user and preserved across subsequent saves.
    Pinned,
}

impl TitleBinding {
    /// Binary wire tag (`0` = `Derived`, `1` = `Pinned`).
    #[must_use]
    pub const fn to_tag(self) -> u8 {
        match self {
            Self::Derived => 0,
            Self::Pinned => 1,
        }
    }

    /// Decodes a binary wire tag.
    #[must_use]
    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Derived),
            1 => Some(Self::Pinned),
            _ => None,
        }
    }
}

/// Immutable metadata entry binding a SHA-256 [`ContentHash`] (and optional stable [`ObjectId`])
/// to a title, [`TitleBinding`], kind, and user tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentRecord {
    hash: ContentHash,
    object_id: Option<ObjectId>,
    kind: ContentKind,
    title: ContentTitle,
    title_binding: TitleBinding,
    tags: [Option<ContentTag>; MAX_RECORD_TAGS],
    tag_count: usize,
    revision: u32,
}

impl ContentRecord {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(
        hash: ContentHash,
        kind: ContentKind,
        title: ContentTitle,
        tags: [Option<ContentTag>; MAX_RECORD_TAGS],
        tag_count: usize,
        revision: u32,
    ) -> Self {
        Self::from_parts_with_id(hash, None, kind, title, tags, tag_count, revision)
    }

    /// Secondary constructor preserving an optional stable [`ObjectId`] with [`TitleBinding::Derived`].
    #[must_use]
    pub const fn from_parts_with_id(
        hash: ContentHash,
        object_id: Option<ObjectId>,
        kind: ContentKind,
        title: ContentTitle,
        tags: [Option<ContentTag>; MAX_RECORD_TAGS],
        tag_count: usize,
        revision: u32,
    ) -> Self {
        Self::from_full_parts(
            hash,
            object_id,
            kind,
            title,
            TitleBinding::Derived,
            tags,
            tag_count,
            revision,
        )
    }

    /// Complete code-free constructor preserving explicit [`TitleBinding`].
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub const fn from_full_parts(
        hash: ContentHash,
        object_id: Option<ObjectId>,
        kind: ContentKind,
        title: ContentTitle,
        title_binding: TitleBinding,
        tags: [Option<ContentTag>; MAX_RECORD_TAGS],
        tag_count: usize,
        revision: u32,
    ) -> Self {
        Self {
            hash,
            object_id,
            kind,
            title,
            title_binding,
            tags,
            tag_count,
            revision,
        }
    }

    /// Secondary constructor creating an untagged record at revision `1`.
    #[must_use]
    pub const fn new(hash: ContentHash, kind: ContentKind, title: ContentTitle) -> Self {
        Self::from_parts(hash, kind, title, [None; MAX_RECORD_TAGS], 0, 1)
    }

    /// Returns a new immutable [`ContentRecord`] bound to stable logical `object_id`.
    #[must_use]
    pub const fn with_object_id(&self, object_id: ObjectId) -> Self {
        Self::from_full_parts(
            self.hash,
            Some(object_id),
            self.kind,
            self.title,
            self.title_binding,
            self.tags,
            self.tag_count,
            self.revision,
        )
    }

    /// Returns a new immutable [`ContentRecord`] with a user-pinned display `title`.
    #[must_use]
    pub const fn with_pinned_title(&self, title: ContentTitle) -> Self {
        Self::from_full_parts(
            self.hash,
            self.object_id,
            self.kind,
            title,
            TitleBinding::Pinned,
            self.tags,
            self.tag_count,
            self.revision,
        )
    }

    /// Returns a new immutable [`ContentRecord`] with an additional tag attached.
    pub fn with_tag(&self, tag: ContentTag) -> Result<Self, CatalogFault> {
        if self.tags().any(|existing| existing == tag) {
            return Ok(*self);
        }
        if self.tag_count >= MAX_RECORD_TAGS {
            return Err(CatalogFault::TooManyTags);
        }
        let mut tags = self.tags;
        tags[self.tag_count] = Some(tag);
        Ok(Self::from_full_parts(
            self.hash,
            self.object_id,
            self.kind,
            self.title,
            self.title_binding,
            tags,
            self.tag_count + 1,
            self.revision,
        ))
    }

    /// Atomically replaces `from` with `to` while preserving the user's insertion order
    /// (deduplicating cleanly if `to` is already present, or attaching `to` if `from` was absent).
    pub fn with_replaced_tag(
        &self,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<Self, CatalogFault> {
        if from == to {
            return Ok(*self);
        }
        if !self.has_tag(from) {
            return self.with_tag(to);
        }
        if self.has_tag(to) {
            let (deduped, _) = self.without_tag(from);
            return Ok(deduped);
        }
        let mut tags = self.tags;
        for slot in tags[..self.tag_count].iter_mut() {
            if *slot == Some(from) {
                *slot = Some(to);
                break;
            }
        }
        Ok(Self::from_full_parts(
            self.hash,
            self.object_id,
            self.kind,
            self.title,
            self.title_binding,
            tags,
            self.tag_count,
            self.revision,
        ))
    }

    /// Returns `(updated_record, removed)` with `tag` detached when present.
    #[must_use]
    pub fn without_tag(&self, tag: ContentTag) -> (Self, bool) {
        let mut tags = [None; MAX_RECORD_TAGS];
        let mut count = 0usize;
        let mut removed = false;
        for existing in self.tags() {
            if existing == tag {
                removed = true;
                continue;
            }
            tags[count] = Some(existing);
            count += 1;
        }
        (
            Self::from_full_parts(
                self.hash,
                self.object_id,
                self.kind,
                self.title,
                self.title_binding,
                tags,
                count,
                self.revision,
            ),
            removed,
        )
    }

    /// Returns `true` when `tag` is attached to this record.
    #[must_use]
    pub fn has_tag(&self, tag: ContentTag) -> bool {
        self.tags().any(|existing| existing == tag)
    }

    /// Number of tags currently attached to this record.
    #[must_use]
    pub const fn tag_count(&self) -> usize {
        self.tag_count
    }

    /// Returns the `index`-th attached [`ContentTag`] in insertion order, if any.
    #[must_use]
    pub const fn tag_at(&self, index: usize) -> Option<ContentTag> {
        if index < self.tag_count {
            self.tags[index]
        } else {
            None
        }
    }

    /// Returns a new immutable [`ContentRecord`] at `revision`.
    #[must_use]
    pub const fn with_revision(&self, revision: u32) -> Self {
        Self::from_full_parts(
            self.hash,
            self.object_id,
            self.kind,
            self.title,
            self.title_binding,
            self.tags,
            self.tag_count,
            revision,
        )
    }

    /// Content-addressed SHA-256 root hash of the object.
    #[must_use]
    pub const fn hash(&self) -> ContentHash {
        self.hash
    }

    /// Optional stable logical [`ObjectId`] linking all revisions of this object.
    #[must_use]
    pub const fn object_id(&self) -> Option<ObjectId> {
        self.object_id
    }

    /// Semantic object category.
    #[must_use]
    pub const fn kind(&self) -> ContentKind {
        self.kind
    }

    /// Display title.
    #[must_use]
    pub const fn title(&self) -> &ContentTitle {
        &self.title
    }

    /// Whether the display title is content-derived or explicitly user-pinned.
    #[must_use]
    pub const fn title_binding(&self) -> TitleBinding {
        self.title_binding
    }

    /// Monotonic revision number.
    #[must_use]
    pub const fn revision(&self) -> u32 {
        self.revision
    }

    /// Iterates over attached discovery tags.
    pub fn tags(&self) -> impl Iterator<Item = ContentTag> + '_ {
        self.tags[..self.tag_count].iter().flatten().copied()
    }
}

/// Immutable filetype-agnostic query predicate over [`ContentCatalog`] records.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CatalogFilter {
    kind: Option<ContentKind>,
    tag: Option<ContentTag>,
}

impl CatalogFilter {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(kind: Option<ContentKind>, tag: Option<ContentTag>) -> Self {
        Self { kind, tag }
    }

    /// Secondary constructor matching all records regardless of kind or tag.
    #[must_use]
    pub const fn all() -> Self {
        Self::new(None, None)
    }

    /// Secondary constructor matching records of `kind`.
    #[must_use]
    pub const fn by_kind(kind: ContentKind) -> Self {
        Self::new(Some(kind), None)
    }

    /// Secondary constructor matching records carrying `tag` across all file types.
    #[must_use]
    pub const fn by_tag(tag: ContentTag) -> Self {
        Self::new(None, Some(tag))
    }

    /// Optional semantic [`ContentKind`] filter.
    #[must_use]
    pub const fn kind(self) -> Option<ContentKind> {
        self.kind
    }

    /// Optional [`ContentTag`] filter.
    #[must_use]
    pub const fn tag(self) -> Option<ContentTag> {
        self.tag
    }

    /// Returns a new immutable filter with `kind` updated.
    #[must_use]
    pub const fn with_kind(self, kind: Option<ContentKind>) -> Self {
        Self::new(kind, self.tag)
    }

    /// Returns a new immutable filter with `tag` updated.
    #[must_use]
    pub const fn with_tag(self, tag: Option<ContentTag>) -> Self {
        Self::new(self.kind, tag)
    }

    /// Returns `true` when `record` satisfies both optional predicates.
    #[must_use]
    pub fn matches(&self, record: &ContentRecord) -> bool {
        let kind_ok = self.kind.is_none_or(|k| record.kind() == k);
        let tag_ok = self.tag.is_none_or(|t| record.has_tag(t));
        kind_ok && tag_ok
    }
}

/// Deterministic, zero-heap local catalog mapping content hashes to searchable metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentCatalog<const MAX_RECORDS: usize = DEFAULT_MAX_CATALOG_RECORDS> {
    records: [Option<ContentRecord>; MAX_RECORDS],
    len: usize,
}

impl<const MAX_RECORDS: usize> ContentCatalog<MAX_RECORDS> {
    /// Code-free primary constructor from pre-validated records.
    #[must_use]
    pub const fn from_parts(records: [Option<ContentRecord>; MAX_RECORDS], len: usize) -> Self {
        Self { records, len }
    }

    /// Secondary constructor creating an empty catalog.
    #[must_use]
    pub const fn empty() -> Self {
        Self::from_parts([None; MAX_RECORDS], 0)
    }

    /// Number of indexed records.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when the catalog is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Iterates over indexed [`ContentRecord`]s in insertion order (supports `.rev()` for newest first).
    pub fn records(&self) -> impl DoubleEndedIterator<Item = &ContentRecord> {
        self.records[..self.len].iter().flatten()
    }

    /// Iterates over indexed [`ContentRecord`]s matching `filter`.
    pub fn records_matching(&self, filter: CatalogFilter) -> impl Iterator<Item = &ContentRecord> {
        self.records().filter(move |rec| filter.matches(rec))
    }

    /// Collects deduplicated, lexicographically sorted [`ContentTag`]s present across all records
    /// matching optional `kind` (`None` spans every file type).
    #[must_use]
    pub fn distinct_tags<const CAP: usize>(
        &self,
        kind: Option<ContentKind>,
    ) -> ([Option<ContentTag>; CAP], usize) {
        let mut out = [None; CAP];
        let mut len = 0usize;
        for rec in self.records_matching(CatalogFilter::new(kind, None)) {
            for tag in rec.tags() {
                if out[..len].iter().flatten().any(|&existing| existing == tag) {
                    continue;
                }
                if len >= CAP {
                    break;
                }
                let mut pos = len;
                while pos > 0 {
                    if let Some(prev) = out[pos - 1] {
                        if prev > tag {
                            out[pos] = Some(prev);
                            pos -= 1;
                            continue;
                        }
                    }
                    break;
                }
                out[pos] = Some(tag);
                len += 1;
            }
        }
        (out, len)
    }

    /// Looks up a record by [`ContentHash`].
    #[must_use]
    pub fn get(&self, hash: ContentHash) -> Option<&ContentRecord> {
        self.records().find(|r| r.hash() == hash)
    }

    /// Looks up a record by its stable logical [`ObjectId`].
    #[must_use]
    pub fn get_by_object_id(&self, object_id: ObjectId) -> Option<&ContentRecord> {
        self.records().find(|r| r.object_id() == Some(object_id))
    }

    /// Inserts or replaces a record by stable [`ObjectId`] (when present) or [`ContentHash`],
    /// returning an updated immutable catalog without colliding distinct objects that share bytes.
    pub fn with_record(&self, record: ContentRecord) -> Result<Self, CatalogFault> {
        let mut next = self.records;
        for slot in next[..self.len].iter_mut() {
            let same = match (slot.as_ref(), record.object_id()) {
                (Some(existing), Some(id)) => existing.object_id() == Some(id),
                (Some(existing), None) => {
                    existing.object_id().is_none() && existing.hash() == record.hash()
                }
                (None, _) => false,
            };
            if same {
                *slot = Some(record);
                return Ok(Self::from_parts(next, self.len));
            }
        }
        if self.len >= MAX_RECORDS {
            return Err(CatalogFault::CatalogFull);
        }
        next[self.len] = Some(record);
        Ok(Self::from_parts(next, self.len + 1))
    }

    /// Removes a record by [`ContentHash`], returning `(updated_catalog, existed)`.
    #[must_use]
    pub fn without_record(&self, hash: ContentHash) -> (Self, bool) {
        let mut next = [None; MAX_RECORDS];
        let mut count = 0usize;
        let mut removed = false;
        for existing in self.records() {
            if existing.hash() == hash {
                removed = true;
                continue;
            }
            next[count] = Some(*existing);
            count += 1;
        }
        (Self::from_parts(next, count), removed)
    }

    /// Exact encoded byte length of this catalog (`v3`).
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        let mut total = CATALOG_HEADER_LEN;
        for rec in self.records() {
            total += 32 + 8 + 1 + 1 + 1 + rec.title().as_str().len() + 1 + 4;
            for tag in rec.tags() {
                total += 1 + tag.as_str().len();
            }
        }
        total
    }

    /// Deterministically serializes this catalog (`v3`) into `out`.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, CatalogFault> {
        let required = self.encoded_len();
        if out.len() < required {
            return Err(CatalogFault::BufferTooSmall {
                required,
                provided: out.len(),
            });
        }
        out[0..8].copy_from_slice(&CATALOG_MAGIC);
        out[8..10].copy_from_slice(&CATALOG_FORMAT_VERSION.to_le_bytes());
        out[10..12].copy_from_slice(&(self.len as u16).to_le_bytes());

        let mut cursor = CATALOG_HEADER_LEN;
        for rec in self.records() {
            out[cursor..cursor + 32].copy_from_slice(rec.hash().as_bytes());
            cursor += 32;
            let raw_id = rec.object_id().map_or(0u64, ObjectId::raw);
            out[cursor..cursor + 8].copy_from_slice(&raw_id.to_le_bytes());
            cursor += 8;
            out[cursor] = rec.kind().to_tag();
            cursor += 1;
            out[cursor] = rec.title_binding().to_tag();
            cursor += 1;
            let title_bytes = rec.title().as_str().as_bytes();
            out[cursor] = title_bytes.len() as u8;
            cursor += 1;
            out[cursor..cursor + title_bytes.len()].copy_from_slice(title_bytes);
            cursor += title_bytes.len();
            out[cursor] = rec.tag_count as u8;
            cursor += 1;
            for tag in rec.tags() {
                let tb = tag.as_str().as_bytes();
                out[cursor] = tb.len() as u8;
                cursor += 1;
                out[cursor..cursor + tb.len()].copy_from_slice(tb);
                cursor += tb.len();
            }
            out[cursor..cursor + 4].copy_from_slice(&rec.revision().to_le_bytes());
            cursor += 4;
        }
        Ok(cursor)
    }

    /// Decodes a deterministically serialized [`ContentCatalog`] (`v1`, `v2`, or `v3`).
    pub fn decode(raw: &[u8]) -> Result<Self, CatalogFault> {
        if raw.len() < CATALOG_HEADER_LEN || raw[0..8] != CATALOG_MAGIC {
            return Err(CatalogFault::CorruptCatalog);
        }
        let version = u16::from_le_bytes([raw[8], raw[9]]);
        if !(1..=CATALOG_FORMAT_VERSION).contains(&version) {
            return Err(CatalogFault::CorruptCatalog);
        }
        let count = usize::from(u16::from_le_bytes([raw[10], raw[11]]));
        if count > MAX_RECORDS {
            return Err(CatalogFault::CatalogFull);
        }

        let mut catalog = Self::empty();
        let mut cursor = CATALOG_HEADER_LEN;
        let fixed_prefix = match version {
            1 => 34,
            2 => 42,
            _ => 43,
        };
        for _ in 0..count {
            if cursor + fixed_prefix > raw.len() {
                return Err(CatalogFault::CorruptCatalog);
            }
            let hash = ContentHash::from_slice(&raw[cursor..cursor + 32])
                .ok_or(CatalogFault::CorruptCatalog)?;
            cursor += 32;
            let object_id = if version >= 2 {
                let raw_id = u64::from_le_bytes([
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
                ObjectId::new(raw_id)
            } else {
                None
            };
            let kind = ContentKind::from_tag(raw[cursor]).ok_or(CatalogFault::CorruptCatalog)?;
            cursor += 1;
            let title_binding = if version >= 3 {
                let binding =
                    TitleBinding::from_tag(raw[cursor]).ok_or(CatalogFault::CorruptCatalog)?;
                cursor += 1;
                binding
            } else {
                TitleBinding::Derived
            };
            let title_len = usize::from(raw[cursor]);
            cursor += 1;
            if cursor + title_len + 1 > raw.len() {
                return Err(CatalogFault::CorruptCatalog);
            }
            let title_str = core::str::from_utf8(&raw[cursor..cursor + title_len])
                .map_err(|_| CatalogFault::CorruptCatalog)?;
            let title = ContentTitle::parse(title_str)?;
            cursor += title_len;

            let tag_count = usize::from(raw[cursor]);
            cursor += 1;
            if tag_count > MAX_RECORD_TAGS {
                return Err(CatalogFault::TooManyTags);
            }
            let mut rec = ContentRecord::new(hash, kind, title);
            if title_binding == TitleBinding::Pinned {
                rec = rec.with_pinned_title(title);
            }
            if let Some(id) = object_id {
                rec = rec.with_object_id(id);
            }
            for _ in 0..tag_count {
                if cursor >= raw.len() {
                    return Err(CatalogFault::CorruptCatalog);
                }
                let tlen = usize::from(raw[cursor]);
                cursor += 1;
                if cursor + tlen > raw.len() {
                    return Err(CatalogFault::CorruptCatalog);
                }
                let tstr = core::str::from_utf8(&raw[cursor..cursor + tlen])
                    .map_err(|_| CatalogFault::CorruptCatalog)?;
                rec = rec.with_tag(ContentTag::parse(tstr)?)?;
                cursor += tlen;
            }
            if cursor + 4 > raw.len() {
                return Err(CatalogFault::CorruptCatalog);
            }
            let rev = u32::from_le_bytes([
                raw[cursor],
                raw[cursor + 1],
                raw[cursor + 2],
                raw[cursor + 3],
            ]);
            cursor += 4;
            if catalog.get(hash).is_some() {
                return Err(CatalogFault::CorruptCatalog);
            }
            catalog = catalog.with_record(rec.with_revision(rev))?;
        }
        if cursor != raw.len() {
            return Err(CatalogFault::CorruptCatalog);
        }
        Ok(catalog)
    }
}

impl<const MAX_RECORDS: usize> Default for ContentCatalog<MAX_RECORDS> {
    fn default() -> Self {
        Self::empty()
    }
}

/// Polymorphic contract for persisting and querying a user's [`ContentCatalog`].
pub trait ContentIndex {
    /// Loads the current [`ContentCatalog`] snapshot.
    fn load(&mut self) -> Result<ContentCatalog, CatalogFault>;

    /// Inserts or updates a [`ContentRecord`].
    fn upsert(&mut self, record: ContentRecord) -> Result<(), CatalogFault>;

    /// Removes a record by [`ContentHash`], returning `true` if it existed.
    fn remove(&mut self, hash: ContentHash) -> Result<bool, CatalogFault>;
}

impl<I: ContentIndex + ?Sized> ContentIndex for &mut I {
    fn load(&mut self) -> Result<ContentCatalog, CatalogFault> {
        (**self).load()
    }

    fn upsert(&mut self, record: ContentRecord) -> Result<(), CatalogFault> {
        (**self).upsert(record)
    }

    fn remove(&mut self, hash: ContentHash) -> Result<bool, CatalogFault> {
        (**self).remove(hash)
    }
}

/// Small 3-method OS-wide contract mutating [`ContentTag`] metadata on any cataloged object
/// (`Note`, `Spreadsheet`, `Photo`, `Project`, `Document`) without altering object bytes.
pub trait ContentTagStore {
    /// Attaches `tag` to the cataloged object at `hash` (idempotent).
    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault>;

    /// Detaches `tag` from the cataloged object at `hash`, returning `true` if it was present.
    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault>;

    /// Atomically replaces `from` with `to` in insertion order on the cataloged object at `hash`.
    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault>;
}

impl<T: ContentTagStore + ?Sized> ContentTagStore for &mut T {
    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        (**self).add_tag(hash, tag)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        (**self).remove_tag(hash, tag)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        (**self).replace_tag(hash, from, to)
    }
}

/// Small 1-method OS-wide contract pinning a user-chosen [`ContentTitle`] on any cataloged
/// object (`Note`, `Spreadsheet`, `Photo`, `Project`, `Document`) without altering object bytes.
pub trait ContentTitleStore {
    /// Pins `title` as the explicit display title for the cataloged object at `hash`.
    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault>;
}

impl<T: ContentTitleStore + ?Sized> ContentTitleStore for &mut T {
    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        (**self).rename(hash, title)
    }
}

/// Filetype-agnostic [`ContentTagStore`] adapter operating over any [`ContentIndex`].
#[derive(Clone, Debug)]
pub struct IndexedTagStore<I> {
    index: I,
}

impl<I> IndexedTagStore<I> {
    /// Code-free primary constructor wrapping `index`.
    #[must_use]
    pub const fn new(index: I) -> Self {
        Self { index }
    }

    /// Borrows the wrapped [`ContentIndex`].
    #[must_use]
    pub const fn inner(&self) -> &I {
        &self.index
    }

    /// Mutably borrows the wrapped [`ContentIndex`].
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut I {
        &mut self.index
    }
}

impl<I: ContentIndex> ContentTagStore for IndexedTagStore<I> {
    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        let catalog = self.index.load()?;
        let rec = catalog.get(hash).ok_or(CatalogFault::NotFound)?;
        let updated = rec.with_tag(tag)?;
        self.index.upsert(updated)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        let catalog = self.index.load()?;
        let rec = catalog.get(hash).ok_or(CatalogFault::NotFound)?;
        let (updated, removed) = rec.without_tag(tag);
        if removed {
            self.index.upsert(updated)?;
        }
        Ok(removed)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        let catalog = self.index.load()?;
        let rec = catalog.get(hash).ok_or(CatalogFault::NotFound)?;
        let updated = rec.with_replaced_tag(from, to)?;
        self.index.upsert(updated)
    }
}

/// Filetype-agnostic [`ContentTitleStore`] adapter operating over any [`ContentIndex`].
#[derive(Clone, Debug)]
pub struct IndexedTitleStore<I> {
    index: I,
}

impl<I> IndexedTitleStore<I> {
    /// Code-free primary constructor wrapping `index`.
    #[must_use]
    pub const fn new(index: I) -> Self {
        Self { index }
    }

    /// Borrows the wrapped [`ContentIndex`].
    #[must_use]
    pub const fn inner(&self) -> &I {
        &self.index
    }

    /// Mutably borrows the wrapped [`ContentIndex`].
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut I {
        &mut self.index
    }
}

impl<I: ContentIndex> ContentTitleStore for IndexedTitleStore<I> {
    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        let catalog = self.index.load()?;
        let rec = catalog.get(hash).ok_or(CatalogFault::NotFound)?;
        let updated = rec.with_pinned_title(title);
        self.index.upsert(updated)
    }
}

/// [`ContentIndex`] persisted encrypted inside a user's `badger-storage` `data/` container.
pub struct RealmContentIndex<S> {
    storage: S,
    data_cap: DataCap,
    path: ScopedPath,
}

impl<S> RealmContentIndex<S> {
    /// Code-free primary constructor binding `storage`, a container [`DataCap`], and `path`.
    #[must_use]
    pub const fn with_path(storage: S, data_cap: DataCap, path: ScopedPath) -> Self {
        Self {
            storage,
            data_cap,
            path,
        }
    }

    /// Secondary constructor using [`DEFAULT_CATALOG_PATH`].
    pub fn new(storage: S, data_cap: DataCap) -> Result<Self, CatalogFault> {
        let path = ScopedPath::parse(DEFAULT_CATALOG_PATH)
            .map_err(|e| CatalogFault::Storage(StorageFault::Path(e)))?;
        Ok(Self::with_path(storage, data_cap, path))
    }

    /// Borrows the underlying [`Storage`].
    #[must_use]
    pub const fn storage(&self) -> &S {
        &self.storage
    }
}

impl<S: Storage> ContentIndex for RealmContentIndex<S> {
    fn load(&mut self) -> Result<ContentCatalog, CatalogFault> {
        let mut buf = [0u8; CATALOG_MAX_ENCODED_BYTES];
        match self
            .storage
            .read_data_entry(&self.data_cap, &self.path, &mut buf)
        {
            Ok(len) => ContentCatalog::decode(&buf[..len]),
            Err(StorageFault::Archive(ArchiveFault::EntryNotFound)) => Ok(ContentCatalog::empty()),
            Err(err) => Err(CatalogFault::Storage(err)),
        }
    }

    fn upsert(&mut self, record: ContentRecord) -> Result<(), CatalogFault> {
        let current = self.load()?;
        let updated = current.with_record(record)?;
        let mut buf = [0u8; CATALOG_MAX_ENCODED_BYTES];
        let len = updated.encode(&mut buf)?;
        self.storage
            .write_data_entry(&self.data_cap, &self.path, &buf[..len])?;
        Ok(())
    }

    fn remove(&mut self, hash: ContentHash) -> Result<bool, CatalogFault> {
        let current = self.load()?;
        let (updated, existed) = current.without_record(hash);
        if !existed {
            return Ok(false);
        }
        let mut buf = [0u8; CATALOG_MAX_ENCODED_BYTES];
        let len = updated.encode(&mut buf)?;
        self.storage
            .write_data_entry(&self.data_cap, &self.path, &buf[..len])?;
        Ok(true)
    }
}

/// Non-generic crash-safe catalog page object backed by any `badger-store` [`ObjectStore`],
/// compiled once inside `badger-storage` (`opt-level = 2`) so callers keep minimal stack frames.
struct StoreCatalogPage<'a> {
    store: &'a mut dyn ObjectStore,
    root: RootId,
}

impl<'a> StoreCatalogPage<'a> {
    const fn new(store: &'a mut dyn ObjectStore, root: RootId) -> Self {
        Self { store, root }
    }

    #[inline(never)]
    fn load(&mut self) -> Result<ContentCatalog, CatalogFault> {
        match self.store.resolve_root(self.root) {
            Some(hash) => {
                let mut raw = [0u8; CATALOG_MAX_ENCODED_BYTES];
                let len = self
                    .store
                    .read_object(hash, &mut raw)
                    .map_err(|err| CatalogFault::Storage(StorageFault::Store(err)))?;
                ContentCatalog::decode(&raw[..len])
            }
            None => Ok(ContentCatalog::empty()),
        }
    }

    #[inline(never)]
    fn save(&mut self, catalog: &ContentCatalog) -> Result<(), CatalogFault> {
        let mut encoded = [0u8; CATALOG_MAX_ENCODED_BYTES];
        let len = catalog.encode(&mut encoded)?;
        if self.store.stats().writable_free_blocks() <= 12 {
            let _ = self.store.collect_garbage();
        }
        let write = self.commit_bytes(&encoded[..len]);
        if let Err(err) = write {
            self.store.discard_batch();
            return Err(CatalogFault::Storage(StorageFault::Store(err)));
        }
        Ok(())
    }

    fn commit_bytes(&mut self, bytes: &[u8]) -> Result<(), StoreFault> {
        let hash = self.store.put_object(bytes)?;
        self.store.set_root(self.root, hash)?;
        let _ = self.store.commit()?;
        Ok(())
    }
}

/// Crash-safe [`ContentIndex`] persisted directly under a `badger-store` [`RootId`] with atomic
/// A/B superblock commits (composable with [`CachedContentIndex`], [`ReadOnlyContentIndex`], and
/// [`AuditedContentIndex`]).
pub struct StoreContentIndex<S> {
    store: S,
    root: RootId,
}

impl<S> StoreContentIndex<S> {
    /// Code-free primary constructor binding `store` and `root`.
    #[must_use]
    pub const fn new(store: S, root: RootId) -> Self {
        Self { store, root }
    }
}

impl<S: ObjectStore> ContentIndex for StoreContentIndex<S> {
    fn load(&mut self) -> Result<ContentCatalog, CatalogFault> {
        StoreCatalogPage::new(&mut self.store, self.root).load()
    }

    fn upsert(&mut self, record: ContentRecord) -> Result<(), CatalogFault> {
        let mut page = StoreCatalogPage::new(&mut self.store, self.root);
        let updated = page.load()?.with_record(record)?;
        page.save(&updated)
    }

    fn remove(&mut self, hash: ContentHash) -> Result<bool, CatalogFault> {
        let mut page = StoreCatalogPage::new(&mut self.store, self.root);
        let (updated, existed) = page.load()?.without_record(hash);
        if !existed {
            return Ok(false);
        }
        page.save(&updated)?;
        Ok(true)
    }
}

/// Deterministic in-memory fake [`ContentIndex`] for tests.
pub struct FakeContentIndex {
    catalog: ContentCatalog,
}

impl FakeContentIndex {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            catalog: ContentCatalog::empty(),
        }
    }
}

impl Default for FakeContentIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl ContentIndex for FakeContentIndex {
    fn load(&mut self) -> Result<ContentCatalog, CatalogFault> {
        Ok(self.catalog.clone())
    }

    fn upsert(&mut self, record: ContentRecord) -> Result<(), CatalogFault> {
        self.catalog = self.catalog.with_record(record)?;
        Ok(())
    }

    fn remove(&mut self, hash: ContentHash) -> Result<bool, CatalogFault> {
        let (next, existed) = self.catalog.without_record(hash);
        self.catalog = next;
        Ok(existed)
    }
}

/// Decorator caching [`ContentCatalog`] reads/writes in RAM to avoid repeated AEAD decrypts.
pub struct CachedContentIndex<I> {
    inner: I,
    cached: Option<ContentCatalog>,
    loads: u64,
    cache_hits: u64,
}

impl<I> CachedContentIndex<I> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: I) -> Self {
        Self {
            inner,
            cached: None,
            loads: 0,
            cache_hits: 0,
        }
    }

    /// Borrows the wrapped index.
    #[must_use]
    pub const fn inner(&self) -> &I {
        &self.inner
    }

    /// Total backend loads triggered.
    #[must_use]
    pub const fn loads(&self) -> u64 {
        self.loads
    }

    /// Total cache hits served from RAM.
    #[must_use]
    pub const fn cache_hits(&self) -> u64 {
        self.cache_hits
    }
}

impl<I: ContentIndex> ContentIndex for CachedContentIndex<I> {
    fn load(&mut self) -> Result<ContentCatalog, CatalogFault> {
        if let Some(ref cat) = self.cached {
            self.cache_hits += 1;
            return Ok(cat.clone());
        }
        self.loads += 1;
        let cat = self.inner.load()?;
        self.cached = Some(cat.clone());
        Ok(cat)
    }

    fn upsert(&mut self, record: ContentRecord) -> Result<(), CatalogFault> {
        self.inner.upsert(record)?;
        let current = match self.cached.take() {
            Some(c) => c,
            None => self.inner.load()?,
        };
        self.cached = Some(current.with_record(record)?);
        Ok(())
    }

    fn remove(&mut self, hash: ContentHash) -> Result<bool, CatalogFault> {
        let existed = self.inner.remove(hash)?;
        if let Some(cat) = self.cached.take() {
            let (next, _) = cat.without_record(hash);
            self.cached = Some(next);
        }
        Ok(existed)
    }
}

/// Decorator enforcing read-only access on any [`ContentIndex`].
pub struct ReadOnlyContentIndex<I> {
    inner: I,
}

impl<I> ReadOnlyContentIndex<I> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: I) -> Self {
        Self { inner }
    }

    /// Borrows the wrapped index.
    #[must_use]
    pub const fn inner(&self) -> &I {
        &self.inner
    }
}

impl<I: ContentIndex> ContentIndex for ReadOnlyContentIndex<I> {
    fn load(&mut self) -> Result<ContentCatalog, CatalogFault> {
        self.inner.load()
    }

    fn upsert(&mut self, _record: ContentRecord) -> Result<(), CatalogFault> {
        Err(CatalogFault::ReadOnly)
    }

    fn remove(&mut self, _hash: ContentHash) -> Result<bool, CatalogFault> {
        Err(CatalogFault::ReadOnly)
    }
}

/// Immutable audit event emitted by [`AuditedContentIndex`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogAuditEvent {
    /// Loaded the content catalog.
    Load(usize),
    /// Indexed or updated a content record.
    Upsert(ContentHash),
    /// Removed a content record.
    Remove(ContentHash, bool),
}

/// Ring log specialization for [`CatalogAuditEvent`].
pub type RingCatalogLog<const CAP: usize = DEFAULT_CATALOG_AUDIT_CAP> =
    RingAuditLog<CatalogAuditEvent, CAP>;

/// Decorator auditing [`ContentIndex`] operations into an [`AuditSink<CatalogAuditEvent>`].
pub struct AuditedContentIndex<I, L> {
    inner: I,
    log: L,
}

impl<I, L> AuditedContentIndex<I, L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: I, log: L) -> Self {
        Self { inner, log }
    }

    /// Borrows the wrapped index.
    #[must_use]
    pub const fn inner(&self) -> &I {
        &self.inner
    }

    /// Borrows the audit log.
    #[must_use]
    pub const fn log(&self) -> &L {
        &self.log
    }
}

impl<I: ContentIndex, L: AuditSink<CatalogAuditEvent>> ContentIndex for AuditedContentIndex<I, L> {
    fn load(&mut self) -> Result<ContentCatalog, CatalogFault> {
        let cat = self.inner.load()?;
        self.log.record(CatalogAuditEvent::Load(cat.len()));
        Ok(cat)
    }

    fn upsert(&mut self, record: ContentRecord) -> Result<(), CatalogFault> {
        self.inner.upsert(record)?;
        self.log.record(CatalogAuditEvent::Upsert(record.hash()));
        Ok(())
    }

    fn remove(&mut self, hash: ContentHash) -> Result<bool, CatalogFault> {
        let existed = self.inner.remove(hash)?;
        self.log.record(CatalogAuditEvent::Remove(hash, existed));
        Ok(existed)
    }
}

#[cfg(test)]
mod tests {
    use badger_store::{FakeRamDisk, LogStore};

    use super::*;
    use crate::container::ContainerArchive;
    use crate::crypto::{ChaCha20Poly1305, RealmKey};
    use crate::path::{AppId, RealmId};
    use crate::quota::QuotaLimit;
    use crate::service::RealmStorage;

    #[test]
    fn content_catalog_persists_encrypted_in_realm_and_vanishes_on_crypto_shred() {
        let disk = FakeRamDisk::<128>::new();
        let store = LogStore::<_, 128, 32, 16, 4>::format(disk, 8).unwrap();
        let (mut storage, owner) = RealmStorage::<_, _, 4, 8, 8, 8, 1024, 1600>::bootstrap(
            store,
            ChaCha20Poly1305::new(),
            77,
        );
        let realm = RealmId::new(1).unwrap();
        let app = AppId::new(11).unwrap();
        storage
            .create_realm(&owner, realm, QuotaLimit::new(4096, 32))
            .unwrap();
        let rcap = storage
            .unlock_realm(realm, RealmKey::from_bytes([0x42; 32]).unwrap())
            .unwrap();
        let mut bundle = ContainerArchive::<8, 1024>::new();
        bundle
            .put(ScopedPath::parse("bin/app.elf").unwrap(), b"ELF")
            .unwrap();
        let receipt = storage
            .install_package(&rcap, app, 1, &bundle, QuotaLimit::new(2048, 16))
            .unwrap();

        let rec = ContentRecord::new(
            ContentHash::of(b"steuer-sheet"),
            ContentKind::Spreadsheet,
            ContentTitle::parse("Steuer 2026").unwrap(),
        )
        .with_tag(ContentTag::parse("Finanzen").unwrap())
        .unwrap()
        .with_tag(ContentTag::parse("2026").unwrap())
        .unwrap();

        {
            let realm_idx = RealmContentIndex::new(&mut storage, receipt.data_cap()).unwrap();
            let cached = CachedContentIndex::new(realm_idx);
            let mut audited = AuditedContentIndex::new(cached, RingCatalogLog::<8>::new());

            audited.upsert(rec).unwrap();
            let loaded = audited.load().unwrap();
            assert_eq!(loaded.len(), 1);
            assert_eq!(
                loaded.get(rec.hash()).unwrap().title().as_str(),
                "Steuer 2026"
            );
            assert_eq!(audited.inner().cache_hits(), 1);
            assert_eq!(audited.log().total(), 2);
        }

        storage.crypto_shred_realm(rcap).unwrap();
        let mut ro_check = RealmContentIndex::new(&mut storage, receipt.data_cap()).unwrap();
        assert!(ro_check.load().is_err());
    }

    #[test]
    fn readonly_content_index_decorator_blocks_mutations() {
        let mut fk = FakeContentIndex::new();
        let rec = ContentRecord::new(
            ContentHash::of(b"note"),
            ContentKind::Note,
            ContentTitle::parse("Einkaufsliste").unwrap(),
        );
        fk.upsert(rec).unwrap();

        let mut ro = ReadOnlyContentIndex::new(fk);
        assert_eq!(ro.load().unwrap().len(), 1);
        assert_eq!(ro.upsert(rec), Err(CatalogFault::ReadOnly));
        assert_eq!(ro.remove(rec.hash()), Err(CatalogFault::ReadOnly));
    }

    #[test]
    fn normalized_tags_and_filetype_agnostic_tag_store_filter_all_kinds() {
        assert_eq!(
            ContentTag::parse_normalized("#Bücher").unwrap().as_str(),
            "buecher"
        );
        assert_eq!(
            ContentTag::parse_normalized("  Straße_2026 ")
                .unwrap()
                .as_str(),
            "strasse_2026"
        );
        assert_eq!(
            ContentTag::parse_normalized("#with space"),
            Err(CatalogFault::InvalidTag)
        );

        let mut idx = FakeContentIndex::new();
        let note = ContentRecord::new(
            ContentHash::of(b"note-bytes"),
            ContentKind::Note,
            ContentTitle::parse("Rezept").unwrap(),
        );
        let sheet = ContentRecord::new(
            ContentHash::of(b"sheet-bytes"),
            ContentKind::Spreadsheet,
            ContentTitle::parse("Budget").unwrap(),
        );
        let photo = ContentRecord::new(
            ContentHash::of(b"photo-bytes"),
            ContentKind::Photo,
            ContentTitle::parse("Urlaub").unwrap(),
        );
        idx.upsert(note).unwrap();
        idx.upsert(sheet).unwrap();
        idx.upsert(photo).unwrap();

        let privat = ContentTag::parse("privat").unwrap();
        let arbeit = ContentTag::parse("arbeit").unwrap();
        let mut store = IndexedTagStore::new(&mut idx);
        store.add_tag(note.hash(), privat).unwrap();
        store.add_tag(photo.hash(), privat).unwrap();
        store.add_tag(sheet.hash(), arbeit).unwrap();
        assert_eq!(
            store.add_tag(ContentHash::of(b"missing"), privat),
            Err(CatalogFault::NotFound)
        );

        let catalog = idx.load().unwrap();
        // Cross-filetype filter by tag #privat returns both Note and Photo without touching bytes.
        let privat_count = catalog
            .records_matching(CatalogFilter::by_tag(privat))
            .count();
        assert_eq!(privat_count, 2);
        // Combined filter (Photo + #privat) returns only Photo.
        let photo_privat = catalog
            .records_matching(CatalogFilter::new(Some(ContentKind::Photo), Some(privat)))
            .count();
        assert_eq!(photo_privat, 1);

        let (tags, len) = catalog.distinct_tags::<8>(None);
        assert_eq!(len, 2);
        assert_eq!(tags[0], Some(arbeit));
        assert_eq!(tags[1], Some(privat));

        // Remove tag cleanly without modifying hash or title.
        let mut store = IndexedTagStore::new(&mut idx);
        assert!(store.remove_tag(photo.hash(), privat).unwrap());
        assert!(!store.remove_tag(photo.hash(), privat).unwrap());
        let after = idx.load().unwrap();
        assert!(!after.get(photo.hash()).unwrap().has_tag(privat));
        assert_eq!(
            after
                .records_matching(CatalogFilter::by_tag(privat))
                .count(),
            1
        );
    }

    #[test]
    fn replace_tag_preserves_insertion_order_and_pinned_title_round_trips() {
        let mut idx = FakeContentIndex::new();
        let hash = ContentHash::of(b"trip-notes");
        let rec = ContentRecord::new(
            hash,
            ContentKind::Note,
            ContentTitle::parse("Draft").unwrap(),
        );
        idx.upsert(rec).unwrap();

        let urlaub = ContentTag::parse("urlaub").unwrap();
        let arbeit = ContentTag::parse("arbeit").unwrap();
        let berlin = ContentTag::parse("berlin").unwrap();
        let buero = ContentTag::parse("buero").unwrap();

        let mut tag_store = IndexedTagStore::new(&mut idx);
        tag_store.add_tag(hash, urlaub).unwrap();
        tag_store.add_tag(hash, arbeit).unwrap();
        tag_store.add_tag(hash, berlin).unwrap();
        // Replace #arbeit -> #buero in place: insertion order stays [#urlaub, #buero, #berlin].
        tag_store.replace_tag(hash, arbeit, buero).unwrap();
        let loaded = idx.load().unwrap();
        let saved = loaded.get(hash).unwrap();
        assert_eq!(saved.tag_count(), 3);
        assert_eq!(saved.tag_at(0), Some(urlaub));
        assert_eq!(saved.tag_at(1), Some(buero));
        assert_eq!(saved.tag_at(2), Some(berlin));

        // Replacing #buero with already-present #berlin deduplicates cleanly.
        let mut tag_store = IndexedTagStore::new(&mut idx);
        tag_store.replace_tag(hash, buero, berlin).unwrap();
        let loaded = idx.load().unwrap();
        let saved = loaded.get(hash).unwrap();
        assert_eq!(saved.tag_count(), 2);
        assert_eq!(saved.tag_at(0), Some(urlaub));
        assert_eq!(saved.tag_at(1), Some(berlin));

        // Explicit rename pins the title and round-trips through binary v3 encoding.
        let mut title_store = IndexedTitleStore::new(&mut idx);
        let pinned = ContentTitle::parse("Berlin Reise").unwrap();
        title_store.rename(hash, pinned).unwrap();

        let catalog = idx.load().unwrap();
        let mut encoded = [0u8; CATALOG_MAX_ENCODED_BYTES];
        let len = catalog.encode(&mut encoded).unwrap();
        let decoded: ContentCatalog = ContentCatalog::decode(&encoded[..len]).unwrap();
        let round_tripped = decoded.get(hash).unwrap();
        assert_eq!(round_tripped.title().as_str(), "Berlin Reise");
        assert_eq!(round_tripped.title_binding(), TitleBinding::Pinned);
    }
}
