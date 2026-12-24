//! ADR-002 content-addressed & project-portal storage adapters for [`badger-text`](crate) in
//! Elegant Objects style:
//! - Immutable value objects: [`NoteTitle`], [`NoteTarget`], [`SavedNote`], [`SaveStatus`],
//!   [`DocumentAuditEvent`].
//! - Small polymorphic contracts: [`DocumentStore`], [`NoteArchive`], and [`DocumentAuditLog`].
//! - Concrete adapters & fakes: [`VaultNoteStore`] (folder-free notes in [`ContentVault`]),
//!   [`PortalFileStore`] (Git-compatible project files via [`ProjectTreePortal`]),
//!   [`VersionedNoteArchive`] (multi-note [`VersionedObjects`] + [`ContentIndex`] catalog),
//!   [`FakeDocumentStore`], [`FakeNoteArchive`], [`RingDocumentLog`].
//! - Composable decorators: [`CommittedVault`], [`IndexedNoteStore`], [`ReadOnlyDocumentStore`],
//!   [`MaxBytesDocumentStore`], [`AuditedDocumentStore`], [`ReadOnlyNoteArchive`],
//!   [`MaxBytesNoteArchive`], [`AuditedNoteArchive`].

use badger_storage::{
    CatalogFault, ContentCatalog, ContentHash, ContentIndex, ContentKind, ContentRecord,
    ContentTag, ContentTagStore, ContentTitle, ContentTitleStore, ContentVault, DeviceFault,
    EntryKind, FakeContentIndex, FakeVersionedObjects, GcReport, ObjectId, PathTree, ProjectFault,
    ProjectTreePortal, RetainedVersionStore, ScopedPath, StorageFault, StoreFault, TitleBinding,
    TreeFault, VersionFault, VersionHistory, VersionKind, VersionedObjects, MAX_CONTENT_TITLE_LEN,
};

use crate::buffer::{TextBuffer, TextFault, DEFAULT_DOC_BYTES};
use crate::mode::{DocumentKind, EditorStrings};

/// Default capacity of [`RingDocumentLog`].
pub const DEFAULT_DOC_AUDIT_CAP: usize = 16;

/// Default maximum non-head rolling [`VersionKind::AutoSave`] snapshots retained per note
/// alongside user-pinned [`VersionKind::Checkpoint`] milestones (`2`).
pub const DEFAULT_NOTE_AUTOSAVE_RETENTION: usize = 2;

/// Typed failure produced by [`DocumentStore`] / [`NoteArchive`] implementations and decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentStoreFault {
    /// Underlying [`ContentVault`] returned a tree/blob error.
    Vault(TreeFault),
    /// Underlying [`ProjectTreePortal`] returned a portal/capability error.
    Portal(ProjectFault),
    /// Underlying [`ContentIndex`] returned a catalog error.
    Catalog(CatalogFault),
    /// Underlying [`VersionedObjects`] returned a versioning error.
    Version(VersionFault),
    /// Stored bytes were not valid UTF-8.
    InvalidUtf8,
    /// Document exceeded [`TextBuffer`] capacity.
    Buffer(TextFault),
    /// Save was rejected by [`ReadOnlyDocumentStore`] or [`ReadOnlyNoteArchive`].
    ReadOnly,
    /// Save exceeded the byte budget enforced by [`MaxBytesDocumentStore`] or
    /// [`MaxBytesNoteArchive`].
    LimitExceeded { bytes: usize, limit: usize },
}

/// Flat domain classification of a [`DocumentStoreFault`] so UI chrome and compositor error
/// notices never dissect deeply nested storage/version/device fault variants (`G4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentFaultKind {
    /// Save rejected because the target store is read-only.
    ReadOnly,
    /// Document exceeded configured byte capacity.
    TooLarge,
    /// Persistent log store has no writable blocks left.
    StorageFull,
    /// Document catalog or version registry reached its object limit.
    RegistryFull,
    /// Block device did not complete write or flush within its wait budget.
    DiskTimeout,
    /// Block device reported a hardware I/O or power-loss fault.
    IoError,
    /// Any other storage, portal, or encoding failure.
    Other,
}

impl DocumentStoreFault {
    const fn classify_store(fault: StoreFault) -> DocumentFaultKind {
        match fault {
            StoreFault::ReserveExhausted => DocumentFaultKind::StorageFull,
            other => match other.device_fault() {
                Some(DeviceFault::Timeout) => DocumentFaultKind::DiskTimeout,
                Some(DeviceFault::ReadOnly) => DocumentFaultKind::ReadOnly,
                Some(
                    DeviceFault::IoError
                    | DeviceFault::PowerLoss
                    | DeviceFault::OutOfBounds { .. }
                    | DeviceFault::CacheFull,
                ) => DocumentFaultKind::IoError,
                None => DocumentFaultKind::Other,
            },
        }
    }

    /// Projects this nested fault onto its flat [`DocumentFaultKind`] (`G4`).
    #[must_use]
    pub const fn kind(self) -> DocumentFaultKind {
        match self {
            Self::ReadOnly
            | Self::Version(VersionFault::ReadOnly)
            | Self::Catalog(CatalogFault::ReadOnly) => DocumentFaultKind::ReadOnly,
            Self::LimitExceeded { .. } | Self::Version(VersionFault::LimitExceeded { .. }) => {
                DocumentFaultKind::TooLarge
            }
            Self::Version(VersionFault::RegistryFull)
            | Self::Catalog(CatalogFault::CatalogFull) => DocumentFaultKind::RegistryFull,
            Self::Version(VersionFault::Store(store))
            | Self::Catalog(CatalogFault::Storage(StorageFault::Store(store))) => {
                Self::classify_store(store)
            }
            _ => DocumentFaultKind::Other,
        }
    }
}

impl From<VersionFault> for DocumentStoreFault {
    fn from(fault: VersionFault) -> Self {
        match fault {
            VersionFault::ReadOnly => Self::ReadOnly,
            VersionFault::LimitExceeded { bytes, limit } => Self::LimitExceeded { bytes, limit },
            other => Self::Version(other),
        }
    }
}

/// Small polymorphic contract loading and saving one UTF-8 document without ambient authority.
pub trait DocumentStore {
    /// Loads the verified UTF-8 document bytes into `out`, returning the byte length written.
    fn load_bytes(&mut self, out: &mut [u8]) -> Result<usize, DocumentStoreFault>;

    /// Loads the UTF-8 document into a bounded [`TextBuffer`].
    fn load<const CAP: usize>(&mut self) -> Result<TextBuffer<CAP>, DocumentStoreFault>
    where
        Self: Sized,
    {
        let mut raw = [0u8; CAP];
        let len = self.load_bytes(&mut raw)?;
        let text =
            core::str::from_utf8(&raw[..len]).map_err(|_| DocumentStoreFault::InvalidUtf8)?;
        TextBuffer::parse(text).map_err(DocumentStoreFault::Buffer)
    }

    /// Saves `text` and returns the resulting content-addressed [`ContentHash`].
    fn save(&mut self, text: &str) -> Result<ContentHash, DocumentStoreFault>;

    /// Structural [`DocumentKind`] (`Prose` or `Code`) associated with this store target.
    fn doc_kind(&self) -> DocumentKind;
}

impl<S: DocumentStore + ?Sized> DocumentStore for &mut S {
    fn load_bytes(&mut self, out: &mut [u8]) -> Result<usize, DocumentStoreFault> {
        (**self).load_bytes(out)
    }

    fn save(&mut self, text: &str) -> Result<ContentHash, DocumentStoreFault> {
        (**self).save(text)
    }

    fn doc_kind(&self) -> DocumentKind {
        (**self).doc_kind()
    }
}

/// Concrete [`DocumentStore`] for folder-free prose notes backed by any [`ContentVault`]
/// (ADR-002 content-addressed blobs with automatic root pinning).
#[derive(Clone, Debug)]
pub struct VaultNoteStore<V> {
    vault: V,
    current_hash: Option<ContentHash>,
}

impl<V> VaultNoteStore<V> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(vault: V, current_hash: Option<ContentHash>) -> Self {
        Self {
            vault,
            current_hash,
        }
    }

    /// Most recently saved or loaded [`ContentHash`].
    #[must_use]
    pub const fn current_hash(&self) -> Option<ContentHash> {
        self.current_hash
    }

    /// Borrowed access to the underlying vault.
    #[must_use]
    pub const fn vault(&self) -> &V {
        &self.vault
    }
}

impl<V: ContentVault> DocumentStore for VaultNoteStore<V> {
    fn load_bytes(&mut self, out: &mut [u8]) -> Result<usize, DocumentStoreFault> {
        let Some(hash) = self.current_hash else {
            return Ok(0);
        };
        let len = self
            .vault
            .get_blob(hash, out)
            .map_err(DocumentStoreFault::Vault)?;
        core::str::from_utf8(&out[..len]).map_err(|_| DocumentStoreFault::InvalidUtf8)?;
        Ok(len)
    }

    fn save(&mut self, text: &str) -> Result<ContentHash, DocumentStoreFault> {
        let next = self
            .vault
            .put_blob(text.as_bytes())
            .map_err(DocumentStoreFault::Vault)?;
        self.vault.pin(next).map_err(DocumentStoreFault::Vault)?;
        if let Some(prev) = self.current_hash {
            if prev != next {
                let _ = self.vault.unpin(prev);
            }
        }
        self.current_hash = Some(next);
        Ok(next)
    }

    fn doc_kind(&self) -> DocumentKind {
        DocumentKind::Prose
    }
}

/// Concrete [`DocumentStore`] for Git-compatible project files backed by a capability-scoped
/// [`ProjectTreePortal`] and a validated [`ScopedPath`].
#[derive(Clone, Debug)]
pub struct PortalFileStore<P> {
    portal: P,
    path: ScopedPath,
}

impl<P> PortalFileStore<P> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(portal: P, path: ScopedPath) -> Self {
        Self { portal, path }
    }

    /// Target [`ScopedPath`] inside the project portal.
    #[must_use]
    pub const fn path(&self) -> &ScopedPath {
        &self.path
    }

    /// Borrowed access to the underlying portal.
    #[must_use]
    pub const fn portal(&self) -> &P {
        &self.portal
    }
}

impl<P: ProjectTreePortal> DocumentStore for PortalFileStore<P> {
    fn load_bytes(&mut self, out: &mut [u8]) -> Result<usize, DocumentStoreFault> {
        let len = self
            .portal
            .read_file(&self.path, out)
            .map_err(DocumentStoreFault::Portal)?;
        core::str::from_utf8(&out[..len]).map_err(|_| DocumentStoreFault::InvalidUtf8)?;
        Ok(len)
    }

    fn save(&mut self, text: &str) -> Result<ContentHash, DocumentStoreFault> {
        self.portal
            .write_file(&self.path, EntryKind::Blob, text.as_bytes())
            .map_err(DocumentStoreFault::Portal)
    }

    fn doc_kind(&self) -> DocumentKind {
        classify_path(self.path.as_str())
    }
}

/// Deterministic zero-heap fake [`DocumentStore`] for unit tests (Elegant Objects style).
#[derive(Clone, Debug)]
pub struct FakeDocumentStore<const CAP: usize = DEFAULT_DOC_BYTES> {
    buffer: TextBuffer<CAP>,
    doc_kind: DocumentKind,
    hash: ContentHash,
}

impl<const CAP: usize> FakeDocumentStore<CAP> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(buffer: TextBuffer<CAP>, doc_kind: DocumentKind, hash: ContentHash) -> Self {
        Self {
            buffer,
            doc_kind,
            hash,
        }
    }

    /// Currently stored UTF-8 text.
    #[must_use]
    pub fn saved_text(&self) -> &str {
        self.buffer.as_str()
    }
}

impl<const CAP: usize> DocumentStore for FakeDocumentStore<CAP> {
    fn load_bytes(&mut self, out: &mut [u8]) -> Result<usize, DocumentStoreFault> {
        let bytes = self.buffer.as_str().as_bytes();
        if bytes.len() > out.len() {
            return Err(DocumentStoreFault::Buffer(TextFault::CapacityExceeded));
        }
        out[..bytes.len()].copy_from_slice(bytes);
        Ok(bytes.len())
    }

    fn save(&mut self, text: &str) -> Result<ContentHash, DocumentStoreFault> {
        self.buffer = TextBuffer::parse(text).map_err(DocumentStoreFault::Buffer)?;
        Ok(self.hash)
    }

    fn doc_kind(&self) -> DocumentKind {
        self.doc_kind
    }
}

/// Decorator rejecting every [`DocumentStore::save`] call with [`DocumentStoreFault::ReadOnly`].
#[derive(Clone, Debug)]
pub struct ReadOnlyDocumentStore<S> {
    origin: S,
}

impl<S> ReadOnlyDocumentStore<S> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self { origin }
    }
}

impl<S: DocumentStore> DocumentStore for ReadOnlyDocumentStore<S> {
    fn load_bytes(&mut self, out: &mut [u8]) -> Result<usize, DocumentStoreFault> {
        self.origin.load_bytes(out)
    }

    fn save(&mut self, _text: &str) -> Result<ContentHash, DocumentStoreFault> {
        Err(DocumentStoreFault::ReadOnly)
    }

    fn doc_kind(&self) -> DocumentKind {
        self.origin.doc_kind()
    }
}

/// Decorator bounding the maximum UTF-8 byte length permitted on [`DocumentStore::save`].
#[derive(Clone, Debug)]
pub struct MaxBytesDocumentStore<S> {
    origin: S,
    max_bytes: usize,
}

impl<S> MaxBytesDocumentStore<S> {
    /// Code-free primary constructor wrapping `origin` with a fixed `max_bytes` ceiling.
    #[must_use]
    pub const fn new(origin: S, max_bytes: usize) -> Self {
        Self { origin, max_bytes }
    }
}

impl<S: DocumentStore> DocumentStore for MaxBytesDocumentStore<S> {
    fn load_bytes(&mut self, out: &mut [u8]) -> Result<usize, DocumentStoreFault> {
        self.origin.load_bytes(out)
    }

    fn save(&mut self, text: &str) -> Result<ContentHash, DocumentStoreFault> {
        if text.len() > self.max_bytes {
            return Err(DocumentStoreFault::LimitExceeded {
                bytes: text.len(),
                limit: self.max_bytes,
            });
        }
        self.origin.save(text)
    }

    fn doc_kind(&self) -> DocumentKind {
        self.origin.doc_kind()
    }
}

/// Kind of storage operation recorded by [`AuditedDocumentStore`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentAuditOp {
    Load,
    Save,
}

/// Immutable audit record emitted by [`AuditedDocumentStore`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentAuditEvent {
    op: DocumentAuditOp,
    bytes: usize,
    ok: bool,
}

impl DocumentAuditEvent {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(op: DocumentAuditOp, bytes: usize, ok: bool) -> Self {
        Self { op, bytes, ok }
    }

    /// Operation performed.
    #[must_use]
    pub const fn op(self) -> DocumentAuditOp {
        self.op
    }

    /// Payload size in UTF-8 bytes.
    #[must_use]
    pub const fn bytes(self) -> usize {
        self.bytes
    }

    /// Whether the operation succeeded.
    #[must_use]
    pub const fn ok(self) -> bool {
        self.ok
    }
}

/// Small polymorphic sink recording [`DocumentStore`] operations.
pub trait DocumentAuditLog {
    /// Records one [`DocumentAuditEvent`].
    fn record(&mut self, event: DocumentAuditEvent);
}

/// Bounded zero-heap ring log implementing [`DocumentAuditLog`].
#[derive(Clone, Debug)]
pub struct RingDocumentLog<const CAP: usize = DEFAULT_DOC_AUDIT_CAP> {
    slots: [Option<DocumentAuditEvent>; CAP],
    head: usize,
    len: usize,
}

impl<const CAP: usize> Default for RingDocumentLog<CAP> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<const CAP: usize> RingDocumentLog<CAP> {
    /// Code-free primary constructor.
    #[must_use]
    const fn new(slots: [Option<DocumentAuditEvent>; CAP], head: usize, len: usize) -> Self {
        Self { slots, head, len }
    }

    /// Secondary constructor creating an empty log.
    #[must_use]
    pub const fn empty() -> Self {
        Self::new([None; CAP], 0, 0)
    }

    /// Number of recorded events.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no events have been recorded.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Fetches the `index`-th oldest recorded event.
    #[must_use]
    pub const fn get(&self, index: usize) -> Option<DocumentAuditEvent> {
        if index >= self.len || CAP == 0 {
            return None;
        }
        let start = if self.len == CAP { self.head } else { 0 };
        self.slots[(start + index) % CAP]
    }
}

impl<const CAP: usize> DocumentAuditLog for RingDocumentLog<CAP> {
    fn record(&mut self, event: DocumentAuditEvent) {
        if CAP == 0 {
            return;
        }
        self.slots[self.head] = Some(event);
        self.head = (self.head + 1) % CAP;
        if self.len < CAP {
            self.len += 1;
        }
    }
}

/// Decorator auditing every [`DocumentStore::load`] and [`DocumentStore::save`] call into a
/// [`DocumentAuditLog`].
#[derive(Clone, Debug)]
pub struct AuditedDocumentStore<S, L> {
    origin: S,
    log: L,
}

impl<S, L> AuditedDocumentStore<S, L> {
    /// Code-free primary constructor wrapping `origin` and `log`.
    #[must_use]
    pub const fn new(origin: S, log: L) -> Self {
        Self { origin, log }
    }

    /// Borrowed access to the audit log.
    #[must_use]
    pub const fn log(&self) -> &L {
        &self.log
    }
}

impl<S: DocumentStore, L: DocumentAuditLog> DocumentStore for AuditedDocumentStore<S, L> {
    fn load_bytes(&mut self, out: &mut [u8]) -> Result<usize, DocumentStoreFault> {
        match self.origin.load_bytes(out) {
            Ok(len) => {
                self.log
                    .record(DocumentAuditEvent::new(DocumentAuditOp::Load, len, true));
                Ok(len)
            }
            Err(fault) => {
                self.log
                    .record(DocumentAuditEvent::new(DocumentAuditOp::Load, 0, false));
                Err(fault)
            }
        }
    }

    fn save(&mut self, text: &str) -> Result<ContentHash, DocumentStoreFault> {
        match self.origin.save(text) {
            Ok(hash) => {
                self.log.record(DocumentAuditEvent::new(
                    DocumentAuditOp::Save,
                    text.len(),
                    true,
                ));
                Ok(hash)
            }
            Err(fault) => {
                self.log.record(DocumentAuditEvent::new(
                    DocumentAuditOp::Save,
                    text.len(),
                    false,
                ));
                Err(fault)
            }
        }
    }

    fn doc_kind(&self) -> DocumentKind {
        self.origin.doc_kind()
    }
}

fn classify_path(path: &str) -> DocumentKind {
    if path.ends_with(".md") || path.ends_with(".txt") || path.ends_with(".markdown") {
        DocumentKind::Prose
    } else {
        DocumentKind::Code
    }
}

/// Immutable value object deriving a validated [`ContentTitle`] (`1..=32` UTF-8 bytes, no control
/// characters) from the first non-empty line of a note, stripping leading Markdown heading/list
/// prefixes and falling back to a default title when the note is blank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteTitle {
    title: ContentTitle,
}

impl NoteTitle {
    /// Code-free primary constructor from an already-validated [`ContentTitle`].
    #[must_use]
    pub const fn new(title: ContentTitle) -> Self {
        Self { title }
    }

    /// Secondary constructor extracting a clean [`ContentTitle`] from `text`, falling back to
    /// `fallback` (or `"Note"`) when `text` has no printable title line.
    #[must_use]
    pub fn from_text(text: &str, fallback: &str) -> Self {
        let candidate = text
            .lines()
            .map(Self::strip_markdown_prefix)
            .find(|line| !line.is_empty())
            .unwrap_or(fallback);
        let title = Self::parse_sanitized(candidate)
            .or_else(|| Self::parse_sanitized(fallback))
            .unwrap_or_else(|| ContentTitle::parse("Note").expect("static fallback title valid"));
        Self::new(title)
    }

    /// Validated [`ContentTitle`] value.
    #[must_use]
    pub const fn title(self) -> ContentTitle {
        self.title
    }

    /// Title text slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.title.as_str()
    }

    /// Builds a `ContentKind::Note` [`ContentRecord`] at `hash` and `revision` without wasting a
    /// user tag slot on the redundant `"note"` kind label.
    #[must_use]
    pub const fn to_catalog_record(self, hash: ContentHash, revision: u32) -> ContentRecord {
        ContentRecord::new(hash, ContentKind::Note, self.title).with_revision(revision)
    }

    fn strip_markdown_prefix(line: &str) -> &str {
        let trimmed = line.trim();
        let after_hashes = trimmed.trim_start_matches('#').trim_start();
        after_hashes
            .strip_prefix("- ")
            .or_else(|| after_hashes.strip_prefix("* "))
            .unwrap_or(after_hashes)
            .trim()
    }

    fn parse_sanitized(raw: &str) -> Option<ContentTitle> {
        let mut buf = [0u8; MAX_CONTENT_TITLE_LEN];
        let mut len = 0usize;
        for ch in raw.trim().chars() {
            if ch.is_control() {
                continue;
            }
            let need = ch.len_utf8();
            if len + need > MAX_CONTENT_TITLE_LEN {
                break;
            }
            ch.encode_utf8(&mut buf[len..len + need]);
            len += need;
        }
        let slice = core::str::from_utf8(&buf[..len]).ok()?.trim();
        ContentTitle::parse(slice).ok()
    }
}

/// Immutable receipt returned when a note is persisted or restored through [`NoteArchive`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedNote {
    object_id: ObjectId,
    hash: ContentHash,
    title: ContentTitle,
    revision: u32,
    kind: VersionKind,
}

impl SavedNote {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        object_id: ObjectId,
        hash: ContentHash,
        title: ContentTitle,
        revision: u32,
        kind: VersionKind,
    ) -> Self {
        Self {
            object_id,
            hash,
            title,
            revision,
            kind,
        }
    }

    /// Stable logical [`ObjectId`] preserved across all versions of this note.
    #[must_use]
    pub const fn object_id(self) -> ObjectId {
        self.object_id
    }

    /// Content-addressed SHA-256 hash of the persisted UTF-8 blob.
    #[must_use]
    pub const fn hash(self) -> ContentHash {
        self.hash
    }

    /// Cataloged display title derived from the saved note.
    #[must_use]
    pub const fn title(self) -> ContentTitle {
        self.title
    }

    /// Monotonic save revision number (`1`, `2`, …).
    #[must_use]
    pub const fn revision(self) -> u32 {
        self.revision
    }

    /// Durability class of this version ([`VersionKind::AutoSave`] or [`VersionKind::Checkpoint`]).
    #[must_use]
    pub const fn kind(self) -> VersionKind {
        self.kind
    }
}

/// Immutable persistence status of an open editor document rendered by [`crate::SavedHudUi`] and
/// [`crate::SaveHints`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveStatus {
    /// Document has never been saved or was edited since its last save.
    Unsaved,
    /// Document matches the explicitly persisted blob at `hash` and `revision`.
    Saved { hash: ContentHash, revision: u32 },
    /// Most recent explicit save attempt failed with `fault`.
    Failed(DocumentStoreFault),
}

impl SaveStatus {
    /// Returns `true` whenever the document has unsaved edits or a failed save attempt.
    #[must_use]
    pub const fn is_unsaved(self) -> bool {
        !matches!(self, Self::Saved { .. })
    }

    /// Localized concise status badge for the card header (`"saved"` / `"gespeichert"`,
    /// `"unsaved"` / `"ungespeichert"`, or localized failure label).
    #[must_use]
    pub const fn label_in(self, strings: EditorStrings) -> &'static str {
        match self {
            Self::Unsaved => strings.status_unsaved(),
            Self::Saved { .. } => strings.status_saved(),
            Self::Failed(fault) => match fault.kind() {
                DocumentFaultKind::ReadOnly => strings.status_read_only(),
                DocumentFaultKind::TooLarge => strings.status_too_large(),
                DocumentFaultKind::StorageFull => strings.status_storage_full(),
                DocumentFaultKind::RegistryFull => strings.status_catalog_full(),
                DocumentFaultKind::DiskTimeout => strings.status_disk_timeout(),
                DocumentFaultKind::IoError => strings.status_io_error(),
                DocumentFaultKind::Other => strings.status_save_error(),
            },
        }
    }

    /// Localized failure message for the bottom status bar (`None` unless [`Self::Failed`]).
    #[must_use]
    pub const fn failure_label_in(self, strings: EditorStrings) -> Option<&'static str> {
        match self {
            Self::Failed(_) => Some(self.label_in(strings)),
            Self::Unsaved | Self::Saved { .. } => None,
        }
    }
}

/// [`ContentVault`] decorator atomically committing the underlying vault whenever a root hash is
/// pinned (separating crash-safe commit policy from [`VaultNoteStore`]).
#[derive(Clone, Debug)]
pub struct CommittedVault<V> {
    origin: V,
}

impl<V> CommittedVault<V> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: V) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`ContentVault`].
    #[must_use]
    pub const fn inner(&self) -> &V {
        &self.origin
    }

    /// Mutably borrows the wrapped [`ContentVault`].
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut V {
        &mut self.origin
    }
}

impl<V: ContentVault> ContentVault for CommittedVault<V> {
    fn put_blob(&mut self, data: &[u8]) -> Result<ContentHash, TreeFault> {
        self.origin.put_blob(data)
    }

    fn get_blob(&mut self, hash: ContentHash, out: &mut [u8]) -> Result<usize, TreeFault> {
        self.origin.get_blob(hash, out)
    }

    fn put_tree(&mut self, tree: &PathTree) -> Result<ContentHash, TreeFault> {
        self.origin.put_tree(tree)
    }

    fn get_tree(&mut self, hash: ContentHash) -> Result<PathTree, TreeFault> {
        self.origin.get_tree(hash)
    }

    fn pin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        self.origin.pin(hash)?;
        self.origin.commit()
    }

    fn unpin(&mut self, hash: ContentHash) -> Result<(), TreeFault> {
        self.origin.unpin(hash)
    }

    fn writable_free_blocks(&self) -> u64 {
        self.origin.writable_free_blocks()
    }

    fn collect_garbage(&mut self) -> Result<GcReport, TreeFault> {
        self.origin.collect_garbage()
    }

    fn commit(&mut self) -> Result<(), TreeFault> {
        self.origin.commit()
    }
}

/// [`DocumentStore`] decorator automatically indexing every saved note in a [`ContentIndex`]
/// (ADR-002 folder-free Intent Search discovery) and replacing prior hash entries in place.
#[derive(Clone, Debug)]
pub struct IndexedNoteStore<'a, S, I> {
    origin: S,
    index: I,
    last_hash: Option<ContentHash>,
    revision: u32,
    fallback_title: &'a str,
}

impl<'a, S, I> IndexedNoteStore<'a, S, I> {
    /// Code-free primary constructor wrapping `origin`, `index`, and localized `fallback_title`.
    #[must_use]
    pub const fn from_parts(
        origin: S,
        index: I,
        last_hash: Option<ContentHash>,
        revision: u32,
        fallback_title: &'a str,
    ) -> Self {
        Self {
            origin,
            index,
            last_hash,
            revision,
            fallback_title,
        }
    }

    /// Secondary constructor for a new note with no prior saved hash.
    #[must_use]
    pub const fn new(origin: S, index: I, fallback_title: &'a str) -> Self {
        Self::from_parts(origin, index, None, 0, fallback_title)
    }

    /// Most recently indexed [`ContentHash`].
    #[must_use]
    pub const fn last_hash(&self) -> Option<ContentHash> {
        self.last_hash
    }

    /// Current revision count.
    #[must_use]
    pub const fn revision(&self) -> u32 {
        self.revision
    }

    /// Borrows the underlying [`ContentIndex`].
    #[must_use]
    pub const fn index(&self) -> &I {
        &self.index
    }
}

impl<S: DocumentStore, I: ContentIndex> DocumentStore for IndexedNoteStore<'_, S, I> {
    fn load_bytes(&mut self, out: &mut [u8]) -> Result<usize, DocumentStoreFault> {
        self.origin.load_bytes(out)
    }

    fn save(&mut self, text: &str) -> Result<ContentHash, DocumentStoreFault> {
        let hash = self.origin.save(text)?;
        let title = NoteTitle::from_text(text, self.fallback_title).title();
        let next_rev = self.revision.saturating_add(1);
        let record = ContentRecord::new(hash, ContentKind::Note, title).with_revision(next_rev);
        if let Some(prev) = self.last_hash {
            if prev != hash {
                let _ = self.index.remove(prev);
            }
        }
        self.index
            .upsert(record)
            .map_err(DocumentStoreFault::Catalog)?;
        self.last_hash = Some(hash);
        self.revision = next_rev;
        Ok(hash)
    }

    fn doc_kind(&self) -> DocumentKind {
        self.origin.doc_kind()
    }
}

/// Immutable save target passed to [`NoteArchive::save_note`] (eliminating nullable
/// `Option<ObjectId>` mode-switching arguments).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteTarget {
    /// Allocate a brand-new logical note with a fresh [`ObjectId`].
    New,
    /// Append a new version to an existing logical note identified by [`ObjectId`].
    Existing(ObjectId),
}

/// Immutable UTF-8 byte slice validated into a bounded [`TextBuffer`].
#[derive(Clone, Copy)]
struct Utf8NoteBytes<'a> {
    raw: &'a [u8],
}

impl<'a> Utf8NoteBytes<'a> {
    const fn new(raw: &'a [u8]) -> Self {
        Self { raw }
    }

    fn parse_buffer<const CAP: usize>(self) -> Result<TextBuffer<CAP>, DocumentStoreFault> {
        let text = core::str::from_utf8(self.raw).map_err(|_| DocumentStoreFault::InvalidUtf8)?;
        TextBuffer::parse(text).map_err(DocumentStoreFault::Buffer)
    }
}

/// Small polymorphic contract persisting, time-traveling, and reopening folder-free UTF-8 notes
/// backed by OS-wide [`VersionedObjects`] alongside a live [`ContentCatalog`] for Intent Search.
pub trait NoteArchive {
    /// Saves `text` for `target` ([`NoteTarget::New`] or [`NoteTarget::Existing`]), recording a
    /// rolling [`VersionKind::AutoSave`] or pinned [`VersionKind::Checkpoint`] at `timestamp_ms`.
    fn save_note(
        &mut self,
        target: NoteTarget,
        kind: VersionKind,
        timestamp_ms: u64,
        fallback_title: &str,
        text: &str,
    ) -> Result<SavedNote, DocumentStoreFault>;

    /// Non-destructively restores the previous distinct version of `object_id` as a new head
    /// revision at `timestamp_ms`, updating the discovery catalog and returning [`SavedNote`].
    fn restore_previous(
        &mut self,
        object_id: ObjectId,
        timestamp_ms: u64,
        fallback_title: &str,
    ) -> Result<SavedNote, DocumentStoreFault>;

    /// Loads a previously saved UTF-8 note's verified bytes by its [`ContentHash`] into `out`.
    fn load_note_bytes(
        &mut self,
        hash: ContentHash,
        out: &mut [u8],
    ) -> Result<usize, DocumentStoreFault>;

    /// Loads a previously saved UTF-8 note by its [`ContentHash`] into a [`TextBuffer`].
    fn load_note<const CAP: usize>(
        &mut self,
        hash: ContentHash,
    ) -> Result<TextBuffer<CAP>, DocumentStoreFault>
    where
        Self: Sized,
    {
        let mut raw = [0u8; CAP];
        let len = self.load_note_bytes(hash, &mut raw)?;
        Utf8NoteBytes::new(&raw[..len]).parse_buffer()
    }

    /// Resolves the stable [`ObjectId`] whose current head matches `hash`, if any.
    fn object_id_for(&self, hash: ContentHash) -> Option<ObjectId>;

    /// Returns the retained [`VersionHistory`] for `object_id`.
    fn history(&self, object_id: ObjectId) -> VersionHistory;

    /// Snapshot of all indexed notes for `ContentSearchLookup`.
    fn catalog(&self) -> &ContentCatalog;
}

impl<A: NoteArchive + ?Sized> NoteArchive for &mut A {
    fn save_note(
        &mut self,
        target: NoteTarget,
        kind: VersionKind,
        timestamp_ms: u64,
        fallback_title: &str,
        text: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        (**self).save_note(target, kind, timestamp_ms, fallback_title, text)
    }

    fn restore_previous(
        &mut self,
        object_id: ObjectId,
        timestamp_ms: u64,
        fallback_title: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        (**self).restore_previous(object_id, timestamp_ms, fallback_title)
    }

    fn load_note_bytes(
        &mut self,
        hash: ContentHash,
        out: &mut [u8],
    ) -> Result<usize, DocumentStoreFault> {
        (**self).load_note_bytes(hash, out)
    }

    fn object_id_for(&self, hash: ContentHash) -> Option<ObjectId> {
        (**self).object_id_for(hash)
    }

    fn history(&self, object_id: ObjectId) -> VersionHistory {
        (**self).history(object_id)
    }

    fn catalog(&self) -> &ContentCatalog {
        (**self).catalog()
    }
}

/// Concrete [`NoteArchive`] composing any OS-wide [`VersionedObjects`] decorator stack with any
/// [`ContentIndex`] (such as `CachedContentIndex<StoreContentIndex<...>>` or `FakeContentIndex`),
/// keeping a synchronized [`ContentCatalog`] snapshot for zero-I/O Intent Search.
pub struct VersionedNoteArchive<V, I> {
    objects: V,
    index: I,
    catalog: ContentCatalog,
}

impl<V, I> VersionedNoteArchive<V, I> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(objects: V, index: I, catalog: ContentCatalog) -> Self {
        Self {
            objects,
            index,
            catalog,
        }
    }

    /// Secondary constructor initializing with an empty catalog snapshot.
    #[must_use]
    pub const fn new(objects: V, index: I) -> Self {
        Self::from_parts(objects, index, ContentCatalog::empty())
    }

    /// Borrows the underlying [`VersionedObjects`].
    #[must_use]
    pub const fn objects(&self) -> &V {
        &self.objects
    }
}

impl<V, I: ContentIndex> VersionedNoteArchive<V, I> {
    /// Secondary constructor hydrating the initial [`ContentCatalog`] snapshot from `index` so
    /// persisted notes are immediately discoverable after a cold reboot.
    pub fn open(objects: V, mut index: I) -> Result<Self, DocumentStoreFault> {
        let catalog = index.load().map_err(DocumentStoreFault::Catalog)?;
        Ok(Self::from_parts(objects, index, catalog))
    }
}

impl<V: VersionedObjects, I: ContentIndex> VersionedNoteArchive<V, I> {
    fn sync_index(
        &mut self,
        object_id: ObjectId,
        prev_head: Option<ContentHash>,
        hash: ContentHash,
        note_title: NoteTitle,
        revision: u32,
    ) -> Result<ContentTitle, DocumentStoreFault> {
        let existing_record = self
            .catalog
            .get_by_object_id(object_id)
            .or_else(|| prev_head.and_then(|prev| self.catalog.get(prev)))
            .or_else(|| self.catalog.get(hash))
            .copied();
        let (effective_title, binding) = match existing_record {
            Some(prev_rec) if prev_rec.title_binding() == TitleBinding::Pinned => {
                (*prev_rec.title(), TitleBinding::Pinned)
            }
            _ => (note_title.title(), TitleBinding::Derived),
        };
        let already_current = existing_record.is_some_and(|rec| {
            rec.object_id() == Some(object_id)
                && rec.hash() == hash
                && *rec.title() == effective_title
                && rec.title_binding() == binding
                && rec.revision() == revision
        });
        if already_current {
            return Ok(effective_title);
        }
        // Clean up legacy v1 hash-only record if it lacked an `ObjectId`.
        if let Some(prev) = prev_head {
            if prev != hash
                && self
                    .catalog
                    .get(prev)
                    .is_some_and(|rec| rec.object_id().is_none())
            {
                let _ = self.index.remove(prev);
            }
        }
        let mut record = NoteTitle::new(effective_title)
            .to_catalog_record(hash, revision)
            .with_object_id(object_id);
        if binding == TitleBinding::Pinned {
            record = record.with_pinned_title(effective_title);
        }
        if let Some(prev_rec) = existing_record {
            for tag in prev_rec.tags() {
                if let Ok(tagged) = record.with_tag(tag) {
                    record = tagged;
                }
            }
        }
        self.index
            .upsert(record)
            .map_err(DocumentStoreFault::Catalog)?;
        self.catalog = self.index.load().map_err(DocumentStoreFault::Catalog)?;
        Ok(effective_title)
    }
}

impl<V: VersionedObjects, I: ContentIndex> NoteArchive for VersionedNoteArchive<V, I> {
    #[inline(never)]
    fn save_note(
        &mut self,
        target: NoteTarget,
        kind: VersionKind,
        timestamp_ms: u64,
        fallback_title: &str,
        text: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        let id = match target {
            NoteTarget::New => self.objects.allocate_id()?,
            NoteTarget::Existing(existing) => existing,
        };
        let prev_head = self.objects.history(id).head().map(|v| v.hash());
        let version = self
            .objects
            .commit(id, text.as_bytes(), kind, timestamp_ms)?;
        let note_title = NoteTitle::from_text(text, fallback_title);
        let title = self.sync_index(
            id,
            prev_head,
            version.hash(),
            note_title,
            version.revision(),
        )?;
        Ok(SavedNote::new(
            id,
            version.hash(),
            title,
            version.revision(),
            version.kind(),
        ))
    }

    #[inline(never)]
    fn restore_previous(
        &mut self,
        object_id: ObjectId,
        timestamp_ms: u64,
        fallback_title: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        let hist = self.objects.history(object_id);
        let prev_head = hist.head().map(|v| v.hash());
        let target = hist
            .previous_distinct()
            .ok_or(VersionFault::NoPreviousVersion)?;
        let restored = self.objects.restore(
            object_id,
            target.hash(),
            VersionKind::Checkpoint,
            timestamp_ms,
        )?;
        let buf = self.load_note::<DEFAULT_DOC_BYTES>(restored.hash())?;
        let note_title = NoteTitle::from_text(buf.as_str(), fallback_title);
        let title = self.sync_index(
            object_id,
            prev_head,
            restored.hash(),
            note_title,
            restored.revision(),
        )?;
        Ok(SavedNote::new(
            object_id,
            restored.hash(),
            title,
            restored.revision(),
            restored.kind(),
        ))
    }

    #[inline(never)]
    fn load_note_bytes(
        &mut self,
        hash: ContentHash,
        out: &mut [u8],
    ) -> Result<usize, DocumentStoreFault> {
        let len = self.objects.load(hash, out)?;
        core::str::from_utf8(&out[..len]).map_err(|_| DocumentStoreFault::InvalidUtf8)?;
        Ok(len)
    }

    fn object_id_for(&self, hash: ContentHash) -> Option<ObjectId> {
        self.objects.find_by_head(hash)
    }

    fn history(&self, object_id: ObjectId) -> VersionHistory {
        self.objects.history(object_id)
    }

    fn catalog(&self) -> &ContentCatalog {
        &self.catalog
    }
}

impl<V, I: ContentIndex> ContentTagStore for VersionedNoteArchive<V, I> {
    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        let rec = self.catalog.get(hash).ok_or(CatalogFault::NotFound)?;
        let updated = rec.with_tag(tag)?;
        self.index.upsert(updated)?;
        self.catalog = self.index.load()?;
        Ok(())
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        let rec = self.catalog.get(hash).ok_or(CatalogFault::NotFound)?;
        let (updated, removed) = rec.without_tag(tag);
        if removed {
            self.index.upsert(updated)?;
            self.catalog = self.index.load()?;
        }
        Ok(removed)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        let rec = self.catalog.get(hash).ok_or(CatalogFault::NotFound)?;
        let updated = rec.with_replaced_tag(from, to)?;
        self.index.upsert(updated)?;
        self.catalog = self.index.load()?;
        Ok(())
    }
}

impl<V, I: ContentIndex> ContentTitleStore for VersionedNoteArchive<V, I> {
    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        let rec = self.catalog.get(hash).ok_or(CatalogFault::NotFound)?;
        let updated = rec.with_pinned_title(title);
        self.index.upsert(updated)?;
        self.catalog = self.index.load()?;
        Ok(())
    }
}

/// Deterministic zero-heap fake [`NoteArchive`] composing [`RetainedVersionStore`] over
/// [`FakeVersionedObjects`] + [`FakeContentIndex`] for isolated unit tests.
pub struct FakeNoteArchive<const CAP: usize = 16, const OBJ_BYTES: usize = DEFAULT_DOC_BYTES> {
    inner: VersionedNoteArchive<
        RetainedVersionStore<FakeVersionedObjects<CAP, OBJ_BYTES>>,
        FakeContentIndex,
    >,
}

impl<const CAP: usize, const OBJ_BYTES: usize> FakeNoteArchive<CAP, OBJ_BYTES> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: VersionedNoteArchive::new(
                RetainedVersionStore::new(
                    FakeVersionedObjects::new(),
                    DEFAULT_NOTE_AUTOSAVE_RETENTION,
                ),
                FakeContentIndex::new(),
            ),
        }
    }
}

impl<const CAP: usize, const OBJ_BYTES: usize> Default for FakeNoteArchive<CAP, OBJ_BYTES> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize, const OBJ_BYTES: usize> NoteArchive for FakeNoteArchive<CAP, OBJ_BYTES> {
    fn save_note(
        &mut self,
        target: NoteTarget,
        kind: VersionKind,
        timestamp_ms: u64,
        fallback_title: &str,
        text: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        self.inner
            .save_note(target, kind, timestamp_ms, fallback_title, text)
    }

    fn restore_previous(
        &mut self,
        object_id: ObjectId,
        timestamp_ms: u64,
        fallback_title: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        self.inner
            .restore_previous(object_id, timestamp_ms, fallback_title)
    }

    fn load_note_bytes(
        &mut self,
        hash: ContentHash,
        out: &mut [u8],
    ) -> Result<usize, DocumentStoreFault> {
        self.inner.load_note_bytes(hash, out)
    }

    fn object_id_for(&self, hash: ContentHash) -> Option<ObjectId> {
        self.inner.object_id_for(hash)
    }

    fn history(&self, object_id: ObjectId) -> VersionHistory {
        self.inner.history(object_id)
    }

    fn catalog(&self) -> &ContentCatalog {
        self.inner.catalog()
    }
}

impl<const CAP: usize, const OBJ_BYTES: usize> ContentTagStore for FakeNoteArchive<CAP, OBJ_BYTES> {
    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        self.inner.add_tag(hash, tag)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        self.inner.remove_tag(hash, tag)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.inner.replace_tag(hash, from, to)
    }
}

impl<const CAP: usize, const OBJ_BYTES: usize> ContentTitleStore
    for FakeNoteArchive<CAP, OBJ_BYTES>
{
    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        self.inner.rename(hash, title)
    }
}

/// [`NoteArchive`] decorator rejecting every mutating call with [`DocumentStoreFault::ReadOnly`]
/// while still permitting loads, history inspection, and catalog discovery.
#[derive(Clone, Debug)]
pub struct ReadOnlyNoteArchive<A> {
    origin: A,
}

impl<A> ReadOnlyNoteArchive<A> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: A) -> Self {
        Self { origin }
    }
}

impl<A: NoteArchive> NoteArchive for ReadOnlyNoteArchive<A> {
    fn save_note(
        &mut self,
        _target: NoteTarget,
        _kind: VersionKind,
        _timestamp_ms: u64,
        _fallback_title: &str,
        _text: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        Err(DocumentStoreFault::ReadOnly)
    }

    fn restore_previous(
        &mut self,
        _object_id: ObjectId,
        _timestamp_ms: u64,
        _fallback_title: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        Err(DocumentStoreFault::ReadOnly)
    }

    fn load_note_bytes(
        &mut self,
        hash: ContentHash,
        out: &mut [u8],
    ) -> Result<usize, DocumentStoreFault> {
        self.origin.load_note_bytes(hash, out)
    }

    fn object_id_for(&self, hash: ContentHash) -> Option<ObjectId> {
        self.origin.object_id_for(hash)
    }

    fn history(&self, object_id: ObjectId) -> VersionHistory {
        self.origin.history(object_id)
    }

    fn catalog(&self) -> &ContentCatalog {
        self.origin.catalog()
    }
}

impl<A: ContentTagStore> ContentTagStore for ReadOnlyNoteArchive<A> {
    fn add_tag(&mut self, _hash: ContentHash, _tag: ContentTag) -> Result<(), CatalogFault> {
        Err(CatalogFault::ReadOnly)
    }

    fn remove_tag(&mut self, _hash: ContentHash, _tag: ContentTag) -> Result<bool, CatalogFault> {
        Err(CatalogFault::ReadOnly)
    }

    fn replace_tag(
        &mut self,
        _hash: ContentHash,
        _from: ContentTag,
        _to: ContentTag,
    ) -> Result<(), CatalogFault> {
        Err(CatalogFault::ReadOnly)
    }
}

impl<A: ContentTitleStore> ContentTitleStore for ReadOnlyNoteArchive<A> {
    fn rename(&mut self, _hash: ContentHash, _title: ContentTitle) -> Result<(), CatalogFault> {
        Err(CatalogFault::ReadOnly)
    }
}

/// [`NoteArchive`] decorator enforcing a strict UTF-8 byte ceiling on [`NoteArchive::save_note`].
#[derive(Clone, Debug)]
pub struct MaxBytesNoteArchive<A> {
    origin: A,
    max_bytes: usize,
}

impl<A> MaxBytesNoteArchive<A> {
    /// Code-free primary constructor wrapping `origin` with a fixed `max_bytes` limit.
    #[must_use]
    pub const fn new(origin: A, max_bytes: usize) -> Self {
        Self { origin, max_bytes }
    }

    /// Borrows the wrapped [`NoteArchive`].
    #[must_use]
    pub const fn inner(&self) -> &A {
        &self.origin
    }
}

impl<A: NoteArchive> NoteArchive for MaxBytesNoteArchive<A> {
    fn save_note(
        &mut self,
        target: NoteTarget,
        kind: VersionKind,
        timestamp_ms: u64,
        fallback_title: &str,
        text: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        if text.len() > self.max_bytes {
            return Err(DocumentStoreFault::LimitExceeded {
                bytes: text.len(),
                limit: self.max_bytes,
            });
        }
        self.origin
            .save_note(target, kind, timestamp_ms, fallback_title, text)
    }

    fn restore_previous(
        &mut self,
        object_id: ObjectId,
        timestamp_ms: u64,
        fallback_title: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        self.origin
            .restore_previous(object_id, timestamp_ms, fallback_title)
    }

    fn load_note_bytes(
        &mut self,
        hash: ContentHash,
        out: &mut [u8],
    ) -> Result<usize, DocumentStoreFault> {
        self.origin.load_note_bytes(hash, out)
    }

    fn object_id_for(&self, hash: ContentHash) -> Option<ObjectId> {
        self.origin.object_id_for(hash)
    }

    fn history(&self, object_id: ObjectId) -> VersionHistory {
        self.origin.history(object_id)
    }

    fn catalog(&self) -> &ContentCatalog {
        self.origin.catalog()
    }
}

impl<A: ContentTagStore> ContentTagStore for MaxBytesNoteArchive<A> {
    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        self.origin.add_tag(hash, tag)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        self.origin.remove_tag(hash, tag)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.origin.replace_tag(hash, from, to)
    }
}

impl<A: ContentTitleStore> ContentTitleStore for MaxBytesNoteArchive<A> {
    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        self.origin.rename(hash, title)
    }
}

/// [`NoteArchive`] decorator auditing every [`NoteArchive::save_note`],
/// [`NoteArchive::restore_previous`], and [`NoteArchive::load_note`] call into a
/// [`DocumentAuditLog`].
#[derive(Clone, Debug)]
pub struct AuditedNoteArchive<A, L> {
    origin: A,
    log: L,
}

impl<A, L> AuditedNoteArchive<A, L> {
    /// Code-free primary constructor wrapping `origin` and `log`.
    #[must_use]
    pub const fn new(origin: A, log: L) -> Self {
        Self { origin, log }
    }

    /// Borrows the wrapped [`NoteArchive`].
    #[must_use]
    pub const fn inner(&self) -> &A {
        &self.origin
    }

    /// Borrows the underlying [`DocumentAuditLog`].
    #[must_use]
    pub const fn log(&self) -> &L {
        &self.log
    }
}

impl<A: NoteArchive, L: DocumentAuditLog> NoteArchive for AuditedNoteArchive<A, L> {
    fn save_note(
        &mut self,
        target: NoteTarget,
        kind: VersionKind,
        timestamp_ms: u64,
        fallback_title: &str,
        text: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        match self
            .origin
            .save_note(target, kind, timestamp_ms, fallback_title, text)
        {
            Ok(saved) => {
                self.log.record(DocumentAuditEvent::new(
                    DocumentAuditOp::Save,
                    text.len(),
                    true,
                ));
                Ok(saved)
            }
            Err(fault) => {
                self.log.record(DocumentAuditEvent::new(
                    DocumentAuditOp::Save,
                    text.len(),
                    false,
                ));
                Err(fault)
            }
        }
    }

    fn restore_previous(
        &mut self,
        object_id: ObjectId,
        timestamp_ms: u64,
        fallback_title: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        match self
            .origin
            .restore_previous(object_id, timestamp_ms, fallback_title)
        {
            Ok(saved) => {
                self.log
                    .record(DocumentAuditEvent::new(DocumentAuditOp::Save, 0, true));
                Ok(saved)
            }
            Err(fault) => {
                self.log
                    .record(DocumentAuditEvent::new(DocumentAuditOp::Save, 0, false));
                Err(fault)
            }
        }
    }

    fn load_note_bytes(
        &mut self,
        hash: ContentHash,
        out: &mut [u8],
    ) -> Result<usize, DocumentStoreFault> {
        match self.origin.load_note_bytes(hash, out) {
            Ok(len) => {
                self.log
                    .record(DocumentAuditEvent::new(DocumentAuditOp::Load, len, true));
                Ok(len)
            }
            Err(fault) => {
                self.log
                    .record(DocumentAuditEvent::new(DocumentAuditOp::Load, 0, false));
                Err(fault)
            }
        }
    }

    fn object_id_for(&self, hash: ContentHash) -> Option<ObjectId> {
        self.origin.object_id_for(hash)
    }

    fn history(&self, object_id: ObjectId) -> VersionHistory {
        self.origin.history(object_id)
    }

    fn catalog(&self) -> &ContentCatalog {
        self.origin.catalog()
    }
}

impl<A: ContentTagStore, L> ContentTagStore for AuditedNoteArchive<A, L> {
    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        self.origin.add_tag(hash, tag)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        self.origin.remove_tag(hash, tag)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.origin.replace_tag(hash, from, to)
    }
}

impl<A: ContentTitleStore, L> ContentTitleStore for AuditedNoteArchive<A, L> {
    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        self.origin.rename(hash, title)
    }
}

/// Named domain envelope encapsulating size-bounded and audited note persistence
/// (`AuditedNoteArchive<MaxBytesNoteArchive<A>, L>`) so callers avoid deep generic towers (`R15`).
#[derive(Clone, Debug)]
pub struct GuardedNoteArchive<A, L> {
    inner: AuditedNoteArchive<MaxBytesNoteArchive<A>, L>,
}

impl<A, L> GuardedNoteArchive<A, L> {
    const fn from_inner(inner: AuditedNoteArchive<MaxBytesNoteArchive<A>, L>) -> Self {
        Self { inner }
    }

    /// Secondary constructor enforcing `max_bytes` and auditing operations into `log`.
    #[must_use]
    pub const fn new(origin: A, max_bytes: usize, log: L) -> Self {
        Self::from_inner(AuditedNoteArchive::new(
            MaxBytesNoteArchive::new(origin, max_bytes),
            log,
        ))
    }

    /// Borrows the underlying [`DocumentAuditLog`].
    #[must_use]
    pub const fn log(&self) -> &L {
        self.inner.log()
    }
}

impl<A: NoteArchive, L: DocumentAuditLog> NoteArchive for GuardedNoteArchive<A, L> {
    fn save_note(
        &mut self,
        target: NoteTarget,
        kind: VersionKind,
        timestamp_ms: u64,
        fallback_title: &str,
        text: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        self.inner
            .save_note(target, kind, timestamp_ms, fallback_title, text)
    }

    fn restore_previous(
        &mut self,
        object_id: ObjectId,
        timestamp_ms: u64,
        fallback_title: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        self.inner
            .restore_previous(object_id, timestamp_ms, fallback_title)
    }

    fn load_note_bytes(
        &mut self,
        hash: ContentHash,
        out: &mut [u8],
    ) -> Result<usize, DocumentStoreFault> {
        self.inner.load_note_bytes(hash, out)
    }

    fn object_id_for(&self, hash: ContentHash) -> Option<ObjectId> {
        self.inner.object_id_for(hash)
    }

    fn history(&self, object_id: ObjectId) -> VersionHistory {
        self.inner.history(object_id)
    }

    fn catalog(&self) -> &ContentCatalog {
        self.inner.catalog()
    }
}

impl<A: ContentTagStore, L> ContentTagStore for GuardedNoteArchive<A, L> {
    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        self.inner.add_tag(hash, tag)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        self.inner.remove_tag(hash, tag)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.inner.replace_tag(hash, from, to)
    }
}

impl<A: ContentTitleStore, L> ContentTitleStore for GuardedNoteArchive<A, L> {
    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        self.inner.rename(hash, title)
    }
}
