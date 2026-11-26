use crate::console::{Console, Scribe};

/// Hardware substrate contract isolating `badger-core` from CPU-specific instructions.
///
/// Designed around *Tell, Don't Ask*: instead of exposing string getters for its
/// architecture and privilege ring, a [`Machine`] announces itself directly to a [`Console`].
pub trait Machine {
    /// Announces the active CPU architecture and hardware execution ring onto `console`.
    fn announce(&self, console: &mut dyn Console);

    /// Relaxes or parks the processor for one idle step (for example `wfe` or `hlt`).
    fn relax(&mut self);
}

impl<M: Machine + ?Sized> Machine for &mut M {
    fn announce(&self, console: &mut dyn Console) {
        (**self).announce(console);
    }

    fn relax(&mut self) {
        (**self).relax();
    }
}

/// First-class fake [`Machine`] (`FkMachine`) shipped alongside the [`Machine`] trait.
///
/// Enables deterministic unit testing and host simulation without hardware or mocks.
pub struct FkMachine {
    architecture: &'static str,
    privilege: &'static str,
    relaxed_cycles: usize,
}

impl FkMachine {
    /// Creates a fake machine with the given `architecture` and `privilege` labels.
    pub const fn new(architecture: &'static str, privilege: &'static str) -> Self {
        Self {
            architecture,
            privilege,
            relaxed_cycles: 0,
        }
    }

    /// Returns how many idle cycles have been executed via [`Machine::relax`].
    pub const fn relaxed_cycles(&self) -> usize {
        self.relaxed_cycles
    }
}

impl Machine for FkMachine {
    fn announce(&self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "Architecture {} active in {}",
            self.architecture, self.privilege
        ));
    }

    fn relax(&mut self) {
        self.relaxed_cycles += 1;
    }
}
