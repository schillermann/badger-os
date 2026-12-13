use core::fmt;
use core::num::{NonZeroU16, NonZeroU64};

use crate::captable::DmaStreamId;
use crate::domain::{DomainId, FrameAddress, PageAccess, PAGE_SIZE};
use crate::frame::FrameFault;
use crate::ownership::{FrameDisposition, MemoryFault, OwnershipTransition, PageSpace};
use crate::quarantine::{
    DmaFrameGuard, DmaPin, QuarantineFault, QuarantinedFrames, StreamResetProof,
};
use crate::timer::TimerQuantum;

/// Strictly positive per-process `Exclusive` physical RAM ceiling in 4 KiB pages.
///
/// Wrapping [`NonZeroU16`] makes a zero-page process RAM quota unrepresentable at compile time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RamQuota {
    max_pages: NonZeroU16,
}

impl RamQuota {
    /// Primary code-free constructor binding a guaranteed non-zero page ceiling.
    #[must_use]
    pub const fn from_nonzero_pages(max_pages: NonZeroU16) -> Self {
        Self { max_pages }
    }

    /// Secondary constructor creating a [`RamQuota`] if and only if `pages > 0`.
    #[must_use]
    pub const fn from_pages(pages: u16) -> Option<Self> {
        match NonZeroU16::new(pages) {
            Some(nz) => Some(Self::from_nonzero_pages(nz)),
            None => None,
        }
    }

    /// Returns the maximum number of `Exclusive` 4 KiB frames permitted simultaneously.
    #[must_use]
    pub const fn max_pages(self) -> NonZeroU16 {
        self.max_pages
    }

    /// Returns the total byte ceiling (`max_pages * 4096`).
    #[must_use]
    pub const fn max_bytes(self) -> u64 {
        (self.max_pages.get() as u64) * PAGE_SIZE
    }

    /// Verifies that a domain currently holding `current_pages` may claim one more `Exclusive`
    /// frame without exceeding this [`RamQuota`] (*Tell, Don't Ask*).
    pub const fn check_headroom(self, current_pages: u16) -> Result<(), FrameFault> {
        if current_pages < self.max_pages.get() {
            Ok(())
        } else {
            Err(FrameFault::QuotaExceeded)
        }
    }
}

impl fmt::Display for RamQuota {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}p ({} KiB)",
            self.max_pages.get(),
            (self.max_pages.get() as u32) * 4
        )
    }
}

/// Bandwidth-throttled per-process CPU time budget (`budget` within each `period` window).
///
/// Enforces `0 < budget <= period` at construction so impossible >100% single-core shares
/// or zero-duration windows cannot exist in the type system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CpuQuota {
    budget: TimerQuantum,
    period: TimerQuantum,
}

impl CpuQuota {
    const fn from_parts(budget: TimerQuantum, period: TimerQuantum) -> Self {
        Self { budget, period }
    }

    /// Constructs a validated [`CpuQuota`] if and only if `budget <= period`.
    #[must_use]
    pub const fn new(budget: TimerQuantum, period: TimerQuantum) -> Option<Self> {
        if budget.nanos().get() <= period.nanos().get() {
            Some(Self::from_parts(budget, period))
        } else {
            None
        }
    }

    /// Unthrottled (`100%`) CPU share over `period` (`budget == period`).
    #[must_use]
    pub const fn unbounded(period: TimerQuantum) -> Self {
        Self::from_parts(period, period)
    }

    /// Constructs a percentage-based [`CpuQuota`] (`1..=100`% of `period`).
    #[must_use]
    pub const fn percent(percent: u8, period: TimerQuantum) -> Option<Self> {
        if percent == 0 || percent > 100 {
            return None;
        }
        let scaled = (period.nanos().get() as u128 * (percent as u128)) / 100;
        let raw = if scaled == 0 { 1 } else { scaled as u64 };
        match NonZeroU64::new(raw) {
            Some(nz) => Self::new(TimerQuantum::from_nonzero_nanos(nz), period),
            None => None,
        }
    }

    /// Returns the maximum CPU time allowed per replenishment window.
    #[must_use]
    pub const fn budget(self) -> TimerQuantum {
        self.budget
    }

    /// Returns the replenishment window duration.
    #[must_use]
    pub const fn period(self) -> TimerQuantum {
        self.period
    }
}

impl fmt::Display for CpuQuota {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.budget, self.period)
    }
}

/// Cohesive per-process resource envelope combining scheduling time-slice, [`CpuQuota`], and [`RamQuota`].
///
/// Guarantees `slice <= cpu.budget() <= cpu.period()` at construction so contradictory
/// time-slices exceeding the process's entire window budget are unrepresentable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcessQuota {
    slice: TimerQuantum,
    cpu: CpuQuota,
    ram: RamQuota,
}

impl ProcessQuota {
    const fn from_parts(slice: TimerQuantum, cpu: CpuQuota, ram: RamQuota) -> Self {
        Self { slice, cpu, ram }
    }

    /// Validates and constructs a [`ProcessQuota`] if and only if `slice <= cpu.budget()`.
    #[must_use]
    pub const fn new(slice: TimerQuantum, cpu: CpuQuota, ram: RamQuota) -> Option<Self> {
        if slice.nanos().get() <= cpu.budget().nanos().get() {
            Some(Self::from_parts(slice, cpu, ram))
        } else {
            None
        }
    }

    /// Returns the uninterrupted preemptive time-slice quantum.
    #[must_use]
    pub const fn slice(self) -> TimerQuantum {
        self.slice
    }

    /// Returns the per-window [`CpuQuota`] bandwidth ceiling.
    #[must_use]
    pub const fn cpu(self) -> CpuQuota {
        self.cpu
    }

    /// Returns the per-process [`RamQuota`] physical frame ceiling.
    #[must_use]
    pub const fn ram(self) -> RamQuota {
        self.ram
    }
}

impl fmt::Display for ProcessQuota {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "slice={} cpu={} ram={}", self.slice, self.cpu, self.ram)
    }
}

/// Preemption and bandwidth-throttling verdict produced by [`CpuAccount::charge`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceVerdict {
    /// Process retains headroom in both its current time-slice and its [`CpuQuota`] window.
    Continue,
    /// Uninterrupted time-slice reached `quota.slice()`; rotate to tail of ready queue.
    PreemptSlice,
    /// Per-period [`CpuQuota`] budget exhausted; suspend until next replenishment window.
    ThrottleQuota,
}

/// Runtime CPU execution accounting state for a single isolated process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuAccount {
    total_ns: u64,
    window_used_ns: u64,
    slice_used_ns: u64,
}

impl CpuAccount {
    /// Primary code-free constructor binding explicit accounting counters.
    #[must_use]
    pub const fn with_usage(total_ns: u64, window_used_ns: u64, slice_used_ns: u64) -> Self {
        Self {
            total_ns,
            window_used_ns,
            slice_used_ns,
        }
    }

    /// Secondary constructor initializing all CPU counters to zero.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_usage(0, 0, 0)
    }

    /// Charges `delta_ns` of executed CPU time against `quota` and returns the [`SliceVerdict`].
    pub fn charge(&mut self, delta_ns: u64, quota: ProcessQuota) -> SliceVerdict {
        self.total_ns = self.total_ns.saturating_add(delta_ns);
        self.window_used_ns = self.window_used_ns.saturating_add(delta_ns);
        self.slice_used_ns = self.slice_used_ns.saturating_add(delta_ns);

        if self.window_used_ns >= quota.cpu().budget().nanos().get() {
            self.slice_used_ns = 0;
            SliceVerdict::ThrottleQuota
        } else if self.slice_used_ns >= quota.slice().nanos().get() {
            self.slice_used_ns = 0;
            SliceVerdict::PreemptSlice
        } else {
            SliceVerdict::Continue
        }
    }

    /// Resets the current replenishment window usage and active slice counter.
    pub fn replenish_window(&mut self) {
        self.window_used_ns = 0;
        self.slice_used_ns = 0;
    }

    /// Resets the current uninterrupted time-slice counter upon yield, block, or preemption.
    pub fn reset_slice(&mut self) {
        self.slice_used_ns = 0;
    }

    /// Returns cumulative CPU nanoseconds consumed over this process's lifetime.
    #[must_use]
    pub const fn total_nanos(self) -> u64 {
        self.total_ns
    }

    /// Returns CPU nanoseconds consumed within the active replenishment period.
    #[must_use]
    pub const fn window_nanos(self) -> u64 {
        self.window_used_ns
    }
}

/// Failure reason returned when configuring per-process [`RamQuota`] entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuotaFault {
    /// Attempted to assign a user [`RamQuota`] to [`DomainId::KERNEL`].
    KernelDomainForbidden,
    /// Per-domain quota table has no free entries remaining.
    QuotaTableFull,
    /// Target [`DomainId`] has no registered [`RamQuota`].
    QuotaMissing,
    /// Requested [`RamQuota`] update is lower than the domain's currently held `Exclusive` pages,
    /// or attempted to remove a quota while `Exclusive` pages are still held.
    ActivePagesHeld,
}

#[derive(Clone, Copy)]
struct DomainRamEntry {
    domain: DomainId,
    quota: RamQuota,
    used_pages: u16,
}

impl DomainRamEntry {
    const PLACEHOLDER: Self = Self {
        domain: DomainId::KERNEL,
        quota: RamQuota::from_nonzero_pages(NonZeroU16::MIN),
        used_pages: 0,
    };
}

/// Fixed-capacity `no_std` table tracking individual [`RamQuota`] limits and active usage per domain.
struct DomainRamTable<const MAX_DOMAINS: usize> {
    entries: [DomainRamEntry; MAX_DOMAINS],
    len: usize,
}

impl<const MAX_DOMAINS: usize> DomainRamTable<MAX_DOMAINS> {
    const fn new() -> Self {
        Self {
            entries: [DomainRamEntry::PLACEHOLDER; MAX_DOMAINS],
            len: 0,
        }
    }

    fn slot_of(&self, domain: DomainId) -> Option<usize> {
        self.entries[..self.len]
            .iter()
            .position(|entry| entry.domain == domain)
    }

    fn assign(&mut self, domain: DomainId, quota: RamQuota) -> Result<(), QuotaFault> {
        if domain == DomainId::KERNEL {
            return Err(QuotaFault::KernelDomainForbidden);
        }
        if let Some(slot) = self.slot_of(domain) {
            if self.entries[slot].used_pages > quota.max_pages().get() {
                return Err(QuotaFault::ActivePagesHeld);
            }
            self.entries[slot].quota = quota;
            return Ok(());
        }
        if self.len >= MAX_DOMAINS {
            return Err(QuotaFault::QuotaTableFull);
        }
        self.entries[self.len] = DomainRamEntry {
            domain,
            quota,
            used_pages: 0,
        };
        self.len += 1;
        Ok(())
    }

    fn unregister(&mut self, domain: DomainId) -> Result<(), QuotaFault> {
        let slot = self.slot_of(domain).ok_or(QuotaFault::QuotaMissing)?;
        if self.entries[slot].used_pages != 0 {
            return Err(QuotaFault::ActivePagesHeld);
        }
        self.len -= 1;
        self.entries[slot] = self.entries[self.len];
        Ok(())
    }

    fn verify_headroom(&self, domain: DomainId) -> Result<Option<usize>, MemoryFault> {
        if domain == DomainId::KERNEL {
            return Ok(None);
        }
        let slot = self
            .slot_of(domain)
            .ok_or(MemoryFault::Pool(FrameFault::QuotaExceeded))?;
        let entry = self.entries[slot];
        entry
            .quota
            .check_headroom(entry.used_pages)
            .map_err(MemoryFault::Pool)?;
        Ok(Some(slot))
    }

    fn charge_slot(&mut self, slot: Option<usize>) {
        if let Some(idx) = slot {
            self.entries[idx].used_pages += 1;
        }
    }

    fn credit_domain(&mut self, domain: DomainId) {
        if let Some(idx) = self.slot_of(domain) {
            self.entries[idx].used_pages = self.entries[idx].used_pages.saturating_sub(1);
        }
    }

    fn verify_batch_headroom(
        &self,
        domain: DomainId,
        pages: usize,
    ) -> Result<Option<usize>, MemoryFault> {
        if domain == DomainId::KERNEL {
            return Ok(None);
        }
        let slot = self
            .slot_of(domain)
            .ok_or(MemoryFault::Pool(FrameFault::QuotaExceeded))?;
        let entry = self.entries[slot];
        let remaining = usize::from(
            entry
                .quota
                .max_pages()
                .get()
                .saturating_sub(entry.used_pages),
        );
        if pages > remaining {
            return Err(MemoryFault::Pool(FrameFault::QuotaExceeded));
        }
        Ok(Some(slot))
    }

    fn charge_batch(&mut self, slot: Option<usize>, pages: usize) {
        if let Some(idx) = slot {
            self.entries[idx].used_pages = self.entries[idx]
                .used_pages
                .saturating_add(pages.min(u16::MAX as usize) as u16);
        }
    }
}

/// [`PageSpace`] decorator enforcing distinct per-process [`RamQuota`] budgets on every user
/// [`DomainId`] across allocations, zero-copy `Move` transfers, `Freeze` transitions, and releases.
///
/// Unregistered user domains have zero frame authority (`QuotaExceeded`), whereas [`DomainId::KERNEL`]
/// may allocate kernel-owned frames without per-process user quota registration.
pub struct ProcessQuotaPageSpace<S, const MAX_DOMAINS: usize> {
    quotas: DomainRamTable<MAX_DOMAINS>,
    origin: S,
}

impl<S, const MAX_DOMAINS: usize> ProcessQuotaPageSpace<S, MAX_DOMAINS> {
    /// Code-free constructor wrapping `origin` with an initially empty per-process [`RamQuota`] table.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self {
            quotas: DomainRamTable::new(),
            origin,
        }
    }

    /// Registers or updates the [`RamQuota`] assigned to user `domain`.
    pub fn assign_quota(&mut self, domain: DomainId, quota: RamQuota) -> Result<(), QuotaFault> {
        self.quotas.assign(domain, quota)
    }

    /// Removes `domain`'s [`RamQuota`] registration once all of its `Exclusive` frames are released.
    pub fn remove_quota(&mut self, domain: DomainId) -> Result<(), QuotaFault> {
        self.quotas.unregister(domain)
    }

    /// Returns the number of `Exclusive` pages currently charged to `domain` (unit-test inspection).
    #[cfg(test)]
    #[must_use]
    pub fn exclusive_pages_of(&self, domain: DomainId) -> u16 {
        self.quotas
            .slot_of(domain)
            .map_or(0, |idx| self.quotas.entries[idx].used_pages)
    }
}

impl<S: PageSpace, const MAX_DOMAINS: usize> PageSpace for ProcessQuotaPageSpace<S, MAX_DOMAINS> {
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault> {
        let slot = self.quotas.verify_headroom(owner)?;
        let frame = self.origin.allocate_exclusive(owner)?;
        self.quotas.charge_slot(slot);
        Ok(frame)
    }

    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault> {
        match change {
            OwnershipTransition::Move { from, to } if from != to => {
                let dst_slot = self.quotas.verify_headroom(to)?;
                self.origin.transition(frame, change)?;
                self.quotas.credit_domain(from);
                self.quotas.charge_slot(dst_slot);
                Ok(())
            }
            OwnershipTransition::Freeze { owner } => {
                self.origin.transition(frame, change)?;
                self.quotas.credit_domain(owner);
                Ok(())
            }
            OwnershipTransition::Move { .. } | OwnershipTransition::ShareFrozen => {
                self.origin.transition(frame, change)
            }
        }
    }

    fn release_frame(
        &mut self,
        frame: FrameAddress,
        caller: DomainId,
    ) -> Result<FrameDisposition, MemoryFault> {
        let disposition = self.origin.release_frame(frame, caller)?;
        if matches!(
            disposition,
            FrameDisposition::ReclaimedExclusive | FrameDisposition::Quarantined { .. }
        ) {
            self.quotas.credit_domain(caller);
        }
        Ok(disposition)
    }

    fn authorize_mapping(
        &self,
        frame: FrameAddress,
        domain: DomainId,
        access: PageAccess,
    ) -> Result<(), MemoryFault> {
        self.origin.authorize_mapping(frame, domain, access)
    }
}

impl<S: PageSpace + DmaFrameGuard, const MAX_DOMAINS: usize> DmaFrameGuard
    for ProcessQuotaPageSpace<S, MAX_DOMAINS>
{
    fn pin_dma(&mut self, pin: DmaPin, ceiling_pages: NonZeroU16) -> Result<(), QuarantineFault> {
        self.origin.pin_dma(pin, ceiling_pages)
    }

    fn unpin_dma(&mut self, pin: DmaPin) -> Result<(), QuarantineFault> {
        self.origin.unpin_dma(pin)
    }

    fn reclaim_quarantined_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        self.origin.reclaim_quarantined_stream(proof)
    }

    fn rebind_quarantined_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        // Ensure `new_owner` has a registered RamQuota before touching underlying state.
        let _ = self
            .quotas
            .verify_batch_headroom(new_owner, 0)
            .map_err(QuarantineFault::Memory)?;
        let rebound = self
            .origin
            .rebind_quarantined_stream(stream, new_owner, ceiling_pages)?;
        match self.quotas.verify_batch_headroom(new_owner, rebound.len()) {
            Ok(slot) => {
                self.quotas.charge_batch(slot, rebound.len());
                Ok(rebound)
            }
            Err(mem_err) => {
                // Re-quarantine every rebound frame atomically back to `stream` on quota failure.
                for &frame in rebound.frames() {
                    let _ = self.origin.release_frame(frame, new_owner);
                }
                Err(QuarantineFault::Memory(mem_err))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FakeFramePool, FrameSpan};
    use crate::ownership::OwnedPageSpace;

    #[test]
    fn cpu_and_ram_quotas_reject_invalid_bounds_and_account_slices_and_throttling() {
        assert!(RamQuota::from_pages(0).is_none());
        let ram = RamQuota::from_pages(4).unwrap();
        assert_eq!(ram.max_bytes(), 16_384);
        assert_eq!(ram.check_headroom(3), Ok(()));
        assert_eq!(ram.check_headroom(4), Err(FrameFault::QuotaExceeded));

        let slice = TimerQuantum::from_millis(2).unwrap();
        let budget = TimerQuantum::from_millis(5).unwrap();
        let period = TimerQuantum::from_millis(20).unwrap();
        assert!(CpuQuota::new(period, budget).is_none());
        assert!(CpuQuota::percent(0, period).is_none());
        assert!(CpuQuota::percent(101, period).is_none());

        let cpu = CpuQuota::percent(25, period).unwrap();
        assert_eq!(cpu.budget(), budget);
        // Contradictory slice > cpu.budget() is rejected at construction:
        assert!(ProcessQuota::new(period, cpu, ram).is_none());
        let quota = ProcessQuota::new(slice, cpu, ram).unwrap();

        let mut account = CpuAccount::new();
        assert_eq!(account.charge(1_000_000, quota), SliceVerdict::Continue);
        // Crosses 2 ms slice (2_000_000 ns) while below 5 ms budget -> PreemptSlice:
        assert_eq!(account.charge(1_000_000, quota), SliceVerdict::PreemptSlice);
        assert_eq!(account.window_nanos(), 2_000_000);

        // Next 3 ms reaches 5 ms CPU budget -> ThrottleQuota:
        assert_eq!(
            account.charge(3_000_000, quota),
            SliceVerdict::ThrottleQuota
        );
        assert_eq!(account.total_nanos(), 5_000_000);

        account.replenish_window();
        assert_eq!(account.window_nanos(), 0);
        assert_eq!(account.total_nanos(), 5_000_000);
    }

    #[test]
    fn process_quota_page_space_enforces_heterogeneous_per_domain_ram_ceilings() {
        let span = FrameSpan::new(FrameAddress::from_aligned(0x5000_0000).unwrap(), 8);
        let mut pool = FakeFramePool::<8>::new();
        pool.seed_span(span);

        let dom_small = DomainId::new(1);
        let dom_large = DomainId::new(2);
        let dom_unregistered = DomainId::new(3);

        let mut space = ProcessQuotaPageSpace::<_, 4>::new(OwnedPageSpace::<_, 8>::new(&mut pool));
        assert_eq!(
            space.assign_quota(DomainId::KERNEL, RamQuota::from_pages(1).unwrap()),
            Err(QuotaFault::KernelDomainForbidden)
        );
        space
            .assign_quota(dom_small, RamQuota::from_pages(1).unwrap())
            .unwrap();
        space
            .assign_quota(dom_large, RamQuota::from_pages(3).unwrap())
            .unwrap();

        // Unregistered domain cannot allocate any frames:
        assert_eq!(
            space.allocate_exclusive(dom_unregistered),
            Err(MemoryFault::Pool(FrameFault::QuotaExceeded))
        );

        // dom_small capped at 1 page, while dom_large can hold up to 3 pages:
        let f_small = space.allocate_exclusive(dom_small).unwrap();
        assert_eq!(
            space.allocate_exclusive(dom_small),
            Err(MemoryFault::Pool(FrameFault::QuotaExceeded))
        );

        let f_large_1 = space.allocate_exclusive(dom_large).unwrap();
        let f_large_2 = space.allocate_exclusive(dom_large).unwrap();
        assert_eq!(space.exclusive_pages_of(dom_large), 2);

        // Zero-copy Move from dom_small -> dom_large succeeds (dom_large goes 2 -> 3, dom_small 1 -> 0):
        space
            .transition(
                f_small,
                OwnershipTransition::Move {
                    from: dom_small,
                    to: dom_large,
                },
            )
            .unwrap();
        assert_eq!(space.exclusive_pages_of(dom_small), 0);
        assert_eq!(space.exclusive_pages_of(dom_large), 3);

        // Removing quota while frames are still held is blocked; dom_small (0 held) can be removed:
        assert_eq!(
            space.remove_quota(dom_large),
            Err(QuotaFault::ActivePagesHeld)
        );
        space.remove_quota(dom_small).unwrap();

        // Freezing credits exclusive RAM usage:
        space
            .transition(f_large_1, OwnershipTransition::Freeze { owner: dom_large })
            .unwrap();
        assert_eq!(space.exclusive_pages_of(dom_large), 2);

        space.release_frame(f_large_1, dom_large).unwrap();
        space.release_frame(f_large_2, dom_large).unwrap();
        space.release_frame(f_small, dom_large).unwrap();
        assert_eq!(space.exclusive_pages_of(dom_large), 0);
        space.remove_quota(dom_large).unwrap();
    }
}
