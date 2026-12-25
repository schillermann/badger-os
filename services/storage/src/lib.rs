//! # `badger-storage`
//!
//! Capability-based storage & package service layered on top of `badger-store`, pure `#![no_std]`,
//! `#![forbid(unsafe_code)]`, and zero-heap:
//! - Confined application containers (`bundle/` immutable via [`BundleCap`], `data/` mutable via
//!   [`DataCap`] with strict [`ScopedPath`] validation forbidding `..` and absolute paths).
//! - Per-user encrypted realms using pure-Rust RFC 8439 [`ChaCha20Poly1305`] AEAD with
//!   domain-separated AAD, monotonic nonces, lock/unlock, and irreversible crypto-shredding.
//! - Hierarchical per-realm and per-container byte/entry quotas ([`QuotaLedger`]).
//! - Single-file File Picker Portal capability grants ([`PortalCap`], [`PortalRegistry`]) with
//!   monotonic attenuation and instant revocation.
//! - `sudo`-free Trusted Path administration ([`OwnerAdminCap`]) able to enforce quotas and purge
//!   user realms for disk reclamation without decrypting user data.

#![no_std]
#![forbid(unsafe_code)]

pub mod catalog;
pub mod container;
pub mod crypto;
pub mod path;
pub mod portal;
pub mod project;
pub mod projection;
pub mod quota;
pub mod service;
pub mod tree;
pub mod version;

pub use badger_store::{
    ContentHash, DeviceFault, GcReport, ObjectStore, RootId, SharedObjectStore, StoreFault,
};
pub use catalog::{
    AuditedContentIndex, CachedContentIndex, CatalogAuditEvent, CatalogFault, CatalogFilter,
    ContentCatalog, ContentIndex, ContentKind, ContentRecord, ContentTag, ContentTagStore,
    ContentTitle, ContentTitleStore, FakeContentIndex, IndexedTagStore, IndexedTitleStore,
    ReadOnlyContentIndex, RealmContentIndex, RingCatalogLog, StoreContentIndex, TitleBinding,
    CATALOG_FORMAT_VERSION, CATALOG_HEADER_LEN, CATALOG_MAGIC, CATALOG_MAX_ENCODED_BYTES,
    DEFAULT_CATALOG_AUDIT_CAP, DEFAULT_CATALOG_PATH, DEFAULT_MAX_CATALOG_RECORDS,
    MAX_CONTENT_TAG_LEN, MAX_CONTENT_TITLE_LEN, MAX_RECORD_TAGS,
};
pub use container::{
    ArchiveFault, ContainerArchive, ARCHIVE_HEADER_LEN, ARCHIVE_MAGIC, DEFAULT_MAX_ARCHIVE_BYTES,
    DEFAULT_MAX_ENTRIES, ENTRY_FRAMING_LEN,
};
pub use crypto::{
    AeadCipher, AeadNonce, AuthTag, ChaCha20Poly1305, CryptoFault, RealmKey, RealmKeyRing,
    RealmKeyState, ENVELOPE_OVERHEAD, KEY_LEN, NONCE_LEN, TAG_LEN,
};
pub use path::{
    realm_object_root, root_id_for, AppId, ContainerSpace, DeviceRoot, PathFault, RealmId,
    ScopedPath, MAX_PATH_LEN,
};
pub use portal::{PortalCap, PortalFault, PortalId, PortalRegistry, PortalRights, PortalTarget};
pub use project::{
    AuditedProjectPortal, FakeProjectPortal, GatedProjectPortal, ProjectAuditEvent, ProjectCap,
    ProjectFault, ProjectGate, ProjectId, ProjectPortalRegistry, ProjectRights, ProjectSnapshot,
    ProjectTreePortal, ProjectedEntry, RingProjectLog, SubtreeScopedPortal, VaultProjectPortal,
    DEFAULT_MAX_PROJECTS, DEFAULT_PROJECT_AUDIT_CAP, MAX_PROJECT_DEPTH,
};
pub use projection::{
    crc32_ieee, ArchiveProjectionSink, ArchiveProjectionSource, AuditedProjectionSink, FakeVolume,
    Fat32SafeProjectionSink, MaxSizeBoundedSink, PortalProjectionSink, PortalProjectionSource,
    PrefixFilterMode, PrefixFilteredSink, ProjectionAuditEvent, ProjectionFault, ProjectionSink,
    ProjectionSource, RingProjectionLog, ZipProjectionSink, ZipProjectionSource,
    DEFAULT_PROJECTION_AUDIT_CAP, DEFAULT_ZIP_MAX_ENTRIES,
};
pub use quota::{QuotaFault, QuotaLedger, QuotaLimit, QuotaUsage};
pub use service::{
    AccessMode, BundleCap, CountedStorage, DataCap, DeviceRootStore, EncryptedRealmVault,
    InstallReceipt, OwnerAdminCap, PersistentRealmVault, RealmCap, RealmStorage, RealmVault,
    Storage, StorageFault, DEFAULT_BUF_CAP, DEFAULT_MAX_APPS, DEFAULT_MAX_PORTALS,
    DEFAULT_MAX_REALMS, REALM_OBJECT_SCRATCH_CAP,
};
pub use tree::{
    AuditSink, AuditedContentVault, AutoGcContentVault, CachedTreeVault, ContentAuditEvent,
    ContentVault, EntryKind, EntryName, FakeContentVault, GitTreeObject, PathTree,
    ReadOnlyContentVault, RingAuditLog, RingContentLog, StoreContentVault, TreeEntry, TreeFault,
    DEFAULT_CONTENT_AUDIT_CAP, DEFAULT_MAX_TREE_ENTRIES, DEFAULT_TREE_WIRE_BYTES,
    MAX_ENTRY_NAME_LEN, TREE_ENTRY_WIRE_OVERHEAD, TREE_HEADER_LEN, TREE_MAGIC,
};
pub use version::{
    AuditedObjects, DeduplicatedObjects, FakeVersionedObjects, MaxBytesObjects, ObjectId,
    ObjectVersion, ReadOnlyObjects, RetainedObjects, RetainedVersionStore, RingVersionLog,
    StoreVersionedObjects, VersionAuditEvent, VersionFault, VersionHistory, VersionKind,
    VersionedObjects, DEFAULT_MAX_VERSIONED_OBJECTS, DEFAULT_MAX_VERSIONS,
    DEFAULT_VERSION_AUDIT_CAP, VERSION_REGISTRY_FORMAT_VERSION, VERSION_REGISTRY_HEADER_LEN,
    VERSION_REGISTRY_MAGIC, VERSION_REGISTRY_MAX_ENCODED_BYTES,
};
