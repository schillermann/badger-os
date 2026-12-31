//! Trusted File Picker Portal capability grants ([`PortalCap`], [`PortalRights`],
//! [`PortalTarget`]) and [`PortalRegistry`] confining external file access to a single file with
//! monotonic attenuation and instant revocation.

use core::fmt;
use core::num::NonZeroU64;

use crate::path::{AppId, RealmId, ScopedPath};

/// Strongly typed non-zero identifier for an issued single-file portal grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PortalId(NonZeroU64);

impl PortalId {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_non_zero(id: NonZeroU64) -> Self {
        Self(id)
    }

    /// Raw 64-bit portal identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for PortalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "portal#{}", self.raw())
    }
}

/// Access rights carried by a single-file portal grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PortalRights {
    /// Grantee may read only the single target file.
    ReadOnly,
    /// Grantee may read and overwrite only the single target file.
    ReadWrite,
}

impl PortalRights {
    /// Monotonically attenuates rights (`ReadWrite -> ReadOnly` allowed; escalation denied).
    pub const fn attenuate(self, target: Self) -> Result<Self, PortalFault> {
        match (self, target) {
            (Self::ReadWrite, Self::ReadWrite) => Ok(Self::ReadWrite),
            (Self::ReadWrite | Self::ReadOnly, Self::ReadOnly) => Ok(Self::ReadOnly),
            (Self::ReadOnly, Self::ReadWrite) => Err(PortalFault::EscalationDenied),
        }
    }

    /// Returns `true` if write operations are permitted.
    #[must_use]
    pub const fn allows_write(self) -> bool {
        matches!(self, Self::ReadWrite)
    }
}

/// Exact single-file target of a portal grant (`realm`, `owner_app`, `path`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PortalTarget {
    realm: RealmId,
    owner_app: AppId,
    path: ScopedPath,
}

impl PortalTarget {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(realm: RealmId, owner_app: AppId, path: ScopedPath) -> Self {
        Self {
            realm,
            owner_app,
            path,
        }
    }

    /// Owning user realm of the target file.
    #[must_use]
    pub const fn realm(self) -> RealmId {
        self.realm
    }

    /// Owning application container of the target file.
    #[must_use]
    pub const fn owner_app(self) -> AppId {
        self.owner_app
    }

    /// Exact confined path of the single granted file inside `owner_app`'s `data/` container.
    #[must_use]
    pub const fn path(self) -> ScopedPath {
        self.path
    }
}

/// Unforgeable single-file portal capability token held by a grantee application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortalCap {
    id: PortalId,
    grantee: AppId,
    rights: PortalRights,
    generation: u64,
}

impl PortalCap {
    /// Code-free primary constructor.
    pub(crate) const fn new(
        id: PortalId,
        grantee: AppId,
        rights: PortalRights,
        generation: u64,
    ) -> Self {
        Self {
            id,
            grantee,
            rights,
            generation,
        }
    }

    /// Unique portal grant identifier.
    #[must_use]
    pub const fn id(self) -> PortalId {
        self.id
    }

    /// Application authorized to present this portal capability.
    #[must_use]
    pub const fn grantee(self) -> AppId {
        self.grantee
    }

    /// Rights carried by this capability handle.
    #[must_use]
    pub const fn rights(self) -> PortalRights {
        self.rights
    }

    /// Monotonically attenuates this capability handle (e.g. `ReadWrite -> ReadOnly`).
    pub const fn attenuate(self, target: PortalRights) -> Result<Self, PortalFault> {
        match self.rights.attenuate(target) {
            Ok(reduced) => Ok(Self::new(self.id, self.grantee, reduced, self.generation)),
            Err(fault) => Err(fault),
        }
    }
}

/// Typed failure raised by [`PortalRegistry`] and portal capability checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalFault {
    /// Fixed-capacity portal registry is full.
    RegistryFull,
    /// Portal grant does not exist or has been revoked.
    RevokedOrNotFound(PortalId),
    /// Capability generation does not match the active registry slot (stale/replayed handle).
    StaleGeneration,
    /// Grantee mismatch or unauthorized caller.
    WrongGrantee,
    /// Attempted to escalate `ReadOnly` portal rights to `ReadWrite`.
    EscalationDenied,
    /// Attempted to write through a `ReadOnly` portal.
    ReadOnlyPortal,
    /// Portal identifier counter exhausted.
    IdExhausted,
}

impl fmt::Display for PortalFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RegistryFull => write!(f, "portal grant registry is full"),
            Self::RevokedOrNotFound(id) => write!(f, "{id} is revoked or does not exist"),
            Self::StaleGeneration => write!(f, "stale portal capability generation"),
            Self::WrongGrantee => write!(f, "portal capability grantee mismatch"),
            Self::EscalationDenied => write!(f, "portal rights escalation denied"),
            Self::ReadOnlyPortal => write!(f, "write denied on ReadOnly portal capability"),
            Self::IdExhausted => write!(f, "portal identifier sequence exhausted"),
        }
    }
}

#[derive(Clone, Copy)]
struct PortalRecord {
    id: PortalId,
    target: PortalTarget,
    grantee: AppId,
    rights: PortalRights,
    generation: u64,
}

/// Fixed-capacity registry of active single-file portal grants.
pub struct PortalRegistry<const MAX_PORTALS: usize> {
    records: [Option<PortalRecord>; MAX_PORTALS],
    next_id: u64,
    next_generation: u64,
}

impl<const MAX_PORTALS: usize> PortalRegistry<MAX_PORTALS> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            records: [None; MAX_PORTALS],
            next_id: 1,
            next_generation: 1,
        }
    }

    /// Issues a new single-file [`PortalCap`] granting `grantee` access to `target`.
    pub fn issue(
        &mut self,
        target: PortalTarget,
        grantee: AppId,
        rights: PortalRights,
    ) -> Result<PortalCap, PortalFault> {
        let empty = self
            .records
            .iter()
            .position(Option::is_none)
            .ok_or(PortalFault::RegistryFull)?;
        let id = NonZeroU64::new(self.next_id)
            .map(PortalId::from_non_zero)
            .ok_or(PortalFault::IdExhausted)?;
        let generation = self.next_generation;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(PortalFault::IdExhausted)?;
        self.next_generation = self
            .next_generation
            .checked_add(1)
            .ok_or(PortalFault::IdExhausted)?;

        self.records[empty] = Some(PortalRecord {
            id,
            target,
            grantee,
            rights,
            generation,
        });
        Ok(PortalCap::new(id, grantee, rights, generation))
    }

    /// Resolves and authorizes `cap` for read or write access, returning its exact [`PortalTarget`].
    pub fn authorize(
        &self,
        cap: &PortalCap,
        require_write: bool,
    ) -> Result<PortalTarget, PortalFault> {
        let record = self
            .records
            .iter()
            .flatten()
            .find(|r| r.id == cap.id)
            .ok_or(PortalFault::RevokedOrNotFound(cap.id))?;

        if record.generation != cap.generation {
            return Err(PortalFault::StaleGeneration);
        }
        if record.grantee != cap.grantee {
            return Err(PortalFault::WrongGrantee);
        }
        // Cap may be attenuated relative to record, never escalated above record:
        record.rights.attenuate(cap.rights)?;
        if require_write && (!cap.rights.allows_write() || !record.rights.allows_write()) {
            return Err(PortalFault::ReadOnlyPortal);
        }
        Ok(record.target)
    }

    /// Revokes a single portal grant belonging to `realm`.
    pub fn revoke(&mut self, realm: RealmId, id: PortalId) -> Result<(), PortalFault> {
        let idx = self
            .records
            .iter()
            .position(|slot| matches!(slot, Some(r) if r.id == id && r.target.realm() == realm))
            .ok_or(PortalFault::RevokedOrNotFound(id))?;
        self.records[idx] = None;
        Ok(())
    }

    /// Revokes all portal grants targeting a specific deleted file `(realm, owner_app, path)`.
    pub fn revoke_for_file(&mut self, realm: RealmId, owner_app: AppId, path: ScopedPath) -> usize {
        let mut count = 0usize;
        for slot in &mut self.records {
            if let Some(rec) = slot {
                if rec.target.realm() == realm
                    && rec.target.owner_app() == owner_app
                    && rec.target.path() == path
                {
                    *slot = None;
                    count += 1;
                }
            }
        }
        count
    }

    /// Revokes all portal grants targeting `(realm, app)` or granted to `app` in `realm`.
    pub fn revoke_for_container(&mut self, realm: RealmId, app: AppId) -> usize {
        let mut count = 0usize;
        for slot in &mut self.records {
            if let Some(rec) = slot {
                if rec.target.realm() == realm
                    && (rec.target.owner_app() == app || rec.grantee == app)
                {
                    *slot = None;
                    count += 1;
                }
            }
        }
        count
    }

    /// Revokes all portal grants targeting `realm`.
    pub fn revoke_for_realm(&mut self, realm: RealmId) -> usize {
        let mut count = 0usize;
        for slot in &mut self.records {
            if matches!(slot, Some(rec) if rec.target.realm() == realm) {
                *slot = None;
                count += 1;
            }
        }
        count
    }

    /// Returns the number of currently active portal grants.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.records.iter().filter(|s| s.is_some()).count()
    }
}

impl<const MAX_PORTALS: usize> Default for PortalRegistry<MAX_PORTALS> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_registry_enforces_attenuation_and_revocation() {
        let r1 = RealmId::new(1).unwrap();
        let owner = AppId::new(10).unwrap();
        let viewer = AppId::new(20).unwrap();
        let file = ScopedPath::parse("photos/cat.png").unwrap();

        let mut reg = PortalRegistry::<4>::new();
        let rw = reg
            .issue(
                PortalTarget::new(r1, owner, file),
                viewer,
                PortalRights::ReadWrite,
            )
            .unwrap();
        assert_eq!(reg.authorize(&rw, true).unwrap().path(), file);

        let ro = rw.attenuate(PortalRights::ReadOnly).unwrap();
        assert_eq!(reg.authorize(&ro, false).unwrap().path(), file);
        assert_eq!(reg.authorize(&ro, true), Err(PortalFault::ReadOnlyPortal));
        assert_eq!(
            ro.attenuate(PortalRights::ReadWrite),
            Err(PortalFault::EscalationDenied)
        );

        reg.revoke(r1, rw.id()).unwrap();
        assert_eq!(
            reg.authorize(&rw, false),
            Err(PortalFault::RevokedOrNotFound(rw.id()))
        );
        assert_eq!(reg.active_count(), 0);
    }
}
