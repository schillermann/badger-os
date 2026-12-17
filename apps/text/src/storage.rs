//! ADR-002 content-addressed & project-portal storage adapters for [`badger-text`](crate) in
//! Elegant Objects style:
//! - Small polymorphic contract [`DocumentStore`] + [`DocumentAuditLog`].
//! - Concrete adapters: [`VaultNoteStore`] (folder-free notes in [`ContentVault`]),
//!   [`PortalFileStore`] (Git-compatible project files via [`ProjectTreePortal`]),
//!   [`FakeDocumentStore`] (deterministic test fake), [`RingDocumentLog`].
//! - Composable decorators: [`ReadOnlyDocumentStore`], [`MaxBytesDocumentStore`],
//!   [`AuditedDocumentStore`].

use badger_storage::{
    ContentHash, ContentVault, EntryKind, ProjectFault, ProjectTreePortal, ScopedPath, TreeFault,
};

use crate::buffer::{TextBuffer, TextFault, DEFAULT_DOC_BYTES};
use crate::mode::DocumentKind;

/// Default capacity of [`RingDocumentLog`].
pub const DEFAULT_DOC_AUDIT_CAP: usize = 16;

/// Typed failure produced by [`DocumentStore`] implementations and decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentStoreFault {
    /// Underlying [`ContentVault`] returned a tree/blob error.
    Vault(TreeFault),
    /// Underlying [`ProjectTreePortal`] returned a portal/capability error.
    Portal(ProjectFault),
    /// Stored bytes were not valid UTF-8.
    InvalidUtf8,
    /// Document exceeded [`TextBuffer`] capacity.
    Buffer(TextFault),
    /// Save was rejected by [`ReadOnlyDocumentStore`].
    ReadOnly,
    /// Save exceeded the byte budget enforced by [`MaxBytesDocumentStore`].
    LimitExceeded { bytes: usize, limit: usize },
}

/// Small polymorphic contract loading and saving one UTF-8 document without ambient authority.
pub trait DocumentStore {
    /// Loads the UTF-8 document into a bounded [`TextBuffer`].
    fn load<const CAP: usize>(&mut self) -> Result<TextBuffer<CAP>, DocumentStoreFault>;

    /// Saves `text` and returns the resulting content-addressed [`ContentHash`].
    fn save(&mut self, text: &str) -> Result<ContentHash, DocumentStoreFault>;

    /// Structural [`DocumentKind`] (`Prose` or `Code`) associated with this store target.
    fn doc_kind(&self) -> DocumentKind;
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
    fn load<const CAP: usize>(&mut self) -> Result<TextBuffer<CAP>, DocumentStoreFault> {
        let Some(hash) = self.current_hash else {
            return Ok(TextBuffer::empty());
        };
        let mut raw = [0u8; CAP];
        let len = self
            .vault
            .get_blob(hash, &mut raw)
            .map_err(DocumentStoreFault::Vault)?;
        let text =
            core::str::from_utf8(&raw[..len]).map_err(|_| DocumentStoreFault::InvalidUtf8)?;
        TextBuffer::parse(text).map_err(DocumentStoreFault::Buffer)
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
    fn load<const CAP: usize>(&mut self) -> Result<TextBuffer<CAP>, DocumentStoreFault> {
        let mut raw = [0u8; CAP];
        let len = self
            .portal
            .read_file(&self.path, &mut raw)
            .map_err(DocumentStoreFault::Portal)?;
        let text =
            core::str::from_utf8(&raw[..len]).map_err(|_| DocumentStoreFault::InvalidUtf8)?;
        TextBuffer::parse(text).map_err(DocumentStoreFault::Buffer)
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
    fn load<const OUT: usize>(&mut self) -> Result<TextBuffer<OUT>, DocumentStoreFault> {
        TextBuffer::parse(self.buffer.as_str()).map_err(DocumentStoreFault::Buffer)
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
    fn load<const CAP: usize>(&mut self) -> Result<TextBuffer<CAP>, DocumentStoreFault> {
        self.origin.load()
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
    fn load<const CAP: usize>(&mut self) -> Result<TextBuffer<CAP>, DocumentStoreFault> {
        self.origin.load()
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
    fn load<const CAP: usize>(&mut self) -> Result<TextBuffer<CAP>, DocumentStoreFault> {
        match self.origin.load() {
            Ok(buf) => {
                self.log.record(DocumentAuditEvent::new(
                    DocumentAuditOp::Load,
                    buf.len(),
                    true,
                ));
                Ok(buf)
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
