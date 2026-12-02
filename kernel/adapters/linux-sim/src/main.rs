#![forbid(unsafe_code)]

use std::env;
use std::process::ExitCode;

use adapter_linux_sim::{HostTerminal, HostedShell, HostedSimulation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunMode {
    Cycles,
    InteractiveShell,
}

impl RunMode {
    fn from_args<I>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = String>,
    {
        args.into_iter()
            .try_fold(Self::Cycles, |_mode, arg| match arg.as_str() {
                "--shell" => Ok(Self::InteractiveShell),
                other => Err(format!(
                    "unrecognized argument `{other}` (supported: --shell)"
                )),
            })
    }
}

fn main() -> ExitCode {
    match RunMode::from_args(env::args().skip(1)) {
        Ok(RunMode::Cycles) => {
            HostedSimulation::new(HostTerminal::new(), 4).run();
            ExitCode::SUCCESS
        }
        Ok(RunMode::InteractiveShell) => {
            HostedSimulation::new(HostTerminal::new(), 4).run();
            match HostedShell::stdio().run() {
                Ok(_) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("[SIM ] shell terminated with fault: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Err(err) => {
            eprintln!("[SIM ] {err}");
            ExitCode::FAILURE
        }
    }
}
