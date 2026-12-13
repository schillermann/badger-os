use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::IrqLine;

/// Failure reason returned by an [`IrqChip`] operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrqFault {
    /// Requested [`IrqLine`] exceeds the interrupt chip's supported line count.
    LineOutOfRange,
    /// `complete` was invoked for an [`IrqLine`] that is not currently claimed in-flight.
    NotInFlight,
}

/// Hardware interrupt distribution chip contract (`GICv2`, `PLIC`, [`FakeIrqChip`]).
///
/// Named as a concrete hardware noun (`IrqChip` rather than `-er`) with strictly 4 methods
/// (`< 5` per *Elegant Objects* §3.1). Composes cleanly with [`BoundedIrqChip`],
/// [`DisciplinedIrqChip`], [`StormGuardedIrqChip`], and [`TracedIrqChip`] decorators
/// as well as the [`SafeIrqChip`] envelope.
pub trait IrqChip {
    /// Unmasks `irq` so asserted hardware signals reach the processor.
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault>;

    /// Masks `irq` so hardware ceases delivering it.
    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault>;

    /// Claims the highest-priority pending [`IrqLine`], returning `None` if idle/spurious.
    fn claim_pending(&mut self) -> Option<IrqLine>;

    /// Signals end-of-interrupt (EOI) completion for a previously claimed `irq`.
    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault>;
}

impl<I: IrqChip + ?Sized> IrqChip for &mut I {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        (**self).unmask(irq)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        (**self).mask(irq)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        (**self).claim_pending()
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        (**self).complete(irq)
    }
}

/// Decorator rejecting any [`IrqLine`] with `irq.raw() >= limit` before touching `origin`.
pub struct BoundedIrqChip<I> {
    limit: u32,
    origin: I,
}

impl<I> BoundedIrqChip<I> {
    /// Code-free constructor enforcing `irq.raw() < limit` around `origin`.
    pub const fn new(limit: u32, origin: I) -> Self {
        Self { limit, origin }
    }

    const fn check_bounds(&self, irq: IrqLine) -> Result<(), IrqFault> {
        if irq.raw() < self.limit {
            Ok(())
        } else {
            Err(IrqFault::LineOutOfRange)
        }
    }
}

impl<I: IrqChip> IrqChip for BoundedIrqChip<I> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.check_bounds(irq)?;
        self.origin.unmask(irq)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.check_bounds(irq)?;
        self.origin.mask(irq)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        self.origin.claim_pending()
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.check_bounds(irq)?;
        self.origin.complete(irq)
    }
}

/// Fixed-capacity `no_std` table tracking claimed-but-uncompleted [`IrqLine`]s.
struct ActiveIrqSet<const N: usize> {
    lines: [IrqLine; N],
    len: usize,
}

impl<const N: usize> ActiveIrqSet<N> {
    const fn new() -> Self {
        Self {
            lines: [IrqLine::new(0); N],
            len: 0,
        }
    }

    fn active(&self) -> &[IrqLine] {
        &self.lines[..self.len]
    }

    fn slot_of(&self, irq: IrqLine) -> Option<usize> {
        self.active().iter().position(|entry| *entry == irq)
    }

    fn insert(&mut self, irq: IrqLine) {
        if self.slot_of(irq).is_some() {
            return;
        }
        assert!(
            self.len < N,
            "DisciplinedIrqChip in-flight IRQ table exhausted"
        );
        self.lines[self.len] = irq;
        self.len += 1;
    }

    fn remove_slot(&mut self, slot: usize) {
        self.len -= 1;
        self.lines[slot] = self.lines[self.len];
    }
}

/// Decorator enforcing strict claim-before-complete EOI discipline around `origin`.
///
/// Guarantees that [`IrqChip::complete`] is only forwarded to hardware for an [`IrqLine`]
/// that was genuinely claimed via [`IrqChip::claim_pending`] and not yet completed.
pub struct DisciplinedIrqChip<I, const MAX_ACTIVE: usize> {
    in_flight: ActiveIrqSet<MAX_ACTIVE>,
    origin: I,
}

impl<I, const MAX_ACTIVE: usize> DisciplinedIrqChip<I, MAX_ACTIVE> {
    /// Code-free constructor wrapping `origin` with an empty in-flight set.
    pub const fn new(origin: I) -> Self {
        Self {
            in_flight: ActiveIrqSet::new(),
            origin,
        }
    }

    /// Number of claimed interrupts currently awaiting EOI completion.
    pub const fn in_flight_count(&self) -> usize {
        self.in_flight.len
    }
}

impl<I: IrqChip, const MAX_ACTIVE: usize> IrqChip for DisciplinedIrqChip<I, MAX_ACTIVE> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.origin.unmask(irq)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.origin.mask(irq)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        let claimed = self.origin.claim_pending()?;
        self.in_flight.insert(claimed);
        Some(claimed)
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let slot = self.in_flight.slot_of(irq).ok_or(IrqFault::NotInFlight)?;
        self.origin.complete(irq)?;
        self.in_flight.remove_slot(slot);
        Ok(())
    }
}

/// Diagnostic [`IrqChip`] decorator logging mask, claim, and EOI events onto `console`.
pub struct TracedIrqChip<I, C> {
    origin: I,
    console: C,
}

impl<I, C> TracedIrqChip<I, C> {
    /// Code-free constructor wrapping `origin` with `[IRQ  ]` logs onto `console`.
    pub const fn new(origin: I, console: C) -> Self {
        Self { origin, console }
    }
}

impl<I: IrqChip, C: Console> IrqChip for TracedIrqChip<I, C> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let outcome = self.origin.unmask(irq);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IRQ  ] "))
            .inscribe_line(format_args!("unmask({}) -> {outcome:?}", irq.raw()));
        outcome
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let outcome = self.origin.mask(irq);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IRQ  ] "))
            .inscribe_line(format_args!("mask({}) -> {outcome:?}", irq.raw()));
        outcome
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        let claimed = self.origin.claim_pending();
        if let Some(irq) = claimed {
            Scribe::new(TaggedConsole::new(&mut self.console, "[IRQ  ] "))
                .inscribe_line(format_args!("claim -> {}", irq.raw()));
        }
        claimed
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let outcome = self.origin.complete(irq);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IRQ  ] "))
            .inscribe_line(format_args!("eoi({}) -> {outcome:?}", irq.raw()));
        outcome
    }
}

/// Decorator protecting the microkernel from runaway peripheral interrupt storms.
///
/// If the same [`IrqLine`] is claimed more than `max_streak` consecutive times without
/// an idle gap, `StormGuardedIrqChip` automatically masks and completes the runaway line
/// so faulty user-space drivers cannot livelock the CPU.
pub struct StormGuardedIrqChip<I> {
    max_streak: u32,
    streak_line: IrqLine,
    streak_count: u32,
    origin: I,
}

impl<I> StormGuardedIrqChip<I> {
    /// Code-free constructor enforcing at most `max_streak` consecutive claims of one line.
    pub const fn new(max_streak: u32, origin: I) -> Self {
        Self {
            max_streak,
            streak_line: IrqLine::new(0),
            streak_count: 0,
            origin,
        }
    }

    /// Current consecutive claim streak observed on the active line.
    pub const fn current_streak(&self) -> u32 {
        self.streak_count
    }
}

impl<I: IrqChip> IrqChip for StormGuardedIrqChip<I> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        if self.streak_line == irq {
            self.streak_count = 0;
        }
        self.origin.unmask(irq)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        if self.streak_line == irq {
            self.streak_count = 0;
        }
        self.origin.mask(irq)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        loop {
            let Some(claimed) = self.origin.claim_pending() else {
                self.streak_count = 0;
                return None;
            };

            if self.streak_count > 0 && self.streak_line == claimed {
                self.streak_count = self.streak_count.saturating_add(1);
            } else {
                self.streak_line = claimed;
                self.streak_count = 1;
            }

            if self.streak_count <= self.max_streak {
                return Some(claimed);
            }

            // Storm threshold exceeded: silence and complete the runaway line fail-fast.
            self.origin
                .mask(claimed)
                .expect("StormGuardedIrqChip failed to mask runaway IRQ line");
            self.origin
                .complete(claimed)
                .expect("StormGuardedIrqChip failed to complete runaway IRQ line");
            self.streak_count = 0;
        }
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.origin.complete(irq)
    }
}

/// Envelope combining [`DisciplinedIrqChip`] and [`BoundedIrqChip`] around `I`.
pub struct SafeIrqChip<I, const MAX_ACTIVE: usize> {
    inner: DisciplinedIrqChip<BoundedIrqChip<I>, MAX_ACTIVE>,
}

impl<I, const MAX_ACTIVE: usize> SafeIrqChip<I, MAX_ACTIVE> {
    const fn from_inner(inner: DisciplinedIrqChip<BoundedIrqChip<I>, MAX_ACTIVE>) -> Self {
        Self { inner }
    }

    /// Secondary constructor guarding `raw` with `line_limit` bounds and EOI tracking.
    pub const fn new(line_limit: u32, raw: I) -> Self {
        Self::from_inner(DisciplinedIrqChip::new(BoundedIrqChip::new(
            line_limit, raw,
        )))
    }
}

impl<I: IrqChip, const MAX_ACTIVE: usize> IrqChip for SafeIrqChip<I, MAX_ACTIVE> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.inner.unmask(irq)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.inner.mask(irq)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        self.inner.claim_pending()
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.inner.complete(irq)
    }
}

/// Fixed-capacity `no_std` queue inside [`FakeIrqChip`].
struct PendingIrqs<const N: usize> {
    queue: [IrqLine; N],
    len: usize,
}

impl<const N: usize> PendingIrqs<N> {
    const fn new() -> Self {
        Self {
            queue: [IrqLine::new(0); N],
            len: 0,
        }
    }

    fn push(&mut self, irq: IrqLine) {
        assert!(self.len < N, "FakeIrqChip pending queue exhausted");
        self.queue[self.len] = irq;
        self.len += 1;
    }

    fn pop_matching(&mut self, enabled: &[bool]) -> Option<IrqLine> {
        let pos = self.queue[..self.len]
            .iter()
            .position(|irq| enabled.get(irq.raw() as usize).copied().unwrap_or(false))?;
        let claimed = self.queue[pos];
        self.queue.copy_within((pos + 1)..self.len, pos);
        self.len -= 1;
        Some(claimed)
    }
}

/// First-class fake [`IrqChip`] (`FakeIrqChip`) for deterministic `no_std` unit testing.
pub struct FakeIrqChip<const MAX_LINES: usize, const MAX_PENDING: usize> {
    enabled: [bool; MAX_LINES],
    pending: PendingIrqs<MAX_PENDING>,
    completed: usize,
}

impl<const MAX_LINES: usize, const MAX_PENDING: usize> FakeIrqChip<MAX_LINES, MAX_PENDING> {
    /// Code-free constructor creating an all-masked fake interrupt chip.
    pub const fn new() -> Self {
        Self {
            enabled: [false; MAX_LINES],
            pending: PendingIrqs::new(),
            completed: 0,
        }
    }

    /// Asserts a simulated interrupt line in the pending queue.
    pub fn raise(&mut self, irq: IrqLine) {
        self.pending.push(irq);
    }

    /// Asserts `irq` only when that line is currently unmasked (*Tell, Don't Ask*).
    pub fn raise_if_unmasked(&mut self, irq: IrqLine) {
        if self
            .enabled
            .get(irq.raw() as usize)
            .copied()
            .unwrap_or(false)
        {
            self.pending.push(irq);
        }
    }

    /// Returns the total count of completed EOI signals observed.
    pub const fn completed_count(&self) -> usize {
        self.completed
    }
}

impl<const MAX_LINES: usize, const MAX_PENDING: usize> Default
    for FakeIrqChip<MAX_LINES, MAX_PENDING>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_LINES: usize, const MAX_PENDING: usize> IrqChip
    for FakeIrqChip<MAX_LINES, MAX_PENDING>
{
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let slot = self
            .enabled
            .get_mut(irq.raw() as usize)
            .ok_or(IrqFault::LineOutOfRange)?;
        *slot = true;
        Ok(())
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let slot = self
            .enabled
            .get_mut(irq.raw() as usize)
            .ok_or(IrqFault::LineOutOfRange)?;
        *slot = false;
        Ok(())
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        self.pending.pop_matching(&self.enabled)
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        if (irq.raw() as usize) >= MAX_LINES {
            return Err(IrqFault::LineOutOfRange);
        }
        self.completed += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;

    #[test]
    fn safe_and_traced_irq_chip_decorators_enforce_bounds_masking_and_eoi_discipline() {
        let mut raw = FakeIrqChip::<64, 8>::new();
        let mut log = FakeConsole::<256>::new();

        let uart_irq = IrqLine::new(33);
        raw.raise(uart_irq);

        {
            let mut chip = TracedIrqChip::new(SafeIrqChip::<_, 4>::new(64, &mut raw), &mut log);

            // Out-of-range IRQ line is rejected by BoundedIrqChip:
            assert_eq!(chip.unmask(IrqLine::new(64)), Err(IrqFault::LineOutOfRange));

            // Masked pending line is not claimed until unmasked:
            assert_eq!(chip.claim_pending(), None);
            chip.unmask(uart_irq).unwrap();
            assert_eq!(chip.claim_pending(), Some(uart_irq));

            // Forged EOI for an unclaimed IRQ line is rejected by DisciplinedIrqChip:
            assert_eq!(chip.complete(IrqLine::new(27)), Err(IrqFault::NotInFlight));

            // Legitimate EOI succeeds once and rejects duplicate completion:
            chip.complete(uart_irq).unwrap();
            assert_eq!(chip.complete(uart_irq), Err(IrqFault::NotInFlight));
        }

        assert_eq!(raw.completed_count(), 1);
        let text = log.text().unwrap();
        assert!(text.contains("[IRQ  ] unmask(33) -> Ok(())\n"));
        assert!(text.contains("[IRQ  ] claim -> 33\n"));
        assert!(text.contains("[IRQ  ] eoi(33) -> Ok(())\n"));
    }

    #[test]
    fn storm_guarded_decorator_masks_and_completes_runaway_interrupt_line() {
        let mut raw = FakeIrqChip::<32, 8>::new();
        let noisy = IrqLine::new(7);
        raw.unmask(noisy).unwrap();
        for _ in 0..4 {
            raw.raise(noisy);
        }

        let mut guarded = StormGuardedIrqChip::new(2, SafeIrqChip::<_, 4>::new(32, &mut raw));

        // First 2 consecutive claims are permitted:
        assert_eq!(guarded.claim_pending(), Some(noisy));
        guarded.complete(noisy).unwrap();
        assert_eq!(guarded.claim_pending(), Some(noisy));
        guarded.complete(noisy).unwrap();

        // 3rd consecutive claim exceeds max_streak=2 -> auto-masked & auto-completed!
        assert_eq!(guarded.claim_pending(), None);
        assert_eq!(raw.completed_count(), 3);
    }
}
