use core::fmt;

use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{CapTransfer, DomainId, SyscallPayload};
use crate::event::{EventSource, KernelEvent};

const STACK_ALIGNMENT_MASK: u64 = 0xf;

/// Failure reason returned by [`TaskBootstrap`] validation or a [`ContextBank`] operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextFault {
    /// User-space task operations (`spawn`, `imbue_registers`, `retire`) cannot target [`DomainId::KERNEL`].
    KernelDomainForbidden,
    /// Target [`DomainId`] exceeds the context bank's supported domain ceiling.
    InvalidDomain,
    /// Entry instruction pointer is null/invalid or stack pointer violates 16-byte ABI alignment.
    InvalidBootstrap,
    /// Attempted to `spawn` a user context for a domain that already holds a live context.
    AlreadySpawned,
    /// Attempted `imbue_registers` or `retire` on a domain with no active user context.
    NotSpawned,
    /// Context bank has been locked against post-bootstrap `spawn` admissions by [`SealedContextBank`].
    BankSealed,
    /// Fixed-capacity context bank has no free task slots remaining.
    CapacityExhausted,
}

/// ISA-independent initial register seed for a newly spawned unprivileged (`EL0` / `U-mode`) task.
///
/// Guarantees at construction:
/// - `domain != DomainId::KERNEL`
/// - `entry_pc != 0` (null guard page is never executable)
/// - `stack_top != 0` and 16-byte aligned (`stack_top & 0xf == 0`)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskBootstrap {
    domain: DomainId,
    entry_pc: u64,
    stack_top: u64,
    arg0: u64,
}

impl TaskBootstrap {
    const fn from_parts(domain: DomainId, entry_pc: u64, stack_top: u64, arg0: u64) -> Self {
        Self {
            domain,
            entry_pc,
            stack_top,
            arg0,
        }
    }

    /// Validates and constructs an unprivileged [`TaskBootstrap`] seed.
    pub const fn new(
        domain: DomainId,
        entry_pc: u64,
        stack_top: u64,
        arg0: u64,
    ) -> Result<Self, ContextFault> {
        if domain.raw() == DomainId::KERNEL.raw() {
            return Err(ContextFault::KernelDomainForbidden);
        }
        if entry_pc == 0 || stack_top == 0 || (stack_top & STACK_ALIGNMENT_MASK) != 0 {
            return Err(ContextFault::InvalidBootstrap);
        }
        Ok(Self::from_parts(domain, entry_pc, stack_top, arg0))
    }

    /// Returns the isolated user [`DomainId`] owning this execution context.
    #[must_use]
    pub const fn domain(self) -> DomainId {
        self.domain
    }

    /// Returns the initial user-space instruction pointer (`ELR_EL1` / `sepc` / `RIP`).
    #[must_use]
    pub const fn entry_pc(self) -> u64 {
        self.entry_pc
    }

    /// Returns the 16-byte-aligned initial user-space stack pointer (`SP_EL0` / `sp` / `RSP`).
    #[must_use]
    pub const fn stack_top(self) -> u64 {
        self.stack_top
    }

    /// Returns the bootstrap word placed into the first ABI argument register (`x0` / `a0` / `rdi`).
    #[must_use]
    pub const fn arg0(self) -> u64 {
        self.arg0
    }
}

impl fmt::Display for TaskBootstrap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "dom={} pc={:#x} sp={:#x} arg0={:#x}",
            self.domain.raw(),
            self.entry_pc,
            self.stack_top,
            self.arg0
        )
    }
}

/// Hardware-inversion contract managing per-domain unprivileged (`EL0`) CPU register contexts.
///
/// Named as a pure domain noun (`ContextBank` without `-er` suffixes) with strictly 4 methods
/// (`< 5` per *Elegant Objects* §3.1). Concrete banks (`LiveEl0Bank`, [`FakeContextBank`]) also
/// implement [`EventSource`] to resume the selected `EL0` context until its next trap or IRQ.
pub trait ContextBank {
    /// Initializes a zero-scrubbed user-mode register context seeded from `bootstrap`.
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault>;

    /// Selects `domain` (`DomainId::KERNEL` for kernel idle or a user `DomainId`) as active.
    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault>;

    /// Writes Badger OS's 6-word + [`CapTransfer`] ABI registers into `domain`'s saved frame.
    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault>;

    /// Scrubs and destroys `domain`'s user-mode register context.
    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault>;
}

impl<C: ContextBank + ?Sized> ContextBank for &mut C {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        (**self).spawn(bootstrap)
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        (**self).select(domain)
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        (**self).imbue_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        (**self).retire(domain)
    }
}

/// [`ContextBank`] decorator enforcing `[0, max_domains)` bounds and kernel-domain isolation.
pub struct BoundedContextBank<C> {
    max_domains: u16,
    origin: C,
}

impl<C> BoundedContextBank<C> {
    /// Code-free constructor capping valid domain identifiers strictly below `max_domains`.
    #[must_use]
    pub const fn new(max_domains: u16, origin: C) -> Self {
        Self {
            max_domains,
            origin,
        }
    }

    const fn check_domain(&self, domain: DomainId) -> Result<(), ContextFault> {
        if domain.raw() >= self.max_domains {
            Err(ContextFault::InvalidDomain)
        } else {
            Ok(())
        }
    }

    const fn check_user_domain(&self, domain: DomainId) -> Result<(), ContextFault> {
        if domain.raw() == DomainId::KERNEL.raw() {
            Err(ContextFault::KernelDomainForbidden)
        } else {
            self.check_domain(domain)
        }
    }
}

impl<C: ContextBank> ContextBank for BoundedContextBank<C> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        self.check_user_domain(bootstrap.domain())?;
        self.origin.spawn(bootstrap)
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.check_domain(domain)?;
        self.origin.select(domain)
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        self.check_user_domain(domain)?;
        self.origin.imbue_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.check_user_domain(domain)?;
        self.origin.retire(domain)
    }
}

impl<C: EventSource> EventSource for BoundedContextBank<C> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.origin.poll_event()
    }
}

/// Bitmap tracking which [`DomainId`] slots currently own a live spawned user context.
#[derive(Clone, Copy)]
struct SpawnedMask<const WORDS: usize> {
    bits: [u64; WORDS],
}

impl<const WORDS: usize> SpawnedMask<WORDS> {
    const fn new() -> Self {
        Self { bits: [0; WORDS] }
    }

    const fn capacity(&self) -> usize {
        WORDS.saturating_mul(64)
    }

    fn contains(&self, domain: DomainId) -> Result<bool, ContextFault> {
        let idx = usize::from(domain.raw());
        if idx >= self.capacity() {
            return Err(ContextFault::InvalidDomain);
        }
        Ok((self.bits[idx / 64] & (1_u64 << (idx % 64))) != 0)
    }

    fn insert(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        if self.contains(domain)? {
            return Err(ContextFault::AlreadySpawned);
        }
        let idx = usize::from(domain.raw());
        self.bits[idx / 64] |= 1_u64 << (idx % 64);
        Ok(())
    }

    fn remove(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        if !self.contains(domain)? {
            return Err(ContextFault::NotSpawned);
        }
        let idx = usize::from(domain.raw());
        self.bits[idx / 64] &= !(1_u64 << (idx % 64));
        Ok(())
    }
}

/// [`ContextBank`] decorator enforcing strict spawn-before-use and single-spawn lifecycle discipline.
pub struct DisciplinedContextBank<C, const WORDS: usize> {
    spawned: SpawnedMask<WORDS>,
    origin: C,
}

impl<C, const WORDS: usize> DisciplinedContextBank<C, WORDS> {
    /// Code-free constructor wrapping `origin` with a `WORDS * 64`-domain lifecycle bitmap.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self {
            spawned: SpawnedMask::new(),
            origin,
        }
    }
}

impl<C: ContextBank, const WORDS: usize> ContextBank for DisciplinedContextBank<C, WORDS> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        let domain = bootstrap.domain();
        if self.spawned.contains(domain)? {
            return Err(ContextFault::AlreadySpawned);
        }
        self.origin.spawn(bootstrap)?;
        self.spawned.insert(domain)
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.origin.select(domain)
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        if !self.spawned.contains(domain)? {
            return Err(ContextFault::NotSpawned);
        }
        self.origin.imbue_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        if !self.spawned.contains(domain)? {
            return Err(ContextFault::NotSpawned);
        }
        self.origin.retire(domain)?;
        self.spawned.remove(domain)
    }
}

impl<C: EventSource, const WORDS: usize> EventSource for DisciplinedContextBank<C, WORDS> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.origin.poll_event()
    }
}

/// [`ContextBank`] decorator eliding redundant [`ContextBank::select`] calls when the requested
/// [`DomainId`] is already selected and has not been re-spawned or retired in between.
pub struct ElidedSelectContextBank<C> {
    selected: Option<DomainId>,
    origin: C,
}

impl<C> ElidedSelectContextBank<C> {
    const fn with_selected(selected: Option<DomainId>, origin: C) -> Self {
        Self { selected, origin }
    }

    /// Secondary code-free constructor starting with no cached selection.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self::with_selected(None, origin)
    }
}

impl<C: ContextBank> ContextBank for ElidedSelectContextBank<C> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        let domain = bootstrap.domain();
        self.origin.spawn(bootstrap)?;
        if self.selected == Some(domain) {
            self.selected = None;
        }
        Ok(())
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        if self.selected == Some(domain) {
            return Ok(());
        }
        self.origin.select(domain)?;
        self.selected = Some(domain);
        Ok(())
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        self.origin.imbue_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.origin.retire(domain)?;
        if self.selected == Some(domain) {
            self.selected = None;
        }
        Ok(())
    }
}

impl<C: EventSource> EventSource for ElidedSelectContextBank<C> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.origin.poll_event()
    }
}

/// [`ContextBank`] decorator tallying successful [`ContextBank::select`] calls into `tally`.
pub struct CountedContextBank<'a, C> {
    tally: &'a mut usize,
    origin: C,
}

impl<'a, C> CountedContextBank<'a, C> {
    /// Code-free constructor incrementing `tally` on each forwarded `select` call.
    #[must_use]
    pub const fn new(tally: &'a mut usize, origin: C) -> Self {
        Self { tally, origin }
    }
}

impl<C: ContextBank> ContextBank for CountedContextBank<'_, C> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        self.origin.spawn(bootstrap)
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.origin.select(domain)?;
        *self.tally = self.tally.saturating_add(1);
        Ok(())
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        self.origin.imbue_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.origin.retire(domain)
    }
}

impl<C: EventSource> EventSource for CountedContextBank<'_, C> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.origin.poll_event()
    }
}

/// Diagnostic [`ContextBank`] decorator logging context lifecycle operations onto `console`.
pub struct TracedContextBank<C, L> {
    origin: C,
    console: L,
}

impl<C, L> TracedContextBank<C, L> {
    /// Code-free constructor wrapping `origin` with `[CTX  ]` diagnostics onto `console`.
    #[must_use]
    pub const fn new(origin: C, console: L) -> Self {
        Self { origin, console }
    }
}

impl<C: ContextBank, L: Console> ContextBank for TracedContextBank<C, L> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        let outcome = self.origin.spawn(bootstrap);
        Scribe::new(TaggedConsole::new(&mut self.console, "[CTX  ] "))
            .inscribe_line(format_args!("spawn({bootstrap}) -> {outcome:?}"));
        outcome
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        let outcome = self.origin.select(domain);
        Scribe::new(TaggedConsole::new(&mut self.console, "[CTX  ] "))
            .inscribe_line(format_args!("select(dom={}) -> {outcome:?}", domain.raw()));
        outcome
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        let outcome = self.origin.imbue_registers(domain, payload);
        Scribe::new(TaggedConsole::new(&mut self.console, "[CTX  ] ")).inscribe_line(format_args!(
            "imbue(dom={}, w0={:#x}, cap={}) -> {outcome:?}",
            domain.raw(),
            payload.words()[0],
            payload.transfer(),
        ));
        outcome
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        let outcome = self.origin.retire(domain);
        Scribe::new(TaggedConsole::new(&mut self.console, "[CTX  ] "))
            .inscribe_line(format_args!("retire(dom={}) -> {outcome:?}", domain.raw()));
        outcome
    }
}

impl<C: EventSource, L> EventSource for TracedContextBank<C, L> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.origin.poll_event()
    }
}

/// Structural [`ContextBank`] decorator locking down post-boot [`ContextBank::spawn`] calls
/// (`Err(ContextFault::BankSealed)`) while permitting runtime `select`, `imbue_registers`, and `retire`.
pub struct SealedContextBank<C> {
    origin: C,
}

impl<C> SealedContextBank<C> {
    /// Code-free constructor sealing `origin` against new task spawns.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: ContextBank> ContextBank for SealedContextBank<C> {
    fn spawn(&mut self, _bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        Err(ContextFault::BankSealed)
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.origin.select(domain)
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        self.origin.imbue_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.origin.retire(domain)
    }
}

impl<C: EventSource> EventSource for SealedContextBank<C> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.origin.poll_event()
    }
}

/// Envelope composing [`BoundedContextBank`], [`DisciplinedContextBank`], and
/// [`ElidedSelectContextBank`] around a raw [`ContextBank`].
pub struct SafeContextBank<C, const WORDS: usize> {
    inner: BoundedContextBank<DisciplinedContextBank<ElidedSelectContextBank<C>, WORDS>>,
}

impl<C, const WORDS: usize> SafeContextBank<C, WORDS> {
    const fn from_inner(
        inner: BoundedContextBank<DisciplinedContextBank<ElidedSelectContextBank<C>, WORDS>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary code-free constructor guarding `raw` with `max_domains`, lifecycle discipline,
    /// and redundant selection elision.
    #[must_use]
    pub const fn new(max_domains: u16, raw: C) -> Self {
        Self::from_inner(BoundedContextBank::new(
            max_domains,
            DisciplinedContextBank::new(ElidedSelectContextBank::new(raw)),
        ))
    }
}

impl<C: ContextBank, const WORDS: usize> ContextBank for SafeContextBank<C, WORDS> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        self.inner.spawn(bootstrap)
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.inner.select(domain)
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        self.inner.imbue_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.inner.retire(domain)
    }
}

impl<C: EventSource, const WORDS: usize> EventSource for SafeContextBank<C, WORDS> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.inner.poll_event()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FakeTaskSlot {
    bootstrap: TaskBootstrap,
    registers: SyscallPayload,
}

impl FakeTaskSlot {
    const PLACEHOLDER: Self = Self {
        bootstrap: TaskBootstrap::from_parts(DomainId::new(1), 0x1000, 0x2000, 0),
        registers: SyscallPayload::new([0; 6], CapTransfer::None),
    };
}

struct FakeSlotTable<const MAX_TASKS: usize> {
    entries: [FakeTaskSlot; MAX_TASKS],
    len: usize,
}

impl<const MAX_TASKS: usize> FakeSlotTable<MAX_TASKS> {
    const fn new() -> Self {
        Self {
            entries: [FakeTaskSlot::PLACEHOLDER; MAX_TASKS],
            len: 0,
        }
    }

    fn slot_of(&self, domain: DomainId) -> Option<usize> {
        self.entries[..self.len]
            .iter()
            .position(|entry| entry.bootstrap.domain() == domain)
    }

    fn insert(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        if self.slot_of(bootstrap.domain()).is_some() {
            return Err(ContextFault::AlreadySpawned);
        }
        if self.len >= MAX_TASKS {
            return Err(ContextFault::CapacityExhausted);
        }
        let initial_regs =
            SyscallPayload::new([bootstrap.arg0(), 0, 0, 0, 0, 0], CapTransfer::None);
        self.entries[self.len] = FakeTaskSlot {
            bootstrap,
            registers: initial_regs,
        };
        self.len += 1;
        Ok(())
    }

    fn update_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        let idx = self.slot_of(domain).ok_or(ContextFault::NotSpawned)?;
        self.entries[idx].registers = payload;
        Ok(())
    }

    fn remove(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        let idx = self.slot_of(domain).ok_or(ContextFault::NotSpawned)?;
        self.len -= 1;
        self.entries[idx] = self.entries[self.len];
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct ScriptedDomainTrap {
    domain: DomainId,
    event: KernelEvent,
}

struct FakeDomainTrapQueue<const CAP: usize> {
    items: [ScriptedDomainTrap; CAP],
    len: usize,
}

impl<const CAP: usize> FakeDomainTrapQueue<CAP> {
    const fn new() -> Self {
        Self {
            items: [ScriptedDomainTrap {
                domain: DomainId::KERNEL,
                event: KernelEvent::IdleWake,
            }; CAP],
            len: 0,
        }
    }

    fn push(&mut self, domain: DomainId, event: KernelEvent) {
        assert!(
            self.len < CAP,
            "FakeContextBank scripted trap queue exhausted"
        );
        self.items[self.len] = ScriptedDomainTrap { domain, event };
        self.len += 1;
    }

    fn pop_for(&mut self, domain: DomainId) -> Option<KernelEvent> {
        let pos = self.items[..self.len]
            .iter()
            .position(|entry| entry.domain == domain)?;
        let event = self.items[pos].event;
        self.items.copy_within((pos + 1)..self.len, pos);
        self.len -= 1;
        Some(event)
    }

    fn purge_domain(&mut self, domain: DomainId) {
        let mut write = 0;
        for read in 0..self.len {
            if self.items[read].domain != domain {
                self.items[write] = self.items[read];
                write += 1;
            }
        }
        self.len = write;
    }
}

/// First-class deterministic `no_std` fake [`ContextBank`] (`FakeContextBank`) for unit tests
/// and hosted simulation (`adapter-linux-sim`).
///
/// Tracks spawned [`TaskBootstrap`] seeds, imbued ABI register frames, and optional per-domain
/// scripted synchronous traps yielded through [`EventSource`] only while that domain is active.
pub struct FakeContextBank<const MAX_TASKS: usize> {
    slots: FakeSlotTable<MAX_TASKS>,
    active: DomainId,
    traps: FakeDomainTrapQueue<32>,
}

impl<const MAX_TASKS: usize> FakeContextBank<MAX_TASKS> {
    /// Code-free constructor creating an empty fake context bank in [`DomainId::KERNEL`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: FakeSlotTable::new(),
            active: DomainId::KERNEL,
            traps: FakeDomainTrapQueue::new(),
        }
    }

    /// Enqueues a synthetic user-space trap `event` emitted when `domain` executes via [`EventSource`].
    pub fn queue_domain_trap(&mut self, domain: DomainId, event: KernelEvent) {
        self.traps.push(domain, event);
    }

    /// Returns the currently selected [`DomainId`].
    #[must_use]
    pub const fn selected_domain(&self) -> DomainId {
        self.active
    }

    /// Returns the current simulated ABI register frame of `domain`, if spawned.
    #[must_use]
    pub fn registers_of(&self, domain: DomainId) -> Option<SyscallPayload> {
        self.slots
            .slot_of(domain)
            .map(|idx| self.slots.entries[idx].registers)
    }
}

impl<const MAX_TASKS: usize> Default for FakeContextBank<MAX_TASKS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_TASKS: usize> ContextBank for FakeContextBank<MAX_TASKS> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        self.slots.insert(bootstrap)
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.active = domain;
        Ok(())
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        self.slots.update_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.slots.remove(domain)?;
        self.traps.purge_domain(domain);
        if self.active == domain {
            self.active = DomainId::KERNEL;
        }
        Ok(())
    }
}

impl<const MAX_TASKS: usize> EventSource for FakeContextBank<MAX_TASKS> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        if self.active == DomainId::KERNEL || self.slots.slot_of(self.active).is_none() {
            return None;
        }
        self.traps.pop_for(self.active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;
    use crate::domain::CapSlot;

    #[test]
    fn task_bootstrap_rejects_kernel_domain_null_pc_and_misaligned_stacks() {
        assert_eq!(
            TaskBootstrap::new(DomainId::KERNEL, 0x40_0000, 0x40_2000, 0),
            Err(ContextFault::KernelDomainForbidden)
        );
        assert_eq!(
            TaskBootstrap::new(DomainId::new(1), 0, 0x40_2000, 0),
            Err(ContextFault::InvalidBootstrap)
        );
        assert_eq!(
            TaskBootstrap::new(DomainId::new(1), 0x40_0000, 0, 0),
            Err(ContextFault::InvalidBootstrap)
        );
        assert_eq!(
            TaskBootstrap::new(DomainId::new(1), 0x40_0000, 0x40_2008, 0),
            Err(ContextFault::InvalidBootstrap)
        );

        let valid =
            TaskBootstrap::new(DomainId::new(1), 0x40_0000, 0x40_2000, 0xdead_beef).unwrap();
        assert_eq!(valid.domain(), DomainId::new(1));
        assert_eq!(valid.entry_pc(), 0x40_0000);
        assert_eq!(valid.stack_top(), 0x40_2000);
        assert_eq!(valid.arg0(), 0xdead_beef);
    }

    #[test]
    fn safe_counted_and_traced_context_bank_decorators_enforce_lifecycle_and_elision() {
        let mut raw = FakeContextBank::<4>::new();
        let mut log = FakeConsole::<512>::new();
        let mut switches = 0;

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let out_of_range = DomainId::new(8);
        let boot1 = TaskBootstrap::new(dom1, 0x40_0000, 0x40_2000, 77).unwrap();
        let reply = SyscallPayload::new([1, 2, 3, 4, 5, 6], CapTransfer::Move(CapSlot::new(3)));

        raw.queue_domain_trap(dom1, KernelEvent::Syscall(reply));

        {
            let mut safe = SafeContextBank::<_, 1>::new(
                8,
                CountedContextBank::new(&mut switches, TracedContextBank::new(&mut raw, &mut log)),
            );

            assert_eq!(safe.select(out_of_range), Err(ContextFault::InvalidDomain));
            assert_eq!(
                safe.imbue_registers(dom2, reply),
                Err(ContextFault::NotSpawned)
            );

            safe.spawn(boot1).unwrap();
            assert_eq!(safe.spawn(boot1), Err(ContextFault::AlreadySpawned));

            // Selecting dom1 twice is elided to a single underlying switch:
            safe.select(dom1).unwrap();
            safe.select(dom1).unwrap();

            // EventSource yields dom1's scripted trap only while dom1 is active:
            assert_eq!(safe.poll_event(), Some(KernelEvent::Syscall(reply)));
            assert_eq!(safe.poll_event(), None);

            safe.imbue_registers(dom1, reply).unwrap();
            let mut sealed = SealedContextBank::new(&mut safe);
            assert_eq!(sealed.spawn(boot1), Err(ContextFault::BankSealed));
            sealed.retire(dom1).unwrap();
            assert_eq!(sealed.retire(dom1), Err(ContextFault::NotSpawned));
        }

        assert_eq!(switches, 1);
        assert!(raw.registers_of(dom1).is_none());
        assert!(log.text().unwrap().contains("[CTX  ] spawn("));
    }
}
