use core::fmt;
use core::num::NonZeroU16;

use crate::captable::DmaStreamId;
use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{DomainId, FrameAddress, PageAccess};
use crate::frame::{ContiguousFramePool, FrameFault, FramePool, FrameSpan, QuotaFramePool};
use crate::quarantine::{
    DmaFrameGuard, DmaPin, QuarantineFault, QuarantinedFrames, StreamResetProof,
};

/// Outcome of releasing a single domain hold on a tracked physical frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameDisposition {
    /// Frame remains [`PageState::Frozen`] with `readers` active read-only holds remaining.
    Retained { readers: NonZeroU16 },
    /// Sole `Exclusive` owner released the frame, returning it to its [`FramePool`].
    ReclaimedExclusive,
    /// Final `Frozen` reader released the frame, returning it to its [`FramePool`].
    ReclaimedFrozen,
    /// Sole `Exclusive` owner released a DMA-active frame; withheld in kernel quarantine until
    /// hardware `stream` is reset or rebound (`docs/ARCHITECTURE.md` §6).
    Quarantined { stream: DmaStreamId },
}

/// Violation of Badger OS's `1 Writer XOR N Readers` page-ownership state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnershipFault {
    /// Acting [`DomainId`] is not the current `Exclusive` holder of the frame.
    WrongDomain,
    /// Attempted an `Exclusive`-only mutation (`Move`) on an immutable `Frozen` frame.
    FrozenImmutable,
    /// Attempted `Freeze` on a frame that is already `Frozen`.
    AlreadyFrozen,
    /// Attempted `ShareFrozen` on a mutable `Exclusive` frame prior to freezing.
    RequiresFrozenState,
    /// Active `Frozen` reader count reached `u16::MAX`.
    ShareLimitReached,
    /// Requested `(domain, access)` mapping violates `PageState` or RAM-vs-MMIO isolation.
    AccessForbidden,
    /// Attempted `Move`, `Freeze`, or `ShareFrozen` on a frame currently pinned or quarantined for DMA.
    DmaActive,
}

/// Combined failure of a [`PageSpace`] operation across pool allocation and ownership rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryFault {
    /// Underlying [`FramePool`] or quota decorator rejected `acquire` or `release`.
    Pool(FrameFault),
    /// Ownership state-machine invariant rejected the requested transition or mapping.
    Ownership(OwnershipFault),
    /// Target [`FrameAddress`] is not currently tracked as an owned frame in this [`PageSpace`].
    UntrackedFrame,
    /// Fixed-capacity `no_std` tracking table has no free slots remaining.
    TrackingExhausted,
}

/// State-transition command applied to an owned physical frame inside [`PageSpace`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnershipTransition {
    /// Zero-copy `Exclusive` ownership handoff from `from` to `to` (`CapTransfer::Move`).
    Move { from: DomainId, to: DomainId },
    /// Freezes `owner`'s `Exclusive` frame into immutable `Frozen { readers: 1 }`.
    Freeze { owner: DomainId },
    /// Adds one read-only hold to an already `Frozen` frame (`1 -> N` readers).
    ShareFrozen,
}

impl fmt::Display for OwnershipTransition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Move { from, to } => write!(f, "move({} -> {})", from.raw(), to.raw()),
            Self::Freeze { owner } => write!(f, "freeze(dom={})", owner.raw()),
            Self::ShareFrozen => f.write_str("share_frozen"),
        }
    }
}

/// Kernel-enforced `1 Writer XOR N Readers` state of an owned 4 KiB physical page.
///
/// Notice that `Frozen` stores [`NonZeroU16`]: a `Frozen` page with zero readers is
/// unrepresentable at compile time. Per-process `CapTable` handles gate which domains
/// hold frozen references, while `readers` tracks the active reference count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageState {
    /// Mutable page owned strictly by a single protection domain (`&mut Page`).
    Exclusive { owner: DomainId },
    /// Immutable page shared read-only across `readers >= 1` holds (`&Page`).
    Frozen { readers: NonZeroU16 },
}

impl PageState {
    const ONE_READER: NonZeroU16 = NonZeroU16::MIN;

    /// Constructs an initial [`Self::Exclusive`] state owned by `owner`.
    pub const fn exclusive(owner: DomainId) -> Self {
        Self::Exclusive { owner }
    }

    /// Returns `true` when `(domain, access)` is legal under `1 Writer XOR N Readers` and `W^X`.
    #[must_use]
    pub const fn permits_mapping(self, domain: DomainId, access: PageAccess) -> bool {
        match self {
            Self::Exclusive { owner } => {
                owner.raw() == domain.raw()
                    && matches!(access, PageAccess::ReadWrite | PageAccess::ReadOnly)
            }
            Self::Frozen { .. } => {
                matches!(access, PageAccess::ReadOnly | PageAccess::ReadExecute)
            }
        }
    }

    /// Applies `change` (`Move`, `Freeze`, or `ShareFrozen`) to this page state.
    pub const fn apply(self, change: OwnershipTransition) -> Result<Self, OwnershipFault> {
        match change {
            OwnershipTransition::Move { from, to } => match self {
                Self::Exclusive { owner } if owner.raw() == from.raw() => {
                    Ok(Self::Exclusive { owner: to })
                }
                Self::Exclusive { .. } => Err(OwnershipFault::WrongDomain),
                Self::Frozen { .. } => Err(OwnershipFault::FrozenImmutable),
            },
            OwnershipTransition::Freeze { owner: caller } => match self {
                Self::Exclusive { owner } if owner.raw() == caller.raw() => Ok(Self::Frozen {
                    readers: Self::ONE_READER,
                }),
                Self::Exclusive { .. } => Err(OwnershipFault::WrongDomain),
                Self::Frozen { .. } => Err(OwnershipFault::AlreadyFrozen),
            },
            OwnershipTransition::ShareFrozen => match self {
                Self::Frozen { readers } => match readers.checked_add(1) {
                    Some(incremented) => Ok(Self::Frozen {
                        readers: incremented,
                    }),
                    None => Err(OwnershipFault::ShareLimitReached),
                },
                Self::Exclusive { .. } => Err(OwnershipFault::RequiresFrozenState),
            },
        }
    }

    pub(crate) const fn release_hold(
        self,
        caller: DomainId,
    ) -> Result<ReleaseStep, OwnershipFault> {
        match self {
            Self::Exclusive { owner } if owner.raw() == caller.raw() => {
                Ok(ReleaseStep::ReclaimExclusive)
            }
            Self::Exclusive { .. } => Err(OwnershipFault::WrongDomain),
            Self::Frozen { readers } => match NonZeroU16::new(readers.get() - 1) {
                Some(remaining) => Ok(ReleaseStep::Retain(remaining)),
                None => Ok(ReleaseStep::ReclaimFrozen),
            },
        }
    }
}

impl fmt::Display for PageState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exclusive { owner } => write!(f, "Exclusive(dom={})", owner.raw()),
            Self::Frozen { readers } => write!(f, "Frozen(readers={})", readers.get()),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ReleaseStep {
    Retain(NonZeroU16),
    ReclaimExclusive,
    ReclaimFrozen,
}

/// Focused 4-method page-ownership contract (*Tell, Don't Ask*, `< 5` methods).
///
/// Composes with [`DomainQuotaPageSpace`], [`TracedPageSpace`], [`BoundedPageSpace`],
/// and [`crate::OwnershipGuardedPlatform`].
pub trait PageSpace {
    /// Claims a fresh physical frame from the underlying pool in [`PageState::Exclusive`] for `owner`.
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault>;

    /// Applies an [`OwnershipTransition`] (`Move`, `Freeze`, or `ShareFrozen`) to `frame`.
    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault>;

    /// Releases `caller`'s hold on `frame`, returning it to the [`FramePool`] once no holds remain.
    fn release_frame(
        &mut self,
        frame: FrameAddress,
        caller: DomainId,
    ) -> Result<FrameDisposition, MemoryFault>;

    /// Verifies that mapping `frame` into `domain` with `access` satisfies ownership and MMIO laws.
    fn authorize_mapping(
        &self,
        frame: FrameAddress,
        domain: DomainId,
        access: PageAccess,
    ) -> Result<(), MemoryFault>;
}

impl<S: PageSpace + ?Sized> PageSpace for &mut S {
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault> {
        (**self).allocate_exclusive(owner)
    }

    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault> {
        (**self).transition(frame, change)
    }

    fn release_frame(
        &mut self,
        frame: FrameAddress,
        caller: DomainId,
    ) -> Result<FrameDisposition, MemoryFault> {
        (**self).release_frame(frame, caller)
    }

    fn authorize_mapping(
        &self,
        frame: FrameAddress,
        domain: DomainId,
        access: PageAccess,
    ) -> Result<(), MemoryFault> {
        (**self).authorize_mapping(frame, domain, access)
    }
}

#[derive(Clone, Copy)]
struct OwnedFrame {
    frame: FrameAddress,
    state: PageState,
}

impl OwnedFrame {
    const PLACEHOLDER: Self = Self {
        frame: FrameAddress::from_frame_index(0),
        state: PageState::exclusive(DomainId::KERNEL),
    };
}

/// Fixed-capacity `no_std` table mapping active [`FrameAddress`]es to their [`PageState`].
struct OwnershipTable<const N: usize> {
    entries: [OwnedFrame; N],
    len: usize,
}

impl<const N: usize> OwnershipTable<N> {
    const fn new() -> Self {
        Self {
            entries: [OwnedFrame::PLACEHOLDER; N],
            len: 0,
        }
    }

    const fn is_full(&self) -> bool {
        self.len >= N
    }

    fn slot_of(&self, frame: FrameAddress) -> Option<usize> {
        self.entries[..self.len]
            .iter()
            .position(|entry| entry.frame == frame)
    }

    fn insert(&mut self, frame: FrameAddress, state: PageState) {
        self.entries[self.len] = OwnedFrame { frame, state };
        self.len += 1;
    }

    fn remove_slot(&mut self, slot: usize) {
        self.len -= 1;
        self.entries[slot] = self.entries[self.len];
    }
}

/// Core `no_std` [`PageSpace`] binding any [`FramePool`] to a fixed-capacity ownership table.
pub struct OwnedPageSpace<P, const MAX_FRAMES: usize> {
    pool: P,
    table: OwnershipTable<MAX_FRAMES>,
}

impl<P, const MAX_FRAMES: usize> OwnedPageSpace<P, MAX_FRAMES> {
    /// Code-free constructor binding `pool` with an initially empty ownership table.
    pub const fn new(pool: P) -> Self {
        Self {
            pool,
            table: OwnershipTable::new(),
        }
    }

    /// Returns the number of physical frames currently owned (`Exclusive` or `Frozen`).
    pub const fn tracked_frames(&self) -> usize {
        self.table.len
    }
}

impl<P: FramePool, const MAX_FRAMES: usize> PageSpace for OwnedPageSpace<P, MAX_FRAMES> {
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault> {
        if self.table.is_full() {
            return Err(MemoryFault::TrackingExhausted);
        }
        let frame = self.pool.acquire().map_err(MemoryFault::Pool)?;
        self.table.insert(frame, PageState::exclusive(owner));
        Ok(frame)
    }

    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault> {
        let slot = self
            .table
            .slot_of(frame)
            .ok_or(MemoryFault::UntrackedFrame)?;
        let next = self.table.entries[slot]
            .state
            .apply(change)
            .map_err(MemoryFault::Ownership)?;
        self.table.entries[slot].state = next;
        Ok(())
    }

    fn release_frame(
        &mut self,
        frame: FrameAddress,
        caller: DomainId,
    ) -> Result<FrameDisposition, MemoryFault> {
        let slot = self
            .table
            .slot_of(frame)
            .ok_or(MemoryFault::UntrackedFrame)?;
        match self.table.entries[slot]
            .state
            .release_hold(caller)
            .map_err(MemoryFault::Ownership)?
        {
            ReleaseStep::Retain(remaining) => {
                self.table.entries[slot].state = PageState::Frozen { readers: remaining };
                Ok(FrameDisposition::Retained { readers: remaining })
            }
            ReleaseStep::ReclaimExclusive => {
                self.pool.release(frame).map_err(MemoryFault::Pool)?;
                self.table.remove_slot(slot);
                Ok(FrameDisposition::ReclaimedExclusive)
            }
            ReleaseStep::ReclaimFrozen => {
                self.pool.release(frame).map_err(MemoryFault::Pool)?;
                self.table.remove_slot(slot);
                Ok(FrameDisposition::ReclaimedFrozen)
            }
        }
    }

    fn authorize_mapping(
        &self,
        frame: FrameAddress,
        domain: DomainId,
        access: PageAccess,
    ) -> Result<(), MemoryFault> {
        match access {
            PageAccess::DeviceMmio => {
                if self.table.slot_of(frame).is_some() {
                    Err(MemoryFault::Ownership(OwnershipFault::AccessForbidden))
                } else {
                    Ok(())
                }
            }
            PageAccess::ReadOnly | PageAccess::ReadWrite | PageAccess::ReadExecute => {
                let slot = self
                    .table
                    .slot_of(frame)
                    .ok_or(MemoryFault::UntrackedFrame)?;
                if self.table.entries[slot]
                    .state
                    .permits_mapping(domain, access)
                {
                    Ok(())
                } else {
                    Err(MemoryFault::Ownership(OwnershipFault::AccessForbidden))
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct DomainUsage {
    domain: DomainId,
    exclusive_pages: u16,
}

/// Fixed-capacity `no_std` per-domain `Exclusive` page usage table.
struct DomainUsageTable<const N: usize> {
    entries: [DomainUsage; N],
    len: usize,
}

impl<const N: usize> DomainUsageTable<N> {
    const fn new() -> Self {
        Self {
            entries: [DomainUsage {
                domain: DomainId::KERNEL,
                exclusive_pages: 0,
            }; N],
            len: 0,
        }
    }

    fn slot_of(&self, domain: DomainId) -> Option<usize> {
        self.entries[..self.len]
            .iter()
            .position(|entry| entry.domain == domain)
    }

    fn verify_headroom(&self, domain: DomainId, limit: u16) -> Result<(), MemoryFault> {
        match self.slot_of(domain) {
            Some(slot) if self.entries[slot].exclusive_pages >= limit => {
                Err(MemoryFault::Pool(FrameFault::QuotaExceeded))
            }
            Some(_) => Ok(()),
            None if limit == 0 => Err(MemoryFault::Pool(FrameFault::QuotaExceeded)),
            None if self.len >= N => Err(MemoryFault::TrackingExhausted),
            None => Ok(()),
        }
    }

    fn charge(&mut self, domain: DomainId) {
        match self.slot_of(domain) {
            Some(slot) => self.entries[slot].exclusive_pages += 1,
            None => {
                self.entries[self.len] = DomainUsage {
                    domain,
                    exclusive_pages: 1,
                };
                self.len += 1;
            }
        }
    }

    fn credit(&mut self, domain: DomainId) {
        if let Some(slot) = self.slot_of(domain) {
            self.entries[slot].exclusive_pages -= 1;
            if self.entries[slot].exclusive_pages == 0 {
                self.len -= 1;
                self.entries[slot] = self.entries[self.len];
            }
        }
    }
}

/// Decorator enforcing a per-[`DomainId`] ceiling on `Exclusive` pages across allocations,
/// zero-copy `Move` transfers, `Freeze` transitions, and releases.
pub struct DomainQuotaPageSpace<S, const MAX_DOMAINS: usize> {
    limit_per_domain: u16,
    usage: DomainUsageTable<MAX_DOMAINS>,
    origin: S,
}

impl<S, const MAX_DOMAINS: usize> DomainQuotaPageSpace<S, MAX_DOMAINS> {
    /// Code-free constructor capping each domain to at most `limit_per_domain` `Exclusive` pages.
    pub const fn new(limit_per_domain: u16, origin: S) -> Self {
        Self {
            limit_per_domain,
            usage: DomainUsageTable::new(),
            origin,
        }
    }

    /// Returns the number of `Exclusive` pages currently charged to `domain`.
    #[must_use]
    pub fn exclusive_pages_of(&self, domain: DomainId) -> u16 {
        self.usage
            .slot_of(domain)
            .map_or(0, |slot| self.usage.entries[slot].exclusive_pages)
    }
}

impl<S: PageSpace, const MAX_DOMAINS: usize> PageSpace for DomainQuotaPageSpace<S, MAX_DOMAINS> {
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault> {
        self.usage.verify_headroom(owner, self.limit_per_domain)?;
        let frame = self.origin.allocate_exclusive(owner)?;
        self.usage.charge(owner);
        Ok(frame)
    }

    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault> {
        match change {
            OwnershipTransition::Move { from, to } if from != to => {
                self.usage.verify_headroom(to, self.limit_per_domain)?;
                self.origin.transition(frame, change)?;
                self.usage.credit(from);
                self.usage.charge(to);
                Ok(())
            }
            OwnershipTransition::Freeze { owner } => {
                self.origin.transition(frame, change)?;
                self.usage.credit(owner);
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
            self.usage.credit(caller);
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

/// Diagnostic [`PageSpace`] decorator logging ownership transitions onto `console`.
pub struct TracedPageSpace<S, C> {
    origin: S,
    console: C,
}

impl<S, C> TracedPageSpace<S, C> {
    /// Code-free constructor wrapping `origin` with `[MEM  ]` transition logs onto `console`.
    pub const fn new(origin: S, console: C) -> Self {
        Self { origin, console }
    }
}

impl<S: PageSpace, C: Console> PageSpace for TracedPageSpace<S, C> {
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault> {
        let outcome = self.origin.allocate_exclusive(owner);
        match outcome {
            Ok(frame) => {
                Scribe::new(TaggedConsole::new(&mut self.console, "[MEM  ] ")).inscribe_line(
                    format_args!("alloc(dom={}) -> {:#x} Exclusive", owner.raw(), frame.raw()),
                )
            }
            Err(fault) => Scribe::new(TaggedConsole::new(&mut self.console, "[MEM  ] "))
                .inscribe_line(format_args!("alloc(dom={}) -> Err({fault:?})", owner.raw())),
        }
        outcome
    }

    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault> {
        let outcome = self.origin.transition(frame, change);
        Scribe::new(TaggedConsole::new(&mut self.console, "[MEM  ] ")).inscribe_line(format_args!(
            "{change} on {:#x} -> {outcome:?}",
            frame.raw()
        ));
        outcome
    }

    fn release_frame(
        &mut self,
        frame: FrameAddress,
        caller: DomainId,
    ) -> Result<FrameDisposition, MemoryFault> {
        let outcome = self.origin.release_frame(frame, caller);
        Scribe::new(TaggedConsole::new(&mut self.console, "[MEM  ] ")).inscribe_line(format_args!(
            "release({:#x}, dom={}) -> {outcome:?}",
            frame.raw(),
            caller.raw()
        ));
        outcome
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

impl<S: DmaFrameGuard, C: Console> DmaFrameGuard for TracedPageSpace<S, C> {
    fn pin_dma(&mut self, pin: DmaPin, ceiling_pages: NonZeroU16) -> Result<(), QuarantineFault> {
        let outcome = self.origin.pin_dma(pin, ceiling_pages);
        Scribe::new(TaggedConsole::new(&mut self.console, "[MEM  ] "))
            .inscribe_line(format_args!("pin_dma({pin}) -> {outcome:?}"));
        outcome
    }

    fn unpin_dma(&mut self, pin: DmaPin) -> Result<(), QuarantineFault> {
        let outcome = self.origin.unpin_dma(pin);
        Scribe::new(TaggedConsole::new(&mut self.console, "[MEM  ] "))
            .inscribe_line(format_args!("unpin_dma({pin}) -> {outcome:?}"));
        outcome
    }

    fn reclaim_quarantined_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        let outcome = self.origin.reclaim_quarantined_stream(proof);
        Scribe::new(TaggedConsole::new(&mut self.console, "[MEM  ] "))
            .inscribe_line(format_args!("reclaim_dma({proof}) -> {outcome:?}"));
        outcome
    }

    fn rebind_quarantined_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        let outcome = self
            .origin
            .rebind_quarantined_stream(stream, new_owner, ceiling_pages);
        Scribe::new(TaggedConsole::new(&mut self.console, "[MEM  ] ")).inscribe_line(format_args!(
            "rebind_dma(stream={}, dom={}) -> {outcome:?}",
            stream.raw(),
            new_owner.raw()
        ));
        outcome
    }
}

/// Envelope binding [`OwnedPageSpace`] over a [`QuotaFramePool`] and [`ContiguousFramePool`].
pub struct BoundedPageSpace<const WORDS: usize, const MAX_FRAMES: usize> {
    inner: OwnedPageSpace<QuotaFramePool<ContiguousFramePool<WORDS>>, MAX_FRAMES>,
}

impl<const WORDS: usize, const MAX_FRAMES: usize> BoundedPageSpace<WORDS, MAX_FRAMES> {
    const fn from_inner(
        inner: OwnedPageSpace<QuotaFramePool<ContiguousFramePool<WORDS>>, MAX_FRAMES>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary constructor creating a quota-bounded contiguous RAM ownership space.
    pub const fn new(span: FrameSpan, frame_quota: usize) -> Self {
        Self::from_inner(OwnedPageSpace::new(QuotaFramePool::new(
            frame_quota,
            ContiguousFramePool::new(span),
        )))
    }
}

impl<const WORDS: usize, const MAX_FRAMES: usize> PageSpace
    for BoundedPageSpace<WORDS, MAX_FRAMES>
{
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault> {
        self.inner.allocate_exclusive(owner)
    }

    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault> {
        self.inner.transition(frame, change)
    }

    fn release_frame(
        &mut self,
        frame: FrameAddress,
        caller: DomainId,
    ) -> Result<FrameDisposition, MemoryFault> {
        self.inner.release_frame(frame, caller)
    }

    fn authorize_mapping(
        &self,
        frame: FrameAddress,
        domain: DomainId,
        access: PageAccess,
    ) -> Result<(), MemoryFault> {
        self.inner.authorize_mapping(frame, domain, access)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;
    use crate::frame::FakeFramePool;

    #[test]
    fn exclusive_move_freeze_share_and_refcounted_reclaim_lifecycle() {
        let span = FrameSpan::new(FrameAddress::from_aligned(0x4000_0000).unwrap(), 4);
        let mut pool = FakeFramePool::<4>::new();
        pool.seed_span(span);
        let mut log = FakeConsole::<1024>::new();

        let dom_a = DomainId::new(1);
        let dom_b = DomainId::new(2);
        let dom_c = DomainId::new(3);

        {
            let mut space = TracedPageSpace::new(OwnedPageSpace::<_, 4>::new(&mut pool), &mut log);

            let frame = space.allocate_exclusive(dom_a).unwrap();
            assert_eq!(
                space.authorize_mapping(frame, dom_a, PageAccess::ReadWrite),
                Ok(())
            );
            assert_eq!(
                space.authorize_mapping(frame, dom_b, PageAccess::ReadOnly),
                Err(MemoryFault::Ownership(OwnershipFault::AccessForbidden))
            );

            // Foreign domain cannot hijack or release dom_a's Exclusive frame:
            assert_eq!(
                space.transition(
                    frame,
                    OwnershipTransition::Move {
                        from: dom_b,
                        to: dom_c,
                    }
                ),
                Err(MemoryFault::Ownership(OwnershipFault::WrongDomain))
            );
            assert_eq!(
                space.release_frame(frame, dom_b),
                Err(MemoryFault::Ownership(OwnershipFault::WrongDomain))
            );

            // Cannot share an Exclusive frame without freezing first:
            assert_eq!(
                space.transition(frame, OwnershipTransition::ShareFrozen),
                Err(MemoryFault::Ownership(OwnershipFault::RequiresFrozenState))
            );

            // Zero-copy Exclusive handoff dom_a -> dom_b:
            space
                .transition(
                    frame,
                    OwnershipTransition::Move {
                        from: dom_a,
                        to: dom_b,
                    },
                )
                .unwrap();
            assert_eq!(
                space.authorize_mapping(frame, dom_b, PageAccess::ReadWrite),
                Ok(())
            );

            // Freeze by dom_b -> 1 reader, then share -> 2 readers:
            space
                .transition(frame, OwnershipTransition::Freeze { owner: dom_b })
                .unwrap();
            space
                .transition(frame, OwnershipTransition::ShareFrozen)
                .unwrap();

            // Frozen frame is strictly immutable (cannot move or map ReadWrite):
            assert_eq!(
                space.transition(
                    frame,
                    OwnershipTransition::Move {
                        from: dom_b,
                        to: dom_a,
                    }
                ),
                Err(MemoryFault::Ownership(OwnershipFault::FrozenImmutable))
            );
            assert_eq!(
                space.authorize_mapping(frame, dom_b, PageAccess::ReadWrite),
                Err(MemoryFault::Ownership(OwnershipFault::AccessForbidden))
            );
            assert_eq!(
                space.authorize_mapping(frame, dom_c, PageAccess::ReadExecute),
                Ok(())
            );

            // First release retains Frozen(1); second release reclaims physical frame to pool:
            assert_eq!(
                space.release_frame(frame, dom_b),
                Ok(FrameDisposition::Retained {
                    readers: NonZeroU16::new(1).unwrap()
                })
            );
            assert_eq!(
                space.release_frame(frame, dom_c),
                Ok(FrameDisposition::ReclaimedFrozen)
            );
            assert_eq!(
                space.authorize_mapping(frame, dom_c, PageAccess::ReadOnly),
                Err(MemoryFault::UntrackedFrame)
            );
        }

        assert_eq!(pool.available(), 4);
        assert!(log.text().unwrap().contains("[MEM  ] freeze(dom=2)"));
    }

    #[test]
    fn domain_quota_decorator_tracks_allocations_moves_freezes_and_releases() {
        let span = FrameSpan::new(FrameAddress::from_aligned(0x6000_0000).unwrap(), 4);
        let mut pool = FakeFramePool::<4>::new();
        pool.seed_span(span);

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);

        let mut space =
            DomainQuotaPageSpace::<_, 4>::new(1, OwnedPageSpace::<_, 4>::new(&mut pool));

        let f1 = space.allocate_exclusive(dom1).unwrap();
        assert_eq!(space.exclusive_pages_of(dom1), 1);
        assert_eq!(
            space.allocate_exclusive(dom1),
            Err(MemoryFault::Pool(FrameFault::QuotaExceeded))
        );

        let f2 = space.allocate_exclusive(dom2).unwrap();
        // Moving f1 -> dom2 is blocked because dom2 is already at its 1-page quota:
        assert_eq!(
            space.transition(
                f1,
                OwnershipTransition::Move {
                    from: dom1,
                    to: dom2,
                }
            ),
            Err(MemoryFault::Pool(FrameFault::QuotaExceeded))
        );

        // Freezing f2 frees dom2's Exclusive quota slot, allowing f1 -> dom2 Move!
        space
            .transition(f2, OwnershipTransition::Freeze { owner: dom2 })
            .unwrap();
        assert_eq!(space.exclusive_pages_of(dom2), 0);

        space
            .transition(
                f1,
                OwnershipTransition::Move {
                    from: dom1,
                    to: dom2,
                },
            )
            .unwrap();
        assert_eq!(space.exclusive_pages_of(dom1), 0);
        assert_eq!(space.exclusive_pages_of(dom2), 1);

        // Releasing Frozen f2 does NOT corrupt dom2's Exclusive count:
        assert_eq!(
            space.release_frame(f2, dom2),
            Ok(FrameDisposition::ReclaimedFrozen)
        );
        assert_eq!(space.exclusive_pages_of(dom2), 1);

        assert_eq!(
            space.release_frame(f1, dom2),
            Ok(FrameDisposition::ReclaimedExclusive)
        );
        assert_eq!(space.exclusive_pages_of(dom2), 0);
    }

    #[test]
    fn tracking_exhaustion_does_not_leak_physical_frames_from_pool() {
        let span = FrameSpan::new(FrameAddress::from_aligned(0x5000_0000).unwrap(), 3);
        let mut pool = FakeFramePool::<3>::new();
        pool.seed_span(span);
        {
            let mut space = OwnedPageSpace::<_, 1>::new(&mut pool);
            let _f0 = space.allocate_exclusive(DomainId::new(1)).unwrap();
            assert_eq!(
                space.allocate_exclusive(DomainId::new(1)),
                Err(MemoryFault::TrackingExhausted)
            );
        }
        assert_eq!(pool.available(), 2);
    }
}
