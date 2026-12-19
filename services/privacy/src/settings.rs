//! Protected System Settings Service (§7.3).
//!
//! Architecture invariants:
//! - Applications hold **zero** direct write authority over system settings.
//! - Benign preferences (theme, locale, time format, font scale, reduced motion) are published
//!   as immutable, read-only [`FrozenSettingsSnapshot`] values backed by a [`FrozenPage`].
//! - Any proposed modification is queued as a [`SettingProposal`] and takes effect **only**
//!   after explicit user confirmation carrying a linear hardware [`TrustedPathSeal`].

use core::fmt;

use badger_abi::{FrozenPage, LanguageTag};
use badger_storage::AppId;

use crate::audit::{AuditEvent, AuditSink};
use crate::trusted_path::TrustedPathSeal;

/// Default maximum pending setting proposals (`8`).
pub const DEFAULT_MAX_PROPOSALS: usize = 8;

/// Typed failure raised by Protected System Settings operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsFault {
    /// Proposed value type does not match the target [`SettingKey`].
    TypeMismatch { key: SettingKey },
    /// Numeric preference value is outside its safe display bounds.
    OutOfRange { min: u16, max: u16, provided: u16 },
    /// Pending proposal queue reached its fixed capacity.
    ProposalQueueFull,
    /// Proposal identifier was not found (or was already confirmed/rejected).
    ProposalNotFound(ProposalId),
    /// Supplied [`TrustedPathSeal`] did not originate from this console or was replayed.
    InvalidTrustedPath,
    /// Settings mutations are currently blocked by a policy lockdown decorator.
    PolicyLocked,
}

impl fmt::Display for SettingsFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TypeMismatch { key } => write!(f, "setting value type mismatch for {key:?}"),
            Self::OutOfRange { min, max, provided } => {
                write!(
                    f,
                    "setting value {provided} out of allowed range {min}..={max}"
                )
            }
            Self::ProposalQueueFull => write!(f, "system settings proposal queue is full"),
            Self::ProposalNotFound(id) => write!(f, "setting proposal {} not found", id.raw()),
            Self::InvalidTrustedPath => write!(f, "trusted path confirmation seal rejected"),
            Self::PolicyLocked => write!(f, "system settings are locked by active policy"),
        }
    }
}

/// Visual theme preference exposed in [`FrozenSettingsSnapshot`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Light,
    Dark,
    HighContrast,
}

/// Open BCP-47 locale preference exposed in [`FrozenSettingsSnapshot`].
///
/// Thin alias to [`LanguageTag`] so third-party apps can ship arbitrary languages without ever
/// changing the OS settings ABI.
pub type Locale = LanguageTag;

/// Clock display preference exposed in [`FrozenSettingsSnapshot`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeFormat {
    Hour12,
    Hour24,
}

/// Key identifying one benign system preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingKey {
    Theme,
    Locale,
    TimeFormat,
    FontScalePercent,
    ReducedMotion,
}

/// Strongly typed value for a [`SettingKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingValue {
    Theme(Theme),
    Locale(Locale),
    TimeFormat(TimeFormat),
    /// UI font scale in percent (`75..=200`).
    FontScalePercent(u16),
    ReducedMotion(bool),
}

impl SettingValue {
    /// Validates that `self` matches `key` and lies within safe bounds.
    pub const fn validate_for(self, key: SettingKey) -> Result<(), SettingsFault> {
        match (key, self) {
            (SettingKey::Theme, Self::Theme(_))
            | (SettingKey::Locale, Self::Locale(_))
            | (SettingKey::TimeFormat, Self::TimeFormat(_))
            | (SettingKey::ReducedMotion, Self::ReducedMotion(_)) => Ok(()),
            (SettingKey::FontScalePercent, Self::FontScalePercent(pct)) => {
                if pct < 75 || pct > 200 {
                    Err(SettingsFault::OutOfRange {
                        min: 75,
                        max: 200,
                        provided: pct,
                    })
                } else {
                    Ok(())
                }
            }
            _ => Err(SettingsFault::TypeMismatch { key }),
        }
    }
}

/// Opaque identifier of a queued [`SettingProposal`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProposalId(u64);

impl ProposalId {
    const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Underlying numeric proposal identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Pending setting modification submitted by an unprivileged application awaiting user consent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingProposal {
    id: ProposalId,
    proposer: AppId,
    key: SettingKey,
    value: SettingValue,
}

impl SettingProposal {
    const fn new(id: ProposalId, proposer: AppId, key: SettingKey, value: SettingValue) -> Self {
        Self {
            id,
            proposer,
            key,
            value,
        }
    }

    /// Unique proposal identifier.
    #[must_use]
    pub const fn id(self) -> ProposalId {
        self.id
    }

    /// Application that requested the change.
    #[must_use]
    pub const fn proposer(self) -> AppId {
        self.proposer
    }

    /// Target setting key.
    #[must_use]
    pub const fn key(self) -> SettingKey {
        self.key
    }

    /// Proposed setting value.
    #[must_use]
    pub const fn value(self) -> SettingValue {
        self.value
    }
}

/// Immutable, read-only snapshot of benign system preferences distributed via a [`FrozenPage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrozenSettingsSnapshot {
    revision: u64,
    page: FrozenPage,
    theme: Theme,
    locale: Locale,
    time_format: TimeFormat,
    font_scale_percent: u16,
    reduced_motion: bool,
}

impl FrozenSettingsSnapshot {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        revision: u64,
        page: FrozenPage,
        theme: Theme,
        locale: Locale,
        time_format: TimeFormat,
        font_scale_percent: u16,
        reduced_motion: bool,
    ) -> Self {
        Self {
            revision,
            page,
            theme,
            locale,
            time_format,
            font_scale_percent,
            reduced_motion,
        }
    }

    /// Secondary constructor providing safe OS defaults on `page`.
    #[must_use]
    pub const fn defaults(page: FrozenPage) -> Self {
        Self::new(
            1,
            page,
            Theme::Light,
            LanguageTag::EN_US,
            TimeFormat::Hour24,
            100,
            false,
        )
    }

    /// Monotonic snapshot revision incremented on every confirmed change.
    #[must_use]
    pub const fn revision(self) -> u64 {
        self.revision
    }

    /// Read-only `Frozen` page capability carrying this snapshot to apps.
    #[must_use]
    pub const fn page(self) -> FrozenPage {
        self.page
    }

    /// Active visual theme.
    #[must_use]
    pub const fn theme(self) -> Theme {
        self.theme
    }

    /// Active locale.
    #[must_use]
    pub const fn locale(self) -> Locale {
        self.locale
    }

    /// Active clock format.
    #[must_use]
    pub const fn time_format(self) -> TimeFormat {
        self.time_format
    }

    /// Active UI font scale percentage (`75..=200`).
    #[must_use]
    pub const fn font_scale_percent(self) -> u16 {
        self.font_scale_percent
    }

    /// Whether reduced-motion animations are enabled.
    #[must_use]
    pub const fn reduced_motion(self) -> bool {
        self.reduced_motion
    }

    const fn with_applied(self, value: SettingValue) -> Self {
        let rev = self.revision.saturating_add(1);
        match value {
            SettingValue::Theme(theme) => Self::new(
                rev,
                self.page,
                theme,
                self.locale,
                self.time_format,
                self.font_scale_percent,
                self.reduced_motion,
            ),
            SettingValue::Locale(locale) => Self::new(
                rev,
                self.page,
                self.theme,
                locale,
                self.time_format,
                self.font_scale_percent,
                self.reduced_motion,
            ),
            SettingValue::TimeFormat(time_format) => Self::new(
                rev,
                self.page,
                self.theme,
                self.locale,
                time_format,
                self.font_scale_percent,
                self.reduced_motion,
            ),
            SettingValue::FontScalePercent(font_scale_percent) => Self::new(
                rev,
                self.page,
                self.theme,
                self.locale,
                self.time_format,
                font_scale_percent,
                self.reduced_motion,
            ),
            SettingValue::ReducedMotion(reduced_motion) => Self::new(
                rev,
                self.page,
                self.theme,
                self.locale,
                self.time_format,
                self.font_scale_percent,
                reduced_motion,
            ),
        }
    }
}

/// Contract for tamper-proof System Settings access and Trusted Path proposal confirmation.
pub trait SettingsCatalog {
    /// Returns the current read-only [`FrozenSettingsSnapshot`].
    fn snapshot(&self) -> FrozenSettingsSnapshot;

    /// Queues a proposed preference change from an unprivileged app without mutating live state.
    fn propose(
        &mut self,
        proposer: AppId,
        key: SettingKey,
        value: SettingValue,
    ) -> Result<ProposalId, SettingsFault>;

    /// Commits a pending proposal after verifying an explicit user [`TrustedPathSeal`].
    fn confirm(
        &mut self,
        seal: TrustedPathSeal,
        proposal_id: ProposalId,
    ) -> Result<FrozenSettingsSnapshot, SettingsFault>;

    /// Rejects and discards a pending proposal after verifying a [`TrustedPathSeal`].
    fn reject(
        &mut self,
        seal: TrustedPathSeal,
        proposal_id: ProposalId,
    ) -> Result<(), SettingsFault>;

    /// Looks up a pending proposal by identifier.
    fn pending_proposal(&self, proposal_id: ProposalId) -> Option<SettingProposal>;
}

/// Zero-heap Protected System Settings Service implementing [`SettingsCatalog`].
#[derive(Debug)]
pub struct SettingsVault<const MAX_PROPOSALS: usize = DEFAULT_MAX_PROPOSALS> {
    console_id: u64,
    last_seal_seq: u64,
    current: FrozenSettingsSnapshot,
    next_proposal_id: u64,
    proposals: [Option<SettingProposal>; MAX_PROPOSALS],
}

impl<const MAX_PROPOSALS: usize> SettingsVault<MAX_PROPOSALS> {
    /// Code-free primary constructor.
    const fn from_parts(
        console_id: u64,
        last_seal_seq: u64,
        current: FrozenSettingsSnapshot,
        next_proposal_id: u64,
        proposals: [Option<SettingProposal>; MAX_PROPOSALS],
    ) -> Self {
        Self {
            console_id,
            last_seal_seq,
            current,
            next_proposal_id,
            proposals,
        }
    }

    /// Secondary constructor initializing the vault with default preferences on `snapshot_page`.
    #[must_use]
    pub const fn new(console_id: u64, snapshot_page: FrozenPage) -> Self {
        Self::from_parts(
            console_id,
            0,
            FrozenSettingsSnapshot::defaults(snapshot_page),
            1,
            [None; MAX_PROPOSALS],
        )
    }

    /// Number of currently queued pending proposals.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.proposals.iter().flatten().count()
    }

    fn verify_seal(&mut self, seal: TrustedPathSeal) -> Result<(), SettingsFault> {
        if seal.console_id() != self.console_id || seal.sequence() <= self.last_seal_seq {
            return Err(SettingsFault::InvalidTrustedPath);
        }
        self.last_seal_seq = seal.sequence();
        Ok(())
    }

    fn take_proposal(&mut self, proposal_id: ProposalId) -> Result<SettingProposal, SettingsFault> {
        let idx = self
            .proposals
            .iter()
            .position(|slot| matches!(slot, Some(p) if p.id == proposal_id))
            .ok_or(SettingsFault::ProposalNotFound(proposal_id))?;
        self.proposals[idx]
            .take()
            .ok_or(SettingsFault::ProposalNotFound(proposal_id))
    }
}

impl<const MAX_PROPOSALS: usize> SettingsCatalog for SettingsVault<MAX_PROPOSALS> {
    fn snapshot(&self) -> FrozenSettingsSnapshot {
        self.current
    }

    fn propose(
        &mut self,
        proposer: AppId,
        key: SettingKey,
        value: SettingValue,
    ) -> Result<ProposalId, SettingsFault> {
        value.validate_for(key)?;
        let empty = self
            .proposals
            .iter()
            .position(Option::is_none)
            .ok_or(SettingsFault::ProposalQueueFull)?;
        let id = ProposalId::new(self.next_proposal_id);
        self.next_proposal_id = self.next_proposal_id.saturating_add(1);
        self.proposals[empty] = Some(SettingProposal::new(id, proposer, key, value));
        Ok(id)
    }

    fn confirm(
        &mut self,
        seal: TrustedPathSeal,
        proposal_id: ProposalId,
    ) -> Result<FrozenSettingsSnapshot, SettingsFault> {
        self.verify_seal(seal)?;
        let proposal = self.take_proposal(proposal_id)?;
        self.current = self.current.with_applied(proposal.value);
        Ok(self.current)
    }

    fn reject(
        &mut self,
        seal: TrustedPathSeal,
        proposal_id: ProposalId,
    ) -> Result<(), SettingsFault> {
        self.verify_seal(seal)?;
        let _ = self.take_proposal(proposal_id)?;
        Ok(())
    }

    fn pending_proposal(&self, proposal_id: ProposalId) -> Option<SettingProposal> {
        self.proposals
            .iter()
            .flatten()
            .copied()
            .find(|p| p.id == proposal_id)
    }
}

/// Decorator wrapping any [`SettingsCatalog`] to emit [`AuditEvent`] records on proposals,
/// confirmations, and rejections.
#[derive(Debug)]
pub struct AuditedSettings<S, A> {
    inner: S,
    audit: A,
}

impl<S, A> AuditedSettings<S, A> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: S, audit: A) -> Self {
        Self { inner, audit }
    }

    /// Borrows the underlying decorated settings catalog.
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.inner
    }

    /// Borrows the attached audit sink.
    #[must_use]
    pub const fn audit(&self) -> &A {
        &self.audit
    }
}

impl<S: SettingsCatalog, A: AuditSink> SettingsCatalog for AuditedSettings<S, A> {
    fn snapshot(&self) -> FrozenSettingsSnapshot {
        self.inner.snapshot()
    }

    fn propose(
        &mut self,
        proposer: AppId,
        key: SettingKey,
        value: SettingValue,
    ) -> Result<ProposalId, SettingsFault> {
        let id = self.inner.propose(proposer, key, value)?;
        self.audit.record(AuditEvent::SettingProposed {
            proposal_id: id.raw(),
            key,
            proposer,
        });
        Ok(id)
    }

    fn confirm(
        &mut self,
        seal: TrustedPathSeal,
        proposal_id: ProposalId,
    ) -> Result<FrozenSettingsSnapshot, SettingsFault> {
        let key = self.inner.pending_proposal(proposal_id).map(|p| p.key());
        let snap = self.inner.confirm(seal, proposal_id)?;
        if let Some(key) = key {
            self.audit.record(AuditEvent::SettingCommitted {
                proposal_id: proposal_id.raw(),
                key,
            });
        }
        Ok(snap)
    }

    fn reject(
        &mut self,
        seal: TrustedPathSeal,
        proposal_id: ProposalId,
    ) -> Result<(), SettingsFault> {
        let key = self.inner.pending_proposal(proposal_id).map(|p| p.key());
        self.inner.reject(seal, proposal_id)?;
        if let Some(key) = key {
            self.audit.record(AuditEvent::SettingRejected {
                proposal_id: proposal_id.raw(),
                key,
            });
        }
        Ok(())
    }

    fn pending_proposal(&self, proposal_id: ProposalId) -> Option<SettingProposal> {
        self.inner.pending_proposal(proposal_id)
    }
}

/// Decorator wrapping any [`SettingsCatalog`] in an immutable policy lock (e.g. kiosk mode)
/// that denies all proposals and commits while continuing to serve read-only snapshots.
#[derive(Debug)]
pub struct PolicyLockedSettings<S> {
    inner: S,
    locked: bool,
}

impl<S> PolicyLockedSettings<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: S, locked: bool) -> Self {
        Self { inner, locked }
    }

    /// Returns whether the settings catalog is currently policy-locked.
    #[must_use]
    pub const fn is_locked(&self) -> bool {
        self.locked
    }

    /// Toggles the policy lock state.
    pub fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
    }

    /// Borrows the underlying decorated settings catalog.
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.inner
    }
}

impl<S: SettingsCatalog> SettingsCatalog for PolicyLockedSettings<S> {
    fn snapshot(&self) -> FrozenSettingsSnapshot {
        self.inner.snapshot()
    }

    fn propose(
        &mut self,
        proposer: AppId,
        key: SettingKey,
        value: SettingValue,
    ) -> Result<ProposalId, SettingsFault> {
        if self.locked {
            return Err(SettingsFault::PolicyLocked);
        }
        self.inner.propose(proposer, key, value)
    }

    fn confirm(
        &mut self,
        seal: TrustedPathSeal,
        proposal_id: ProposalId,
    ) -> Result<FrozenSettingsSnapshot, SettingsFault> {
        if self.locked {
            return Err(SettingsFault::PolicyLocked);
        }
        self.inner.confirm(seal, proposal_id)
    }

    fn reject(
        &mut self,
        seal: TrustedPathSeal,
        proposal_id: ProposalId,
    ) -> Result<(), SettingsFault> {
        if self.locked {
            return Err(SettingsFault::PolicyLocked);
        }
        self.inner.reject(seal, proposal_id)
    }

    fn pending_proposal(&self, proposal_id: ProposalId) -> Option<SettingProposal> {
        self.inner.pending_proposal(proposal_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::RingAuditLog;
    use crate::trusted_path::SecureAttentionKey;
    use badger_abi::CapSlot;

    #[test]
    fn apps_cannot_mutate_settings_without_trusted_path_confirmation() {
        let page = FrozenPage::new(CapSlot::new(12));
        let mut sak = SecureAttentionKey::new(0x5E77);
        let mut wrong_sak = SecureAttentionKey::new(0xBAD);
        let app = AppId::new(3).unwrap();

        let vault: SettingsVault = SettingsVault::new(0x5E77, page);
        let mut settings = AuditedSettings::new(vault, RingAuditLog::<8>::new());

        assert_eq!(settings.snapshot().theme(), Theme::Light);
        assert_eq!(settings.snapshot().revision(), 1);

        // App proposes dark mode -> live snapshot MUST remain Light!
        let pid = settings
            .propose(app, SettingKey::Theme, SettingValue::Theme(Theme::Dark))
            .unwrap();
        assert_eq!(settings.snapshot().theme(), Theme::Light);

        // Foreign Trusted Path seal is rejected and leaves proposal pending.
        assert_eq!(
            settings.confirm(wrong_sak.press(), pid),
            Err(SettingsFault::InvalidTrustedPath)
        );
        assert!(settings.pending_proposal(pid).is_some());

        // Genuine Trusted Path confirmation commits the change and bumps revision.
        let snap = settings.confirm(sak.press(), pid).unwrap();
        assert_eq!(snap.theme(), Theme::Dark);
        assert_eq!(snap.revision(), 2);
        assert!(settings.pending_proposal(pid).is_none());

        // Out-of-range font scale rejected up front.
        assert_eq!(
            settings.propose(
                app,
                SettingKey::FontScalePercent,
                SettingValue::FontScalePercent(400),
            ),
            Err(SettingsFault::OutOfRange {
                min: 75,
                max: 200,
                provided: 400
            })
        );

        assert_eq!(settings.audit().total_recorded(), 2);
    }

    #[test]
    fn policy_locked_decorator_blocks_writes_while_serving_frozen_snapshots() {
        let page = FrozenPage::new(CapSlot::new(13));
        let app = AppId::new(4).unwrap();
        let mut locked = PolicyLockedSettings::new(SettingsVault::<4>::new(1, page), true);

        assert_eq!(locked.snapshot().locale(), LanguageTag::EN_US);
        assert_eq!(
            locked.propose(
                app,
                SettingKey::Locale,
                SettingValue::Locale(LanguageTag::DE_DE)
            ),
            Err(SettingsFault::PolicyLocked)
        );
    }

    #[test]
    fn settings_vault_accepts_arbitrary_third_party_bcp47_language_tags() {
        let page = FrozenPage::new(CapSlot::new(14));
        let mut sak = SecureAttentionKey::new(0x1188);
        let app = AppId::new(7).unwrap();
        let mut vault: SettingsVault = SettingsVault::new(0x1188, page);

        let pt_br = LanguageTag::parse("pt-BR").unwrap();
        let pid = vault
            .propose(app, SettingKey::Locale, SettingValue::Locale(pt_br))
            .unwrap();
        let snap = vault.confirm(sak.press(), pid).unwrap();
        assert_eq!(snap.locale(), pt_br);
        assert_eq!(snap.locale().base_language(), "pt");
    }
}
