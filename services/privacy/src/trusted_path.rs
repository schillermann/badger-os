//! `sudo`-free Multi-User Login & System Operator Console via hardware Trusted Path.
//!
//! Architecture invariants (§7.2):
//! - Zero `root` or `sudo`: even the device owner's everyday [`UserSession`] is strictly
//!   unprivileged and has no API path to escalate into a [`UserAdminCap`].
//! - Entering the System Operator Console requires BOTH a linear hardware-intercepted
//!   [`TrustedPathSeal`] (minted by [`SecureAttentionKey`]) and the device owner's passphrase.
//! - The owner can create/delete users, adjust realm quotas, and stage/confirm OS updates,
//!   while holding **zero** decryption keys for any other user's realm.
//! - Users can selectively share individual containers locally via [`LocalShareGrant`] using
//!   least-privilege [`AccessMode`] (`ReadOnly` or `ReadWrite`) and a scoped [`ChannelHandle`].

use core::fmt;

use badger_abi::ChannelHandle;
use badger_storage::{AccessMode, AppId, QuotaLimit, RealmId};
use badger_store::{ContentHash, Sha256, HASH_LEN};

use crate::audit::{AuditEvent, AuditSink};

/// Default maximum user accounts tracked by [`OperatorConsole`] (`8`).
pub const DEFAULT_MAX_USERS: usize = 8;

/// Default maximum active local container share grants (`16`).
pub const DEFAULT_MAX_SHARES: usize = 16;

const CREDENTIAL_DOMAIN: &[u8] = b"badger-privacy-credential-v1";

/// Typed failure raised by multi-user login and Trusted Path Operator Console operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthFault {
    /// User identifier `0` is reserved and forbidden.
    InvalidUserId,
    /// Passphrase cannot be empty.
    EmptyPassphrase,
    /// Supplied credentials did not match the stored salted digest.
    InvalidCredentials,
    /// User account does not exist.
    UserNotFound(UserId),
    /// User identifier is already registered.
    DuplicateUser(UserId),
    /// Realm identifier is already bound to another user.
    DuplicateRealm(RealmId),
    /// User table reached its fixed capacity.
    UserTableFull,
    /// Local share table reached its fixed capacity.
    ShareTableFull,
    /// Target recipient realm does not belong to any registered user.
    RealmNotFound(RealmId),
    /// Sharing a container with one's own realm is redundant and rejected.
    CannotShareWithSelf,
    /// Share grant was not found or is not owned by the calling session's realm.
    ShareNotFound(u64),
    /// Supplied [`TrustedPathSeal`] did not originate from this console or was replayed.
    InvalidTrustedPath,
    /// Supplied [`UserSession`] is stale, forged, or already logged out.
    InvalidSession,
    /// Supplied [`UserAdminCap`] is stale, forged, or belongs to another console.
    InvalidAdminCap,
    /// An Operator Console session is already active; exit it before re-entering.
    OperatorAlreadyActive,
    /// The device owner account cannot be deleted.
    CannotDeleteOwner,
    /// OS update version must strictly advance past the previously confirmed version.
    VersionRegression { current: u64, proposed: u64 },
    /// No pending OS update is currently staged for confirmation.
    NoPendingUpdate,
    /// Authentication is temporarily locked out due to repeated credential failures.
    AuthenticationLocked { failures: u32 },
}

impl fmt::Display for AuthFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUserId => write!(f, "user id 0 is reserved"),
            Self::EmptyPassphrase => write!(f, "passphrase must not be empty"),
            Self::InvalidCredentials => write!(f, "authentication credentials rejected"),
            Self::UserNotFound(u) => write!(f, "user {} not found", u.raw()),
            Self::DuplicateUser(u) => write!(f, "user {} already exists", u.raw()),
            Self::DuplicateRealm(r) => write!(f, "realm {} already assigned", r.raw()),
            Self::UserTableFull => write!(f, "user account table is full"),
            Self::ShareTableFull => write!(f, "local container share table is full"),
            Self::RealmNotFound(r) => write!(f, "realm {} not found", r.raw()),
            Self::CannotShareWithSelf => write!(f, "cannot create local share with own realm"),
            Self::ShareNotFound(id) => write!(f, "local share {id} not found or not owned"),
            Self::InvalidTrustedPath => write!(f, "trusted path hardware seal rejected"),
            Self::InvalidSession => write!(f, "user session capability is invalid or expired"),
            Self::InvalidAdminCap => write!(f, "operator admin capability is invalid or expired"),
            Self::OperatorAlreadyActive => write!(f, "operator console session already active"),
            Self::CannotDeleteOwner => write!(f, "device owner account cannot be deleted"),
            Self::VersionRegression { current, proposed } => {
                write!(
                    f,
                    "OS update version {proposed} must exceed current version {current}"
                )
            }
            Self::NoPendingUpdate => write!(f, "no pending OS update staged for confirmation"),
            Self::AuthenticationLocked { failures } => {
                write!(
                    f,
                    "authentication locked after {failures} consecutive failures"
                )
            }
        }
    }
}

/// Non-zero immutable user identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UserId(u32);

impl UserId {
    /// Code-free primary constructor from a validated non-zero raw id.
    const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Secondary constructor rejecting the reserved `0` sentinel.
    pub const fn new(raw: u32) -> Result<Self, AuthFault> {
        if raw == 0 {
            return Err(AuthFault::InvalidUserId);
        }
        Ok(Self::from_raw(raw))
    }

    /// Underlying non-zero numeric identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Domain-separated salted SHA-256 passphrase digest with constant-time verification.
///
/// Raw digest bytes are redacted in [`fmt::Debug`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PassphraseDigest {
    bytes: [u8; HASH_LEN],
}

impl PassphraseDigest {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; HASH_LEN]) -> Self {
        Self { bytes }
    }

    /// Secondary constructor deriving a salted SHA-256 digest from `passphrase`.
    pub fn derive(salt: u64, passphrase: &[u8]) -> Result<Self, AuthFault> {
        if passphrase.is_empty() {
            return Err(AuthFault::EmptyPassphrase);
        }
        let mut h = Sha256::new();
        h.update(CREDENTIAL_DOMAIN);
        h.update(&salt.to_le_bytes());
        h.update(passphrase);
        Ok(Self::from_bytes(*h.finalize().as_bytes()))
    }

    /// Raw 32-byte salted SHA-256 digest bytes for persistent account serialization.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; HASH_LEN] {
        &self.bytes
    }

    /// Constant-time verification against a candidate passphrase.
    #[must_use]
    pub fn matches(&self, salt: u64, candidate: &[u8]) -> bool {
        let Ok(other) = Self::derive(salt, candidate) else {
            return false;
        };
        let mut diff = 0u8;
        let mut i = 0;
        while i < HASH_LEN {
            diff |= self.bytes[i] ^ other.bytes[i];
            i += 1;
        }
        diff == 0
    }
}

impl fmt::Debug for PassphraseDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PassphraseDigest([REDACTED])")
    }
}

/// Hardware-intercepted Secure Attention Key (Trusted Path) emitter.
///
/// Only this hardware-bound object can mint linear [`TrustedPathSeal`] attestations.
#[derive(Debug)]
pub struct SecureAttentionKey {
    console_id: u64,
    next_sequence: u64,
}

impl SecureAttentionKey {
    /// Code-free primary constructor binding a hardware console identifier and initial sequence.
    const fn from_parts(console_id: u64, next_sequence: u64) -> Self {
        Self {
            console_id,
            next_sequence,
        }
    }

    /// Secondary constructor creating a fresh Secure Attention Key emitter for `console_id`.
    #[must_use]
    pub const fn new(console_id: u64) -> Self {
        Self::from_parts(console_id, 1)
    }

    /// Hardware console identifier bound to this Trusted Path.
    #[must_use]
    pub const fn console_id(&self) -> u64 {
        self.console_id
    }

    /// Mints a single-use, non-`Copy` [`TrustedPathSeal`] representing a genuine hardware SAK press.
    pub fn press(&mut self) -> TrustedPathSeal {
        let seq = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        TrustedPathSeal::new(self.console_id, seq)
    }
}

/// Linear, single-use hardware Trusted Path attestation minted exclusively by [`SecureAttentionKey`].
///
/// Intentionally neither `Copy` nor `Clone` so seals cannot be duplicated or replayed.
#[derive(Debug, PartialEq, Eq)]
pub struct TrustedPathSeal {
    console_id: u64,
    sequence: u64,
}

impl TrustedPathSeal {
    const fn new(console_id: u64, sequence: u64) -> Self {
        Self {
            console_id,
            sequence,
        }
    }

    /// Console identifier that emitted this seal.
    #[must_use]
    pub const fn console_id(&self) -> u64 {
        self.console_id
    }

    /// Monotonic hardware sequence number of this seal.
    #[must_use]
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }
}

/// Unprivileged, linear user session capability bound strictly to a single [`RealmId`].
///
/// Even when held by the device owner, `UserSession` exposes **zero** administrative or
/// privilege-escalation methods (`sudo`-free by construction).
#[derive(Debug, PartialEq, Eq)]
pub struct UserSession {
    user: UserId,
    realm: RealmId,
    session_gen: u64,
    channel: ChannelHandle,
}

impl UserSession {
    const fn new(user: UserId, realm: RealmId, session_gen: u64, channel: ChannelHandle) -> Self {
        Self {
            user,
            realm,
            session_gen,
            channel,
        }
    }

    /// Authenticated user owning this session.
    #[must_use]
    pub const fn user(&self) -> UserId {
        self.user
    }

    /// Isolated user realm accessible from this session.
    #[must_use]
    pub const fn realm(&self) -> RealmId {
        self.realm
    }

    /// Scoped IPC channel handle bound to this user session.
    #[must_use]
    pub const fn channel(&self) -> ChannelHandle {
        self.channel
    }
}

/// Linear Operator Console administration capability (`sudo`-free, Trusted Path only).
///
/// Permits user lifecycle management, realm quota updates, and OS update staging/confirmation,
/// while possessing zero decryption authority over user realms.
#[derive(Debug, PartialEq, Eq)]
pub struct UserAdminCap {
    owner: UserId,
    console_id: u64,
    operator_gen: u64,
}

impl UserAdminCap {
    const fn new(owner: UserId, console_id: u64, operator_gen: u64) -> Self {
        Self {
            owner,
            console_id,
            operator_gen,
        }
    }

    /// Device owner currently operating the Trusted Path console.
    #[must_use]
    pub const fn owner(&self) -> UserId {
        self.owner
    }
}

/// A/B OS update lifecycle tracked by the System Operator Console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsUpdateState {
    /// No OS update has been staged or confirmed yet.
    Idle,
    /// A new system root is staged as `pending` awaiting boot verification.
    Pending {
        version: u64,
        root_hash: ContentHash,
    },
    /// The system root was confirmed after successful boot.
    Confirmed {
        version: u64,
        root_hash: ContentHash,
    },
}

/// Selective local container share granted by one user to another user realm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalShareGrant {
    share_id: u64,
    owner_realm: RealmId,
    recipient_realm: RealmId,
    app: AppId,
    mode: AccessMode,
    channel: ChannelHandle,
}

impl LocalShareGrant {
    /// Code-free primary constructor.
    const fn new(
        share_id: u64,
        owner_realm: RealmId,
        recipient_realm: RealmId,
        app: AppId,
        mode: AccessMode,
        channel: ChannelHandle,
    ) -> Self {
        Self {
            share_id,
            owner_realm,
            recipient_realm,
            app,
            mode,
            channel,
        }
    }

    /// Unique identifier of this local share grant.
    #[must_use]
    pub const fn share_id(self) -> u64 {
        self.share_id
    }

    /// Realm that owns the shared container.
    #[must_use]
    pub const fn owner_realm(self) -> RealmId {
        self.owner_realm
    }

    /// Recipient realm granted scoped access.
    #[must_use]
    pub const fn recipient_realm(self) -> RealmId {
        self.recipient_realm
    }

    /// Application container being shared.
    #[must_use]
    pub const fn app(self) -> AppId {
        self.app
    }

    /// Granted access mode (`ReadOnly` or `ReadWrite`).
    #[must_use]
    pub const fn mode(self) -> AccessMode {
        self.mode
    }

    /// Scoped IPC channel handle representing the share capability.
    #[must_use]
    pub const fn channel(self) -> ChannelHandle {
        self.channel
    }
}

/// Contract for multi-user login, local sharing, and Trusted Path Operator Console actions.
pub trait SessionAuthority {
    /// Authenticates a user into an unprivileged [`UserSession`] bound to their own realm.
    fn login_user(
        &mut self,
        user: UserId,
        passphrase: &[u8],
        channel: ChannelHandle,
    ) -> Result<UserSession, AuthFault>;

    /// Closes an active [`UserSession`], consuming the linear capability.
    fn logout_user(&mut self, session: UserSession) -> Result<(), AuthFault>;

    /// Grants a scoped local container share from the caller's realm to `recipient`.
    fn share_container(
        &mut self,
        session: &UserSession,
        recipient: RealmId,
        app: AppId,
        mode: AccessMode,
        channel: ChannelHandle,
    ) -> Result<LocalShareGrant, AuthFault>;

    /// Revokes a previously granted local container share owned by `session`.
    fn revoke_share(&mut self, session: &UserSession, share_id: u64) -> Result<(), AuthFault>;

    /// Enters the System Operator Console via a hardware [`TrustedPathSeal`] + owner passphrase.
    fn enter_operator_console(
        &mut self,
        sak: TrustedPathSeal,
        owner_passphrase: &[u8],
    ) -> Result<UserAdminCap, AuthFault>;

    /// Exits the System Operator Console, consuming the linear [`UserAdminCap`].
    fn exit_operator_console(&mut self, admin: UserAdminCap) -> Result<(), AuthFault>;

    /// Registers a new isolated user account and realm quota from the Operator Console.
    fn create_user(
        &mut self,
        admin: &UserAdminCap,
        user: UserId,
        realm: RealmId,
        passphrase: &[u8],
        quota: QuotaLimit,
    ) -> Result<(), AuthFault>;

    /// Deletes a non-owner user account and returns its [`RealmId`] for whole-realm disk
    /// reclamation (the owner never receives decryption keys).
    fn delete_user(&mut self, admin: &UserAdminCap, user: UserId) -> Result<RealmId, AuthFault>;

    /// Updates the storage quota assigned to a user realm from the Operator Console.
    fn set_realm_quota(
        &mut self,
        admin: &UserAdminCap,
        realm: RealmId,
        quota: QuotaLimit,
    ) -> Result<(), AuthFault>;

    /// Stages a `pending` OS update root from the Operator Console.
    fn stage_os_update(
        &mut self,
        admin: &UserAdminCap,
        version: u64,
        root_hash: ContentHash,
    ) -> Result<(), AuthFault>;

    /// Confirms the staged `pending` OS update root from the Operator Console.
    fn confirm_os_update(&mut self, admin: &UserAdminCap) -> Result<u64, AuthFault>;
}

impl<A: SessionAuthority + ?Sized> SessionAuthority for &mut A {
    fn login_user(
        &mut self,
        user: UserId,
        passphrase: &[u8],
        channel: ChannelHandle,
    ) -> Result<UserSession, AuthFault> {
        (**self).login_user(user, passphrase, channel)
    }

    fn logout_user(&mut self, session: UserSession) -> Result<(), AuthFault> {
        (**self).logout_user(session)
    }

    fn share_container(
        &mut self,
        session: &UserSession,
        recipient: RealmId,
        app: AppId,
        mode: AccessMode,
        channel: ChannelHandle,
    ) -> Result<LocalShareGrant, AuthFault> {
        (**self).share_container(session, recipient, app, mode, channel)
    }

    fn revoke_share(&mut self, session: &UserSession, share_id: u64) -> Result<(), AuthFault> {
        (**self).revoke_share(session, share_id)
    }

    fn enter_operator_console(
        &mut self,
        sak: TrustedPathSeal,
        owner_passphrase: &[u8],
    ) -> Result<UserAdminCap, AuthFault> {
        (**self).enter_operator_console(sak, owner_passphrase)
    }

    fn exit_operator_console(&mut self, admin: UserAdminCap) -> Result<(), AuthFault> {
        (**self).exit_operator_console(admin)
    }

    fn create_user(
        &mut self,
        admin: &UserAdminCap,
        user: UserId,
        realm: RealmId,
        passphrase: &[u8],
        quota: QuotaLimit,
    ) -> Result<(), AuthFault> {
        (**self).create_user(admin, user, realm, passphrase, quota)
    }

    fn delete_user(&mut self, admin: &UserAdminCap, user: UserId) -> Result<RealmId, AuthFault> {
        (**self).delete_user(admin, user)
    }

    fn set_realm_quota(
        &mut self,
        admin: &UserAdminCap,
        realm: RealmId,
        quota: QuotaLimit,
    ) -> Result<(), AuthFault> {
        (**self).set_realm_quota(admin, realm, quota)
    }

    fn stage_os_update(
        &mut self,
        admin: &UserAdminCap,
        version: u64,
        root_hash: ContentHash,
    ) -> Result<(), AuthFault> {
        (**self).stage_os_update(admin, version, root_hash)
    }

    fn confirm_os_update(&mut self, admin: &UserAdminCap) -> Result<u64, AuthFault> {
        (**self).confirm_os_update(admin)
    }
}

#[derive(Clone, Copy, Debug)]
struct UserRecord {
    user: UserId,
    realm: RealmId,
    salt: u64,
    digest: PassphraseDigest,
    quota: QuotaLimit,
    active_session_gen: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
struct ConsoleCounters {
    last_sak_seq: u64,
    active_operator_gen: Option<u64>,
    next_gen: u64,
    next_share_id: u64,
}

impl ConsoleCounters {
    const fn new() -> Self {
        Self {
            last_sak_seq: 0,
            active_operator_gen: None,
            next_gen: 1,
            next_share_id: 1,
        }
    }

    fn alloc_gen(&mut self) -> u64 {
        let g = self.next_gen;
        self.next_gen = self.next_gen.saturating_add(1);
        g
    }

    fn alloc_share_id(&mut self) -> u64 {
        let id = self.next_share_id;
        self.next_share_id = self.next_share_id.saturating_add(1);
        id
    }
}

#[derive(Clone, Copy, Debug)]
struct OsUpdateLedger {
    confirmed_version: u64,
    state: OsUpdateState,
}

impl OsUpdateLedger {
    const fn new() -> Self {
        Self {
            confirmed_version: 0,
            state: OsUpdateState::Idle,
        }
    }

    fn stage(&mut self, version: u64, root_hash: ContentHash) -> Result<(), AuthFault> {
        if version <= self.confirmed_version {
            return Err(AuthFault::VersionRegression {
                current: self.confirmed_version,
                proposed: version,
            });
        }
        self.state = OsUpdateState::Pending { version, root_hash };
        Ok(())
    }

    fn confirm(&mut self) -> Result<u64, AuthFault> {
        match self.state {
            OsUpdateState::Pending { version, root_hash } => {
                self.confirmed_version = version;
                self.state = OsUpdateState::Confirmed { version, root_hash };
                Ok(version)
            }
            OsUpdateState::Idle | OsUpdateState::Confirmed { .. } => {
                Err(AuthFault::NoPendingUpdate)
            }
        }
    }
}

/// Immutable persisted user credential record (strictly salted digest, zero plaintext).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersistedUserRecord {
    user: UserId,
    realm: RealmId,
    salt: u64,
    digest: PassphraseDigest,
    quota: QuotaLimit,
}

impl PersistedUserRecord {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        user: UserId,
        realm: RealmId,
        salt: u64,
        digest: PassphraseDigest,
        quota: QuotaLimit,
    ) -> Self {
        Self {
            user,
            realm,
            salt,
            digest,
            quota,
        }
    }

    /// Non-zero user identifier.
    #[must_use]
    pub const fn user(self) -> UserId {
        self.user
    }

    /// Isolated user realm identifier.
    #[must_use]
    pub const fn realm(self) -> RealmId {
        self.realm
    }

    /// Per-user credential salt.
    #[must_use]
    pub const fn salt(self) -> u64 {
        self.salt
    }

    /// Salted SHA-256 passphrase digest.
    #[must_use]
    pub const fn digest(self) -> PassphraseDigest {
        self.digest
    }

    /// Configured storage quota for this user's realm.
    #[must_use]
    pub const fn quota(self) -> QuotaLimit {
        self.quota
    }
}

/// Zero-heap `sudo`-free Multi-User Login & System Operator Console implementing
/// [`SessionAuthority`].
#[derive(Debug)]
pub struct OperatorConsole<
    const MAX_USERS: usize = DEFAULT_MAX_USERS,
    const MAX_SHARES: usize = DEFAULT_MAX_SHARES,
> {
    console_id: u64,
    owner: UserId,
    counters: ConsoleCounters,
    updates: OsUpdateLedger,
    users: [Option<UserRecord>; MAX_USERS],
    shares: [Option<LocalShareGrant>; MAX_SHARES],
}

impl<const MAX_USERS: usize, const MAX_SHARES: usize> OperatorConsole<MAX_USERS, MAX_SHARES> {
    /// Code-free primary constructor.
    const fn from_parts(
        console_id: u64,
        owner: UserId,
        counters: ConsoleCounters,
        updates: OsUpdateLedger,
        users: [Option<UserRecord>; MAX_USERS],
        shares: [Option<LocalShareGrant>; MAX_SHARES],
    ) -> Self {
        Self {
            console_id,
            owner,
            counters,
            updates,
            users,
            shares,
        }
    }

    /// Secondary constructor provisioning the console with its initial device owner account.
    pub fn bootstrap(
        console_id: u64,
        owner: UserId,
        owner_realm: RealmId,
        owner_passphrase: &[u8],
        owner_quota: QuotaLimit,
    ) -> Result<Self, AuthFault> {
        if MAX_USERS == 0 {
            return Err(AuthFault::UserTableFull);
        }
        let salt = Self::derive_salt(console_id, owner, owner_realm);
        let digest = PassphraseDigest::derive(salt, owner_passphrase)?;
        let mut users = [None; MAX_USERS];
        users[0] = Some(UserRecord {
            user: owner,
            realm: owner_realm,
            salt,
            digest,
            quota: owner_quota,
            active_session_gen: None,
        });
        Ok(Self::from_parts(
            console_id,
            owner,
            ConsoleCounters::new(),
            OsUpdateLedger::new(),
            users,
            [None; MAX_SHARES],
        ))
    }

    /// Secondary constructor restoring an [`OperatorConsole`] from persisted [`PersistedUserRecord`]s
    /// loaded from durable storage across cold boots (zero plaintext passphrases).
    pub fn restore_persisted(
        console_id: u64,
        owner: UserId,
        records: &[PersistedUserRecord],
    ) -> Result<Self, AuthFault> {
        if records.is_empty() || records.len() > MAX_USERS {
            return Err(AuthFault::UserTableFull);
        }
        let mut users = [None; MAX_USERS];
        let mut saw_owner = false;
        for (idx, rec) in records.iter().copied().enumerate() {
            if users
                .iter()
                .take(idx)
                .flatten()
                .any(|existing: &UserRecord| existing.user == rec.user)
            {
                return Err(AuthFault::DuplicateUser(rec.user));
            }
            if users
                .iter()
                .take(idx)
                .flatten()
                .any(|existing: &UserRecord| existing.realm == rec.realm)
            {
                return Err(AuthFault::DuplicateRealm(rec.realm));
            }
            if rec.user == owner {
                saw_owner = true;
            }
            users[idx] = Some(UserRecord {
                user: rec.user,
                realm: rec.realm,
                salt: rec.salt,
                digest: rec.digest,
                quota: rec.quota,
                active_session_gen: None,
            });
        }
        if !saw_owner {
            return Err(AuthFault::UserNotFound(owner));
        }
        Ok(Self::from_parts(
            console_id,
            owner,
            ConsoleCounters::new(),
            OsUpdateLedger::new(),
            users,
            [None; MAX_SHARES],
        ))
    }

    /// Hardware Trusted-Path console identifier bound to this instance.
    #[must_use]
    pub const fn console_id(&self) -> u64 {
        self.console_id
    }

    /// Immutable device owner identifier.
    #[must_use]
    pub const fn owner(&self) -> UserId {
        self.owner
    }

    /// Exports the persisted salted credential record for `user`, if registered.
    #[must_use]
    pub fn persisted_record(&self, user: UserId) -> Option<PersistedUserRecord> {
        self.users.iter().flatten().find_map(|rec| {
            (rec.user == user).then_some(PersistedUserRecord::new(
                rec.user, rec.realm, rec.salt, rec.digest, rec.quota,
            ))
        })
    }

    /// Current OS update state (`Idle`, `Pending`, or `Confirmed`).
    #[must_use]
    pub const fn os_update_state(&self) -> OsUpdateState {
        self.updates.state
    }

    /// Returns the quota configured for `realm`, if registered.
    #[must_use]
    pub fn quota_for_realm(&self, realm: RealmId) -> Option<QuotaLimit> {
        self.users
            .iter()
            .flatten()
            .find(|u| u.realm == realm)
            .map(|u| u.quota)
    }

    /// Number of currently registered user accounts.
    #[must_use]
    pub fn user_count(&self) -> usize {
        self.users.iter().flatten().count()
    }

    /// Number of currently active local container shares.
    #[must_use]
    pub fn share_count(&self) -> usize {
        self.shares.iter().flatten().count()
    }

    /// Looks up an active local share grant by identifier.
    #[must_use]
    pub fn share(&self, share_id: u64) -> Option<LocalShareGrant> {
        self.shares
            .iter()
            .flatten()
            .copied()
            .find(|s| s.share_id == share_id)
    }

    fn derive_salt(console_id: u64, user: UserId, realm: RealmId) -> u64 {
        console_id
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add((u64::from(user.raw()) << 16) ^ u64::from(realm.raw()))
    }

    fn alloc_gen(&mut self) -> u64 {
        self.counters.alloc_gen()
    }

    fn validate_session(&self, session: &UserSession) -> Result<usize, AuthFault> {
        self.users
            .iter()
            .position(|slot| {
                matches!(
                    slot,
                    Some(rec)
                        if rec.user == session.user
                            && rec.realm == session.realm
                            && rec.active_session_gen == Some(session.session_gen)
                )
            })
            .ok_or(AuthFault::InvalidSession)
    }

    fn validate_admin(&self, admin: &UserAdminCap) -> Result<(), AuthFault> {
        if admin.console_id == self.console_id
            && admin.owner == self.owner
            && self.counters.active_operator_gen == Some(admin.operator_gen)
        {
            Ok(())
        } else {
            Err(AuthFault::InvalidAdminCap)
        }
    }
}

impl<const MAX_USERS: usize, const MAX_SHARES: usize> SessionAuthority
    for OperatorConsole<MAX_USERS, MAX_SHARES>
{
    fn login_user(
        &mut self,
        user: UserId,
        passphrase: &[u8],
        channel: ChannelHandle,
    ) -> Result<UserSession, AuthFault> {
        let idx = self
            .users
            .iter()
            .position(|slot| matches!(slot, Some(rec) if rec.user == user))
            .ok_or(AuthFault::UserNotFound(user))?;
        let rec = self.users[idx].ok_or(AuthFault::UserNotFound(user))?;
        if !rec.digest.matches(rec.salt, passphrase) {
            return Err(AuthFault::InvalidCredentials);
        }
        let session_gen = self.alloc_gen();
        if let Some(entry) = self.users[idx].as_mut() {
            entry.active_session_gen = Some(session_gen);
        }
        Ok(UserSession::new(rec.user, rec.realm, session_gen, channel))
    }

    fn logout_user(&mut self, session: UserSession) -> Result<(), AuthFault> {
        let idx = self.validate_session(&session)?;
        if let Some(entry) = self.users[idx].as_mut() {
            entry.active_session_gen = None;
        }
        Ok(())
    }

    fn share_container(
        &mut self,
        session: &UserSession,
        recipient: RealmId,
        app: AppId,
        mode: AccessMode,
        channel: ChannelHandle,
    ) -> Result<LocalShareGrant, AuthFault> {
        let _ = self.validate_session(session)?;
        if recipient == session.realm {
            return Err(AuthFault::CannotShareWithSelf);
        }
        if !self
            .users
            .iter()
            .flatten()
            .any(|rec| rec.realm == recipient)
        {
            return Err(AuthFault::RealmNotFound(recipient));
        }
        let empty = self
            .shares
            .iter()
            .position(Option::is_none)
            .ok_or(AuthFault::ShareTableFull)?;
        let share_id = self.counters.alloc_share_id();
        let grant = LocalShareGrant::new(share_id, session.realm, recipient, app, mode, channel);
        self.shares[empty] = Some(grant);
        Ok(grant)
    }

    fn revoke_share(&mut self, session: &UserSession, share_id: u64) -> Result<(), AuthFault> {
        let _ = self.validate_session(session)?;
        let idx = self
            .shares
            .iter()
            .position(|slot| {
                matches!(
                    slot,
                    Some(g) if g.share_id == share_id && g.owner_realm == session.realm
                )
            })
            .ok_or(AuthFault::ShareNotFound(share_id))?;
        self.shares[idx] = None;
        Ok(())
    }

    fn enter_operator_console(
        &mut self,
        sak: TrustedPathSeal,
        owner_passphrase: &[u8],
    ) -> Result<UserAdminCap, AuthFault> {
        if sak.console_id != self.console_id || sak.sequence <= self.counters.last_sak_seq {
            return Err(AuthFault::InvalidTrustedPath);
        }
        if self.counters.active_operator_gen.is_some() {
            return Err(AuthFault::OperatorAlreadyActive);
        }
        let owner_rec = self
            .users
            .iter()
            .flatten()
            .find(|rec| rec.user == self.owner)
            .copied()
            .ok_or(AuthFault::UserNotFound(self.owner))?;
        if !owner_rec.digest.matches(owner_rec.salt, owner_passphrase) {
            return Err(AuthFault::InvalidCredentials);
        }
        self.counters.last_sak_seq = sak.sequence;
        let op_gen = self.alloc_gen();
        self.counters.active_operator_gen = Some(op_gen);
        Ok(UserAdminCap::new(self.owner, self.console_id, op_gen))
    }

    fn exit_operator_console(&mut self, admin: UserAdminCap) -> Result<(), AuthFault> {
        self.validate_admin(&admin)?;
        self.counters.active_operator_gen = None;
        Ok(())
    }

    fn create_user(
        &mut self,
        admin: &UserAdminCap,
        user: UserId,
        realm: RealmId,
        passphrase: &[u8],
        quota: QuotaLimit,
    ) -> Result<(), AuthFault> {
        self.validate_admin(admin)?;
        if self.users.iter().flatten().any(|rec| rec.user == user) {
            return Err(AuthFault::DuplicateUser(user));
        }
        if self.users.iter().flatten().any(|rec| rec.realm == realm) {
            return Err(AuthFault::DuplicateRealm(realm));
        }
        let empty = self
            .users
            .iter()
            .position(Option::is_none)
            .ok_or(AuthFault::UserTableFull)?;
        let salt = Self::derive_salt(self.console_id, user, realm);
        let digest = PassphraseDigest::derive(salt, passphrase)?;
        self.users[empty] = Some(UserRecord {
            user,
            realm,
            salt,
            digest,
            quota,
            active_session_gen: None,
        });
        Ok(())
    }

    fn delete_user(&mut self, admin: &UserAdminCap, user: UserId) -> Result<RealmId, AuthFault> {
        self.validate_admin(admin)?;
        if user == self.owner {
            return Err(AuthFault::CannotDeleteOwner);
        }
        let idx = self
            .users
            .iter()
            .position(|slot| matches!(slot, Some(rec) if rec.user == user))
            .ok_or(AuthFault::UserNotFound(user))?;
        let removed = self.users[idx]
            .take()
            .ok_or(AuthFault::UserNotFound(user))?;
        // Automatically revoke all local shares involving the deleted realm.
        for slot in &mut self.shares {
            if matches!(
                slot,
                Some(g) if g.owner_realm == removed.realm || g.recipient_realm == removed.realm
            ) {
                *slot = None;
            }
        }
        Ok(removed.realm)
    }

    fn set_realm_quota(
        &mut self,
        admin: &UserAdminCap,
        realm: RealmId,
        quota: QuotaLimit,
    ) -> Result<(), AuthFault> {
        self.validate_admin(admin)?;
        let rec = self
            .users
            .iter_mut()
            .flatten()
            .find(|u| u.realm == realm)
            .ok_or(AuthFault::RealmNotFound(realm))?;
        rec.quota = quota;
        Ok(())
    }

    fn stage_os_update(
        &mut self,
        admin: &UserAdminCap,
        version: u64,
        root_hash: ContentHash,
    ) -> Result<(), AuthFault> {
        self.validate_admin(admin)?;
        self.updates.stage(version, root_hash)
    }

    fn confirm_os_update(&mut self, admin: &UserAdminCap) -> Result<u64, AuthFault> {
        self.validate_admin(admin)?;
        self.updates.confirm()
    }
}

/// Decorator wrapping any [`SessionAuthority`] to record every security event in an [`AuditSink`].
#[derive(Debug)]
pub struct AuditedConsole<C, A> {
    inner: C,
    audit: A,
}

impl<C, A> AuditedConsole<C, A> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: C, audit: A) -> Self {
        Self { inner, audit }
    }

    /// Borrows the underlying decorated console.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.inner
    }

    /// Borrows the attached audit sink for inspection.
    #[must_use]
    pub const fn audit(&self) -> &A {
        &self.audit
    }
}

impl<C: SessionAuthority, A: AuditSink> SessionAuthority for AuditedConsole<C, A> {
    fn login_user(
        &mut self,
        user: UserId,
        passphrase: &[u8],
        channel: ChannelHandle,
    ) -> Result<UserSession, AuthFault> {
        let session = self.inner.login_user(user, passphrase, channel)?;
        self.audit.record(AuditEvent::UserLoggedIn {
            user: session.user(),
            realm: session.realm(),
        });
        Ok(session)
    }

    fn logout_user(&mut self, session: UserSession) -> Result<(), AuthFault> {
        let user = session.user();
        self.inner.logout_user(session)?;
        self.audit.record(AuditEvent::UserLoggedOut { user });
        Ok(())
    }

    fn share_container(
        &mut self,
        session: &UserSession,
        recipient: RealmId,
        app: AppId,
        mode: AccessMode,
        channel: ChannelHandle,
    ) -> Result<LocalShareGrant, AuthFault> {
        let grant = self
            .inner
            .share_container(session, recipient, app, mode, channel)?;
        self.audit.record(AuditEvent::LocalShareGranted {
            from: grant.owner_realm(),
            to: grant.recipient_realm(),
            app: grant.app(),
            mode: grant.mode(),
        });
        Ok(grant)
    }

    fn revoke_share(&mut self, session: &UserSession, share_id: u64) -> Result<(), AuthFault> {
        self.inner.revoke_share(session, share_id)?;
        self.audit
            .record(AuditEvent::LocalShareRevoked { share_id });
        Ok(())
    }

    fn enter_operator_console(
        &mut self,
        sak: TrustedPathSeal,
        owner_passphrase: &[u8],
    ) -> Result<UserAdminCap, AuthFault> {
        let cap = self.inner.enter_operator_console(sak, owner_passphrase)?;
        self.audit
            .record(AuditEvent::OperatorEntered { owner: cap.owner() });
        Ok(cap)
    }

    fn exit_operator_console(&mut self, admin: UserAdminCap) -> Result<(), AuthFault> {
        let owner = admin.owner();
        self.inner.exit_operator_console(admin)?;
        self.audit.record(AuditEvent::OperatorExited { owner });
        Ok(())
    }

    fn create_user(
        &mut self,
        admin: &UserAdminCap,
        user: UserId,
        realm: RealmId,
        passphrase: &[u8],
        quota: QuotaLimit,
    ) -> Result<(), AuthFault> {
        self.inner
            .create_user(admin, user, realm, passphrase, quota)?;
        self.audit
            .record(AuditEvent::UserRegistered { user, realm });
        Ok(())
    }

    fn delete_user(&mut self, admin: &UserAdminCap, user: UserId) -> Result<RealmId, AuthFault> {
        let realm = self.inner.delete_user(admin, user)?;
        self.audit.record(AuditEvent::UserDeleted { user, realm });
        Ok(realm)
    }

    fn set_realm_quota(
        &mut self,
        admin: &UserAdminCap,
        realm: RealmId,
        quota: QuotaLimit,
    ) -> Result<(), AuthFault> {
        self.inner.set_realm_quota(admin, realm, quota)?;
        self.audit.record(AuditEvent::QuotaUpdated {
            realm,
            max_bytes: quota.max_bytes(),
            max_entries: quota.max_entries(),
        });
        Ok(())
    }

    fn stage_os_update(
        &mut self,
        admin: &UserAdminCap,
        version: u64,
        root_hash: ContentHash,
    ) -> Result<(), AuthFault> {
        self.inner.stage_os_update(admin, version, root_hash)?;
        self.audit.record(AuditEvent::OsUpdateStaged { version });
        Ok(())
    }

    fn confirm_os_update(&mut self, admin: &UserAdminCap) -> Result<u64, AuthFault> {
        let version = self.inner.confirm_os_update(admin)?;
        self.audit.record(AuditEvent::OsUpdateConfirmed { version });
        Ok(version)
    }
}

/// Decorator wrapping any [`SessionAuthority`] with brute-force lockout protection after
/// `max_failures` consecutive invalid-credential attempts.
#[derive(Debug)]
pub struct LockoutConsole<C> {
    inner: C,
    max_failures: u32,
    consecutive_failures: u32,
}

impl<C> LockoutConsole<C> {
    /// Code-free primary constructor.
    const fn from_parts(inner: C, max_failures: u32, consecutive_failures: u32) -> Self {
        Self {
            inner,
            max_failures,
            consecutive_failures,
        }
    }

    /// Secondary constructor starting with zero recorded failures.
    #[must_use]
    pub const fn new(inner: C, max_failures: u32) -> Self {
        Self::from_parts(inner, max_failures, 0)
    }

    /// Current consecutive authentication failure count.
    #[must_use]
    pub const fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    /// Borrows the underlying decorated console.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.inner
    }

    fn guard_lockout(&self) -> Result<(), AuthFault> {
        if self.max_failures > 0 && self.consecutive_failures >= self.max_failures {
            return Err(AuthFault::AuthenticationLocked {
                failures: self.consecutive_failures,
            });
        }
        Ok(())
    }

    fn observe_auth<T>(&mut self, result: Result<T, AuthFault>) -> Result<T, AuthFault> {
        match result {
            Ok(v) => {
                self.consecutive_failures = 0;
                Ok(v)
            }
            Err(AuthFault::InvalidCredentials) => {
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                Err(AuthFault::InvalidCredentials)
            }
            Err(other) => Err(other),
        }
    }
}

impl<C: SessionAuthority> SessionAuthority for LockoutConsole<C> {
    fn login_user(
        &mut self,
        user: UserId,
        passphrase: &[u8],
        channel: ChannelHandle,
    ) -> Result<UserSession, AuthFault> {
        self.guard_lockout()?;
        let res = self.inner.login_user(user, passphrase, channel);
        self.observe_auth(res)
    }

    fn logout_user(&mut self, session: UserSession) -> Result<(), AuthFault> {
        self.inner.logout_user(session)
    }

    fn share_container(
        &mut self,
        session: &UserSession,
        recipient: RealmId,
        app: AppId,
        mode: AccessMode,
        channel: ChannelHandle,
    ) -> Result<LocalShareGrant, AuthFault> {
        self.inner
            .share_container(session, recipient, app, mode, channel)
    }

    fn revoke_share(&mut self, session: &UserSession, share_id: u64) -> Result<(), AuthFault> {
        self.inner.revoke_share(session, share_id)
    }

    fn enter_operator_console(
        &mut self,
        sak: TrustedPathSeal,
        owner_passphrase: &[u8],
    ) -> Result<UserAdminCap, AuthFault> {
        self.guard_lockout()?;
        let res = self.inner.enter_operator_console(sak, owner_passphrase);
        self.observe_auth(res)
    }

    fn exit_operator_console(&mut self, admin: UserAdminCap) -> Result<(), AuthFault> {
        self.inner.exit_operator_console(admin)
    }

    fn create_user(
        &mut self,
        admin: &UserAdminCap,
        user: UserId,
        realm: RealmId,
        passphrase: &[u8],
        quota: QuotaLimit,
    ) -> Result<(), AuthFault> {
        self.inner
            .create_user(admin, user, realm, passphrase, quota)
    }

    fn delete_user(&mut self, admin: &UserAdminCap, user: UserId) -> Result<RealmId, AuthFault> {
        self.inner.delete_user(admin, user)
    }

    fn set_realm_quota(
        &mut self,
        admin: &UserAdminCap,
        realm: RealmId,
        quota: QuotaLimit,
    ) -> Result<(), AuthFault> {
        self.inner.set_realm_quota(admin, realm, quota)
    }

    fn stage_os_update(
        &mut self,
        admin: &UserAdminCap,
        version: u64,
        root_hash: ContentHash,
    ) -> Result<(), AuthFault> {
        self.inner.stage_os_update(admin, version, root_hash)
    }

    fn confirm_os_update(&mut self, admin: &UserAdminCap) -> Result<u64, AuthFault> {
        self.inner.confirm_os_update(admin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::RingAuditLog;
    use badger_abi::CapSlot;

    #[test]
    fn operator_console_requires_trusted_path_and_manages_users_without_sudo() {
        let owner = UserId::new(1).unwrap();
        let owner_realm = RealmId::new(10).unwrap();
        let alice = UserId::new(2).unwrap();
        let alice_realm = RealmId::new(20).unwrap();

        let mut sak = SecureAttentionKey::new(0xCAFE);
        let mut wrong_sak = SecureAttentionKey::new(0xDEAD);

        let base: OperatorConsole = OperatorConsole::bootstrap(
            0xCAFE,
            owner,
            owner_realm,
            b"owner-pass",
            QuotaLimit::new(4096, 32),
        )
        .unwrap();
        let mut console =
            AuditedConsole::new(LockoutConsole::new(base, 3), RingAuditLog::<16>::new());

        // Forged/foreign SAK is rejected.
        assert_eq!(
            console.enter_operator_console(wrong_sak.press(), b"owner-pass"),
            Err(AuthFault::InvalidTrustedPath)
        );

        // Owner enters Operator Console with genuine SAK + passphrase.
        let admin = console
            .enter_operator_console(sak.press(), b"owner-pass")
            .unwrap();
        console
            .create_user(
                &admin,
                alice,
                alice_realm,
                b"alice-secret",
                QuotaLimit::new(1024, 16),
            )
            .unwrap();
        console
            .set_realm_quota(&admin, alice_realm, QuotaLimit::new(2048, 24))
            .unwrap();
        console
            .stage_os_update(&admin, 2, ContentHash::from_bytes([0xAB; 32]))
            .unwrap();
        assert_eq!(console.confirm_os_update(&admin), Ok(2));
        assert_eq!(
            console.stage_os_update(&admin, 2, ContentHash::from_bytes([0xCD; 32])),
            Err(AuthFault::VersionRegression {
                current: 2,
                proposed: 2
            })
        );
        console.exit_operator_console(admin).unwrap();

        // Everyday unprivileged user login + local sharing.
        let alice_session = console
            .login_user(alice, b"alice-secret", ChannelHandle::new(CapSlot::new(5)))
            .unwrap();
        let notes = AppId::new(7).unwrap();
        let share = console
            .share_container(
                &alice_session,
                owner_realm,
                notes,
                AccessMode::ReadOnly,
                ChannelHandle::new(CapSlot::new(6)),
            )
            .unwrap();
        assert_eq!(share.owner_realm(), alice_realm);
        assert_eq!(share.recipient_realm(), owner_realm);
        console
            .revoke_share(&alice_session, share.share_id())
            .unwrap();
        console.logout_user(alice_session).unwrap();

        // Owner can delete Alice's account to reclaim disk space, but cannot delete themselves.
        let admin2 = console
            .enter_operator_console(sak.press(), b"owner-pass")
            .unwrap();
        assert_eq!(
            console.delete_user(&admin2, owner),
            Err(AuthFault::CannotDeleteOwner)
        );
        assert_eq!(console.delete_user(&admin2, alice), Ok(alice_realm));
        console.exit_operator_console(admin2).unwrap();

        assert!(console.audit().total_recorded() >= 10);
    }

    #[test]
    fn lockout_decorator_blocks_after_consecutive_bad_passphrases() {
        let owner = UserId::new(1).unwrap();
        let realm = RealmId::new(10).unwrap();
        let base: OperatorConsole =
            OperatorConsole::bootstrap(1, owner, realm, b"good-pass", QuotaLimit::new(1024, 8))
                .unwrap();
        let mut console = LockoutConsole::new(base, 2);

        let ch = ChannelHandle::new(CapSlot::new(1));
        assert_eq!(
            console.login_user(owner, b"wrong1", ch),
            Err(AuthFault::InvalidCredentials)
        );
        assert_eq!(
            console.login_user(owner, b"wrong2", ch),
            Err(AuthFault::InvalidCredentials)
        );
        assert_eq!(
            console.login_user(owner, b"good-pass", ch),
            Err(AuthFault::AuthenticationLocked { failures: 2 })
        );
    }
}
