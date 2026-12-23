//! Hardware-blind machine power control contracts (`PowerOff`, `Restart`) and zero-cost
//! composable decorators (`AbsentMachinePower`, `AvailableMachinePower`, `SealedMachinePower`,
//! `CountedMachinePower`, `TracedMachinePower`, `FakeMachinePower`).

use core::fmt;

use crate::console::{Console, Scribe, TaggedConsole};

/// Requested terminal machine power state transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerTransition {
    /// Cleanly power down the machine (e.g. ARM PSCI `SYSTEM_OFF`, OpenSBI `SRST` shutdown).
    PowerOff,
    /// Cleanly reboot the machine (e.g. ARM PSCI `SYSTEM_RESET`, OpenSBI `SRST` reset).
    Restart,
}

impl PowerTransition {
    /// Human-readable label for audit and console logs.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PowerOff => "power-off",
            Self::Restart => "restart",
        }
    }
}

impl fmt::Display for PowerTransition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Deterministic fault returned when a [`MachinePower`] transition cannot be performed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerFault {
    /// Power transitions have been sealed by policy.
    Sealed,
    /// Underlying platform firmware does not advertise a supported power-control conduit.
    Unsupported,
}

/// Hardware-inversion contract for cleanly powering off or restarting the machine.
///
/// On bare-metal firmware targets a successful transition does not return; returning `Ok(())`
/// allows deterministic in-memory verification with [`FakeMachinePower`] and decorators.
pub trait MachinePower {
    /// Requests the platform to perform `request`.
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault>;
}

impl<P: MachinePower + ?Sized> MachinePower for &mut P {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        (**self).transition(request)
    }
}

/// Null-object [`MachinePower`] representing a platform without firmware power control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AbsentMachinePower;

impl AbsentMachinePower {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl MachinePower for AbsentMachinePower {
    fn transition(&mut self, _request: PowerTransition) -> Result<(), PowerFault> {
        Err(PowerFault::Unsupported)
    }
}

/// [`MachinePower`] decorator delegating to `origin` when discovered at boot, or failing fast
/// via [`AbsentMachinePower`] when the board did not advertise a power conduit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AvailableMachinePower<P> {
    origin: Option<P>,
}

impl<P> AvailableMachinePower<P> {
    /// Primary code-free constructor wrapping an optionally discovered `origin`.
    #[must_use]
    pub const fn new(origin: Option<P>) -> Self {
        Self { origin }
    }
}

impl<P: MachinePower> MachinePower for AvailableMachinePower<P> {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        match &mut self.origin {
            Some(power) => power.transition(request),
            None => AbsentMachinePower::new().transition(request),
        }
    }
}

/// [`MachinePower`] decorator that rejects all transitions once sealed.
#[derive(Clone, Copy, Debug)]
pub struct SealedMachinePower<P> {
    origin: P,
    sealed: bool,
}

impl<P> SealedMachinePower<P> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn from_parts(origin: P, sealed: bool) -> Self {
        Self { origin, sealed }
    }

    /// Secondary constructor starting in the unsealed state.
    #[must_use]
    pub const fn new(origin: P) -> Self {
        Self::from_parts(origin, false)
    }

    /// Permanently seals this gate so subsequent transitions fail with [`PowerFault::Sealed`].
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    /// Returns `true` if power transitions are sealed.
    #[must_use]
    pub const fn is_sealed(&self) -> bool {
        self.sealed
    }

    /// Read-only access to the wrapped [`MachinePower`].
    #[must_use]
    pub const fn inner(&self) -> &P {
        &self.origin
    }
}

impl<P: MachinePower> MachinePower for SealedMachinePower<P> {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        if self.sealed {
            return Err(PowerFault::Sealed);
        }
        self.origin.transition(request)
    }
}

/// [`MachinePower`] decorator counting successful transition requests.
#[derive(Clone, Copy, Debug)]
pub struct CountedMachinePower<P> {
    origin: P,
    transitions: u64,
}

impl<P> CountedMachinePower<P> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn from_parts(origin: P, transitions: u64) -> Self {
        Self {
            origin,
            transitions,
        }
    }

    /// Secondary constructor starting with zero recorded transitions.
    #[must_use]
    pub const fn new(origin: P) -> Self {
        Self::from_parts(origin, 0)
    }

    /// Total number of transitions accepted by the underlying [`MachinePower`].
    #[must_use]
    pub const fn transitions(&self) -> u64 {
        self.transitions
    }

    /// Read-only access to the wrapped [`MachinePower`].
    #[must_use]
    pub const fn inner(&self) -> &P {
        &self.origin
    }
}

impl<P: MachinePower> MachinePower for CountedMachinePower<P> {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        self.origin.transition(request)?;
        self.transitions = self.transitions.saturating_add(1);
        Ok(())
    }
}

/// [`MachinePower`] decorator emitting `[POWER]` audit lines onto `console` prior to invoking
/// `origin` (so terminal non-returning firmware calls are always recorded) and on any fault.
#[derive(Clone, Copy, Debug)]
pub struct TracedMachinePower<P, C> {
    origin: P,
    console: C,
}

impl<P, C> TracedMachinePower<P, C> {
    /// Primary code-free constructor binding `origin` and `console`.
    #[must_use]
    pub const fn new(origin: P, console: C) -> Self {
        Self { origin, console }
    }

    /// Read-only access to the wrapped [`MachinePower`].
    #[must_use]
    pub const fn inner(&self) -> &P {
        &self.origin
    }

    /// Read-only access to the tracing [`Console`].
    #[must_use]
    pub const fn console(&self) -> &C {
        &self.console
    }
}

impl<P: MachinePower, C: Console> MachinePower for TracedMachinePower<P, C> {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        Scribe::new(TaggedConsole::new(&mut self.console, "[POWER] "))
            .inscribe_line(format_args!("transition({request})"));
        let res = self.origin.transition(request);
        if let Err(fault) = res {
            Scribe::new(TaggedConsole::new(&mut self.console, "[POWER] "))
                .inscribe_line(format_args!("transition({request}) failed: {fault:?}"));
        }
        res
    }
}

/// First-class fail-fast fake [`MachinePower`] recording requested transitions without halting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FakeMachinePower {
    supported: bool,
    last_transition: Option<PowerTransition>,
    count: usize,
}

impl FakeMachinePower {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn from_parts(
        supported: bool,
        last_transition: Option<PowerTransition>,
        count: usize,
    ) -> Self {
        Self {
            supported,
            last_transition,
            count,
        }
    }

    /// Secondary constructor accepting all [`PowerTransition`] requests.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts(true, None, 0)
    }

    /// Secondary constructor rejecting all requests with [`PowerFault::Unsupported`].
    #[must_use]
    pub const fn unsupported() -> Self {
        Self::from_parts(false, None, 0)
    }

    /// Most recently accepted [`PowerTransition`], if any.
    #[must_use]
    pub const fn last_transition(&self) -> Option<PowerTransition> {
        self.last_transition
    }

    /// Total number of accepted transitions.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.count
    }
}

impl Default for FakeMachinePower {
    fn default() -> Self {
        Self::new()
    }
}

impl MachinePower for FakeMachinePower {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        if !self.supported {
            return Err(PowerFault::Unsupported);
        }
        self.last_transition = Some(request);
        self.count = self.count.saturating_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::console::FakeConsole;

    use super::*;

    #[test]
    fn fk_and_traced_machine_power_decorators_compose() {
        let mut available = AvailableMachinePower::new(Some(FakeMachinePower::new()));
        let mut counted = CountedMachinePower::new(&mut available as &mut dyn MachinePower);
        let mut console = FakeConsole::<128>::new();
        {
            let mut power =
                TracedMachinePower::new(&mut counted as &mut dyn MachinePower, &mut console);
            assert_eq!(power.transition(PowerTransition::PowerOff), Ok(()));
            assert_eq!(power.transition(PowerTransition::Restart), Ok(()));
        }
        assert_eq!(counted.transitions(), 2);
        assert_eq!(
            console.text(),
            Ok("[POWER] transition(power-off)\n[POWER] transition(restart)\n")
        );
    }

    #[test]
    fn absent_available_and_sealed_machine_power_fail_deterministically() {
        let mut sealed = SealedMachinePower::new(FakeMachinePower::new());
        sealed.seal();
        assert!(sealed.is_sealed());
        assert_eq!(
            sealed.transition(PowerTransition::PowerOff),
            Err(PowerFault::Sealed)
        );
        assert_eq!(sealed.inner().count(), 0);

        let mut absent = TracedMachinePower::new(
            AvailableMachinePower::<FakeMachinePower>::new(None),
            FakeConsole::<128>::new(),
        );
        assert_eq!(
            absent.transition(PowerTransition::Restart),
            Err(PowerFault::Unsupported)
        );
        assert_eq!(
            absent.console().text(),
            Ok("[POWER] transition(restart)\n[POWER] transition(restart) failed: Unsupported\n")
        );
    }
}
