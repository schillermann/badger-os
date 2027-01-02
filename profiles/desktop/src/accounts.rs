//! Persistent multi-user account directory ([`AccountRegistry`]), validated [`AccountName`],
//! shared [`AccountNameBuffer`], zeroizing [`PassphraseBuffer`], and cohesive [`AccountVault`]
//! persistence boundary (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use core::fmt;

use badger_abi::{CapSlot, ChannelHandle};
use badger_privacy::{
    AuthFault, OperatorConsole, PassphraseDigest, PersistedUserRecord, UserId, UserSession,
};
use badger_storage::{
    CryptoFault, DeviceRoot, PersistentRealmVault, QuotaLimit, RealmId, RealmKey, RootId,
    StorageFault,
};
use badger_store::{Sha256, HASH_LEN};

/// Validated non-user `badger-store` metadata root storing the salted multi-user account registry
/// (bit 63 = 0; never holds plaintext passwords or user files).
pub const DEVICE_ACCOUNTS_ROOT: DeviceRoot = match DeviceRoot::new(RootId::new(0x0001_0001)) {
    Some(root) => root,
    None => panic!("DEVICE_ACCOUNTS_ROOT must have bit 63 cleared"),
};

/// Maximum registered desktop user accounts persisted in [`AccountRegistry`].
pub const MAX_DESKTOP_ACCOUNTS: usize = 8;

/// Maximum printable ASCII length of a user display name (`24` bytes).
pub const MAX_ACCOUNT_NAME_LEN: usize = 24;

/// Default per-user encrypted realm storage quota (`16 MiB`, `256` entries).
pub const DEFAULT_REALM_QUOTA: QuotaLimit = QuotaLimit::new(16 * 1024 * 1024, 256);

/// Domain-separated SHA-256 KDF stretching rounds deriving a 256-bit [`RealmKey`] from a user's
/// passphrase and per-user salt (fast on Atom N570 while resisting casual offline guessing).
pub const REALM_KDF_ROUNDS: u32 = 1024;

/// Default volatile-RAM Device Owner account name provisioned strictly in Live-Demo sessions.
pub const LIVE_DEMO_OWNER_NAME: &str = "Demo";

/// Opaque volatile-RAM session secret derived exclusively for passwordless Live-Demo sessions so
/// `AccountVault`, `EncryptedRealmVault`, and `OperatorConsole` keep one uniform cryptographic
/// contract with zero hardcoded user passwords (`G1`, `G5`, `R14`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct EphemeralDemoSecret {
    bytes: [u8; HASH_LEN],
}

impl EphemeralDemoSecret {
    /// Code-free primary constructor wrapping raw digest bytes.
    #[must_use]
    const fn from_bytes(bytes: [u8; HASH_LEN]) -> Self {
        Self { bytes }
    }

    /// Secondary constructor deriving an opaque volatile-RAM secret from `console_id`.
    #[must_use]
    pub fn derive(console_id: u64) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"badger-live-demo-ephemeral-v1");
        hasher.update(&console_id.to_le_bytes());
        Self::from_bytes(*hasher.finalize().as_bytes())
    }

    /// Opaque secret bytes passed strictly to internal `SessionAuth` / `RealmKey` boundaries.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for EphemeralDemoSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EphemeralDemoSecret([REDACTED])")
    }
}

/// Cohesive immutable bundle produced by [`AccountVault::provision_live_demo`] pairing the
/// volatile account directory, unlocked authority, initial linear [`UserSession`], and opaque
/// [`EphemeralDemoSecret`] (strictly 4 cohesive fields, zero loose 4-tuples, `R14`).
pub struct LiveDemoProvision {
    accounts: AccountRegistry,
    authority: crate::DesktopAuthority,
    session: UserSession,
    secret: EphemeralDemoSecret,
}

impl LiveDemoProvision {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        accounts: AccountRegistry,
        authority: crate::DesktopAuthority,
        session: UserSession,
        secret: EphemeralDemoSecret,
    ) -> Self {
        Self {
            accounts,
            authority,
            session,
            secret,
        }
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        AccountRegistry,
        crate::DesktopAuthority,
        UserSession,
        EphemeralDemoSecret,
    ) {
        (self.accounts, self.authority, self.session, self.secret)
    }
}

/// Fixed 8-byte wire magic identifying a serialized [`AccountRegistry`] (`v1`).
const ACCOUNTS_MAGIC: [u8; 8] = *b"BDGRACC1";
const ACCOUNTS_FORMAT_VERSION: u16 = 1;
const ACCOUNTS_HEADER_LEN: usize = 8 + 2 + 8 + 4 + 4 + 1; // 27 bytes
const ACCOUNT_ENTRY_WIRE_LEN: usize = 4 + 2 + 8 + HASH_LEN + 8 + 4 + 1 + MAX_ACCOUNT_NAME_LEN; // 83 bytes
/// Worst-case encoded size of [`AccountRegistry`] (`27 + 8 * 83 = 691` bytes).
pub const ACCOUNTS_MAX_WIRE_BYTES: usize =
    ACCOUNTS_HEADER_LEN + MAX_DESKTOP_ACCOUNTS * ACCOUNT_ENTRY_WIRE_LEN;

/// Typed failure raised when validating, mutating, or decoding persistent user accounts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountFault {
    /// Display name is empty, too long, or contains control/non-ASCII characters.
    InvalidName,
    /// Another account already uses this display name (case-insensitive).
    DuplicateName,
    /// Account table reached [`MAX_DESKTOP_ACCOUNTS`].
    TableFull,
    /// Target user was not found in the registry.
    NotFound(UserId),
    /// Device Owner account cannot be removed.
    CannotDeleteOwner,
    /// Output buffer too small for wire serialization.
    BufferTooSmall,
    /// Wire payload failed magic, version, length, or invariant checks.
    CorruptRegistry,
}

/// Private fixed-capacity UTF-8 byte slot shared by [`AccountNameBuffer`] and [`PassphraseBuffer`]
/// (zero duplicated UTF-8 push/pop/zeroize logic).
struct Utf8Slot<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Utf8Slot<N> {
    const fn empty() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    const fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    fn char_count(&self) -> usize {
        self.bytes[..self.len]
            .iter()
            .filter(|&&b| (b & 0xC0) != 0x80)
            .count()
    }

    fn push_char(&mut self, ch: char) -> bool {
        if ch.is_control() {
            return false;
        }
        let mut encoded = [0u8; 4];
        let src = ch.encode_utf8(&mut encoded).as_bytes();
        if self.len.saturating_add(src.len()) > N {
            return false;
        }
        self.bytes[self.len..self.len + src.len()].copy_from_slice(src);
        self.len += src.len();
        true
    }

    fn pop(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        let mut next_len = self.len - 1;
        while next_len > 0 && (self.bytes[next_len] & 0xC0) == 0x80 {
            next_len -= 1;
        }
        self.bytes[next_len..self.len].fill(0);
        self.len = next_len;
        true
    }

    fn clear(&mut self) -> bool {
        let had = self.len > 0;
        self.bytes.fill(0);
        self.len = 0;
        had
    }

    fn take(&mut self) -> Self {
        let mut out = Self::empty();
        out.bytes[..self.len].copy_from_slice(&self.bytes[..self.len]);
        out.len = self.len;
        self.clear();
        out
    }
}

/// Shared editable fixed-capacity UTF-8 username buffer reused by First-Boot Setup and the
/// Operator Console Create-User form.
pub(crate) struct AccountNameBuffer {
    slot: Utf8Slot<MAX_ACCOUNT_NAME_LEN>,
}

impl AccountNameBuffer {
    pub(crate) const fn empty() -> Self {
        Self {
            slot: Utf8Slot::empty(),
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        self.slot.as_str()
    }

    pub(crate) fn push_char(&mut self, ch: char) -> bool {
        self.slot.push_char(ch)
    }

    pub(crate) fn pop(&mut self) -> bool {
        self.slot.pop()
    }

    pub(crate) fn clear(&mut self) -> bool {
        self.slot.clear()
    }

    pub(crate) fn parse(&self) -> Result<AccountName, AccountFault> {
        AccountName::parse(self.as_str())
    }
}

/// Encapsulated fixed-capacity UTF-8 passphrase buffer that zeroizes its memory on clear and [`Drop`].
pub(crate) struct PassphraseBuffer {
    slot: Utf8Slot<64>,
}

impl PassphraseBuffer {
    pub(crate) const fn empty() -> Self {
        Self {
            slot: Utf8Slot::empty(),
        }
    }

    /// Number of typed Unicode scalar values (used for masked `*` display).
    pub(crate) fn len(&self) -> usize {
        self.slot.char_count()
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.slot.is_empty()
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.slot.as_bytes()
    }

    pub(crate) fn push_char(&mut self, ch: char) -> bool {
        self.slot.push_char(ch)
    }

    pub(crate) fn pop(&mut self) -> bool {
        self.slot.pop()
    }

    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }

    pub(crate) fn take(&mut self) -> Self {
        Self {
            slot: self.slot.take(),
        }
    }

    pub(crate) fn zeroize(&mut self) {
        let _ = self.slot.clear();
    }
}

impl Drop for PassphraseBuffer {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// Validated, zero-heap, immutable user display name (`1..=24` UTF-8 bytes, printable characters).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountName {
    bytes: [u8; MAX_ACCOUNT_NAME_LEN],
    len: u8,
}

impl AccountName {
    const fn from_parts(bytes: [u8; MAX_ACCOUNT_NAME_LEN], len: u8) -> Self {
        Self { bytes, len }
    }

    /// Parses and validates a trimmed printable UTF-8 account name (`1..=24` bytes).
    pub fn parse(raw: &str) -> Result<Self, AccountFault> {
        let trimmed = raw.trim();
        let src = trimmed.as_bytes();
        if src.is_empty() || src.len() > MAX_ACCOUNT_NAME_LEN {
            return Err(AccountFault::InvalidName);
        }
        if !trimmed.chars().all(|c| !c.is_control()) {
            return Err(AccountFault::InvalidName);
        }
        let mut bytes = [0u8; MAX_ACCOUNT_NAME_LEN];
        bytes[..src.len()].copy_from_slice(src);
        Ok(Self::from_parts(bytes, src.len() as u8))
    }

    /// Borrowed display name string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len as usize]).unwrap_or("")
    }

    /// Case-insensitive comparison preventing duplicate usernames like `"Alice"` and `"alice"`.
    #[must_use]
    pub fn matches_ignore_ascii_case(&self, other: &Self) -> bool {
        self.as_str().eq_ignore_ascii_case(other.as_str())
    }
}

/// Tiny little-endian wire writer eliminating manual cursor arithmetic in account encoding.
struct WireWriter<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl<'a> WireWriter<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn written(&self) -> usize {
        self.pos
    }

    fn put_bytes(&mut self, bytes: &[u8]) -> Result<(), AccountFault> {
        let end = self
            .pos
            .checked_add(bytes.len())
            .ok_or(AccountFault::BufferTooSmall)?;
        if end > self.buf.len() {
            return Err(AccountFault::BufferTooSmall);
        }
        self.buf[self.pos..end].copy_from_slice(bytes);
        self.pos = end;
        Ok(())
    }

    fn put_u8(&mut self, value: u8) -> Result<(), AccountFault> {
        self.put_bytes(&[value])
    }

    fn put_u16(&mut self, value: u16) -> Result<(), AccountFault> {
        self.put_bytes(&value.to_le_bytes())
    }

    fn put_u32(&mut self, value: u32) -> Result<(), AccountFault> {
        self.put_bytes(&value.to_le_bytes())
    }

    fn put_u64(&mut self, value: u64) -> Result<(), AccountFault> {
        self.put_bytes(&value.to_le_bytes())
    }
}

/// Tiny little-endian wire reader eliminating manual cursor indexing in account decoding.
struct WireReader<'a> {
    raw: &'a [u8],
    pos: usize,
}

impl<'a> WireReader<'a> {
    const fn new(raw: &'a [u8]) -> Self {
        Self { raw, pos: 0 }
    }

    fn take_slice(&mut self, len: usize) -> Result<&'a [u8], AccountFault> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(AccountFault::CorruptRegistry)?;
        if end > self.raw.len() {
            return Err(AccountFault::CorruptRegistry);
        }
        let slice = &self.raw[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn take_array<const N: usize>(&mut self) -> Result<[u8; N], AccountFault> {
        let slice = self.take_slice(N)?;
        let mut out = [0u8; N];
        out.copy_from_slice(slice);
        Ok(out)
    }

    fn take_u8(&mut self) -> Result<u8, AccountFault> {
        Ok(self.take_array::<1>()?[0])
    }

    fn take_u16(&mut self) -> Result<u16, AccountFault> {
        Ok(u16::from_le_bytes(self.take_array::<2>()?))
    }

    fn take_u32(&mut self) -> Result<u32, AccountFault> {
        Ok(u32::from_le_bytes(self.take_array::<4>()?))
    }

    fn take_u64(&mut self) -> Result<u64, AccountFault> {
        Ok(u64::from_le_bytes(self.take_array::<8>()?))
    }
}

/// Immutable persisted user account binding display [`AccountName`] to salted
/// [`PersistedUserRecord`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountEntry {
    name: AccountName,
    record: PersistedUserRecord,
}

impl AccountEntry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(name: AccountName, record: PersistedUserRecord) -> Self {
        Self { name, record }
    }

    /// Display name of this account.
    #[must_use]
    pub const fn name(&self) -> &AccountName {
        &self.name
    }

    /// Display name as `&str`.
    #[must_use]
    pub fn label(&self) -> &str {
        self.name.as_str()
    }

    /// Salted credential metadata record.
    #[must_use]
    pub const fn record(&self) -> PersistedUserRecord {
        self.record
    }

    /// Non-zero user identifier.
    #[must_use]
    pub const fn user(&self) -> UserId {
        self.record.user()
    }

    /// Isolated user realm identifier.
    #[must_use]
    pub const fn realm(&self) -> RealmId {
        self.record.realm()
    }

    /// Deterministic scoped IPC channel handle for this account.
    #[must_use]
    pub const fn channel(&self) -> ChannelHandle {
        ChannelHandle::new(CapSlot::new(self.record.realm().raw()))
    }

    /// Derives this user's 256-bit [`RealmKey`] from `passphrase` and the persisted per-user salt.
    pub fn derive_realm_key(&self, passphrase: &[u8]) -> Result<RealmKey, CryptoFault> {
        let mut salt_buf = [0u8; 16];
        salt_buf[0..8].copy_from_slice(&self.record.salt().to_le_bytes());
        salt_buf[8..12].copy_from_slice(&self.record.user().raw().to_le_bytes());
        salt_buf[12..14].copy_from_slice(&self.record.realm().raw().to_le_bytes());
        salt_buf[14..16].copy_from_slice(b"RK");
        RealmKey::derive_from_passphrase(passphrase, &salt_buf, REALM_KDF_ROUNDS)
    }

    fn encode_into(&self, writer: &mut WireWriter<'_>) -> Result<(), AccountFault> {
        let rec = self.record;
        writer.put_u32(rec.user().raw())?;
        writer.put_u16(rec.realm().raw())?;
        writer.put_u64(rec.salt())?;
        writer.put_bytes(rec.digest().as_bytes())?;
        writer.put_u64(rec.quota().max_bytes())?;
        writer.put_u32(rec.quota().max_entries())?;
        let name_bytes = self.label().as_bytes();
        writer.put_u8(name_bytes.len() as u8)?;
        let mut padded = [0u8; MAX_ACCOUNT_NAME_LEN];
        padded[..name_bytes.len()].copy_from_slice(name_bytes);
        writer.put_bytes(&padded)
    }

    fn decode_from(reader: &mut WireReader<'_>) -> Result<Self, AccountFault> {
        let user = UserId::new(reader.take_u32()?).map_err(|_| AccountFault::CorruptRegistry)?;
        let realm = RealmId::new(reader.take_u16()?).ok_or(AccountFault::CorruptRegistry)?;
        let salt = reader.take_u64()?;
        let digest = PassphraseDigest::from_bytes(reader.take_array::<HASH_LEN>()?);
        let max_bytes = reader.take_u64()?;
        let max_entries = reader.take_u32()?;
        let name_len = usize::from(reader.take_u8()?);
        let padded = reader.take_array::<MAX_ACCOUNT_NAME_LEN>()?;
        if name_len == 0 || name_len > MAX_ACCOUNT_NAME_LEN {
            return Err(AccountFault::CorruptRegistry);
        }
        let name_str =
            core::str::from_utf8(&padded[..name_len]).map_err(|_| AccountFault::CorruptRegistry)?;
        let name = AccountName::parse(name_str).map_err(|_| AccountFault::CorruptRegistry)?;
        let record = PersistedUserRecord::new(
            user,
            realm,
            salt,
            digest,
            QuotaLimit::new(max_bytes, max_entries),
        );
        Ok(Self::new(name, record))
    }
}

/// Pure in-memory multi-user account directory (strictly salted digests, zero plaintext
/// passphrases, zero storage I/O coupling).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountRegistry {
    console_id: u64,
    owner: UserId,
    next_id: u32,
    entries: [Option<AccountEntry>; MAX_DESKTOP_ACCOUNTS],
}

impl AccountRegistry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(
        console_id: u64,
        owner: UserId,
        next_id: u32,
        entries: [Option<AccountEntry>; MAX_DESKTOP_ACCOUNTS],
    ) -> Self {
        Self {
            console_id,
            owner,
            next_id,
            entries,
        }
    }

    /// Secondary constructor provisioning a fresh device with its initial Device Owner account
    /// (`UserId(1)`, `RealmId(1)`) and returning both the [`AccountRegistry`] and a live
    /// [`OperatorConsole`].
    pub fn bootstrap_owner(
        console_id: u64,
        owner_name: AccountName,
        owner_passphrase: &[u8],
    ) -> Result<
        (
            Self,
            OperatorConsole<MAX_DESKTOP_ACCOUNTS, MAX_DESKTOP_ACCOUNTS>,
        ),
        AuthFault,
    > {
        let owner_user = UserId::new(1)?;
        let owner_realm = RealmId::new(1).ok_or(AuthFault::InvalidUserId)?;
        let op = OperatorConsole::<MAX_DESKTOP_ACCOUNTS, MAX_DESKTOP_ACCOUNTS>::bootstrap(
            console_id,
            owner_user,
            owner_realm,
            owner_passphrase,
            DEFAULT_REALM_QUOTA,
        )?;
        let record = op
            .persisted_record(owner_user)
            .ok_or(AuthFault::UserNotFound(owner_user))?;
        let mut entries = [None; MAX_DESKTOP_ACCOUNTS];
        entries[0] = Some(AccountEntry::new(owner_name, record));
        Ok((Self::from_parts(console_id, owner_user, 2, entries), op))
    }

    /// Hardware Trusted-Path console seed bound to this device.
    #[must_use]
    pub const fn console_id(&self) -> u64 {
        self.console_id
    }

    /// Immutable Device Owner [`UserId`].
    #[must_use]
    pub const fn owner(&self) -> UserId {
        self.owner
    }

    /// Returns `true` when `user` is the Device Owner.
    #[must_use]
    pub fn is_owner(&self, user: UserId) -> bool {
        self.owner == user
    }

    /// Number of currently registered user accounts.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.iter().flatten().count()
    }

    /// Returns `true` if no accounts are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the `index`-th active account (`0..self.len()`).
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&AccountEntry> {
        self.entries.iter().flatten().nth(index)
    }

    /// Looks up a registered account by [`UserId`].
    #[must_use]
    pub fn find_by_user(&self, user: UserId) -> Option<&AccountEntry> {
        self.entries.iter().flatten().find(|e| e.user() == user)
    }

    /// Returns `true` when any registered account already uses `name` (case-insensitive).
    #[must_use]
    pub fn contains_name(&self, name: &AccountName) -> bool {
        self.entries
            .iter()
            .flatten()
            .any(|e| e.name().matches_ignore_ascii_case(name))
    }

    /// Allocates the next monotonic non-zero `(UserId, RealmId)` pair (never reusing deleted IDs).
    #[must_use]
    pub fn allocate_next_ids(&mut self) -> Option<(UserId, RealmId)> {
        let raw = self.next_id;
        let realm_u16 = u16::try_from(raw).ok()?;
        let user = UserId::new(raw).ok()?;
        let realm = RealmId::new(realm_u16)?;
        self.next_id = raw.checked_add(1)?;
        Some((user, realm))
    }

    /// Inserts a newly created account entry after checking uniqueness and capacity.
    pub fn insert(&mut self, entry: AccountEntry) -> Result<(), AccountFault> {
        if self.contains_name(entry.name()) {
            return Err(AccountFault::DuplicateName);
        }
        let slot = self
            .entries
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(AccountFault::TableFull)?;
        *slot = Some(entry);
        Ok(())
    }

    /// Removes a non-owner account from the registry, returning its removed [`AccountEntry`].
    pub fn remove(&mut self, user: UserId) -> Result<AccountEntry, AccountFault> {
        if user == self.owner {
            return Err(AccountFault::CannotDeleteOwner);
        }
        let pos = self
            .entries
            .iter()
            .position(|slot| slot.is_some_and(|e| e.user() == user))
            .ok_or(AccountFault::NotFound(user))?;
        let removed = self.entries[pos]
            .take()
            .ok_or(AccountFault::NotFound(user))?;
        let mut compacted = [None; MAX_DESKTOP_ACCOUNTS];
        for (dst, entry) in self.entries.into_iter().flatten().enumerate() {
            compacted[dst] = Some(entry);
        }
        self.entries = compacted;
        Ok(removed)
    }

    /// Reconstructs an [`OperatorConsole`] populated with all persisted account digests.
    pub fn into_operator_console(
        &self,
    ) -> Result<OperatorConsole<MAX_DESKTOP_ACCOUNTS, MAX_DESKTOP_ACCOUNTS>, AuthFault> {
        let placeholder = PersistedUserRecord::new(
            self.owner,
            RealmId::new(1).expect("realm 1"),
            0,
            PassphraseDigest::from_bytes([0u8; HASH_LEN]),
            DEFAULT_REALM_QUOTA,
        );
        let mut dense = [placeholder; MAX_DESKTOP_ACCOUNTS];
        let mut count = 0usize;
        for entry in self.entries.iter().flatten() {
            dense[count] = entry.record();
            count += 1;
        }
        OperatorConsole::restore_persisted(self.console_id, self.owner, &dense[..count])
    }

    /// Encodes this registry into canonical versioned wire bytes (`"BDGRACC1"`).
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, AccountFault> {
        let count = self.len();
        let mut writer = WireWriter::new(out);
        writer.put_bytes(&ACCOUNTS_MAGIC)?;
        writer.put_u16(ACCOUNTS_FORMAT_VERSION)?;
        writer.put_u64(self.console_id)?;
        writer.put_u32(self.owner.raw())?;
        writer.put_u32(self.next_id)?;
        writer.put_u8(count as u8)?;
        for entry in self.entries.iter().flatten() {
            entry.encode_into(&mut writer)?;
        }
        Ok(writer.written())
    }

    /// Decodes a validated [`AccountRegistry`] from canonical wire bytes.
    pub fn decode(raw: &[u8]) -> Result<Self, AccountFault> {
        let mut reader = WireReader::new(raw);
        if reader.take_array::<8>()? != ACCOUNTS_MAGIC {
            return Err(AccountFault::CorruptRegistry);
        }
        if reader.take_u16()? != ACCOUNTS_FORMAT_VERSION {
            return Err(AccountFault::CorruptRegistry);
        }
        let console_id = reader.take_u64()?;
        let owner = UserId::new(reader.take_u32()?).map_err(|_| AccountFault::CorruptRegistry)?;
        let next_id = reader.take_u32()?;
        let count = usize::from(reader.take_u8()?);
        if count == 0 || count > MAX_DESKTOP_ACCOUNTS {
            return Err(AccountFault::CorruptRegistry);
        }
        if raw.len() != ACCOUNTS_HEADER_LEN + count * ACCOUNT_ENTRY_WIRE_LEN {
            return Err(AccountFault::CorruptRegistry);
        }

        let mut entries = [None; MAX_DESKTOP_ACCOUNTS];
        let mut saw_owner = false;
        let mut max_id = 1u32;
        for slot in entries.iter_mut().take(count) {
            let entry = AccountEntry::decode_from(&mut reader)?;
            if entry.user() == owner {
                saw_owner = true;
            }
            max_id = max_id
                .max(entry.user().raw())
                .max(u32::from(entry.realm().raw()));
            *slot = Some(entry);
        }
        if !saw_owner {
            return Err(AccountFault::CorruptRegistry);
        }
        let safe_next = next_id.max(max_id.saturating_add(1));
        Ok(Self::from_parts(console_id, owner, safe_next, entries))
    }
}

/// Cohesive persistence & provisioning boundary mediating [`AccountRegistry`],
/// [`crate::DesktopAuthority`], and [`PersistentRealmVault`] (`R14`).
pub struct AccountVault<'a> {
    vault: &'a mut dyn PersistentRealmVault,
}

impl<'a> AccountVault<'a> {
    /// Code-free primary constructor binding `vault`.
    #[must_use]
    pub fn new(vault: &'a mut dyn PersistentRealmVault) -> Self {
        Self { vault }
    }

    /// Persists and atomically commits `accounts` at [`DEVICE_ACCOUNTS_ROOT`].
    pub fn save(&mut self, accounts: &AccountRegistry) -> Result<(), StorageFault> {
        let mut buf = [0u8; ACCOUNTS_MAX_WIRE_BYTES];
        let len = accounts
            .encode(&mut buf)
            .map_err(|_| StorageFault::CorruptEnvelope)?;
        let _ = self
            .vault
            .store_device_root(DEVICE_ACCOUNTS_ROOT, &buf[..len])?;
        Ok(())
    }

    /// Loads the persisted [`AccountRegistry`], returning `Ok(None)` when uninitialized.
    pub fn load(&mut self) -> Result<Option<AccountRegistry>, StorageFault> {
        let mut buf = [0u8; ACCOUNTS_MAX_WIRE_BYTES];
        let Some(len) = self
            .vault
            .load_device_root(DEVICE_ACCOUNTS_ROOT, &mut buf)?
        else {
            return Ok(None);
        };
        let registry =
            AccountRegistry::decode(&buf[..len]).map_err(|_| StorageFault::CorruptEnvelope)?;
        Ok(Some(registry))
    }

    fn provision_with_authority(
        &mut self,
        console_id: u64,
        owner_name: AccountName,
        owner_passphrase: &[u8],
        build_authority: fn(
            OperatorConsole<MAX_DESKTOP_ACCOUNTS, MAX_DESKTOP_ACCOUNTS>,
        ) -> crate::DesktopAuthority,
    ) -> Result<(AccountRegistry, crate::DesktopAuthority, UserSession), StorageFault> {
        use crate::SessionAuth;

        let (accounts, op) =
            AccountRegistry::bootstrap_owner(console_id, owner_name, owner_passphrase)
                .map_err(|_| StorageFault::UnauthorizedOwner)?;
        let owner = *accounts.get(0).ok_or(StorageFault::UnauthorizedOwner)?;
        let realm_key = owner
            .derive_realm_key(owner_passphrase)
            .map_err(StorageFault::Crypto)?;
        self.vault
            .create_realm(owner.realm(), DEFAULT_REALM_QUOTA)?;
        self.save(&accounts)?;
        self.vault.unlock_realm(owner.realm(), realm_key)?;
        let mut authority = build_authority(op);
        let session = authority
            .login(owner.user(), owner_passphrase, owner.channel())
            .map_err(|_| {
                self.vault.lock_active_realm();
                StorageFault::UnauthorizedOwner
            })?;
        Ok((accounts, authority, session))
    }

    /// Provisions a freshly formatted persistent vault with the Device Owner account & encrypted
    /// realm, enforces the standard 3-attempt brute-force lockout on [`crate::DesktopAuthority`],
    /// persists [`AccountRegistry`], unlocks the Owner's encrypted realm, and authenticates the
    /// initial linear [`UserSession`].
    pub fn provision(
        &mut self,
        console_id: u64,
        owner_name: AccountName,
        owner_passphrase: &[u8],
    ) -> Result<(AccountRegistry, crate::DesktopAuthority, UserSession), StorageFault> {
        self.provision_with_authority(
            console_id,
            owner_name,
            owner_passphrase,
            crate::DesktopAuthority::from_operator_console,
        )
    }

    /// Provisions a volatile RAM Live-Demo vault with the ephemeral passwordless
    /// [`LIVE_DEMO_OWNER_NAME`] account backed by a derived [`EphemeralDemoSecret`] (zero hardcoded
    /// user passwords) and no hard console lockout so testers can freely explore `RealmGate`,
    /// `Alt+O` user creation, and multi-user switching without ever needing to reboot.
    pub fn provision_live_demo(
        &mut self,
        console_id: u64,
    ) -> Result<LiveDemoProvision, StorageFault> {
        let demo_name = AccountName::parse(LIVE_DEMO_OWNER_NAME)
            .map_err(|_| StorageFault::UnauthorizedOwner)?;
        let secret = EphemeralDemoSecret::derive(console_id);
        let (accounts, authority, session) = self.provision_with_authority(
            console_id,
            demo_name,
            secret.as_bytes(),
            crate::DesktopAuthority::unlimited_from_operator_console,
        )?;
        Ok(LiveDemoProvision::new(accounts, authority, session, secret))
    }

    /// Restores persisted user accounts, registers all locked encrypted realms into the vault,
    /// and reconstructs [`crate::DesktopAuthority`] ready for the Login Screen.
    pub fn restore(
        &mut self,
    ) -> Result<Option<(AccountRegistry, crate::DesktopAuthority)>, StorageFault> {
        let Some(accounts) = self.load()? else {
            return Ok(None);
        };
        let authority = crate::DesktopAuthority::from_registry(&accounts)
            .map_err(|_| StorageFault::CorruptEnvelope)?;
        for idx in 0..accounts.len() {
            if let Some(entry) = accounts.get(idx) {
                match self
                    .vault
                    .create_realm(entry.realm(), entry.record().quota())
                {
                    Ok(()) | Err(StorageFault::RealmAlreadyExists(_)) => {}
                    Err(err) => return Err(err),
                }
            }
        }
        Ok(Some((accounts, authority)))
    }
}
