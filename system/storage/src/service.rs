//! Capability-based storage & package service ([`RealmStorage`]) built on top of
//! `badger-store`'s [`ObjectStore`], plus the [`Storage`] contract and composable
//! [`CountedStorage`] decorator.

use core::fmt;

use badger_store::{
    BootTarget, CommitReceipt, ContentHash, GcReport, ObjectStore, RootId, StoreFault, StoreStats,
};

use crate::container::{ArchiveFault, ContainerArchive};
use crate::crypto::{
    AeadCipher, AeadNonce, CryptoFault, RealmKey, RealmKeyRing, RealmKeyState, ENVELOPE_OVERHEAD,
    NONCE_LEN,
};
use crate::path::{
    realm_object_root, root_id_for, AppId, ContainerSpace, DeviceRoot, PathFault, RealmId,
    ScopedPath,
};
use crate::portal::{PortalCap, PortalFault, PortalId, PortalRegistry, PortalRights, PortalTarget};
use crate::quota::{QuotaFault, QuotaLedger, QuotaLimit, QuotaUsage};

/// Default maximum tracked user realms (`4`).
pub const DEFAULT_MAX_REALMS: usize = 4;
/// Default maximum installed application containers across all realms (`8`).
pub const DEFAULT_MAX_APPS: usize = 8;
/// Default maximum active single-file portal grants (`16`).
pub const DEFAULT_MAX_PORTALS: usize = 16;
/// Default scratch buffer size for archive encoding + AEAD envelope (`3584` bytes).
pub const DEFAULT_BUF_CAP: usize = 3584;

const AAD_PREFIX: &[u8; 17] = b"badger-storage-v1";
const AAD_LEN: usize = 17 + 2 + 4 + 1; // 24 bytes
const REALM_OBJ_AAD_PREFIX: &[u8; 17] = b"badger-realm-obj1";
const REALM_OBJ_AAD_LEN: usize = 17 + 2; // 19 bytes

/// Dedicated scratch buffer capacity (`12 KiB`) for AEAD-sealing realm-scoped `ObjectStore`
/// payloads (large enough for version registries, content catalogs, and notes without stack bloat).
pub const REALM_OBJECT_SCRATCH_CAP: usize = 12 * 1024;

/// Access mode for a container-scoped [`DataCap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccessMode {
    /// Read-only access to the container's `data/` namespace.
    ReadOnly,
    /// Read and write access to the container's `data/` namespace.
    ReadWrite,
}

impl AccessMode {
    /// Monotonically attenuates `AccessMode` (`ReadWrite -> ReadOnly` allowed; escalation denied).
    pub const fn attenuate(self, target: Self) -> Result<Self, StorageFault> {
        match (self, target) {
            (Self::ReadWrite, Self::ReadWrite) => Ok(Self::ReadWrite),
            (Self::ReadWrite | Self::ReadOnly, Self::ReadOnly) => Ok(Self::ReadOnly),
            (Self::ReadOnly, Self::ReadWrite) => Err(StorageFault::DataReadOnly),
        }
    }

    /// Returns `true` if writes are permitted.
    #[must_use]
    pub const fn allows_write(self) -> bool {
        matches!(self, Self::ReadWrite)
    }
}

/// Trusted Path Operator Console authority (`sudo`-free, linear / non-`Copy`).
///
/// Permits realm creation, quota administration, and whole-realm space reclamation
/// (`purge_realm`), while holding **zero** decryption or data-read authority.
#[derive(Debug, PartialEq, Eq)]
pub struct OwnerAdminCap {
    service_token: u64,
}

impl OwnerAdminCap {
    const fn new(service_token: u64) -> Self {
        Self { service_token }
    }
}

/// Authenticated user session capability bound to a single unlocked [`RealmId`].
///
/// Linear (non-`Copy`): calling [`RealmStorage::lock_realm`] or
/// [`RealmStorage::crypto_shred_realm`] consumes the handle at compile time.
#[derive(Debug, PartialEq, Eq)]
pub struct RealmCap {
    realm: RealmId,
    session_gen: u64,
}

impl RealmCap {
    const fn new(realm: RealmId, session_gen: u64) -> Self {
        Self { realm, session_gen }
    }

    /// Realm protected by this session capability.
    #[must_use]
    pub const fn realm(&self) -> RealmId {
        self.realm
    }
}

/// Immutable read-only capability confined strictly to an app's `bundle/` root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BundleCap {
    realm: RealmId,
    app: AppId,
    install_gen: u64,
}

impl BundleCap {
    const fn new(realm: RealmId, app: AppId, install_gen: u64) -> Self {
        Self {
            realm,
            app,
            install_gen,
        }
    }

    /// Owning user realm.
    #[must_use]
    pub const fn realm(self) -> RealmId {
        self.realm
    }

    /// Owning application identifier.
    #[must_use]
    pub const fn app(self) -> AppId {
        self.app
    }
}

/// Container-scoped capability confined strictly to an app's `data/` root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataCap {
    realm: RealmId,
    app: AppId,
    mode: AccessMode,
    install_gen: u64,
}

impl DataCap {
    const fn new(realm: RealmId, app: AppId, mode: AccessMode, install_gen: u64) -> Self {
        Self {
            realm,
            app,
            mode,
            install_gen,
        }
    }

    /// Owning user realm.
    #[must_use]
    pub const fn realm(self) -> RealmId {
        self.realm
    }

    /// Owning application identifier.
    #[must_use]
    pub const fn app(self) -> AppId {
        self.app
    }

    /// Access mode (`ReadOnly` or `ReadWrite`).
    #[must_use]
    pub const fn mode(self) -> AccessMode {
        self.mode
    }

    /// Monotonically attenuates this `DataCap` (e.g. `ReadWrite -> ReadOnly` for local sharing).
    pub const fn attenuate(self, target: AccessMode) -> Result<Self, StorageFault> {
        match self.mode.attenuate(target) {
            Ok(reduced) => Ok(Self::new(self.realm, self.app, reduced, self.install_gen)),
            Err(fault) => Err(fault),
        }
    }
}

/// Immutable receipt returned when installing a package into a user realm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallReceipt {
    app: AppId,
    version: u32,
    bundle_root: RootId,
    data_root: RootId,
    bundle_hash: ContentHash,
    data_hash: ContentHash,
    bundle_cap: BundleCap,
    data_cap: DataCap,
}

impl InstallReceipt {
    /// Code-free primary constructor.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub const fn new(
        app: AppId,
        version: u32,
        bundle_root: RootId,
        data_root: RootId,
        bundle_hash: ContentHash,
        data_hash: ContentHash,
        bundle_cap: BundleCap,
        data_cap: DataCap,
    ) -> Self {
        Self {
            app,
            version,
            bundle_root,
            data_root,
            bundle_hash,
            data_hash,
            bundle_cap,
            data_cap,
        }
    }

    /// Installed application identifier.
    #[must_use]
    pub const fn app(&self) -> AppId {
        self.app
    }

    /// Installed package version.
    #[must_use]
    pub const fn version(&self) -> u32 {
        self.version
    }

    /// `badger-store` root identifier holding the encrypted `bundle/` archive.
    #[must_use]
    pub const fn bundle_root(&self) -> RootId {
        self.bundle_root
    }

    /// `badger-store` root identifier holding the encrypted `data/` archive.
    #[must_use]
    pub const fn data_root(&self) -> RootId {
        self.data_root
    }

    /// Content hash of the committed encrypted `bundle/` Merkle root.
    #[must_use]
    pub const fn bundle_hash(&self) -> ContentHash {
        self.bundle_hash
    }

    /// Content hash of the committed encrypted `data/` Merkle root.
    #[must_use]
    pub const fn data_hash(&self) -> ContentHash {
        self.data_hash
    }

    /// Read-only capability for the installed `bundle/`.
    #[must_use]
    pub const fn bundle_cap(&self) -> BundleCap {
        self.bundle_cap
    }

    /// Read-write capability for the installed `data/`.
    #[must_use]
    pub const fn data_cap(&self) -> DataCap {
        self.data_cap
    }
}

/// Typed failure raised by [`RealmStorage`] and [`Storage`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageFault {
    /// Underlying `badger-store` Merkle log error.
    Store(StoreFault),
    /// AEAD encryption/decryption or realm key error.
    Crypto(CryptoFault),
    /// Confined path validation error.
    Path(PathFault),
    /// Realm or container quota limit exceeded.
    Quota(QuotaFault),
    /// Single-file portal grant error.
    Portal(PortalFault),
    /// Container archive encoding/decoding or capacity error.
    Archive(ArchiveFault),
    /// Caller presented an invalid [`OwnerAdminCap`].
    UnauthorizedOwner,
    /// Target realm does not exist.
    RealmNotFound(RealmId),
    /// Realm already exists.
    RealmAlreadyExists(RealmId),
    /// Realm was permanently crypto-shredded or purged.
    RealmShredded(RealmId),
    /// Application container is not installed in the target realm.
    AppNotFound(AppId),
    /// Application container is already installed in the target realm.
    AppAlreadyInstalled(AppId),
    /// Attempted to install or upgrade with an empty `bundle/`.
    EmptyBundle,
    /// Attempted to write through a `ReadOnly` [`DataCap`].
    DataReadOnly,
    /// Capability handle is stale (realm locked/shredded or app uninstalled/reinstalled).
    StaleCapability,
    /// Fixed-capacity realm or app table is full.
    TableFull,
    /// Output buffer is too small for the requested file entry.
    BufferTooSmall { required: usize, provided: usize },
    /// Encrypted envelope on disk is malformed or truncated.
    CorruptEnvelope,
}

impl From<StoreFault> for StorageFault {
    fn from(fault: StoreFault) -> Self {
        Self::Store(fault)
    }
}

impl From<CryptoFault> for StorageFault {
    fn from(fault: CryptoFault) -> Self {
        Self::Crypto(fault)
    }
}

impl From<PathFault> for StorageFault {
    fn from(fault: PathFault) -> Self {
        Self::Path(fault)
    }
}

impl From<QuotaFault> for StorageFault {
    fn from(fault: QuotaFault) -> Self {
        Self::Quota(fault)
    }
}

impl From<PortalFault> for StorageFault {
    fn from(fault: PortalFault) -> Self {
        Self::Portal(fault)
    }
}

impl From<ArchiveFault> for StorageFault {
    fn from(fault: ArchiveFault) -> Self {
        Self::Archive(fault)
    }
}

impl fmt::Display for StorageFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(s) => write!(f, "storage backend fault: {s}"),
            Self::Crypto(c) => write!(f, "storage crypto fault: {c}"),
            Self::Path(p) => write!(f, "storage path fault: {p}"),
            Self::Quota(q) => write!(f, "storage quota fault: {q}"),
            Self::Portal(p) => write!(f, "storage portal fault: {p}"),
            Self::Archive(a) => write!(f, "storage archive fault: {a}"),
            Self::UnauthorizedOwner => write!(f, "invalid OwnerAdminCap"),
            Self::RealmNotFound(r) => write!(f, "{r} not found"),
            Self::RealmAlreadyExists(r) => write!(f, "{r} already exists"),
            Self::RealmShredded(r) => write!(f, "{r} was permanently shredded"),
            Self::AppNotFound(a) => write!(f, "{a} is not installed"),
            Self::AppAlreadyInstalled(a) => write!(f, "{a} is already installed"),
            Self::EmptyBundle => write!(f, "package bundle must contain at least one entry"),
            Self::DataReadOnly => write!(f, "write denied on ReadOnly DataCap"),
            Self::StaleCapability => write!(f, "capability handle is stale or revoked"),
            Self::TableFull => write!(f, "storage service metadata table is full"),
            Self::BufferTooSmall { required, provided } => {
                write!(f, "buffer too small: need {required} bytes, got {provided}")
            }
            Self::CorruptEnvelope => write!(f, "corrupt encrypted container envelope"),
        }
    }
}

/// Polymorphic contract for confined application and single-file portal storage I/O.
pub trait Storage {
    /// Reads a file from an application's immutable `bundle/` namespace.
    fn read_bundle_entry(
        &mut self,
        cap: &BundleCap,
        path: &ScopedPath,
        out: &mut [u8],
    ) -> Result<usize, StorageFault>;

    /// Lists all entries inside an application's immutable `bundle/` namespace.
    fn list_bundle_entries(
        &mut self,
        cap: &BundleCap,
        out: &mut [ScopedPath],
    ) -> Result<usize, StorageFault>;

    /// Reads a file from an application's confined `data/` namespace.
    fn read_data_entry(
        &mut self,
        cap: &DataCap,
        path: &ScopedPath,
        out: &mut [u8],
    ) -> Result<usize, StorageFault>;

    /// Creates or overwrites a file inside an application's confined `data/` namespace.
    fn write_data_entry(
        &mut self,
        cap: &DataCap,
        path: &ScopedPath,
        data: &[u8],
    ) -> Result<(), StorageFault>;

    /// Deletes a file from an application's confined `data/` namespace.
    fn delete_data_entry(&mut self, cap: &DataCap, path: &ScopedPath) -> Result<(), StorageFault>;

    /// Lists all entries inside an application's confined `data/` namespace.
    fn list_data_entries(
        &mut self,
        cap: &DataCap,
        out: &mut [ScopedPath],
    ) -> Result<usize, StorageFault>;

    /// Reads the single external file authorized by `cap`.
    fn read_portal(&mut self, cap: &PortalCap, out: &mut [u8]) -> Result<usize, StorageFault>;

    /// Overwrites the single external file authorized by a `ReadWrite` `cap`.
    fn write_portal(&mut self, cap: &PortalCap, data: &[u8]) -> Result<(), StorageFault>;
}

impl<S: Storage + ?Sized> Storage for &mut S {
    fn read_bundle_entry(
        &mut self,
        cap: &BundleCap,
        path: &ScopedPath,
        out: &mut [u8],
    ) -> Result<usize, StorageFault> {
        (**self).read_bundle_entry(cap, path, out)
    }

    fn list_bundle_entries(
        &mut self,
        cap: &BundleCap,
        out: &mut [ScopedPath],
    ) -> Result<usize, StorageFault> {
        (**self).list_bundle_entries(cap, out)
    }

    fn read_data_entry(
        &mut self,
        cap: &DataCap,
        path: &ScopedPath,
        out: &mut [u8],
    ) -> Result<usize, StorageFault> {
        (**self).read_data_entry(cap, path, out)
    }

    fn write_data_entry(
        &mut self,
        cap: &DataCap,
        path: &ScopedPath,
        data: &[u8],
    ) -> Result<(), StorageFault> {
        (**self).write_data_entry(cap, path, data)
    }

    fn delete_data_entry(&mut self, cap: &DataCap, path: &ScopedPath) -> Result<(), StorageFault> {
        (**self).delete_data_entry(cap, path)
    }

    fn list_data_entries(
        &mut self,
        cap: &DataCap,
        out: &mut [ScopedPath],
    ) -> Result<usize, StorageFault> {
        (**self).list_data_entries(cap, out)
    }

    fn read_portal(&mut self, cap: &PortalCap, out: &mut [u8]) -> Result<usize, StorageFault> {
        (**self).read_portal(cap, out)
    }

    fn write_portal(&mut self, cap: &PortalCap, data: &[u8]) -> Result<(), StorageFault> {
        (**self).write_portal(cap, data)
    }
}

#[derive(Clone, Copy)]
struct RealmRecord {
    id: RealmId,
    session_gen: u64,
    shredded: bool,
}

#[derive(Clone, Copy)]
struct AppRecord {
    realm: RealmId,
    app: AppId,
    version: u32,
    install_gen: u64,
    bundle_bytes: u64,
    bundle_entries: u32,
}

/// Capability-based storage & package service layered on top of `badger-store`.
pub struct RealmStorage<
    S,
    C,
    const MAX_REALMS: usize = DEFAULT_MAX_REALMS,
    const MAX_APPS: usize = DEFAULT_MAX_APPS,
    const MAX_PORTALS: usize = DEFAULT_MAX_PORTALS,
    const MAX_ENTRIES: usize = 16,
    const MAX_ARCHIVE: usize = 2048,
    const BUF_CAP: usize = DEFAULT_BUF_CAP,
> {
    store: S,
    cipher: C,
    service_token: u64,
    mount_epoch: u32,
    keys: RealmKeyRing<MAX_REALMS>,
    quotas: QuotaLedger<MAX_REALMS, MAX_APPS>,
    portals: PortalRegistry<MAX_PORTALS>,
    realms: [Option<RealmRecord>; MAX_REALMS],
    apps: [Option<AppRecord>; MAX_APPS],
    next_gen: u64,
}

impl<
        S: ObjectStore,
        C: AeadCipher,
        const MAX_REALMS: usize,
        const MAX_APPS: usize,
        const MAX_PORTALS: usize,
        const MAX_ENTRIES: usize,
        const MAX_ARCHIVE: usize,
        const BUF_CAP: usize,
    > RealmStorage<S, C, MAX_REALMS, MAX_APPS, MAX_PORTALS, MAX_ENTRIES, MAX_ARCHIVE, BUF_CAP>
{
    /// Bootstraps a new [`RealmStorage`] and returns `(service, OwnerAdminCap)`.
    ///
    /// Seeds `mount_epoch` from the persistent `badger-store` superblock generation so AEAD
    /// nonces remain unique across reboots and crash recoveries.
    #[must_use]
    pub fn bootstrap(store: S, cipher: C, service_token: u64) -> (Self, OwnerAdminCap) {
        let mount_epoch = store.stats().generation() as u32;
        let svc = Self {
            store,
            cipher,
            service_token,
            mount_epoch,
            keys: RealmKeyRing::new(),
            quotas: QuotaLedger::new(),
            portals: PortalRegistry::new(),
            realms: [None; MAX_REALMS],
            apps: [None; MAX_APPS],
            next_gen: 1,
        };
        (svc, OwnerAdminCap::new(service_token))
    }

    /// Borrows the underlying `badger-store` instance for inspection.
    #[must_use]
    pub const fn store(&self) -> &S {
        &self.store
    }

    /// Mutably borrows the underlying `badger-store` instance (e.g. for raw-envelope verification).
    #[must_use]
    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    /// Consumes the service and returns the underlying `badger-store` instance.
    #[must_use]
    pub fn into_store(self) -> S {
        self.store
    }

    fn verify_owner(&self, admin: &OwnerAdminCap) -> Result<(), StorageFault> {
        if admin.service_token != self.service_token {
            return Err(StorageFault::UnauthorizedOwner);
        }
        Ok(())
    }

    fn alloc_gen(&mut self) -> u64 {
        let g = self.next_gen;
        self.next_gen = self.next_gen.wrapping_add(1).max(1);
        g
    }

    fn realm_index(&self, realm: RealmId) -> Option<usize> {
        self.realms
            .iter()
            .position(|slot| matches!(slot, Some(r) if r.id == realm))
    }

    fn app_index(&self, realm: RealmId, app: AppId) -> Option<usize> {
        self.apps
            .iter()
            .position(|slot| matches!(slot, Some(a) if a.realm == realm && a.app == app))
    }

    fn verify_realm_cap(&self, cap: &RealmCap) -> Result<usize, StorageFault> {
        let idx = self
            .realm_index(cap.realm)
            .ok_or(StorageFault::RealmNotFound(cap.realm))?;
        let rec = self.realms[idx].ok_or(StorageFault::RealmNotFound(cap.realm))?;
        if rec.shredded {
            return Err(StorageFault::RealmShredded(cap.realm));
        }
        if rec.session_gen != cap.session_gen {
            return Err(StorageFault::StaleCapability);
        }
        if self.keys.state(cap.realm.raw()) != Some(RealmKeyState::Unlocked) {
            return Err(StorageFault::Crypto(CryptoFault::RealmLocked));
        }
        Ok(idx)
    }

    fn verify_app_cap(
        &self,
        realm: RealmId,
        app: AppId,
        install_gen: u64,
    ) -> Result<usize, StorageFault> {
        let r_idx = self
            .realm_index(realm)
            .ok_or(StorageFault::RealmNotFound(realm))?;
        let r_rec = self.realms[r_idx].ok_or(StorageFault::RealmNotFound(realm))?;
        if r_rec.shredded {
            return Err(StorageFault::RealmShredded(realm));
        }
        let a_idx = self
            .app_index(realm, app)
            .ok_or(StorageFault::AppNotFound(app))?;
        let a_rec = self.apps[a_idx].ok_or(StorageFault::AppNotFound(app))?;
        if a_rec.install_gen != install_gen {
            return Err(StorageFault::StaleCapability);
        }
        Ok(a_idx)
    }

    const fn build_aad(realm: RealmId, app: AppId, space: ContainerSpace) -> [u8; AAD_LEN] {
        let r = realm.raw().to_le_bytes();
        let a = app.raw().to_le_bytes();
        [
            AAD_PREFIX[0],
            AAD_PREFIX[1],
            AAD_PREFIX[2],
            AAD_PREFIX[3],
            AAD_PREFIX[4],
            AAD_PREFIX[5],
            AAD_PREFIX[6],
            AAD_PREFIX[7],
            AAD_PREFIX[8],
            AAD_PREFIX[9],
            AAD_PREFIX[10],
            AAD_PREFIX[11],
            AAD_PREFIX[12],
            AAD_PREFIX[13],
            AAD_PREFIX[14],
            AAD_PREFIX[15],
            AAD_PREFIX[16],
            r[0],
            r[1],
            a[0],
            a[1],
            a[2],
            a[3],
            space.tag(),
        ]
    }

    fn encrypt_and_stage(
        &mut self,
        realm: RealmId,
        app: AppId,
        space: ContainerSpace,
        archive: &ContainerArchive<MAX_ENTRIES, MAX_ARCHIVE>,
    ) -> Result<(RootId, ContentHash), StorageFault> {
        let mut plain = [0u8; BUF_CAP];
        let plain_len = archive.encode(&mut plain)?;
        if plain_len + ENVELOPE_OVERHEAD > BUF_CAP {
            return Err(StorageFault::BufferTooSmall {
                required: plain_len + ENVELOPE_OVERHEAD,
                provided: BUF_CAP,
            });
        }

        let nonce = self
            .keys
            .next_nonce_in_epoch(realm.raw(), self.mount_epoch)?;
        let key = *self.keys.active_key(realm.raw())?;
        let aad = Self::build_aad(realm, app, space);

        let mut envelope = [0u8; BUF_CAP];
        envelope[..NONCE_LEN].copy_from_slice(nonce.as_bytes());
        let sealed_len = self.cipher.seal(
            &key,
            nonce,
            &aad,
            &plain[..plain_len],
            &mut envelope[NONCE_LEN..],
        )?;
        let total_len = NONCE_LEN + sealed_len;

        let hash = self.store.put_object(&envelope[..total_len])?;
        let root_id = root_id_for(realm, app, space);
        self.store.set_root(root_id, hash)?;
        Ok((root_id, hash))
    }

    fn load_and_decrypt(
        &mut self,
        realm: RealmId,
        app: AppId,
        space: ContainerSpace,
    ) -> Result<ContainerArchive<MAX_ENTRIES, MAX_ARCHIVE>, StorageFault> {
        let key = *self.keys.active_key(realm.raw())?;
        let root_id = root_id_for(realm, app, space);
        let hash = self
            .store
            .resolve_root(root_id)
            .ok_or(StorageFault::AppNotFound(app))?;

        let mut envelope = [0u8; BUF_CAP];
        let env_len = self.store.read_object(hash, &mut envelope)?;
        if env_len < ENVELOPE_OVERHEAD {
            return Err(StorageFault::CorruptEnvelope);
        }
        let mut nonce_bytes = [0u8; NONCE_LEN];
        nonce_bytes.copy_from_slice(&envelope[..NONCE_LEN]);
        let nonce = AeadNonce::from_bytes(nonce_bytes);
        let aad = Self::build_aad(realm, app, space);

        let mut plain = [0u8; BUF_CAP];
        let plain_len =
            self.cipher
                .open(&key, nonce, &aad, &envelope[NONCE_LEN..env_len], &mut plain)?;
        Ok(ContainerArchive::decode(&plain[..plain_len])?)
    }

    // ---------------------------------------------------------------------
    // Trusted Path Owner Administration (zero access to user keys/plaintext)
    // ---------------------------------------------------------------------

    /// Creates a new user realm with a storage quota ceiling (initially locked).
    pub fn create_realm(
        &mut self,
        admin: &OwnerAdminCap,
        realm: RealmId,
        quota: QuotaLimit,
    ) -> Result<(), StorageFault> {
        self.verify_owner(admin)?;
        if self.realm_index(realm).is_some() {
            return Err(StorageFault::RealmAlreadyExists(realm));
        }
        let empty = self
            .realms
            .iter()
            .position(Option::is_none)
            .ok_or(StorageFault::TableFull)?;
        self.keys.register_realm(realm.raw())?;
        self.quotas.set_realm_limit(realm, quota)?;
        self.realms[empty] = Some(RealmRecord {
            id: realm,
            session_gen: 0,
            shredded: false,
        });
        Ok(())
    }

    /// Updates a user realm's storage quota ceiling.
    pub fn set_realm_quota(
        &mut self,
        admin: &OwnerAdminCap,
        realm: RealmId,
        quota: QuotaLimit,
    ) -> Result<(), StorageFault> {
        self.verify_owner(admin)?;
        if self.realm_index(realm).is_none() {
            return Err(StorageFault::RealmNotFound(realm));
        }
        self.quotas.set_realm_limit(realm, quota)?;
        Ok(())
    }

    /// Updates an application container's storage quota ceiling.
    pub fn set_app_quota(
        &mut self,
        admin: &OwnerAdminCap,
        realm: RealmId,
        app: AppId,
        quota: QuotaLimit,
    ) -> Result<(), StorageFault> {
        self.verify_owner(admin)?;
        if self.app_index(realm, app).is_none() {
            return Err(StorageFault::AppNotFound(app));
        }
        self.quotas.set_container_limit(realm, app, quota)?;
        Ok(())
    }

    const fn build_realm_object_aad(realm: RealmId) -> [u8; REALM_OBJ_AAD_LEN] {
        let r = realm.raw().to_le_bytes();
        [
            REALM_OBJ_AAD_PREFIX[0],
            REALM_OBJ_AAD_PREFIX[1],
            REALM_OBJ_AAD_PREFIX[2],
            REALM_OBJ_AAD_PREFIX[3],
            REALM_OBJ_AAD_PREFIX[4],
            REALM_OBJ_AAD_PREFIX[5],
            REALM_OBJ_AAD_PREFIX[6],
            REALM_OBJ_AAD_PREFIX[7],
            REALM_OBJ_AAD_PREFIX[8],
            REALM_OBJ_AAD_PREFIX[9],
            REALM_OBJ_AAD_PREFIX[10],
            REALM_OBJ_AAD_PREFIX[11],
            REALM_OBJ_AAD_PREFIX[12],
            REALM_OBJ_AAD_PREFIX[13],
            REALM_OBJ_AAD_PREFIX[14],
            REALM_OBJ_AAD_PREFIX[15],
            REALM_OBJ_AAD_PREFIX[16],
            r[0],
            r[1],
        ]
    }

    /// AEAD-seals `plaintext` under the unlocked realm's active 256-bit key and monotonic
    /// `mount_epoch` nonce, persisting the ciphertext envelope into `badger-store` (optionally
    /// keeping `refs` GC-reachable when non-empty).
    pub fn seal_realm_object(
        &mut self,
        cap: &RealmCap,
        plaintext: &[u8],
        refs: &[ContentHash],
        scratch: &mut [u8],
    ) -> Result<ContentHash, StorageFault> {
        let _ = self.verify_realm_cap(cap)?;
        let required = plaintext
            .len()
            .checked_add(ENVELOPE_OVERHEAD)
            .ok_or(StorageFault::CorruptEnvelope)?;
        if required > scratch.len() {
            return Err(StorageFault::BufferTooSmall {
                required,
                provided: scratch.len(),
            });
        }
        let nonce = self
            .keys
            .next_nonce_in_epoch(cap.realm.raw(), self.mount_epoch)?;
        let key = *self.keys.active_key(cap.realm.raw())?;
        let aad = Self::build_realm_object_aad(cap.realm);
        scratch[..NONCE_LEN].copy_from_slice(nonce.as_bytes());
        let sealed_len = self.cipher.seal(
            &key,
            nonce,
            &aad,
            plaintext,
            &mut scratch[NONCE_LEN..required],
        )?;
        let total = NONCE_LEN + sealed_len;
        let hash = if refs.is_empty() {
            self.store.put_object(&scratch[..total])?
        } else {
            self.store.put_linked_object(&scratch[..total], refs)?
        };
        scratch[..total].fill(0);
        Ok(hash)
    }

    /// Reads and AEAD-decrypts an encrypted realm object addressed by `hash` into `out`.
    pub fn open_realm_object(
        &mut self,
        cap: &RealmCap,
        hash: ContentHash,
        out: &mut [u8],
        scratch: &mut [u8],
    ) -> Result<usize, StorageFault> {
        let _ = self.verify_realm_cap(cap)?;
        let key = *self.keys.active_key(cap.realm.raw())?;
        let env_len = self.store.read_object(hash, scratch)?;
        if env_len < ENVELOPE_OVERHEAD {
            scratch[..env_len].fill(0);
            return Err(StorageFault::CorruptEnvelope);
        }
        let mut nonce_bytes = [0u8; NONCE_LEN];
        nonce_bytes.copy_from_slice(&scratch[..NONCE_LEN]);
        let nonce = AeadNonce::from_bytes(nonce_bytes);
        let aad = Self::build_realm_object_aad(cap.realm);
        let res = self
            .cipher
            .open(&key, nonce, &aad, &scratch[NONCE_LEN..env_len], out);
        scratch[..env_len].fill(0);
        Ok(res?)
    }

    /// Binds a realm-scoped logical root `local_root` to encrypted object `hash`.
    pub fn set_realm_root(
        &mut self,
        cap: &RealmCap,
        local_root: RootId,
        hash: ContentHash,
    ) -> Result<(), StorageFault> {
        let _ = self.verify_realm_cap(cap)?;
        self.store
            .set_root(realm_object_root(cap.realm, local_root), hash)?;
        Ok(())
    }

    /// Resolves a realm-scoped logical root `local_root` for the unlocked realm.
    pub fn resolve_realm_root(
        &self,
        cap: &RealmCap,
        local_root: RootId,
    ) -> Result<Option<ContentHash>, StorageFault> {
        let _ = self.verify_realm_cap(cap)?;
        Ok(self
            .store
            .resolve_root(realm_object_root(cap.realm, local_root)))
    }

    /// Removes a realm-scoped logical root `local_root` for the unlocked realm.
    pub fn remove_realm_root(
        &mut self,
        cap: &RealmCap,
        local_root: RootId,
    ) -> Result<ContentHash, StorageFault> {
        let _ = self.verify_realm_cap(cap)?;
        Ok(self
            .store
            .remove_root(realm_object_root(cap.realm, local_root))?)
    }

    /// Flushes and commits staged encrypted writes for the unlocked realm.
    pub fn commit_realm(&mut self, cap: &RealmCap) -> Result<CommitReceipt, StorageFault> {
        let _ = self.verify_realm_cap(cap)?;
        Ok(self.store.commit()?)
    }

    /// Purges a user realm's containers AND any additional realm-scoped desktop roots
    /// (e.g. `NOTE_CATALOG_ROOT`, `NOTE_VERSION_ROOT`) before crypto-shredding the realm key.
    pub fn purge_realm_roots(
        &mut self,
        admin: &OwnerAdminCap,
        realm: RealmId,
        local_roots: &[RootId],
    ) -> Result<(), StorageFault> {
        self.verify_owner(admin)?;
        let mut dropped = false;
        for &local in local_roots {
            let scoped = realm_object_root(realm, local);
            if self.store.resolve_root(scoped).is_some() {
                self.store.remove_root(scoped)?;
                dropped = true;
            }
        }
        if dropped {
            self.store.commit()?;
        }
        self.destroy_realm_internal(realm)
    }

    /// Deletes an entire user realm's encrypted containers to reclaim disk space without
    /// needing or decrypting the user's private key.
    pub fn purge_realm(
        &mut self,
        admin: &OwnerAdminCap,
        realm: RealmId,
    ) -> Result<(), StorageFault> {
        self.verify_owner(admin)?;
        self.destroy_realm_internal(realm)
    }

    fn destroy_realm_internal(&mut self, realm: RealmId) -> Result<(), StorageFault> {
        let r_idx = self
            .realm_index(realm)
            .ok_or(StorageFault::RealmNotFound(realm))?;

        let mut dropped_any = false;
        for slot in &mut self.apps {
            if let Some(rec) = *slot {
                if rec.realm == realm {
                    let b_root = root_id_for(realm, rec.app, ContainerSpace::Bundle);
                    let d_root = root_id_for(realm, rec.app, ContainerSpace::Data);
                    if self.store.resolve_root(b_root).is_some() {
                        self.store.remove_root(b_root)?;
                        dropped_any = true;
                    }
                    if self.store.resolve_root(d_root).is_some() {
                        self.store.remove_root(d_root)?;
                        dropped_any = true;
                    }
                    *slot = None;
                }
            }
        }
        if dropped_any {
            self.store.commit()?;
        }
        self.portals.revoke_for_realm(realm);
        self.quotas.reclaim_realm(realm);
        let _ = self.keys.shred(realm.raw());
        let next_gen = self.alloc_gen();
        if let Some(ref mut rec) = self.realms[r_idx] {
            rec.shredded = true;
            rec.session_gen = next_gen;
        }
        Ok(())
    }

    // ---------------------------------------------------------------------
    // User Realm Lifecycle & Crypto-Shredding
    // ---------------------------------------------------------------------

    /// Unlocks a user realm with its [`RealmKey`] and returns an active [`RealmCap`].
    pub fn unlock_realm(
        &mut self,
        realm: RealmId,
        key: RealmKey,
    ) -> Result<RealmCap, StorageFault> {
        let r_idx = self
            .realm_index(realm)
            .ok_or(StorageFault::RealmNotFound(realm))?;
        if self.realms[r_idx].is_some_and(|r| r.shredded) {
            return Err(StorageFault::RealmShredded(realm));
        }
        self.keys.unlock(realm.raw(), key)?;
        let session_gen = self.alloc_gen();
        if let Some(ref mut rec) = self.realms[r_idx] {
            rec.session_gen = session_gen;
        }
        Ok(RealmCap::new(realm, session_gen))
    }

    /// Locks a user realm, erasing its in-RAM key and invalidating `cap`.
    pub fn lock_realm(&mut self, cap: RealmCap) -> Result<(), StorageFault> {
        let r_idx = self.verify_realm_cap(&cap)?;
        self.keys.lock(cap.realm.raw())?;
        let next = self.alloc_gen();
        if let Some(ref mut rec) = self.realms[r_idx] {
            rec.session_gen = next;
        }
        Ok(())
    }

    /// Permanently crypto-shreds the user's realm key, drops all container roots, revokes all
    /// portals, and reclaims quota.
    pub fn crypto_shred_realm(&mut self, cap: RealmCap) -> Result<(), StorageFault> {
        self.verify_realm_cap(&cap)?;
        self.destroy_realm_internal(cap.realm)
    }

    // ---------------------------------------------------------------------
    // Package Service (Install, Upgrade, Uninstall) & Local Sharing
    // ---------------------------------------------------------------------

    /// Installs a new application container (`bundle/` + empty `data/`) into the user's realm.
    pub fn install_package(
        &mut self,
        realm_cap: &RealmCap,
        app: AppId,
        version: u32,
        bundle: &ContainerArchive<MAX_ENTRIES, MAX_ARCHIVE>,
        app_quota: QuotaLimit,
    ) -> Result<InstallReceipt, StorageFault> {
        self.verify_realm_cap(realm_cap)?;
        let realm = realm_cap.realm;
        if bundle.entry_count() == 0 {
            return Err(StorageFault::EmptyBundle);
        }
        if self.app_index(realm, app).is_some() {
            return Err(StorageFault::AppAlreadyInstalled(app));
        }
        let empty_slot = self
            .apps
            .iter()
            .position(Option::is_none)
            .ok_or(StorageFault::TableFull)?;

        let bundle_bytes = bundle.total_bytes() as u64;
        let bundle_entries = bundle.entry_count() as u32;

        // Pre-check quota before touching the log store
        self.quotas.set_container_limit(realm, app, app_quota)?;
        if let Err(q_err) = self
            .quotas
            .check_delta(realm, app, 0, bundle_bytes, 0, bundle_entries)
        {
            self.quotas.reclaim_container(realm, app);
            return Err(StorageFault::Quota(q_err));
        }

        let empty_data = ContainerArchive::<MAX_ENTRIES, MAX_ARCHIVE>::new();
        let stage_res = (|| -> Result<(RootId, ContentHash, RootId, ContentHash), StorageFault> {
            let (b_root, b_hash) =
                self.encrypt_and_stage(realm, app, ContainerSpace::Bundle, bundle)?;
            let (d_root, d_hash) =
                self.encrypt_and_stage(realm, app, ContainerSpace::Data, &empty_data)?;
            self.store.commit()?;
            Ok((b_root, b_hash, d_root, d_hash))
        })();

        let (bundle_root, bundle_hash, data_root, data_hash) = match stage_res {
            Ok(res) => res,
            Err(err) => {
                self.store.discard_batch();
                self.quotas.reclaim_container(realm, app);
                return Err(err);
            }
        };

        self.quotas
            .commit_delta(realm, app, 0, bundle_bytes, 0, bundle_entries)?;

        let install_gen = self.alloc_gen();
        self.apps[empty_slot] = Some(AppRecord {
            realm,
            app,
            version,
            install_gen,
            bundle_bytes,
            bundle_entries,
        });

        Ok(InstallReceipt::new(
            app,
            version,
            bundle_root,
            data_root,
            bundle_hash,
            data_hash,
            BundleCap::new(realm, app, install_gen),
            DataCap::new(realm, app, AccessMode::ReadWrite, install_gen),
        ))
    }

    /// Atomically replaces an installed app's immutable `bundle/` while preserving its `data/`.
    pub fn upgrade_package(
        &mut self,
        realm_cap: &RealmCap,
        app: AppId,
        new_version: u32,
        new_bundle: &ContainerArchive<MAX_ENTRIES, MAX_ARCHIVE>,
    ) -> Result<ContentHash, StorageFault> {
        self.verify_realm_cap(realm_cap)?;
        let realm = realm_cap.realm;
        if new_bundle.entry_count() == 0 {
            return Err(StorageFault::EmptyBundle);
        }
        let a_idx = self
            .app_index(realm, app)
            .ok_or(StorageFault::AppNotFound(app))?;
        let old = self.apps[a_idx].ok_or(StorageFault::AppNotFound(app))?;

        let new_bytes = new_bundle.total_bytes() as u64;
        let new_entries = new_bundle.entry_count() as u32;
        self.quotas.check_delta(
            realm,
            app,
            old.bundle_bytes,
            new_bytes,
            old.bundle_entries,
            new_entries,
        )?;

        let commit_res = (|| -> Result<ContentHash, StorageFault> {
            let (_, hash) =
                self.encrypt_and_stage(realm, app, ContainerSpace::Bundle, new_bundle)?;
            self.store.commit()?;
            Ok(hash)
        })();
        let hash = match commit_res {
            Ok(h) => h,
            Err(err) => {
                self.store.discard_batch();
                return Err(err);
            }
        };

        self.quotas.commit_delta(
            realm,
            app,
            old.bundle_bytes,
            new_bytes,
            old.bundle_entries,
            new_entries,
        )?;
        if let Some(ref mut rec) = self.apps[a_idx] {
            rec.version = new_version;
            rec.bundle_bytes = new_bytes;
            rec.bundle_entries = new_entries;
        }
        Ok(hash)
    }

    /// Atomically uninstalls an app container (`bundle/` + `data/`), revokes all associated
    /// portal grants, and reclaims all quota with zero residue.
    pub fn uninstall_package(
        &mut self,
        realm_cap: &RealmCap,
        app: AppId,
    ) -> Result<(), StorageFault> {
        self.verify_realm_cap(realm_cap)?;
        let realm = realm_cap.realm;
        let a_idx = self
            .app_index(realm, app)
            .ok_or(StorageFault::AppNotFound(app))?;

        let b_root = root_id_for(realm, app, ContainerSpace::Bundle);
        let d_root = root_id_for(realm, app, ContainerSpace::Data);
        let drop_res = (|| -> Result<(), StorageFault> {
            self.store.remove_root(b_root)?;
            self.store.remove_root(d_root)?;
            self.store.commit()?;
            Ok(())
        })();
        if let Err(err) = drop_res {
            self.store.discard_batch();
            return Err(err);
        }

        self.apps[a_idx] = None;
        self.portals.revoke_for_container(realm, app);
        self.quotas.reclaim_container(realm, app);
        Ok(())
    }

    /// Issues an explicitly scoped `DataCap` (`ReadOnly` or `ReadWrite`) for local container
    /// sharing without exposing any other container in the realm.
    pub fn share_data_cap(
        &self,
        realm_cap: &RealmCap,
        app: AppId,
        mode: AccessMode,
    ) -> Result<DataCap, StorageFault> {
        self.verify_realm_cap(realm_cap)?;
        let a_idx = self
            .app_index(realm_cap.realm, app)
            .ok_or(StorageFault::AppNotFound(app))?;
        let rec = self.apps[a_idx].ok_or(StorageFault::AppNotFound(app))?;
        Ok(DataCap::new(realm_cap.realm, app, mode, rec.install_gen))
    }

    /// Issues an unforgeable single-file [`PortalCap`] via the trusted File Picker Portal.
    pub fn issue_portal(
        &mut self,
        realm_cap: &RealmCap,
        owner_app: AppId,
        path: ScopedPath,
        grantee: AppId,
        rights: PortalRights,
    ) -> Result<PortalCap, StorageFault> {
        self.verify_realm_cap(realm_cap)?;
        let realm = realm_cap.realm;
        if self.app_index(realm, owner_app).is_none() {
            return Err(StorageFault::AppNotFound(owner_app));
        }
        // Verify the target file currently exists in owner_app's data/ container
        let data_arc = self.load_and_decrypt(realm, owner_app, ContainerSpace::Data)?;
        if data_arc.get(&path).is_none() {
            return Err(StorageFault::Archive(ArchiveFault::EntryNotFound));
        }
        Ok(self
            .portals
            .issue(PortalTarget::new(realm, owner_app, path), grantee, rights)?)
    }

    /// Revokes a single-file portal grant immediately.
    pub fn revoke_portal(
        &mut self,
        realm_cap: &RealmCap,
        portal: PortalId,
    ) -> Result<(), StorageFault> {
        self.verify_realm_cap(realm_cap)?;
        self.portals.revoke(realm_cap.realm, portal)?;
        Ok(())
    }

    /// Runs crash-safe copy-forward garbage collection on the underlying `badger-store`.
    pub fn collect_garbage(&mut self) -> Result<GcReport, StorageFault> {
        Ok(self.store.collect_garbage()?)
    }

    /// Queries current quota usage for `realm`.
    #[must_use]
    pub fn realm_usage(&self, realm: RealmId) -> Option<QuotaUsage> {
        self.quotas.realm_usage(realm)
    }

    /// Queries current quota usage for `(realm, app)`.
    #[must_use]
    pub fn container_usage(&self, realm: RealmId, app: AppId) -> Option<QuotaUsage> {
        self.quotas.container_usage(realm, app)
    }

    /// Returns the number of active single-file portal grants.
    #[must_use]
    pub fn active_portals(&self) -> usize {
        self.portals.active_count()
    }

    fn write_data_internal(
        &mut self,
        realm: RealmId,
        app: AppId,
        path: &ScopedPath,
        data: &[u8],
    ) -> Result<(), StorageFault> {
        let mut arc = self.load_and_decrypt(realm, app, ContainerSpace::Data)?;
        let (old_bytes, old_entries) = match arc.entry_len(path) {
            Some(len) => (len as u64, 1u32),
            None => (0u64, 0u32),
        };
        let new_bytes = data.len() as u64;
        let new_entries = 1u32;

        self.quotas
            .check_delta(realm, app, old_bytes, new_bytes, old_entries, new_entries)?;
        arc.put(*path, data)?;

        let commit_res = (|| -> Result<(), StorageFault> {
            self.encrypt_and_stage(realm, app, ContainerSpace::Data, &arc)?;
            self.store.commit()?;
            Ok(())
        })();
        if let Err(err) = commit_res {
            self.store.discard_batch();
            return Err(err);
        }

        self.quotas
            .commit_delta(realm, app, old_bytes, new_bytes, old_entries, new_entries)?;
        Ok(())
    }
}

impl<
        S: ObjectStore,
        C: AeadCipher,
        const MAX_REALMS: usize,
        const MAX_APPS: usize,
        const MAX_PORTALS: usize,
        const MAX_ENTRIES: usize,
        const MAX_ARCHIVE: usize,
        const BUF_CAP: usize,
    > Storage
    for RealmStorage<S, C, MAX_REALMS, MAX_APPS, MAX_PORTALS, MAX_ENTRIES, MAX_ARCHIVE, BUF_CAP>
{
    fn read_bundle_entry(
        &mut self,
        cap: &BundleCap,
        path: &ScopedPath,
        out: &mut [u8],
    ) -> Result<usize, StorageFault> {
        self.verify_app_cap(cap.realm, cap.app, cap.install_gen)?;
        let arc = self.load_and_decrypt(cap.realm, cap.app, ContainerSpace::Bundle)?;
        let bytes = arc
            .get(path)
            .ok_or(StorageFault::Archive(ArchiveFault::EntryNotFound))?;
        if out.len() < bytes.len() {
            return Err(StorageFault::BufferTooSmall {
                required: bytes.len(),
                provided: out.len(),
            });
        }
        out[..bytes.len()].copy_from_slice(bytes);
        Ok(bytes.len())
    }

    fn list_bundle_entries(
        &mut self,
        cap: &BundleCap,
        out: &mut [ScopedPath],
    ) -> Result<usize, StorageFault> {
        self.verify_app_cap(cap.realm, cap.app, cap.install_gen)?;
        let arc = self.load_and_decrypt(cap.realm, cap.app, ContainerSpace::Bundle)?;
        Ok(arc.list(out)?)
    }

    fn read_data_entry(
        &mut self,
        cap: &DataCap,
        path: &ScopedPath,
        out: &mut [u8],
    ) -> Result<usize, StorageFault> {
        self.verify_app_cap(cap.realm, cap.app, cap.install_gen)?;
        let arc = self.load_and_decrypt(cap.realm, cap.app, ContainerSpace::Data)?;
        let bytes = arc
            .get(path)
            .ok_or(StorageFault::Archive(ArchiveFault::EntryNotFound))?;
        if out.len() < bytes.len() {
            return Err(StorageFault::BufferTooSmall {
                required: bytes.len(),
                provided: out.len(),
            });
        }
        out[..bytes.len()].copy_from_slice(bytes);
        Ok(bytes.len())
    }

    fn write_data_entry(
        &mut self,
        cap: &DataCap,
        path: &ScopedPath,
        data: &[u8],
    ) -> Result<(), StorageFault> {
        self.verify_app_cap(cap.realm, cap.app, cap.install_gen)?;
        if !cap.mode.allows_write() {
            return Err(StorageFault::DataReadOnly);
        }
        self.write_data_internal(cap.realm, cap.app, path, data)
    }

    fn delete_data_entry(&mut self, cap: &DataCap, path: &ScopedPath) -> Result<(), StorageFault> {
        self.verify_app_cap(cap.realm, cap.app, cap.install_gen)?;
        if !cap.mode.allows_write() {
            return Err(StorageFault::DataReadOnly);
        }
        let mut arc = self.load_and_decrypt(cap.realm, cap.app, ContainerSpace::Data)?;
        let removed_len = arc.remove(path)? as u64;

        let commit_res = (|| -> Result<(), StorageFault> {
            self.encrypt_and_stage(cap.realm, cap.app, ContainerSpace::Data, &arc)?;
            self.store.commit()?;
            Ok(())
        })();
        if let Err(err) = commit_res {
            self.store.discard_batch();
            return Err(err);
        }
        self.quotas
            .commit_delta(cap.realm, cap.app, removed_len, 0, 1, 0)?;
        self.portals.revoke_for_file(cap.realm, cap.app, *path);
        Ok(())
    }

    fn list_data_entries(
        &mut self,
        cap: &DataCap,
        out: &mut [ScopedPath],
    ) -> Result<usize, StorageFault> {
        self.verify_app_cap(cap.realm, cap.app, cap.install_gen)?;
        let arc = self.load_and_decrypt(cap.realm, cap.app, ContainerSpace::Data)?;
        Ok(arc.list(out)?)
    }

    fn read_portal(&mut self, cap: &PortalCap, out: &mut [u8]) -> Result<usize, StorageFault> {
        let target = self.portals.authorize(cap, false)?;
        let arc =
            self.load_and_decrypt(target.realm(), target.owner_app(), ContainerSpace::Data)?;
        let bytes = arc
            .get(&target.path())
            .ok_or(StorageFault::Archive(ArchiveFault::EntryNotFound))?;
        if out.len() < bytes.len() {
            return Err(StorageFault::BufferTooSmall {
                required: bytes.len(),
                provided: out.len(),
            });
        }
        out[..bytes.len()].copy_from_slice(bytes);
        Ok(bytes.len())
    }

    fn write_portal(&mut self, cap: &PortalCap, data: &[u8]) -> Result<(), StorageFault> {
        let target = self.portals.authorize(cap, true)?;
        // A portal may only overwrite an existing granted file, never resurrect a deleted one
        let arc =
            self.load_and_decrypt(target.realm(), target.owner_app(), ContainerSpace::Data)?;
        if arc.get(&target.path()).is_none() {
            return Err(StorageFault::Archive(ArchiveFault::EntryNotFound));
        }
        self.write_data_internal(target.realm(), target.owner_app(), &target.path(), data)
    }
}

/// Composable decorator counting reads, writes, deletes, portal accesses, and denied operations.
pub struct CountedStorage<T> {
    inner: T,
    reads: u64,
    writes: u64,
    deletes: u64,
    portal_reads: u64,
    portal_writes: u64,
}

impl<T> CountedStorage<T> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: T) -> Self {
        Self {
            inner,
            reads: 0,
            writes: 0,
            deletes: 0,
            portal_reads: 0,
            portal_writes: 0,
        }
    }

    /// Borrows the wrapped storage service.
    #[must_use]
    pub const fn inner(&self) -> &T {
        &self.inner
    }

    /// Mutably borrows the wrapped storage service.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut T {
        &mut self.inner
    }

    /// Total container writes performed through this decorator.
    #[must_use]
    pub const fn writes(&self) -> u64 {
        self.writes
    }

    /// Total container deletes performed through this decorator.
    #[must_use]
    pub const fn deletes(&self) -> u64 {
        self.deletes
    }

    /// Total single-file portal writes performed through this decorator.
    #[must_use]
    pub const fn portal_writes(&self) -> u64 {
        self.portal_writes
    }

    /// Total container reads performed through this decorator.
    #[must_use]
    pub const fn reads(&self) -> u64 {
        self.reads
    }

    /// Total portal reads performed through this decorator.
    #[must_use]
    pub const fn portal_reads(&self) -> u64 {
        self.portal_reads
    }
}

impl<T: Storage> Storage for CountedStorage<T> {
    fn read_bundle_entry(
        &mut self,
        cap: &BundleCap,
        path: &ScopedPath,
        out: &mut [u8],
    ) -> Result<usize, StorageFault> {
        let n = self.inner.read_bundle_entry(cap, path, out)?;
        self.reads += 1;
        Ok(n)
    }

    fn list_bundle_entries(
        &mut self,
        cap: &BundleCap,
        out: &mut [ScopedPath],
    ) -> Result<usize, StorageFault> {
        self.inner.list_bundle_entries(cap, out)
    }

    fn read_data_entry(
        &mut self,
        cap: &DataCap,
        path: &ScopedPath,
        out: &mut [u8],
    ) -> Result<usize, StorageFault> {
        let n = self.inner.read_data_entry(cap, path, out)?;
        self.reads += 1;
        Ok(n)
    }

    fn write_data_entry(
        &mut self,
        cap: &DataCap,
        path: &ScopedPath,
        data: &[u8],
    ) -> Result<(), StorageFault> {
        self.inner.write_data_entry(cap, path, data)?;
        self.writes += 1;
        Ok(())
    }

    fn delete_data_entry(&mut self, cap: &DataCap, path: &ScopedPath) -> Result<(), StorageFault> {
        self.inner.delete_data_entry(cap, path)?;
        self.deletes += 1;
        Ok(())
    }

    fn list_data_entries(
        &mut self,
        cap: &DataCap,
        out: &mut [ScopedPath],
    ) -> Result<usize, StorageFault> {
        self.inner.list_data_entries(cap, out)
    }

    fn read_portal(&mut self, cap: &PortalCap, out: &mut [u8]) -> Result<usize, StorageFault> {
        let n = self.inner.read_portal(cap, out)?;
        self.portal_reads += 1;
        Ok(n)
    }

    fn write_portal(&mut self, cap: &PortalCap, data: &[u8]) -> Result<(), StorageFault> {
        self.inner.write_portal(cap, data)?;
        self.portal_writes += 1;
        Ok(())
    }
}

/// Narrow 4-method contract governing encrypted per-user realm lifecycle without inheriting
/// `ObjectStore` or mixing in device metadata I/O (`R14`, `R15`).
pub trait RealmVault {
    /// Registers a new encrypted realm with `quota` (initially locked).
    fn create_realm(&mut self, realm: RealmId, quota: QuotaLimit) -> Result<(), StorageFault>;

    /// Purges and permanently crypto-shreds `realm` plus its realm-scoped `local_roots`.
    fn purge_realm(&mut self, realm: RealmId, local_roots: &[RootId]) -> Result<(), StorageFault>;

    /// Unlocks `realm` with `key` as the sole active encrypted context.
    fn unlock_realm(&mut self, realm: RealmId, key: RealmKey) -> Result<(), StorageFault>;

    /// Locks the active realm, erasing its 256-bit key and clearing scratch buffers in RAM.
    fn lock_active_realm(&mut self);
}

/// Narrow 2-method contract persisting non-user device metadata (e.g. salted account directory)
/// strictly under validated [`DeviceRoot`] identifiers (`R14`).
pub trait DeviceRootStore {
    /// Persists non-user device metadata under `root` and commits atomically.
    fn store_device_root(
        &mut self,
        root: DeviceRoot,
        bytes: &[u8],
    ) -> Result<ContentHash, StorageFault>;

    /// Loads non-user device metadata from `root`, returning `Ok(None)` when absent.
    fn load_device_root(
        &mut self,
        root: DeviceRoot,
        out: &mut [u8],
    ) -> Result<Option<usize>, StorageFault>;
}

/// Zero-method composition marker uniting [`RealmVault`] and [`DeviceRootStore`] for single
/// trait-object handles (`&RefCell<dyn PersistentRealmVault>`) without inflating either contract.
pub trait PersistentRealmVault: RealmVault + DeviceRootStore {}

impl<T: RealmVault + DeviceRootStore + ?Sized> PersistentRealmVault for T {}

impl StorageFault {
    /// Maps a [`StorageFault`] onto the closest [`StoreFault`] at the [`ObjectStore`] boundary.
    #[must_use]
    pub const fn into_store_fault(self) -> StoreFault {
        match self {
            Self::Store(sf) => sf,
            Self::BufferTooSmall { required, provided }
            | Self::Crypto(CryptoFault::BufferTooSmall { required, provided }) => {
                StoreFault::BufferTooSmall { required, provided }
            }
            _ => StoreFault::InvalidObjectRoot,
        }
    }
}

/// Named envelope encapsulating [`RealmStorage`], its linear [`OwnerAdminCap`], the active user's
/// linear [`RealmCap`], and an in-struct scratch buffer (`R8`, `R15`) so callers see only
/// `&dyn ObjectStore` / `&dyn PersistentRealmVault`.
pub struct EncryptedRealmVault<
    S,
    C,
    const MAX_REALMS: usize = 8,
    const MAX_APPS: usize = 8,
    const MAX_PORTALS: usize = 8,
    const MAX_ENTRIES: usize = 8,
    const MAX_ARCHIVE: usize = 1024,
    const BUF_CAP: usize = 1536,
> {
    storage:
        RealmStorage<S, C, MAX_REALMS, MAX_APPS, MAX_PORTALS, MAX_ENTRIES, MAX_ARCHIVE, BUF_CAP>,
    owner_cap: OwnerAdminCap,
    active_realm: Option<RealmCap>,
    scratch: [u8; REALM_OBJECT_SCRATCH_CAP],
}

impl<
        S: ObjectStore,
        C: AeadCipher,
        const MAX_REALMS: usize,
        const MAX_APPS: usize,
        const MAX_PORTALS: usize,
        const MAX_ENTRIES: usize,
        const MAX_ARCHIVE: usize,
        const BUF_CAP: usize,
    >
    EncryptedRealmVault<S, C, MAX_REALMS, MAX_APPS, MAX_PORTALS, MAX_ENTRIES, MAX_ARCHIVE, BUF_CAP>
{
    /// Code-free primary constructor.
    const fn from_parts(
        storage: RealmStorage<
            S,
            C,
            MAX_REALMS,
            MAX_APPS,
            MAX_PORTALS,
            MAX_ENTRIES,
            MAX_ARCHIVE,
            BUF_CAP,
        >,
        owner_cap: OwnerAdminCap,
        active_realm: Option<RealmCap>,
        scratch: [u8; REALM_OBJECT_SCRATCH_CAP],
    ) -> Self {
        Self {
            storage,
            owner_cap,
            active_realm,
            scratch,
        }
    }

    /// Secondary constructor bootstrapping an encrypted [`EncryptedRealmVault`] over `store` with
    /// all realms initially locked.
    #[must_use]
    pub fn open(store: S, cipher: C, service_token: u64) -> Self {
        let (storage, owner_cap) = RealmStorage::bootstrap(store, cipher, service_token);
        Self::from_parts(storage, owner_cap, None, [0u8; REALM_OBJECT_SCRATCH_CAP])
    }

    /// Borrows the underlying [`RealmStorage`] immutably for diagnostics or tests.
    #[must_use]
    pub const fn storage(
        &self,
    ) -> &RealmStorage<S, C, MAX_REALMS, MAX_APPS, MAX_PORTALS, MAX_ENTRIES, MAX_ARCHIVE, BUF_CAP>
    {
        &self.storage
    }

    /// Currently unlocked [`RealmId`], or `None` while locked.
    #[must_use]
    pub fn active_realm(&self) -> Option<RealmId> {
        self.active_realm.as_ref().map(RealmCap::realm)
    }
}

impl<
        S: ObjectStore,
        C: AeadCipher,
        const MAX_REALMS: usize,
        const MAX_APPS: usize,
        const MAX_PORTALS: usize,
        const MAX_ENTRIES: usize,
        const MAX_ARCHIVE: usize,
        const BUF_CAP: usize,
    > ObjectStore
    for EncryptedRealmVault<
        S,
        C,
        MAX_REALMS,
        MAX_APPS,
        MAX_PORTALS,
        MAX_ENTRIES,
        MAX_ARCHIVE,
        BUF_CAP,
    >
{
    fn put_object(&mut self, data: &[u8]) -> Result<ContentHash, StoreFault> {
        let cap = self
            .active_realm
            .as_ref()
            .ok_or(StoreFault::InvalidObjectRoot)?;
        self.storage
            .seal_realm_object(cap, data, &[], &mut self.scratch)
            .map_err(StorageFault::into_store_fault)
    }

    fn put_linked_object(
        &mut self,
        data: &[u8],
        refs: &[ContentHash],
    ) -> Result<ContentHash, StoreFault> {
        let cap = self
            .active_realm
            .as_ref()
            .ok_or(StoreFault::InvalidObjectRoot)?;
        self.storage
            .seal_realm_object(cap, data, refs, &mut self.scratch)
            .map_err(StorageFault::into_store_fault)
    }

    fn read_object(&mut self, root: ContentHash, out: &mut [u8]) -> Result<usize, StoreFault> {
        let cap = self
            .active_realm
            .as_ref()
            .ok_or(StoreFault::InvalidObjectRoot)?;
        self.storage
            .open_realm_object(cap, root, out, &mut self.scratch)
            .map_err(StorageFault::into_store_fault)
    }

    fn set_root(&mut self, id: RootId, root: ContentHash) -> Result<(), StoreFault> {
        let cap = self
            .active_realm
            .as_ref()
            .ok_or(StoreFault::InvalidObjectRoot)?;
        self.storage
            .set_realm_root(cap, id, root)
            .map_err(StorageFault::into_store_fault)
    }

    fn remove_root(&mut self, id: RootId) -> Result<ContentHash, StoreFault> {
        let cap = self
            .active_realm
            .as_ref()
            .ok_or(StoreFault::InvalidObjectRoot)?;
        self.storage
            .remove_realm_root(cap, id)
            .map_err(StorageFault::into_store_fault)
    }

    fn resolve_root(&self, id: RootId) -> Option<ContentHash> {
        let cap = self.active_realm.as_ref()?;
        self.storage.resolve_realm_root(cap, id).ok().flatten()
    }

    fn pin_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        if self.active_realm.is_none() {
            return Err(StoreFault::InvalidObjectRoot);
        }
        self.storage.store_mut().pin_root(root)
    }

    fn unpin_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        if self.active_realm.is_none() {
            return Err(StoreFault::InvalidObjectRoot);
        }
        self.storage.store_mut().unpin_root(root)
    }

    fn stage_system_root(&mut self, _root: ContentHash) -> Result<(), StoreFault> {
        Err(StoreFault::InvalidObjectRoot)
    }

    fn confirm_system_root(&mut self) -> Result<(), StoreFault> {
        Err(StoreFault::NoPendingSystemRoot)
    }

    fn rollback_system_root(&mut self) -> Result<(), StoreFault> {
        Err(StoreFault::NoPendingSystemRoot)
    }

    fn begin_boot(&mut self) -> Result<BootTarget, StoreFault> {
        self.storage.store_mut().begin_boot()
    }

    fn commit(&mut self) -> Result<CommitReceipt, StoreFault> {
        let cap = self
            .active_realm
            .as_ref()
            .ok_or(StoreFault::InvalidObjectRoot)?;
        self.storage
            .commit_realm(cap)
            .map_err(StorageFault::into_store_fault)
    }

    fn discard_batch(&mut self) {
        self.storage.store_mut().discard_batch();
    }

    fn collect_garbage(&mut self) -> Result<GcReport, StoreFault> {
        self.storage.store_mut().collect_garbage()
    }

    fn stats(&self) -> StoreStats {
        self.storage.store().stats()
    }
}

impl<
        S: ObjectStore,
        C: AeadCipher,
        const MAX_REALMS: usize,
        const MAX_APPS: usize,
        const MAX_PORTALS: usize,
        const MAX_ENTRIES: usize,
        const MAX_ARCHIVE: usize,
        const BUF_CAP: usize,
    > RealmVault
    for EncryptedRealmVault<
        S,
        C,
        MAX_REALMS,
        MAX_APPS,
        MAX_PORTALS,
        MAX_ENTRIES,
        MAX_ARCHIVE,
        BUF_CAP,
    >
{
    fn create_realm(&mut self, realm: RealmId, quota: QuotaLimit) -> Result<(), StorageFault> {
        self.storage.create_realm(&self.owner_cap, realm, quota)
    }

    fn purge_realm(&mut self, realm: RealmId, local_roots: &[RootId]) -> Result<(), StorageFault> {
        if self
            .active_realm
            .as_ref()
            .is_some_and(|cap| cap.realm() == realm)
        {
            self.lock_active_realm();
        }
        self.storage
            .purge_realm_roots(&self.owner_cap, realm, local_roots)?;
        let _ = self.storage.collect_garbage();
        Ok(())
    }

    fn unlock_realm(&mut self, realm: RealmId, key: RealmKey) -> Result<(), StorageFault> {
        self.lock_active_realm();
        let cap = self.storage.unlock_realm(realm, key)?;
        self.active_realm = Some(cap);
        Ok(())
    }

    fn lock_active_realm(&mut self) {
        if let Some(cap) = self.active_realm.take() {
            let _ = self.storage.lock_realm(cap);
        }
        self.scratch.fill(0);
    }
}

impl<
        S: ObjectStore,
        C: AeadCipher,
        const MAX_REALMS: usize,
        const MAX_APPS: usize,
        const MAX_PORTALS: usize,
        const MAX_ENTRIES: usize,
        const MAX_ARCHIVE: usize,
        const BUF_CAP: usize,
    > DeviceRootStore
    for EncryptedRealmVault<
        S,
        C,
        MAX_REALMS,
        MAX_APPS,
        MAX_PORTALS,
        MAX_ENTRIES,
        MAX_ARCHIVE,
        BUF_CAP,
    >
{
    fn store_device_root(
        &mut self,
        root: DeviceRoot,
        bytes: &[u8],
    ) -> Result<ContentHash, StorageFault> {
        let store = self.storage.store_mut();
        let hash = store.put_object(bytes)?;
        store.set_root(root.root_id(), hash)?;
        store.commit()?;
        Ok(hash)
    }

    fn load_device_root(
        &mut self,
        root: DeviceRoot,
        out: &mut [u8],
    ) -> Result<Option<usize>, StorageFault> {
        let Some(hash) = self.storage.store().resolve_root(root.root_id()) else {
            return Ok(None);
        };
        let len = self.storage.store_mut().read_object(hash, out)?;
        Ok(Some(len))
    }
}

#[cfg(test)]
mod tests {
    use badger_store::{FakeRamDisk, LogStore};

    use super::*;
    use crate::crypto::ChaCha20Poly1305;

    type TestStore = LogStore<FakeRamDisk<128>, 128, 32, 16, 4>;
    type TestService = RealmStorage<TestStore, ChaCha20Poly1305, 4, 8, 8, 8, 1024, 1600>;

    fn make_service() -> (TestService, OwnerAdminCap) {
        let disk = FakeRamDisk::<128>::new();
        let store = LogStore::<_, 128, 32, 16, 4>::format(disk, 8).unwrap();
        RealmStorage::bootstrap(store, ChaCha20Poly1305::new(), 0xBADC_0FFE_CAFE_0001)
    }

    fn sample_bundle(elf: &[u8], manifest: &[u8]) -> ContainerArchive<8, 1024> {
        let mut arc = ContainerArchive::new();
        arc.put(ScopedPath::parse("bin/app.elf").unwrap(), elf)
            .unwrap();
        arc.put(ScopedPath::parse("manifest.toml").unwrap(), manifest)
            .unwrap();
        arc
    }

    #[test]
    fn bundle_and_data_confinement_upgrade_and_zero_residue_uninstall() {
        let (mut svc, owner) = make_service();
        let r1 = RealmId::new(1).unwrap();
        let app = AppId::new(100).unwrap();
        let key = RealmKey::derive_from_passphrase(b"alice-secret", b"salt-1", 4).unwrap();

        svc.create_realm(&owner, r1, QuotaLimit::new(2048, 16))
            .unwrap();
        let rcap = svc.unlock_realm(r1, key).unwrap();

        let bundle_v1 = sample_bundle(b"ELF-V1-CODE", b"caps=data");
        let receipt = svc
            .install_package(&rcap, app, 1, &bundle_v1, QuotaLimit::new(512, 8))
            .unwrap();

        // Bundle is readable via BundleCap, data/ is separate and mutable via DataCap
        let mut buf = [0u8; 64];
        let elf_path = ScopedPath::parse("bin/app.elf").unwrap();
        let n = svc
            .read_bundle_entry(&receipt.bundle_cap(), &elf_path, &mut buf)
            .unwrap();
        assert_eq!(&buf[..n], b"ELF-V1-CODE");

        let note_path = ScopedPath::parse("notes/hello.txt").unwrap();
        svc.write_data_entry(&receipt.data_cap(), &note_path, b"private-note")
            .unwrap();
        let m = svc
            .read_data_entry(&receipt.data_cap(), &note_path, &mut buf)
            .unwrap();
        assert_eq!(&buf[..m], b"private-note");

        // Upgrade replaces bundle/ atomically while preserving data/
        let bundle_v2 = sample_bundle(b"ELF-V2-UPGRADED", b"caps=data");
        svc.upgrade_package(&rcap, app, 2, &bundle_v2).unwrap();
        let n2 = svc
            .read_bundle_entry(&receipt.bundle_cap(), &elf_path, &mut buf)
            .unwrap();
        assert_eq!(&buf[..n2], b"ELF-V2-UPGRADED");
        let m2 = svc
            .read_data_entry(&receipt.data_cap(), &note_path, &mut buf)
            .unwrap();
        assert_eq!(&buf[..m2], b"private-note");

        // Uninstall drops both roots, invalidates caps, reclaims quota, and GC reclaims blocks
        svc.uninstall_package(&rcap, app).unwrap();
        assert_eq!(svc.realm_usage(r1), Some(QuotaUsage::new(0, 0)));
        assert_eq!(
            svc.read_data_entry(&receipt.data_cap(), &note_path, &mut buf),
            Err(StorageFault::AppNotFound(app))
        );
        let gc = svc.collect_garbage().unwrap();
        assert!(gc.reclaimed_blocks() > 0);
        assert_eq!(svc.store().stats().log_used(), 0);
    }

    #[test]
    fn encrypted_realms_isolate_users_and_crypto_shredding_erases_access() {
        let (mut svc, owner) = make_service();
        let alice = RealmId::new(1).unwrap();
        let bob = RealmId::new(2).unwrap();
        let app = AppId::new(7).unwrap();

        let alice_key = RealmKey::derive_from_passphrase(b"alice-pass", b"salt-a", 4).unwrap();
        let bob_key = RealmKey::derive_from_passphrase(b"bob-pass", b"salt-b", 4).unwrap();

        svc.create_realm(&owner, alice, QuotaLimit::new(2048, 16))
            .unwrap();
        svc.create_realm(&owner, bob, QuotaLimit::new(2048, 16))
            .unwrap();

        let alice_cap = svc.unlock_realm(alice, alice_key).unwrap();
        let bob_cap = svc.unlock_realm(bob, bob_key).unwrap();

        let bundle = sample_bundle(b"SECRET-ELF", b"manifest");
        let alice_rec = svc
            .install_package(&alice_cap, app, 1, &bundle, QuotaLimit::new(512, 8))
            .unwrap();
        let secret_path = ScopedPath::parse("diary.txt").unwrap();
        svc.write_data_entry(&alice_rec.data_cap(), &secret_path, b"TOP-SECRET-ALICE")
            .unwrap();

        // Snapshot raw encrypted root hash before shredding
        let raw_hash = svc
            .store()
            .resolve_root(root_id_for(alice, app, ContainerSpace::Data))
            .unwrap();
        let mut raw_envelope = [0u8; 1600];
        let raw_len = svc
            .store_mut()
            .read_object(raw_hash, &mut raw_envelope)
            .unwrap();
        // Plaintext must NEVER appear in the stored ciphertext envelope
        assert!(!raw_envelope[..raw_len]
            .windows(b"TOP-SECRET-ALICE".len())
            .any(|w| w == b"TOP-SECRET-ALICE"));

        // Bob cannot decrypt Alice's raw envelope with Bob's key
        let mut nonce_bytes = [0u8; NONCE_LEN];
        nonce_bytes.copy_from_slice(&raw_envelope[..NONCE_LEN]);
        let aad = TestService::build_aad(alice, app, ContainerSpace::Data);
        let mut out = [0u8; 1600];
        assert_eq!(
            ChaCha20Poly1305::new().open(
                &bob_key,
                AeadNonce::from_bytes(nonce_bytes),
                &aad,
                &raw_envelope[NONCE_LEN..raw_len],
                &mut out,
            ),
            Err(CryptoFault::AuthenticationFailed)
        );

        // Crypto-shred Alice's realm -> permanently irrecoverable, Bob unaffected
        svc.crypto_shred_realm(alice_cap).unwrap();
        assert_eq!(
            svc.unlock_realm(alice, alice_key),
            Err(StorageFault::RealmShredded(alice))
        );
        assert_eq!(
            svc.read_data_entry(&alice_rec.data_cap(), &secret_path, &mut out),
            Err(StorageFault::RealmShredded(alice))
        );

        // Bob can still install and use his own realm cleanly
        let bob_rec = svc
            .install_package(&bob_cap, app, 1, &bundle, QuotaLimit::new(512, 8))
            .unwrap();
        svc.write_data_entry(&bob_rec.data_cap(), &secret_path, b"BOB-OK")
            .unwrap();
        let n = svc
            .read_data_entry(&bob_rec.data_cap(), &secret_path, &mut out)
            .unwrap();
        assert_eq!(&out[..n], b"BOB-OK");
    }

    #[test]
    fn single_file_portal_and_quota_enforcement_and_counted_decorator() {
        let (svc, owner) = make_service();
        let mut counted = CountedStorage::new(svc);
        let r1 = RealmId::new(1).unwrap();
        let notes_app = AppId::new(10).unwrap();
        let viewer_app = AppId::new(20).unwrap();
        let key = RealmKey::derive_from_passphrase(b"user-pass", b"salt-u", 4).unwrap();

        counted
            .inner_mut()
            .create_realm(&owner, r1, QuotaLimit::new(128, 6))
            .unwrap();
        let rcap = counted.inner_mut().unlock_realm(r1, key).unwrap();

        let bundle = sample_bundle(b"ELF", b"M"); // 4 bytes, 2 entries
        let notes_rec = counted
            .inner_mut()
            .install_package(&rcap, notes_app, 1, &bundle, QuotaLimit::new(64, 4))
            .unwrap();

        let shared_file = ScopedPath::parse("report.txt").unwrap();
        let private_file = ScopedPath::parse("secret.txt").unwrap();
        counted
            .write_data_entry(&notes_rec.data_cap(), &shared_file, b"v1-report")
            .unwrap();
        counted
            .write_data_entry(&notes_rec.data_cap(), &private_file, b"do-not-share")
            .unwrap();

        // Exceeding container quota (64 bytes) is rejected without corrupting state
        assert!(matches!(
            counted.write_data_entry(&notes_rec.data_cap(), &shared_file, &[0xAA; 60]),
            Err(StorageFault::Quota(
                QuotaFault::ContainerBytesExceeded { .. }
            ))
        ));

        // Issue single-file ReadWrite portal to viewer_app for report.txt only
        let portal_rw = counted
            .inner_mut()
            .issue_portal(
                &rcap,
                notes_app,
                shared_file,
                viewer_app,
                PortalRights::ReadWrite,
            )
            .unwrap();
        let portal_ro = portal_rw.attenuate(PortalRights::ReadOnly).unwrap();

        let mut buf = [0u8; 64];
        let n = counted.read_portal(&portal_ro, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"v1-report");
        assert_eq!(
            counted.write_portal(&portal_ro, b"nope"),
            Err(StorageFault::Portal(PortalFault::ReadOnlyPortal))
        );
        counted.write_portal(&portal_rw, b"v2-edited").unwrap();
        let n2 = counted.read_portal(&portal_ro, &mut buf).unwrap();
        assert_eq!(&buf[..n2], b"v2-edited");
        assert_eq!(counted.writes(), 2);
        assert_eq!(counted.portal_writes(), 1);
        assert_eq!(counted.portal_reads(), 2);

        // Revoking portal immediately blocks further access
        counted
            .inner_mut()
            .revoke_portal(&rcap, portal_rw.id())
            .unwrap();
        assert_eq!(
            counted.read_portal(&portal_rw, &mut buf),
            Err(StorageFault::Portal(PortalFault::RevokedOrNotFound(
                portal_rw.id()
            )))
        );

        // Local ReadOnly container sharing via attenuated DataCap
        let shared_ro = counted
            .inner()
            .share_data_cap(&rcap, notes_app, AccessMode::ReadOnly)
            .unwrap();
        let n3 = counted
            .read_data_entry(&shared_ro, &private_file, &mut buf)
            .unwrap();
        assert_eq!(&buf[..n3], b"do-not-share");
        assert_eq!(
            counted.write_data_entry(&shared_ro, &private_file, b"tamper"),
            Err(StorageFault::DataReadOnly)
        );
    }

    #[test]
    fn owner_can_purge_realm_without_user_key_and_reclaim_all_space() {
        let (mut svc, owner) = make_service();
        let r1 = RealmId::new(1).unwrap();
        let app = AppId::new(5).unwrap();
        let key = RealmKey::derive_from_passphrase(b"private-user-pw", b"salt-5", 4).unwrap();

        svc.create_realm(&owner, r1, QuotaLimit::new(1024, 10))
            .unwrap();
        let rcap = svc.unlock_realm(r1, key).unwrap();
        let bundle = sample_bundle(b"BIN", b"MAN");
        svc.install_package(&rcap, app, 1, &bundle, QuotaLimit::new(512, 8))
            .unwrap();
        svc.lock_realm(rcap).unwrap();

        // Owner purges the locked realm without ever possessing the user's key
        svc.purge_realm(&owner, r1).unwrap();
        assert_eq!(svc.realm_usage(r1), Some(QuotaUsage::new(0, 0)));
        let gc = svc.collect_garbage().unwrap();
        assert!(gc.reclaimed_blocks() > 0);
        assert_eq!(svc.store().stats().log_used(), 0);
    }

    #[test]
    fn deleting_target_file_immediately_revokes_portal_and_blocks_resurrection() {
        let (mut svc, owner) = make_service();
        let r1 = RealmId::new(1).unwrap();
        let owner_app = AppId::new(11).unwrap();
        let viewer_app = AppId::new(22).unwrap();
        let key = RealmKey::derive_from_passphrase(b"pass-11", b"salt-11", 4).unwrap();

        svc.create_realm(&owner, r1, QuotaLimit::new(1024, 10))
            .unwrap();
        let rcap = svc.unlock_realm(r1, key).unwrap();
        let bundle = sample_bundle(b"ELF", b"M");
        let rec = svc
            .install_package(&rcap, owner_app, 1, &bundle, QuotaLimit::new(512, 8))
            .unwrap();

        let file = ScopedPath::parse("doc.txt").unwrap();
        svc.write_data_entry(&rec.data_cap(), &file, b"hello")
            .unwrap();
        let portal = svc
            .issue_portal(&rcap, owner_app, file, viewer_app, PortalRights::ReadWrite)
            .unwrap();
        assert_eq!(svc.active_portals(), 1);

        // Owner deletes doc.txt -> portal is revoked and cannot resurrect the file
        svc.delete_data_entry(&rec.data_cap(), &file).unwrap();
        assert_eq!(svc.active_portals(), 0);
        assert_eq!(
            svc.write_portal(&portal, b"resurrected"),
            Err(StorageFault::Portal(PortalFault::RevokedOrNotFound(
                portal.id()
            )))
        );
    }
}
