#![forbid(unsafe_code)]

use std::env;
use std::path::Path;
use std::process::ExitCode;

use xtask::{CliTask, ExitStatus};

fn main() -> ExitCode {
    ExitStatus::new(CliTask::new(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask crate must reside inside workspace root"),
        env::args().skip(1).collect(),
    ))
    .code()
}
