//! Encrypted per-user [`UserIntentProfile`] persistence in Elegant Objects style:
//! - Deterministic, versioned, zero-heap binary wire codec ([`PROFILE_MAGIC`],
//!   [`PROFILE_FORMAT_VERSION`], [`PROFILE_MAX_ENCODED_BYTES`]).
//! - Polymorphic [`ProfileVault`] contract backed by `badger-storage` encrypted user realms
//!   ([`RealmProfileVault`]) or an in-memory fake ([`FakeProfileVault`]).
//! - Composable Decorators:
//!   - [`CachedProfileVault`]: write-through in-memory cache avoiding redundant AEAD decrypts.
//!   - [`ReadOnlyProfileVault`]: enforces read-only sessions (e.g. guest or attenuated access).
//!   - [`AuditedProfileVault`]: records immutable [`ProfileAuditEvent`]s into any
//!     [`ProfileAuditSink`] (e.g. [`RingProfileLog`]).

use core::fmt;

use badger_abi::{LanguageTag, MAX_LANGUAGE_TAG_BYTES};
use badger_storage::{ArchiveFault, DataCap, ScopedPath, Storage, StorageFault};

use crate::{
    IntentKind, LearnedAssociation, UserIntentProfile, LOCAL_INTENT_COUNT, MAX_LEARNED_ASSOCIATIONS,
};

/// 4-byte magic prefix identifying a serialized [`UserIntentProfile`].
pub const PROFILE_MAGIC: &[u8; 4] = b"BGIP";

/// Wire format version for [`UserIntentProfile`] encoding (v2 includes per-entry [`LanguageTag`]).
pub const PROFILE_FORMAT_VERSION: u16 = 2;

/// Default relative path inside the desktop-shell's confined `data/` container.
pub const DEFAULT_PROFILE_PATH: &str = "intent/profile.bin";

/// Header size: `magic(4) + version(2) + reserved(2) + total_selections(4) + frecency(8) + len(2)`.
const HEADER_BYTES: usize = 4 + 2 + 2 + 4 + (LOCAL_INTENT_COUNT * 2) + 2;

/// Encoded size of a single `(language_len: u8, language_bytes: [u8; 8], token_hash: u64, intent_tag: u8, count: u16)` association.
const ENTRY_BYTES: usize = 1 + MAX_LANGUAGE_TAG_BYTES + 8 + 1 + 2;

/// Maximum serialized byte length of a [`UserIntentProfile`].
pub const PROFILE_MAX_ENCODED_BYTES: usize =
    HEADER_BYTES + (MAX_LEARNED_ASSOCIATIONS * ENTRY_BYTES);

/// Default capacity of [`RingProfileLog`].
pub const DEFAULT_PROFILE_AUDIT_CAP: usize = 32;

/// Typed failure returned by [`ProfileVault`] implementations and decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileFault {
    /// Caller buffer was too small to hold the serialized profile.
    BufferTooSmall { required: usize, provided: usize },
    /// Serialized profile payload was truncated or had trailing bytes.
    InvalidLength { expected: usize, actual: usize },
    /// Magic prefix did not match [`PROFILE_MAGIC`].
    InvalidMagic,
    /// Wire format version was not [`PROFILE_FORMAT_VERSION`].
    UnsupportedVersion(u16),
    /// Encoded association count exceeded [`MAX_LEARNED_ASSOCIATIONS`].
    AssociationCountExceeded(usize),
    /// Encoded intent tag did not map to a valid [`IntentKind`].
    UnknownIntentTag(u8),
    /// Encoded [`LanguageTag`] was malformed or corrupted.
    InvalidLanguageTag,
    /// Mutation was rejected by [`ReadOnlyProfileVault`].
    ReadOnly,
    /// Underlying `badger-storage` service failed (including `RealmLocked` / `RealmShredded`).
    Storage(StorageFault),
}

impl From<StorageFault> for ProfileFault {
    fn from(fault: StorageFault) -> Self {
        Self::Storage(fault)
    }
}

impl fmt::Display for ProfileFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BufferTooSmall { required, provided } => {
                write!(
                    f,
                    "profile buffer too small: need {required}, got {provided}"
                )
            }
            Self::InvalidLength { expected, actual } => {
                write!(
                    f,
                    "invalid profile length: expected {expected}, got {actual}"
                )
            }
            Self::InvalidMagic => f.write_str("invalid UserIntentProfile magic header"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported profile format version {v}"),
            Self::AssociationCountExceeded(n) => {
                write!(f, "profile association count {n} exceeds limit")
            }
            Self::UnknownIntentTag(tag) => write!(f, "unknown intent tag {tag}"),
            Self::InvalidLanguageTag => f.write_str("invalid language tag in UserIntentProfile"),
            Self::ReadOnly => f.write_str("profile vault is read-only"),
            Self::Storage(err) => write!(f, "profile storage fault: {err}"),
        }
    }
}

impl UserIntentProfile {
    /// Serializes this profile into `out`, returning the exact byte length written.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, ProfileFault> {
        let required = HEADER_BYTES + self.len * ENTRY_BYTES;
        if out.len() < required {
            return Err(ProfileFault::BufferTooSmall {
                required,
                provided: out.len(),
            });
        }

        let mut offset = 0usize;
        out[offset..offset + 4].copy_from_slice(PROFILE_MAGIC);
        offset += 4;
        out[offset..offset + 2].copy_from_slice(&PROFILE_FORMAT_VERSION.to_le_bytes());
        offset += 2;
        out[offset..offset + 2].copy_from_slice(&0u16.to_le_bytes());
        offset += 2;
        out[offset..offset + 4].copy_from_slice(&self.total_selections.to_le_bytes());
        offset += 4;
        for score in self.frecency {
            out[offset..offset + 2].copy_from_slice(&score.to_le_bytes());
            offset += 2;
        }
        out[offset..offset + 2].copy_from_slice(&(self.len as u16).to_le_bytes());
        offset += 2;

        for assoc in self.associations[..self.len].iter().flatten() {
            let (lang_bytes, lang_len) = assoc.language.to_wire();
            out[offset] = lang_len;
            offset += 1;
            out[offset..offset + MAX_LANGUAGE_TAG_BYTES].copy_from_slice(&lang_bytes);
            offset += MAX_LANGUAGE_TAG_BYTES;
            out[offset..offset + 8].copy_from_slice(&assoc.token_hash.to_le_bytes());
            offset += 8;
            out[offset] = assoc.intent.to_tag();
            offset += 1;
            out[offset..offset + 2].copy_from_slice(&assoc.count.to_le_bytes());
            offset += 2;
        }

        Ok(offset)
    }

    /// Decodes a [`UserIntentProfile`] from `bytes`, rejecting malformed or tampered payloads.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProfileFault> {
        if bytes.len() < HEADER_BYTES {
            return Err(ProfileFault::InvalidLength {
                expected: HEADER_BYTES,
                actual: bytes.len(),
            });
        }
        if &bytes[0..4] != PROFILE_MAGIC {
            return Err(ProfileFault::InvalidMagic);
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != PROFILE_FORMAT_VERSION {
            return Err(ProfileFault::UnsupportedVersion(version));
        }
        let reserved = u16::from_le_bytes([bytes[6], bytes[7]]);
        if reserved != 0 {
            return Err(ProfileFault::InvalidMagic);
        }

        let total_selections = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let mut offset = 12usize;
        let mut frecency = [0u16; LOCAL_INTENT_COUNT];
        for slot in &mut frecency {
            let raw = u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
            *slot = raw.min(Self::MAX_FRECENCY);
            offset += 2;
        }

        let len = usize::from(u16::from_le_bytes([bytes[offset], bytes[offset + 1]]));
        offset += 2;
        if len > MAX_LEARNED_ASSOCIATIONS {
            return Err(ProfileFault::AssociationCountExceeded(len));
        }

        let expected = HEADER_BYTES + len * ENTRY_BYTES;
        if bytes.len() != expected {
            return Err(ProfileFault::InvalidLength {
                expected,
                actual: bytes.len(),
            });
        }

        let mut associations = [None; MAX_LEARNED_ASSOCIATIONS];
        for slot in associations.iter_mut().take(len) {
            let lang_len = bytes[offset];
            offset += 1;
            let mut lang_bytes = [0u8; MAX_LANGUAGE_TAG_BYTES];
            lang_bytes.copy_from_slice(&bytes[offset..offset + MAX_LANGUAGE_TAG_BYTES]);
            offset += MAX_LANGUAGE_TAG_BYTES;
            let language = LanguageTag::from_wire(lang_bytes, lang_len)
                .map_err(|_| ProfileFault::InvalidLanguageTag)?;
            let token_hash = u64::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
                bytes[offset + 4],
                bytes[offset + 5],
                bytes[offset + 6],
                bytes[offset + 7],
            ]);
            offset += 8;
            let tag = bytes[offset];
            offset += 1;
            let intent = IntentKind::from_tag(tag).ok_or(ProfileFault::UnknownIntentTag(tag))?;
            let raw_count = u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
            if raw_count == 0 {
                return Err(ProfileFault::InvalidLength {
                    expected,
                    actual: bytes.len(),
                });
            }
            let count = raw_count.min(Self::MAX_TOKEN_COUNT);
            offset += 2;
            *slot = Some(LearnedAssociation {
                language,
                token_hash,
                intent,
                count,
            });
        }

        Ok(Self {
            associations,
            len,
            frecency,
            total_selections,
        })
    }
}

/// Polymorphic contract for persisting a user's [`UserIntentProfile`] inside an encrypted realm.
pub trait ProfileVault {
    /// Loads the persisted profile, or `Ok(None)` on a fresh cold-start realm.
    fn load(&mut self) -> Result<Option<UserIntentProfile>, ProfileFault>;

    /// Persists `profile`, replacing any previously stored snapshot.
    fn save(&mut self, profile: &UserIntentProfile) -> Result<(), ProfileFault>;

    /// Erases the persisted profile from the realm.
    fn erase(&mut self) -> Result<(), ProfileFault>;
}

impl<V: ProfileVault + ?Sized> ProfileVault for &mut V {
    fn load(&mut self) -> Result<Option<UserIntentProfile>, ProfileFault> {
        (**self).load()
    }

    fn save(&mut self, profile: &UserIntentProfile) -> Result<(), ProfileFault> {
        (**self).save(profile)
    }

    fn erase(&mut self) -> Result<(), ProfileFault> {
        (**self).erase()
    }
}

/// [`ProfileVault`] storing [`UserIntentProfile`] encrypted inside a user's `badger-storage`
/// `data/` container via an unforgeable [`DataCap`].
///
/// Crypto-shredding or locking the owning realm immediately revokes decryption access.
pub struct RealmProfileVault<S> {
    storage: S,
    data_cap: DataCap,
    path: ScopedPath,
}

impl<S> RealmProfileVault<S> {
    /// Primary code-free constructor binding `storage`, a container [`DataCap`], and a `path`.
    #[must_use]
    pub const fn with_path(storage: S, data_cap: DataCap, path: ScopedPath) -> Self {
        Self {
            storage,
            data_cap,
            path,
        }
    }

    /// Secondary constructor using the default [`DEFAULT_PROFILE_PATH`].
    pub fn new(storage: S, data_cap: DataCap) -> Result<Self, ProfileFault> {
        let path = ScopedPath::parse(DEFAULT_PROFILE_PATH)
            .map_err(|e| ProfileFault::Storage(StorageFault::Path(e)))?;
        Ok(Self::with_path(storage, data_cap, path))
    }

    /// Borrows the underlying `Storage` implementation.
    #[must_use]
    pub const fn storage(&self) -> &S {
        &self.storage
    }

    /// Mutably borrows the underlying `Storage` implementation.
    pub fn storage_mut(&mut self) -> &mut S {
        &mut self.storage
    }
}

impl<S: Storage> ProfileVault for RealmProfileVault<S> {
    fn load(&mut self) -> Result<Option<UserIntentProfile>, ProfileFault> {
        let mut buf = [0u8; PROFILE_MAX_ENCODED_BYTES];
        match self
            .storage
            .read_data_entry(&self.data_cap, &self.path, &mut buf)
        {
            Ok(len) => UserIntentProfile::decode(&buf[..len]).map(Some),
            Err(StorageFault::Archive(ArchiveFault::EntryNotFound)) => Ok(None),
            Err(err) => Err(ProfileFault::Storage(err)),
        }
    }

    fn save(&mut self, profile: &UserIntentProfile) -> Result<(), ProfileFault> {
        let mut buf = [0u8; PROFILE_MAX_ENCODED_BYTES];
        let len = profile.encode(&mut buf)?;
        self.storage
            .write_data_entry(&self.data_cap, &self.path, &buf[..len])
            .map_err(ProfileFault::from)
    }

    fn erase(&mut self) -> Result<(), ProfileFault> {
        match self.storage.delete_data_entry(&self.data_cap, &self.path) {
            Ok(()) | Err(StorageFault::Archive(ArchiveFault::EntryNotFound)) => Ok(()),
            Err(err) => Err(ProfileFault::Storage(err)),
        }
    }
}

/// Deterministic zero-heap in-memory [`ProfileVault`] fake for unit tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeProfileVault {
    stored: Option<UserIntentProfile>,
    loads: u32,
    saves: u32,
}

impl FakeProfileVault {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            stored: None,
            loads: 0,
            saves: 0,
        }
    }

    /// Number of `load` calls served by this fake.
    #[must_use]
    pub const fn load_count(&self) -> u32 {
        self.loads
    }

    /// Number of `save` calls served by this fake.
    #[must_use]
    pub const fn save_count(&self) -> u32 {
        self.saves
    }
}

impl ProfileVault for FakeProfileVault {
    fn load(&mut self) -> Result<Option<UserIntentProfile>, ProfileFault> {
        self.loads = self.loads.saturating_add(1);
        Ok(self.stored)
    }

    fn save(&mut self, profile: &UserIntentProfile) -> Result<(), ProfileFault> {
        self.saves = self.saves.saturating_add(1);
        self.stored = Some(*profile);
        Ok(())
    }

    fn erase(&mut self) -> Result<(), ProfileFault> {
        self.stored = None;
        Ok(())
    }
}

/// Write-through caching decorator wrapping any [`ProfileVault`] to avoid redundant AEAD
/// decryptions on repeated reads.
#[derive(Debug)]
pub struct CachedProfileVault<V> {
    origin: V,
    cached: Option<Option<UserIntentProfile>>,
}

impl<V> CachedProfileVault<V> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: V) -> Self {
        Self {
            origin,
            cached: None,
        }
    }

    /// Drops the in-memory cache so the next `load` reads fresh state from `origin`.
    pub fn invalidate(&mut self) {
        self.cached = None;
    }

    /// Borrows the wrapped [`ProfileVault`].
    #[must_use]
    pub const fn origin(&self) -> &V {
        &self.origin
    }

    /// Mutably borrows the wrapped [`ProfileVault`].
    pub fn origin_mut(&mut self) -> &mut V {
        &mut self.origin
    }
}

impl<V: ProfileVault> ProfileVault for CachedProfileVault<V> {
    fn load(&mut self) -> Result<Option<UserIntentProfile>, ProfileFault> {
        if let Some(hit) = self.cached {
            return Ok(hit);
        }
        let loaded = self.origin.load()?;
        self.cached = Some(loaded);
        Ok(loaded)
    }

    fn save(&mut self, profile: &UserIntentProfile) -> Result<(), ProfileFault> {
        self.origin.save(profile)?;
        self.cached = Some(Some(*profile));
        Ok(())
    }

    fn erase(&mut self) -> Result<(), ProfileFault> {
        self.origin.erase()?;
        self.cached = Some(None);
        Ok(())
    }
}

/// Read-only attenuation decorator wrapping any [`ProfileVault`].
///
/// Permits `load()` while rejecting `save()` and `erase()` with [`ProfileFault::ReadOnly`].
#[derive(Debug)]
pub struct ReadOnlyProfileVault<V> {
    origin: V,
}

impl<V> ReadOnlyProfileVault<V> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: V) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`ProfileVault`].
    #[must_use]
    pub const fn origin(&self) -> &V {
        &self.origin
    }
}

impl<V: ProfileVault> ProfileVault for ReadOnlyProfileVault<V> {
    fn load(&mut self) -> Result<Option<UserIntentProfile>, ProfileFault> {
        self.origin.load()
    }

    fn save(&mut self, _profile: &UserIntentProfile) -> Result<(), ProfileFault> {
        Err(ProfileFault::ReadOnly)
    }

    fn erase(&mut self) -> Result<(), ProfileFault> {
        Err(ProfileFault::ReadOnly)
    }
}

/// Immutable audit event emitted by [`AuditedProfileVault`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileAuditEvent {
    /// Profile was loaded (`found = false` indicates a cold start).
    Loaded { found: bool, selections: u32 },
    /// Profile snapshot was saved.
    Saved {
        selections: u32,
        associations: usize,
    },
    /// Profile snapshot was erased.
    Erased,
    /// A vault operation failed or was denied by policy.
    Denied(ProfileFault),
}

/// Sink contract receiving immutable [`ProfileAuditEvent`] records.
pub trait ProfileAuditSink {
    /// Appends one [`ProfileAuditEvent`].
    fn record(&mut self, event: ProfileAuditEvent);
}

/// Zero-heap ring buffer implementing [`ProfileAuditSink`].
#[derive(Debug)]
pub struct RingProfileLog<const N: usize = DEFAULT_PROFILE_AUDIT_CAP> {
    entries: [Option<ProfileAuditEvent>; N],
    head: usize,
    len: usize,
    total: u64,
}

impl<const N: usize> RingProfileLog<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            head: 0,
            len: 0,
            total: 0,
        }
    }

    /// Number of retained entries (`<= N`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no events have been recorded.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Total events ever recorded (including overwritten entries).
    #[must_use]
    pub const fn total_recorded(&self) -> u64 {
        self.total
    }

    /// Reads the `index`-th retained entry in FIFO order.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<ProfileAuditEvent> {
        if index >= self.len || N == 0 {
            return None;
        }
        let start = (self.head + N - self.len) % N;
        self.entries[(start + index) % N]
    }
}

impl<const N: usize> Default for RingProfileLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ProfileAuditSink for RingProfileLog<N> {
    fn record(&mut self, event: ProfileAuditEvent) {
        self.total = self.total.wrapping_add(1);
        if N == 0 {
            return;
        }
        self.entries[self.head] = Some(event);
        self.head = (self.head + 1) % N;
        if self.len < N {
            self.len += 1;
        }
    }
}

/// Auditing decorator wrapping any [`ProfileVault`] and emitting [`ProfileAuditEvent`]s.
#[derive(Debug)]
pub struct AuditedProfileVault<V, S> {
    origin: V,
    sink: S,
}

impl<V, S> AuditedProfileVault<V, S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: V, sink: S) -> Self {
        Self { origin, sink }
    }

    /// Borrows the wrapped [`ProfileVault`].
    #[must_use]
    pub const fn origin(&self) -> &V {
        &self.origin
    }

    /// Borrows the audit sink.
    #[must_use]
    pub const fn sink(&self) -> &S {
        &self.sink
    }
}

impl<V: ProfileVault, S: ProfileAuditSink> ProfileVault for AuditedProfileVault<V, S> {
    fn load(&mut self) -> Result<Option<UserIntentProfile>, ProfileFault> {
        match self.origin.load() {
            Ok(Some(profile)) => {
                self.sink.record(ProfileAuditEvent::Loaded {
                    found: true,
                    selections: profile.total_selections(),
                });
                Ok(Some(profile))
            }
            Ok(None) => {
                self.sink.record(ProfileAuditEvent::Loaded {
                    found: false,
                    selections: 0,
                });
                Ok(None)
            }
            Err(fault) => {
                self.sink.record(ProfileAuditEvent::Denied(fault));
                Err(fault)
            }
        }
    }

    fn save(&mut self, profile: &UserIntentProfile) -> Result<(), ProfileFault> {
        match self.origin.save(profile) {
            Ok(()) => {
                self.sink.record(ProfileAuditEvent::Saved {
                    selections: profile.total_selections(),
                    associations: profile.learned_count(),
                });
                Ok(())
            }
            Err(fault) => {
                self.sink.record(ProfileAuditEvent::Denied(fault));
                Err(fault)
            }
        }
    }

    fn erase(&mut self) -> Result<(), ProfileFault> {
        match self.origin.erase() {
            Ok(()) => {
                self.sink.record(ProfileAuditEvent::Erased);
                Ok(())
            }
            Err(fault) => {
                self.sink.record(ProfileAuditEvent::Denied(fault));
                Err(fault)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use badger_storage::{
        AppId, ChaCha20Poly1305, ContainerArchive, QuotaLimit, RealmId, RealmKey, RealmStorage,
    };
    use badger_store::{FakeRamDisk, LogStore};

    use super::*;
    use crate::Intents;

    type TestStore = LogStore<FakeRamDisk<128>, 128, 32, 16, 4>;
    type TestStorage = RealmStorage<TestStore, ChaCha20Poly1305, 4, 8, 8, 8, 1024, 1600>;

    fn make_storage() -> (TestStorage, badger_storage::OwnerAdminCap) {
        let disk = FakeRamDisk::<128>::new();
        let store = LogStore::<_, 128, 32, 16, 4>::format(disk, 8).unwrap();
        RealmStorage::bootstrap(store, ChaCha20Poly1305::new(), 0xBADC_0FFE_CAFE_1111)
    }

    #[test]
    fn binary_codec_roundtrips_and_rejects_corrupted_payloads() {
        let mut profile = UserIntentProfile::new();
        profile.record_selection_for(
            LanguageTag::DE,
            "monatsabrechnung",
            IntentKind::SpreadsheetCreate,
        );
        profile.record_selection_for(
            LanguageTag::DE,
            "monatsabrechnung",
            IntentKind::SpreadsheetCreate,
        );
        profile.record_selection_for(LanguageTag::EN, "journal", IntentKind::NoteCreate);
        assert_eq!(profile.associations_for(LanguageTag::DE), 1);
        assert_eq!(profile.associations_for(LanguageTag::EN), 1);

        let mut buf = [0u8; PROFILE_MAX_ENCODED_BYTES];
        let len = profile.encode(&mut buf).expect("encode");
        let decoded = UserIntentProfile::decode(&buf[..len]).expect("decode");
        assert_eq!(decoded, profile);

        // Corrupt language tag length byte -> InvalidLanguageTag
        let mut bad_lang = buf;
        bad_lang[HEADER_BYTES] = 99;
        assert_eq!(
            UserIntentProfile::decode(&bad_lang[..len]).unwrap_err(),
            ProfileFault::InvalidLanguageTag
        );

        // Corrupt magic
        let mut bad_magic = buf;
        bad_magic[0] ^= 0xff;
        assert_eq!(
            UserIntentProfile::decode(&bad_magic[..len]).unwrap_err(),
            ProfileFault::InvalidMagic
        );

        // Corrupt version
        let mut bad_ver = buf;
        bad_ver[4] = 99;
        assert_eq!(
            UserIntentProfile::decode(&bad_ver[..len]).unwrap_err(),
            ProfileFault::UnsupportedVersion(99)
        );

        // Trailing garbage rejected
        assert!(matches!(
            UserIntentProfile::decode(&buf[..len + 1]),
            Err(ProfileFault::InvalidLength { .. })
        ));
    }

    #[test]
    fn profile_persists_in_encrypted_realm_and_vanishes_on_crypto_shred() {
        let (mut storage, owner) = make_storage();
        let alice = RealmId::new(1).unwrap();
        let shell_app = AppId::new(42).unwrap();
        let key = RealmKey::derive_from_passphrase(b"alice-pass", b"salt-alice", 4).unwrap();

        storage
            .create_realm(&owner, alice, QuotaLimit::new(4096, 16))
            .unwrap();
        let rcap = storage.unlock_realm(alice, key).unwrap();

        let mut bundle = ContainerArchive::<8, 1024>::new();
        bundle
            .put(ScopedPath::parse("bin/app.elf").unwrap(), b"SHELL-ELF")
            .unwrap();
        let receipt = storage
            .install_package(&rcap, shell_app, 1, &bundle, QuotaLimit::new(2048, 8))
            .unwrap();

        // Cold start returns Ok(None), then train & persist inside encrypted realm
        {
            let mut vault = RealmProfileVault::new(&mut storage, receipt.data_cap()).unwrap();
            assert_eq!(vault.load().unwrap(), None);

            // Train personal vocabulary and save into encrypted realm
            let mut engine = Intents::new();
            engine.record_selection("monatsabrechnung", IntentKind::SpreadsheetCreate);
            engine.record_selection("monatsabrechnung", IntentKind::SpreadsheetCreate);
            vault.save(engine.profile()).unwrap();

            // Simulate restart: new engine loads persisted profile and immediately predicts locally
            let restored = vault.load().unwrap().expect("persisted profile");
            let restarted_engine = Intents::with_profile(restored);
            assert_eq!(
                restarted_engine
                    .rank("monatsabrechnung")
                    .top()
                    .unwrap()
                    .intent(),
                IntentKind::SpreadsheetCreate
            );
        }

        // Crypto-shred Alice's realm -> profile is permanently unreadable
        storage.crypto_shred_realm(rcap).unwrap();

        let mut shredded_vault = RealmProfileVault::new(&mut storage, receipt.data_cap()).unwrap();
        assert_eq!(
            shredded_vault.load().unwrap_err(),
            ProfileFault::Storage(StorageFault::RealmShredded(alice))
        );
    }

    #[test]
    fn stacked_profile_vault_decorators_cache_enforce_readonly_and_audit() {
        let fake = FakeProfileVault::new();
        let cached = CachedProfileVault::new(fake);
        let mut audited = AuditedProfileVault::new(cached, RingProfileLog::<8>::new());

        assert_eq!(audited.load().unwrap(), None);
        // Second load hits cache -> underlying FakeProfileVault still sees only 1 load!
        assert_eq!(audited.load().unwrap(), None);
        assert_eq!(audited.origin().origin().load_count(), 1);

        let mut profile = UserIntentProfile::new();
        profile.record_selection("steuer", IntentKind::SpreadsheetCreate);
        audited.save(&profile).unwrap();
        assert_eq!(audited.load().unwrap(), Some(profile));
        assert_eq!(audited.origin().origin().load_count(), 1);
        assert_eq!(audited.origin().origin().save_count(), 1);

        // Read-only decorator denies writes and audits the denial
        let mut ro_owned = AuditedProfileVault::new(
            ReadOnlyProfileVault::new(FakeProfileVault::new()),
            RingProfileLog::<8>::new(),
        );
        assert_eq!(ro_owned.load().unwrap(), None);
        assert_eq!(ro_owned.save(&profile).unwrap_err(), ProfileFault::ReadOnly);
        assert_eq!(
            ro_owned.sink().get(1),
            Some(ProfileAuditEvent::Denied(ProfileFault::ReadOnly))
        );
    }
}
