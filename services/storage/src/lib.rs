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

pub mod container;
pub mod crypto;
pub mod path;
pub mod portal;
pub mod quota;
pub mod service;

pub use container::{
    ArchiveFault, ContainerArchive, ARCHIVE_HEADER_LEN, ARCHIVE_MAGIC, DEFAULT_MAX_ARCHIVE_BYTES,
    DEFAULT_MAX_ENTRIES, ENTRY_FRAMING_LEN,
};
pub use crypto::{
    AeadCipher, AeadNonce, AuthTag, ChaCha20Poly1305, CryptoFault, RealmKey, RealmKeyRing,
    RealmKeyState, ENVELOPE_OVERHEAD, KEY_LEN, NONCE_LEN, TAG_LEN,
};
pub use path::{root_id_for, AppId, ContainerSpace, PathFault, RealmId, ScopedPath, MAX_PATH_LEN};
pub use portal::{PortalCap, PortalFault, PortalId, PortalRegistry, PortalRights, PortalTarget};
pub use quota::{QuotaFault, QuotaLedger, QuotaLimit, QuotaUsage};
pub use service::{
    AccessMode, BundleCap, CountedStorage, DataCap, InstallReceipt, OwnerAdminCap, RealmCap,
    StorageFault, StorageOps, StorageService, DEFAULT_BUF_CAP, DEFAULT_MAX_APPS,
    DEFAULT_MAX_PORTALS, DEFAULT_MAX_REALMS,
};
