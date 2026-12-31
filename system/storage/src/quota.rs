//! Per-realm and per-container storage quota value objects ([`QuotaLimit`], [`QuotaUsage`]) and
//! [`QuotaLedger`] enforcing byte and entry budgets before commits.

use core::fmt;

use crate::path::{AppId, RealmId};

/// Immutable byte and entry ceiling for a user realm or an application container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuotaLimit {
    max_bytes: u64,
    max_entries: u32,
}

impl QuotaLimit {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(max_bytes: u64, max_entries: u32) -> Self {
        Self {
            max_bytes,
            max_entries,
        }
    }

    /// Maximum stored plaintext bytes allowed.
    #[must_use]
    pub const fn max_bytes(self) -> u64 {
        self.max_bytes
    }

    /// Maximum distinct file entries allowed.
    #[must_use]
    pub const fn max_entries(self) -> u32 {
        self.max_entries
    }
}

/// Immutable accounting snapshot of consumed bytes and entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct QuotaUsage {
    used_bytes: u64,
    used_entries: u32,
}

impl QuotaUsage {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(used_bytes: u64, used_entries: u32) -> Self {
        Self {
            used_bytes,
            used_entries,
        }
    }

    /// Consumed plaintext bytes.
    #[must_use]
    pub const fn used_bytes(self) -> u64 {
        self.used_bytes
    }

    /// Consumed file entry count.
    #[must_use]
    pub const fn used_entries(self) -> u32 {
        self.used_entries
    }

    /// Computes updated usage after replacing `(old_bytes, old_entries)` with
    /// `(new_bytes, new_entries)`.
    pub fn apply_delta(
        self,
        old_bytes: u64,
        new_bytes: u64,
        old_entries: u32,
        new_entries: u32,
    ) -> Result<Self, QuotaFault> {
        let bytes = self
            .used_bytes
            .saturating_sub(old_bytes)
            .checked_add(new_bytes)
            .ok_or(QuotaFault::Overflow)?;
        let entries = self
            .used_entries
            .saturating_sub(old_entries)
            .checked_add(new_entries)
            .ok_or(QuotaFault::Overflow)?;
        Ok(Self::new(bytes, entries))
    }
}

/// Typed failure raised when a write or package install would violate quota budgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuotaFault {
    /// User realm byte ceiling would be exceeded.
    RealmBytesExceeded { limit: u64, requested: u64 },
    /// User realm entry ceiling would be exceeded.
    RealmEntriesExceeded { limit: u32, requested: u32 },
    /// Application container byte ceiling would be exceeded.
    ContainerBytesExceeded { limit: u64, requested: u64 },
    /// Application container entry ceiling would be exceeded.
    ContainerEntriesExceeded { limit: u32, requested: u32 },
    /// Quota ledger table is at fixed capacity.
    LedgerFull,
    /// Arithmetic overflow during quota calculation.
    Overflow,
}

impl fmt::Display for QuotaFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RealmBytesExceeded { limit, requested } => {
                write!(f, "realm byte quota exceeded ({requested} > {limit})")
            }
            Self::RealmEntriesExceeded { limit, requested } => {
                write!(f, "realm entry quota exceeded ({requested} > {limit})")
            }
            Self::ContainerBytesExceeded { limit, requested } => {
                write!(f, "container byte quota exceeded ({requested} > {limit})")
            }
            Self::ContainerEntriesExceeded { limit, requested } => {
                write!(f, "container entry quota exceeded ({requested} > {limit})")
            }
            Self::LedgerFull => write!(f, "quota ledger capacity exceeded"),
            Self::Overflow => write!(f, "quota accounting overflow"),
        }
    }
}

#[derive(Clone, Copy)]
struct RealmAccount {
    realm: RealmId,
    limit: QuotaLimit,
    usage: QuotaUsage,
}

#[derive(Clone, Copy)]
struct ContainerAccount {
    realm: RealmId,
    app: AppId,
    limit: QuotaLimit,
    usage: QuotaUsage,
}

/// Fixed-capacity hierarchical quota ledger enforcing both realm-wide and per-container ceilings.
pub struct QuotaLedger<const MAX_REALMS: usize, const MAX_CONTAINERS: usize> {
    realms: [Option<RealmAccount>; MAX_REALMS],
    containers: [Option<ContainerAccount>; MAX_CONTAINERS],
}

impl<const MAX_REALMS: usize, const MAX_CONTAINERS: usize> QuotaLedger<MAX_REALMS, MAX_CONTAINERS> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            realms: [None; MAX_REALMS],
            containers: [None; MAX_CONTAINERS],
        }
    }

    fn realm_index(&self, realm: RealmId) -> Option<usize> {
        self.realms
            .iter()
            .position(|slot| matches!(slot, Some(r) if r.realm == realm))
    }

    fn container_index(&self, realm: RealmId, app: AppId) -> Option<usize> {
        self.containers
            .iter()
            .position(|slot| matches!(slot, Some(c) if c.realm == realm && c.app == app))
    }

    /// Registers a realm quota ceiling (or updates it if already registered).
    pub fn set_realm_limit(&mut self, realm: RealmId, limit: QuotaLimit) -> Result<(), QuotaFault> {
        if let Some(idx) = self.realm_index(realm) {
            if let Some(ref mut acc) = self.realms[idx] {
                acc.limit = limit;
            }
            return Ok(());
        }
        let empty = self
            .realms
            .iter()
            .position(Option::is_none)
            .ok_or(QuotaFault::LedgerFull)?;
        self.realms[empty] = Some(RealmAccount {
            realm,
            limit,
            usage: QuotaUsage::default(),
        });
        Ok(())
    }

    /// Registers a container quota ceiling (or updates it if already registered).
    pub fn set_container_limit(
        &mut self,
        realm: RealmId,
        app: AppId,
        limit: QuotaLimit,
    ) -> Result<(), QuotaFault> {
        if let Some(idx) = self.container_index(realm, app) {
            if let Some(ref mut acc) = self.containers[idx] {
                acc.limit = limit;
            }
            return Ok(());
        }
        let empty = self
            .containers
            .iter()
            .position(Option::is_none)
            .ok_or(QuotaFault::LedgerFull)?;
        self.containers[empty] = Some(ContainerAccount {
            realm,
            app,
            limit,
            usage: QuotaUsage::default(),
        });
        Ok(())
    }

    /// Verifies that applying a `(old_bytes -> new_bytes, old_entries -> new_entries)` delta to
    /// `(realm, app)` stays within both container and realm limits, without mutating state.
    pub fn check_delta(
        &self,
        realm: RealmId,
        app: AppId,
        old_bytes: u64,
        new_bytes: u64,
        old_entries: u32,
        new_entries: u32,
    ) -> Result<(), QuotaFault> {
        if let Some(Some(c)) = self
            .container_index(realm, app)
            .and_then(|idx| self.containers.get(idx))
        {
            let next = c
                .usage
                .apply_delta(old_bytes, new_bytes, old_entries, new_entries)?;
            if next.used_bytes() > c.limit.max_bytes() {
                return Err(QuotaFault::ContainerBytesExceeded {
                    limit: c.limit.max_bytes(),
                    requested: next.used_bytes(),
                });
            }
            if next.used_entries() > c.limit.max_entries() {
                return Err(QuotaFault::ContainerEntriesExceeded {
                    limit: c.limit.max_entries(),
                    requested: next.used_entries(),
                });
            }
        }
        if let Some(Some(r)) = self.realm_index(realm).and_then(|idx| self.realms.get(idx)) {
            let next = r
                .usage
                .apply_delta(old_bytes, new_bytes, old_entries, new_entries)?;
            if next.used_bytes() > r.limit.max_bytes() {
                return Err(QuotaFault::RealmBytesExceeded {
                    limit: r.limit.max_bytes(),
                    requested: next.used_bytes(),
                });
            }
            if next.used_entries() > r.limit.max_entries() {
                return Err(QuotaFault::RealmEntriesExceeded {
                    limit: r.limit.max_entries(),
                    requested: next.used_entries(),
                });
            }
        }
        Ok(())
    }

    /// Commits a previously checked delta to both container and realm usage counters.
    pub fn commit_delta(
        &mut self,
        realm: RealmId,
        app: AppId,
        old_bytes: u64,
        new_bytes: u64,
        old_entries: u32,
        new_entries: u32,
    ) -> Result<(), QuotaFault> {
        self.check_delta(realm, app, old_bytes, new_bytes, old_entries, new_entries)?;
        if let Some(c_idx) = self.container_index(realm, app) {
            if let Some(ref mut c) = self.containers[c_idx] {
                c.usage = c
                    .usage
                    .apply_delta(old_bytes, new_bytes, old_entries, new_entries)?;
            }
        }
        if let Some(r_idx) = self.realm_index(realm) {
            if let Some(ref mut r) = self.realms[r_idx] {
                r.usage = r
                    .usage
                    .apply_delta(old_bytes, new_bytes, old_entries, new_entries)?;
            }
        }
        Ok(())
    }

    /// Reclaims all quota consumed by `(realm, app)` and removes its container account.
    pub fn reclaim_container(&mut self, realm: RealmId, app: AppId) {
        if let Some(c_idx) = self.container_index(realm, app) {
            if let Some(c) = self.containers[c_idx].take() {
                if let Some(r_idx) = self.realm_index(realm) {
                    if let Some(ref mut r) = self.realms[r_idx] {
                        r.usage = QuotaUsage::new(
                            r.usage.used_bytes().saturating_sub(c.usage.used_bytes()),
                            r.usage
                                .used_entries()
                                .saturating_sub(c.usage.used_entries()),
                        );
                    }
                }
            }
        }
    }

    /// Reclaims all containers belonging to `realm` and resets its usage to zero.
    pub fn reclaim_realm(&mut self, realm: RealmId) {
        for slot in &mut self.containers {
            if matches!(slot, Some(c) if c.realm == realm) {
                *slot = None;
            }
        }
        if let Some(r_idx) = self.realm_index(realm) {
            if let Some(ref mut r) = self.realms[r_idx] {
                r.usage = QuotaUsage::default();
            }
        }
    }

    /// Returns current usage for `realm`.
    #[must_use]
    pub fn realm_usage(&self, realm: RealmId) -> Option<QuotaUsage> {
        let idx = self.realm_index(realm)?;
        self.realms[idx].map(|r| r.usage)
    }

    /// Returns current usage for `(realm, app)`.
    #[must_use]
    pub fn container_usage(&self, realm: RealmId, app: AppId) -> Option<QuotaUsage> {
        let idx = self.container_index(realm, app)?;
        self.containers[idx].map(|c| c.usage)
    }
}

impl<const MAX_REALMS: usize, const MAX_CONTAINERS: usize> Default
    for QuotaLedger<MAX_REALMS, MAX_CONTAINERS>
{
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_ledger_enforces_container_and_realm_ceilings_and_reclaims() {
        let r1 = RealmId::new(1).unwrap();
        let a1 = AppId::new(1).unwrap();
        let a2 = AppId::new(2).unwrap();

        let mut ledger = QuotaLedger::<2, 4>::new();
        ledger
            .set_realm_limit(r1, QuotaLimit::new(1000, 5))
            .unwrap();
        ledger
            .set_container_limit(r1, a1, QuotaLimit::new(600, 3))
            .unwrap();
        ledger
            .set_container_limit(r1, a2, QuotaLimit::new(600, 3))
            .unwrap();

        ledger.commit_delta(r1, a1, 0, 500, 0, 2).unwrap();
        assert_eq!(
            ledger.commit_delta(r1, a1, 0, 150, 0, 1),
            Err(QuotaFault::ContainerBytesExceeded {
                limit: 600,
                requested: 650,
            })
        );
        // App 2 would stay under its own 600 limit, but exceeds realm's 1000 byte limit:
        assert_eq!(
            ledger.commit_delta(r1, a2, 0, 550, 0, 1),
            Err(QuotaFault::RealmBytesExceeded {
                limit: 1000,
                requested: 1050,
            })
        );
        ledger.commit_delta(r1, a2, 0, 400, 0, 1).unwrap();
        assert_eq!(ledger.realm_usage(r1), Some(QuotaUsage::new(900, 3)));

        ledger.reclaim_container(r1, a1);
        assert_eq!(ledger.container_usage(r1, a1), None);
        assert_eq!(ledger.realm_usage(r1), Some(QuotaUsage::new(400, 1)));
    }
}
