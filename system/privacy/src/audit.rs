//! Shared zero-heap privacy audit trail ([`AuditEvent`], [`AuditSink`], [`RingAuditLog`])
//! composed into services exclusively through Elegant Objects decorators.

use badger_storage::{AccessMode, AppId, RealmId};

use crate::clipboard::WindowId;
use crate::media::SensorKind;
use crate::settings::SettingKey;
use crate::trusted_path::UserId;

/// Default capacity of [`RingAuditLog`] (`64` events).
pub const DEFAULT_AUDIT_CAPACITY: usize = 64;

/// Immutable audit record emitted by privacy-service decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditEvent {
    /// A new user account was registered via the System Operator Console.
    UserRegistered { user: UserId, realm: RealmId },
    /// A user account was deleted via the System Operator Console for disk reclamation.
    UserDeleted { user: UserId, realm: RealmId },
    /// A user authenticated into an unprivileged realm session.
    UserLoggedIn { user: UserId, realm: RealmId },
    /// A user closed their unprivileged realm session.
    UserLoggedOut { user: UserId },
    /// The device owner entered the Trusted Path System Operator Console.
    OperatorEntered { owner: UserId },
    /// The device owner exited the Trusted Path System Operator Console.
    OperatorExited { owner: UserId },
    /// A realm storage quota was updated from the Operator Console.
    QuotaUpdated {
        realm: RealmId,
        max_bytes: u64,
        max_entries: u32,
    },
    /// A pending OS update root was staged from the Operator Console.
    OsUpdateStaged { version: u64 },
    /// A staged OS update root was confirmed from the Operator Console.
    OsUpdateConfirmed { version: u64 },
    /// A user granted a local container share to another user realm.
    LocalShareGranted {
        from: RealmId,
        to: RealmId,
        app: AppId,
        mode: AccessMode,
    },
    /// A user revoked an existing local container share.
    LocalShareRevoked { share_id: u64 },
    /// An unprivileged app submitted a pending System Settings proposal.
    SettingProposed {
        proposal_id: u64,
        key: SettingKey,
        proposer: AppId,
    },
    /// The user confirmed a pending System Settings proposal via Trusted Path.
    SettingCommitted { proposal_id: u64, key: SettingKey },
    /// The user rejected a pending System Settings proposal via Trusted Path.
    SettingRejected { proposal_id: u64, key: SettingKey },
    /// A hardware copy/drag gesture staged a read-only `FrozenPage` in the Compositor.
    ClipboardStaged {
        source_window: WindowId,
        page_slot: u16,
    },
    /// A hardware paste/drop gesture delivered a `FrozenPage` to a target window.
    ClipboardTransferred {
        source_window: WindowId,
        target_window: WindowId,
        page_slot: u16,
    },
    /// A clipboard transfer was denied by policy (e.g. cross-realm boundary or missing gesture).
    ClipboardDenied { target_window: WindowId },
    /// A user-consented ephemeral media capture session was opened.
    MediaSessionOpened {
        session_id: u64,
        sensor: SensorKind,
        app: AppId,
    },
    /// An active media capture session was revoked or severed.
    MediaSessionRevoked { session_id: u64, sensor: SensorKind },
    /// All active sessions on a sensor were severed (e.g. hardware mute switch).
    MediaSensorSevered { sensor: SensorKind, count: usize },
    /// All active sessions bound to a closed window were severed.
    MediaWindowClosed { window: WindowId, count: usize },
    /// A zero-copy `FrozenPage` media frame was delivered to an authorized session.
    MediaFrameDelivered {
        session_id: u64,
        sensor: SensorKind,
        page_slot: u16,
    },
    /// A media session open or frame capture attempt was denied.
    MediaCaptureDenied { sensor: SensorKind, app: AppId },
}

/// Sink contract receiving immutable [`AuditEvent`] notifications from decorators.
pub trait AuditSink {
    /// Appends one [`AuditEvent`] to the audit trail.
    fn record(&mut self, event: AuditEvent);
}

/// Fixed-capacity zero-heap ring buffer implementing [`AuditSink`].
#[derive(Debug)]
pub struct RingAuditLog<const N: usize = DEFAULT_AUDIT_CAPACITY> {
    entries: [Option<AuditEvent>; N],
    head: usize,
    len: usize,
    total_recorded: u64,
}

impl<const N: usize> RingAuditLog<N> {
    /// Code-free primary constructor initializing an empty audit ring.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            head: 0,
            len: 0,
            total_recorded: 0,
        }
    }

    /// Number of events currently retained in the ring (`<= N`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no events have been recorded yet.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Monotonic count of all events ever recorded, including overwritten entries.
    #[must_use]
    pub const fn total_recorded(&self) -> u64 {
        self.total_recorded
    }

    /// Returns the most recently recorded event, if any.
    #[must_use]
    pub fn latest(&self) -> Option<AuditEvent> {
        if self.len == 0 || N == 0 {
            return None;
        }
        let idx = (self.head + self.len - 1) % N;
        self.entries[idx]
    }

    /// Returns the `index`-th retained event in oldest-to-newest order.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<AuditEvent> {
        if index >= self.len || N == 0 {
            return None;
        }
        self.entries[(self.head + index) % N]
    }
}

impl<const N: usize> Default for RingAuditLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> AuditSink for RingAuditLog<N> {
    fn record(&mut self, event: AuditEvent) {
        self.total_recorded = self.total_recorded.saturating_add(1);
        if N == 0 {
            return;
        }
        if self.len < N {
            let slot = (self.head + self.len) % N;
            self.entries[slot] = Some(event);
            self.len += 1;
        } else {
            self.entries[self.head] = Some(event);
            self.head = (self.head + 1) % N;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_audit_log_overwrites_oldest_in_fifo_order() {
        let mut log: RingAuditLog<2> = RingAuditLog::new();
        let u1 = UserId::new(1).unwrap();
        let u2 = UserId::new(2).unwrap();
        let u3 = UserId::new(3).unwrap();

        log.record(AuditEvent::UserLoggedOut { user: u1 });
        log.record(AuditEvent::UserLoggedOut { user: u2 });
        log.record(AuditEvent::UserLoggedOut { user: u3 });

        assert_eq!(log.len(), 2);
        assert_eq!(log.total_recorded(), 3);
        assert_eq!(log.get(0), Some(AuditEvent::UserLoggedOut { user: u2 }));
        assert_eq!(log.get(1), Some(AuditEvent::UserLoggedOut { user: u3 }));
        assert_eq!(log.latest(), Some(AuditEvent::UserLoggedOut { user: u3 }));
    }
}
