#![forbid(unsafe_code)]

use adapter_linux_sim::{HostTerminal, HostedSimulation};

fn main() {
    HostedSimulation::new(HostTerminal::new(), 4).run();
}
