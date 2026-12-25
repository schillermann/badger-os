use std::cell::Cell;
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

/// Single-method contract representing a composable build or verification task.
pub trait Task {
    /// Executes the task, returning an error description on failure.
    fn perform(&self) -> Result<(), String>;
}

impl<T: Task + ?Sized> Task for &T {
    fn perform(&self) -> Result<(), String> {
        (**self).perform()
    }
}

/// Ordered flat [`Task`] pipeline executing a slice of `&dyn Task` trait objects sequentially,
/// short-circuiting on the first failure without nested `Sequence<Sequence<...>>` towers (`R15`).
pub struct TaskPipeline<'a> {
    steps: &'a [&'a dyn Task],
}

impl<'a> TaskPipeline<'a> {
    /// Code-free primary constructor binding the ordered task steps.
    pub const fn new(steps: &'a [&'a dyn Task]) -> Self {
        Self { steps }
    }
}

impl Task for TaskPipeline<'_> {
    fn perform(&self) -> Result<(), String> {
        for step in self.steps {
            step.perform()?;
        }
        Ok(())
    }
}

/// Scripted execution result for [`FakeTask`], avoiding naked boolean constructor flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskOutcome {
    /// Task completes with `Ok(())`.
    Success,
    /// Task fails with the given diagnostic message.
    Failure(&'static str),
}

/// First-class fake [`Task`] (`FakeTask`) shipped alongside the [`Task`] contract.
pub struct FakeTask<'a> {
    invocations: &'a Cell<usize>,
    outcome: TaskOutcome,
}

impl<'a> FakeTask<'a> {
    /// Primary code-free constructor binding `invocations` and scripted `outcome`.
    pub const fn with_outcome(invocations: &'a Cell<usize>, outcome: TaskOutcome) -> Self {
        Self {
            invocations,
            outcome,
        }
    }

    /// Secondary constructor creating a fake task that succeeds on each invocation.
    pub const fn succeeding(invocations: &'a Cell<usize>) -> Self {
        Self::with_outcome(invocations, TaskOutcome::Success)
    }

    /// Secondary constructor creating a fake task that fails on each invocation.
    pub const fn failing(invocations: &'a Cell<usize>) -> Self {
        Self::with_outcome(
            invocations,
            TaskOutcome::Failure("simulated FakeTask failure"),
        )
    }
}

impl Task for FakeTask<'_> {
    fn perform(&self) -> Result<(), String> {
        self.invocations.set(self.invocations.get() + 1);
        match self.outcome {
            TaskOutcome::Success => Ok(()),
            TaskOutcome::Failure(reason) => Err(String::from(reason)),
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

/// Decorator retrying a transient [`Task`] up to `retries` additional times after failure.
pub struct RetriedTask<T> {
    retries: usize,
    origin: T,
}

impl<T> RetriedTask<T> {
    /// Code-free constructor wrapping `origin` with `retries` additional attempts (`0` = run once).
    pub const fn new(retries: usize, origin: T) -> Self {
        Self { retries, origin }
    }
}

impl<T: Task> Task for RetriedTask<T> {
    fn perform(&self) -> Result<(), String> {
        for _ in 0..self.retries {
            if self.origin.perform().is_ok() {
                return Ok(());
            }
        }
        self.origin.perform()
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
    missing_hint: Option<&'a str>,
}

impl<'a> DynamicProcess<'a> {
    /// Primary code-free constructor binding `workspace`, `program`, `args`, and an optional
    /// install hint appended when `program` is missing (`ErrorKind::NotFound`).
    pub const fn with_missing_hint(
        workspace: &'a Path,
        program: &'a str,
        args: Vec<OsString>,
        missing_hint: Option<&'a str>,
    ) -> Self {
        Self {
            workspace,
            program,
            args,
            missing_hint,
        }
    }

    /// Secondary constructor binding `workspace`, `program`, and pre-assembled `args`.
    pub const fn new(workspace: &'a Path, program: &'a str, args: Vec<OsString>) -> Self {
        Self::with_missing_hint(workspace, program, args, None)
    }
}

impl Task for DynamicProcess<'_> {
    fn perform(&self) -> Result<(), String> {
        let status = Command::new(self.program)
            .current_dir(self.workspace)
            .args(&self.args)
            .status()
            .map_err(|err| match (err.kind(), self.missing_hint) {
                (io::ErrorKind::NotFound, Some(hint)) => {
                    format!("unable to invoke `{}`: {err} ({hint})", self.program)
                }
                _ => format!("unable to invoke `{}`: {err}", self.program),
            })?;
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

        let step_1 = AnnouncedTask::new("step 1", FakeTask::succeeding(&first_calls));
        let step_2 = AnnouncedTask::new("step 2", FakeTask::succeeding(&second_calls));
        let seq = Sequence::new(&step_1 as &dyn Task, &step_2 as &dyn Task);
        let pipeline = TimedTask::new("full pipeline", &seq as &dyn Task);

        assert!(pipeline.perform().is_ok());
        assert_eq!(first_calls.get(), 1);
        assert_eq!(second_calls.get(), 1);
    }

    #[test]
    fn sequence_short_circuits_when_first_task_fails() {
        let first_calls = Cell::new(0);
        let second_calls = Cell::new(0);

        let step_1 = AnnouncedTask::new("step 1", FakeTask::failing(&first_calls));
        let step_2 = AnnouncedTask::new("step 2", FakeTask::succeeding(&second_calls));
        let seq = Sequence::new(&step_1 as &dyn Task, &step_2 as &dyn Task);
        let pipeline = TimedTask::new("failing pipeline", &seq as &dyn Task);

        assert!(pipeline.perform().is_err());
        assert_eq!(first_calls.get(), 1);
        assert_eq!(second_calls.get(), 0);
    }

    #[test]
    fn retried_task_decorator_exhausts_retry_budget_before_returning_error() {
        let calls = Cell::new(0);
        let retried = RetriedTask::new(2, FakeTask::failing(&calls));
        assert!(retried.perform().is_err());
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn dynamic_process_appends_install_hint_when_program_is_missing() {
        let missing = DynamicProcess::with_missing_hint(
            Path::new("."),
            "badger-nonexistent-tool-42",
            Vec::new(),
            Some("install `xorriso`"),
        );
        let err = missing
            .perform()
            .expect_err("nonexistent binary should fail");
        assert!(err.contains("unable to invoke `badger-nonexistent-tool-42`"));
        assert!(err.contains("(install `xorriso`)"));
    }
}
