use std::cell::Cell;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

/// Single-method contract representing a composable build or verification task.
pub trait Task {
    /// Executes the task, returning an error description on failure.
    fn perform(&self) -> Result<(), String>;
}

/// First-class fake [`Task`] (`FkTask`) shipped alongside the [`Task`] contract.
pub struct FkTask<'a> {
    invocations: &'a Cell<usize>,
    succeed: bool,
}

impl<'a> FkTask<'a> {
    /// Constructs a fake task recording invocation count into `invocations`.
    pub const fn new(invocations: &'a Cell<usize>, succeed: bool) -> Self {
        Self {
            invocations,
            succeed,
        }
    }
}

impl Task for FkTask<'_> {
    fn perform(&self) -> Result<(), String> {
        self.invocations.set(self.invocations.get() + 1);
        if self.succeed {
            Ok(())
        } else {
            Err(String::from("simulated FkTask failure"))
        }
    }
}

/// Decorator printing a structured start announcement before delegating to `origin`.
pub struct AnnouncedTask<'a, T> {
    label: &'a str,
    origin: T,
}

impl<'a, T> AnnouncedTask<'a, T> {
    /// Wraps `origin` with a headline `label` printed prior to execution.
    pub const fn new(label: &'a str, origin: T) -> Self {
        Self { label, origin }
    }
}

impl<T: Task> Task for AnnouncedTask<'_, T> {
    fn perform(&self) -> Result<(), String> {
        eprintln!("[xtask] -> {}", self.label);
        self.origin.perform()
    }
}

/// Decorator measuring wall-clock duration around `origin` and reporting completion status.
pub struct TimedTask<'a, T> {
    label: &'a str,
    origin: T,
}

impl<'a, T> TimedTask<'a, T> {
    /// Wraps `origin` so elapsed milliseconds for `label` are reported upon completion.
    pub const fn new(label: &'a str, origin: T) -> Self {
        Self { label, origin }
    }
}

impl<T: Task> Task for TimedTask<'_, T> {
    fn perform(&self) -> Result<(), String> {
        let started = Instant::now();
        let outcome = self.origin.perform();
        let elapsed_ms = started.elapsed().as_millis();
        match &outcome {
            Ok(()) => eprintln!("[xtask] ok {} ({} ms)", self.label, elapsed_ms),
            Err(reason) => eprintln!(
                "[xtask] !! {} failed after {} ms: {}",
                self.label, elapsed_ms, reason
            ),
        }
        outcome
    }
}

/// Composite task executing `first` and, only if successful, `second`.
pub struct Sequence<A, B> {
    first: A,
    second: B,
}

impl<A, B> Sequence<A, B> {
    /// Chains `first` followed by `second`.
    pub const fn new(first: A, second: B) -> Self {
        Self { first, second }
    }
}

impl<A: Task, B: Task> Task for Sequence<A, B> {
    fn perform(&self) -> Result<(), String> {
        self.first.perform()?;
        self.second.perform()
    }
}

/// Allocation-free subprocess [`Task`] backed by static argument slices.
pub struct StaticProcess<'a> {
    workspace: &'a Path,
    program: &'a str,
    args: &'a [&'a str],
}

impl<'a> StaticProcess<'a> {
    /// Code-free, allocation-free constructor binding static CLI arguments.
    pub const fn new(workspace: &'a Path, program: &'a str, args: &'a [&'a str]) -> Self {
        Self {
            workspace,
            program,
            args,
        }
    }
}

impl Task for StaticProcess<'_> {
    fn perform(&self) -> Result<(), String> {
        let status = Command::new(self.program)
            .current_dir(self.workspace)
            .args(self.args)
            .status()
            .map_err(|err| format!("unable to invoke `{}`: {err}", self.program))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("`{}` exited with {status}", self.program))
        }
    }
}

/// Subprocess [`Task`] accepting runtime-assembled [`OsString`] arguments.
pub struct DynamicProcess<'a> {
    workspace: &'a Path,
    program: &'a str,
    args: Vec<OsString>,
}

impl<'a> DynamicProcess<'a> {
    /// Binds `workspace`, `program`, and pre-assembled `args`.
    pub const fn new(workspace: &'a Path, program: &'a str, args: Vec<OsString>) -> Self {
        Self {
            workspace,
            program,
            args,
        }
    }
}

impl Task for DynamicProcess<'_> {
    fn perform(&self) -> Result<(), String> {
        let status = Command::new(self.program)
            .current_dir(self.workspace)
            .args(&self.args)
            .status()
            .map_err(|err| format!("unable to invoke `{}`: {err}", self.program))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("`{}` exited with {status}", self.program))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decorated_task_sequence_executes_both_steps_on_success() {
        let first_calls = Cell::new(0);
        let second_calls = Cell::new(0);

        let pipeline = TimedTask::new(
            "full pipeline",
            Sequence::new(
                AnnouncedTask::new("step 1", FkTask::new(&first_calls, true)),
                AnnouncedTask::new("step 2", FkTask::new(&second_calls, true)),
            ),
        );

        assert!(pipeline.perform().is_ok());
        assert_eq!(first_calls.get(), 1);
        assert_eq!(second_calls.get(), 1);
    }

    #[test]
    fn sequence_short_circuits_when_first_task_fails() {
        let first_calls = Cell::new(0);
        let second_calls = Cell::new(0);

        let pipeline = TimedTask::new(
            "failing pipeline",
            Sequence::new(
                AnnouncedTask::new("step 1", FkTask::new(&first_calls, false)),
                AnnouncedTask::new("step 2", FkTask::new(&second_calls, true)),
            ),
        );

        assert!(pipeline.perform().is_err());
        assert_eq!(first_calls.get(), 1);
        assert_eq!(second_calls.get(), 0);
    }
}
