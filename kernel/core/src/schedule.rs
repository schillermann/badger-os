use core::fmt;

use crate::captable::EndpointId;
use crate::console::{Console, Scribe, TaggedConsole};
use crate::context::TaskBootstrap;
use crate::domain::{DomainId, IrqLine, MonotonicClock};
use crate::event::{EventTarget, FaultKind, KernelEvent, PageFaultRecord};
use crate::platform::{KernelIntent, Platform, PlatformFault};
use crate::quota::{CpuAccount, ProcessQuota, SliceVerdict};
use crate::reaction::{Reaction, TimeSource};
use crate::timer::TimerQuantum;

/// Synchronization condition causing an isolated process to enter [`TaskState::Blocked`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockReason {
    /// Waiting synchronously to transmit an IPC message on `EndpointId`.
    IpcSend(EndpointId),
    /// Waiting synchronously to receive an IPC message on `EndpointId`.
    IpcRecv(EndpointId),
    /// Waiting synchronously for a two-way `Call` reply on `EndpointId`.
    IpcReply(EndpointId),
    /// Waiting for an unmasked peripheral interrupt asserted on `IrqLine`.
    IrqWait(IrqLine),
    /// Suspended voluntarily until the monotonic clock reaches `MonotonicClock`.
    SleepUntil(MonotonicClock),
}

impl fmt::Display for BlockReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IpcSend(ep) => write!(f, "ipc_send({ep})"),
            Self::IpcRecv(ep) => write!(f, "ipc_recv({ep})"),
            Self::IpcReply(ep) => write!(f, "ipc_reply({ep})"),
            Self::IrqWait(irq) => write!(f, "irq({})", irq.raw()),
            Self::SleepUntil(deadline) => write!(f, "sleep({deadline})"),
        }
    }
}

/// Cause recorded when a process exits or is removed via [`TaskTransition::Terminate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitReason {
    /// Clean voluntary termination carrying an exit status word.
    Normal(u64),
    /// Terminated by the kernel after trapping a synchronous [`FaultKind`] in user space.
    Fault(FaultKind),
    /// Terminated administratively by its supervisor realm.
    Killed,
}

impl fmt::Display for ExitReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Normal(code) => write!(f, "exit({code})"),
            Self::Fault(kind) => write!(f, "fault({kind})"),
            Self::Killed => f.write_str("killed"),
        }
    }
}

/// Scheduling state of an admitted process inside a [`Schedule`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    /// Runnable and queued in the FIFO ready ring.
    Ready,
    /// Currently dispatched as the active CPU execution domain.
    Running,
    /// Suspended awaiting an external IPC, IRQ, or timer wakeup condition.
    Blocked(BlockReason),
    /// Suspended after exhausting its [`crate::CpuQuota`] for the current replenishment period.
    Throttled,
}

impl fmt::Display for TaskState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ready => f.write_str("Ready"),
            Self::Running => f.write_str("Running"),
            Self::Blocked(reason) => write!(f, "Blocked({reason})"),
            Self::Throttled => f.write_str("Throttled"),
        }
    }
}

/// State-transition command applied to an admitted task via [`Schedule::transition_task`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskTransition {
    /// Voluntarily yields the remainder of the current slice and rotates to the back of `Ready`.
    Yield,
    /// Suspends the task until explicitly woken (or until `SleepUntil` expires on a tick).
    Block(BlockReason),
    /// Wakes a [`TaskState::Blocked`] task back into runnable state.
    Wake,
    /// Permanently removes the task from the schedule.
    Terminate(ExitReason),
}

impl fmt::Display for TaskTransition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Yield => f.write_str("yield"),
            Self::Block(reason) => write!(f, "block({reason})"),
            Self::Wake => f.write_str("wake"),
            Self::Terminate(reason) => write!(f, "terminate({reason})"),
        }
    }
}

/// Cohesive admission descriptor pairing an unprivileged [`TaskBootstrap`] with its [`ProcessQuota`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessSpec {
    bootstrap: TaskBootstrap,
    quota: ProcessQuota,
}

impl ProcessSpec {
    /// Primary code-free constructor binding `bootstrap` and `quota`.
    #[must_use]
    pub const fn new(bootstrap: TaskBootstrap, quota: ProcessQuota) -> Self {
        Self { bootstrap, quota }
    }

    /// Returns the target user [`DomainId`].
    #[must_use]
    pub const fn domain(self) -> DomainId {
        self.bootstrap.domain()
    }

    /// Returns the initial [`TaskBootstrap`] seed.
    #[must_use]
    pub const fn bootstrap(self) -> TaskBootstrap {
        self.bootstrap
    }

    /// Returns the bound [`ProcessQuota`] (`slice`, `CpuQuota`, and `RamQuota`).
    #[must_use]
    pub const fn quota(self) -> ProcessQuota {
        self.quota
    }
}

impl fmt::Display for ProcessSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}]", self.bootstrap, self.quota)
    }
}

/// Dispatch directive returned by [`Schedule`] operations (*Tell, Don't Ask*).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleDecision {
    /// Active protection domain remains unchanged (`DomainId::KERNEL` when idle).
    Unchanged(DomainId),
    /// Preempt or context-switch active execution to `DomainId` (`DomainId::KERNEL` when idle).
    SwitchTo(DomainId),
}

impl ScheduleDecision {
    /// Applies [`KernelIntent::ActivateDomain`] on `platform` strictly when a switch occurred.
    pub fn enact<P: Platform>(self, platform: &mut P) -> Result<(), PlatformFault> {
        match self {
            Self::Unchanged(_) => Ok(()),
            Self::SwitchTo(target) => platform.apply(KernelIntent::ActivateDomain(target)),
        }
    }

    /// Returns the resulting active [`DomainId`] regardless of whether a switch was required.
    #[must_use]
    pub const fn resulting_domain(self) -> DomainId {
        match self {
            Self::Unchanged(domain) | Self::SwitchTo(domain) => domain,
        }
    }
}

impl fmt::Display for ScheduleDecision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unchanged(id) => write!(f, "Unchanged(dom={})", id.raw()),
            Self::SwitchTo(id) => write!(f, "SwitchTo(dom={})", id.raw()),
        }
    }
}

/// Cohesive outcome of [`Schedule::fault_active`], replacing anonymous tuples and `active_task` getters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultOutcome {
    culprit: DomainId,
    decision: ScheduleDecision,
}

impl FaultOutcome {
    /// Primary code-free constructor binding `culprit` and replacement `decision`.
    #[must_use]
    pub const fn new(culprit: DomainId, decision: ScheduleDecision) -> Self {
        Self { culprit, decision }
    }

    /// Retires `culprit`'s `EL0` register context on `platform` and enacts the replacement switch.
    pub fn enact_containment<P: Platform>(
        self,
        platform: &mut P,
    ) -> Result<DomainId, PlatformFault> {
        platform.apply(KernelIntent::RetireTask(self.culprit))?;
        self.decision.enact(platform)?;
        Ok(self.culprit)
    }

    /// Returns the faulting user [`DomainId`] that was terminated.
    #[must_use]
    pub const fn culprit(self) -> DomainId {
        self.culprit
    }

    /// Returns the resulting [`ScheduleDecision`] selecting the next runnable domain.
    #[must_use]
    pub const fn decision(self) -> ScheduleDecision {
        self.decision
    }
}

/// Failure reason returned by a [`Schedule`] operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleFault {
    /// [`DomainId::KERNEL`] cannot be scheduled as an unprivileged user process.
    KernelDomainForbidden,
    /// Target [`DomainId`] exceeds the schedule's configured domain ceiling.
    InvalidDomain,
    /// Process time-slice or CPU budget violates configured [`QuantumWindow`] / floor bounds.
    InvalidQuota,
    /// A task for [`DomainId`] is already admitted in this schedule.
    DuplicateDomain,
    /// Target [`DomainId`] is not admitted in this schedule.
    UnknownDomain,
    /// Schedule reached its maximum concurrent task capacity.
    TaskTableFull,
    /// Schedule has been locked against post-bootstrap `admit` calls by [`SealedSchedule`].
    ScheduleSealed,
    /// Requested [`TaskTransition`] is illegal from the task's current [`TaskState`].
    InvalidStateTransition,
}

/// Getter-free, hardware-blind preemptive task-scheduling contract
/// (strictly 4 methods `< 5` per *Elegant Objects* §3.1).
///
/// Named as a pure domain noun (`Schedule` without `-er` suffixes). Composes cleanly with
/// [`BoundedSchedule`], [`MinBudgetSchedule`], [`CappedTaskSchedule`], [`ClampedTickSchedule`],
/// [`SealedSchedule`], [`CountedSchedule`], and [`TracedSchedule`] decorators, the
/// [`SafeSchedule`] envelope, and [`ScheduledReaction`].
pub trait Schedule {
    /// Admits a new isolated user process described by `spec` into runnable rotation.
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault>;

    /// Advances timekeeping by `delta_ns`, enforcing slice preemption and [`crate::CpuQuota`] replenishment.
    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision;

    /// Applies `action` (`Yield`, `Block`, `Wake`, or `Terminate`) to `domain`.
    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault>;

    /// Terminates the currently `Running` user task due to synchronous `kind` fault and selects
    /// its replacement (*Tell, Don't Ask*), returning `None` if [`DomainId::KERNEL`] was idle.
    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome>;
}

impl<S: Schedule + ?Sized> Schedule for &mut S {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        (**self).admit(spec)
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        (**self).on_tick(delta_ns)
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        (**self).transition_task(domain, action)
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        (**self).fault_active(kind)
    }
}

#[derive(Clone, Copy)]
struct TaskLifecycle {
    state: TaskState,
    window_end: MonotonicClock,
}

#[derive(Clone, Copy)]
struct TaskRecord {
    domain: DomainId,
    quota: ProcessQuota,
    lifecycle: TaskLifecycle,
    account: CpuAccount,
}

/// Fixed-capacity `no_std` table holding admitted [`TaskRecord`]s.
struct TaskSlotBank<const MAX_TASKS: usize> {
    entries: [Option<TaskRecord>; MAX_TASKS],
    count: usize,
}

impl<const MAX_TASKS: usize> TaskSlotBank<MAX_TASKS> {
    const fn new() -> Self {
        Self {
            entries: [None; MAX_TASKS],
            count: 0,
        }
    }

    fn slot_of(&self, domain: DomainId) -> Option<usize> {
        self.entries
            .iter()
            .position(|slot| matches!(slot, Some(rec) if rec.domain == domain))
    }

    fn insert(&mut self, record: TaskRecord) -> Result<usize, ScheduleFault> {
        if self.slot_of(record.domain).is_some() {
            return Err(ScheduleFault::DuplicateDomain);
        }
        let free_idx = self
            .entries
            .iter()
            .position(Option::is_none)
            .ok_or(ScheduleFault::TaskTableFull)?;
        self.entries[free_idx] = Some(record);
        self.count += 1;
        Ok(free_idx)
    }

    fn get(&self, domain: DomainId) -> Option<&TaskRecord> {
        let idx = self.slot_of(domain)?;
        self.entries[idx].as_ref()
    }

    fn get_mut(&mut self, domain: DomainId) -> Option<&mut TaskRecord> {
        let idx = self.slot_of(domain)?;
        self.entries[idx].as_mut()
    }

    fn remove(&mut self, domain: DomainId) -> Result<TaskRecord, ScheduleFault> {
        let idx = self.slot_of(domain).ok_or(ScheduleFault::UnknownDomain)?;
        let removed = self.entries[idx].take().expect("verified occupied slot");
        self.count -= 1;
        Ok(removed)
    }
}

/// Circular FIFO ready queue preserving strict O(1) round-robin fairness.
struct ReadyRing<const CAP: usize> {
    buf: [DomainId; CAP],
    head: usize,
    len: usize,
}

impl<const CAP: usize> ReadyRing<CAP> {
    const fn new() -> Self {
        Self {
            buf: [DomainId::KERNEL; CAP],
            head: 0,
            len: 0,
        }
    }

    fn push_back(&mut self, domain: DomainId) {
        assert!(self.len < CAP, "ReadyRing capacity invariant violated");
        let tail = (self.head + self.len) % CAP;
        self.buf[tail] = domain;
        self.len += 1;
    }

    fn pop_front(&mut self) -> Option<DomainId> {
        if self.len == 0 {
            return None;
        }
        let next = self.buf[self.head];
        self.head = (self.head + 1) % CAP;
        self.len -= 1;
        Some(next)
    }

    fn remove(&mut self, domain: DomainId) {
        let mut found = false;
        let original_len = self.len;
        let start = self.head;
        let mut tmp = [DomainId::KERNEL; CAP];
        let mut write = 0;
        for offset in 0..original_len {
            let candidate = self.buf[(start + offset) % CAP];
            if !found && candidate == domain {
                found = true;
            } else {
                tmp[write] = candidate;
                write += 1;
            }
        }
        self.buf = tmp;
        self.head = 0;
        self.len = write;
    }
}

/// Preemptive FIFO round-robin [`Schedule`] with per-process [`crate::CpuQuota`] bandwidth
/// throttling, drift-free replenishment windows, and timer sleep wakeups.
pub struct RoundRobinSchedule<const MAX_TASKS: usize> {
    tasks: TaskSlotBank<MAX_TASKS>,
    ready: ReadyRing<MAX_TASKS>,
    active: Option<DomainId>,
    clock: MonotonicClock,
}

impl<const MAX_TASKS: usize> RoundRobinSchedule<MAX_TASKS> {
    /// Code-free constructor creating an empty preemptive schedule at [`MonotonicClock::ZERO`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            tasks: TaskSlotBank::new(),
            ready: ReadyRing::new(),
            active: None,
            clock: MonotonicClock::ZERO,
        }
    }

    /// Returns the current [`TaskState`] of `domain`, if admitted (unit-test inspection).
    #[cfg(test)]
    #[must_use]
    pub fn state_of(&self, domain: DomainId) -> Option<TaskState> {
        self.tasks.get(domain).map(|rec| rec.lifecycle.state)
    }

    /// Returns cumulative CPU nanoseconds consumed by `domain`, if admitted (unit-test inspection).
    #[cfg(test)]
    #[must_use]
    pub fn cpu_nanos_of(&self, domain: DomainId) -> Option<u64> {
        self.tasks.get(domain).map(|rec| rec.account.total_nanos())
    }

    const fn current_domain(&self) -> DomainId {
        match self.active {
            Some(domain) => domain,
            None => DomainId::KERNEL,
        }
    }

    fn dispatch_next_or_idle(&mut self, previous: DomainId) -> ScheduleDecision {
        if let Some(next) = self.ready.pop_front() {
            if let Some(rec) = self.tasks.get_mut(next) {
                rec.lifecycle.state = TaskState::Running;
            }
            self.active = Some(next);
            if next == previous {
                ScheduleDecision::Unchanged(next)
            } else {
                ScheduleDecision::SwitchTo(next)
            }
        } else {
            self.active = None;
            if previous == DomainId::KERNEL {
                ScheduleDecision::Unchanged(DomainId::KERNEL)
            } else {
                ScheduleDecision::SwitchTo(DomainId::KERNEL)
            }
        }
    }

    fn replenish_and_wake_deadlines(&mut self) {
        let now = self.clock;
        for slot in self.tasks.entries.iter_mut() {
            let Some(rec) = slot.as_mut() else {
                continue;
            };
            if now.has_reached(rec.lifecycle.window_end) {
                let period = rec.quota.cpu().period().nanos().get();
                let behind = now.elapsed_since(rec.lifecycle.window_end);
                let jumps = (behind / period).saturating_add(1);
                rec.lifecycle
                    .window_end
                    .advance(jumps.saturating_mul(period));
                rec.account.replenish_window();

                if rec.lifecycle.state == TaskState::Throttled {
                    rec.lifecycle.state = TaskState::Ready;
                    self.ready.push_back(rec.domain);
                }
            }

            if let TaskState::Blocked(BlockReason::SleepUntil(wake_at)) = rec.lifecycle.state {
                if now.has_reached(wake_at) {
                    rec.lifecycle.state = TaskState::Ready;
                    self.ready.push_back(rec.domain);
                }
            }
        }
    }
}

impl<const MAX_TASKS: usize> Default for RoundRobinSchedule<MAX_TASKS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_TASKS: usize> Schedule for RoundRobinSchedule<MAX_TASKS> {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        let domain = spec.domain();
        if domain == DomainId::KERNEL {
            return Err(ScheduleFault::KernelDomainForbidden);
        }

        let mut window_end = self.clock;
        window_end.advance(spec.quota().cpu().period().nanos().get());

        let initial_state = if self.active.is_none() {
            TaskState::Running
        } else {
            TaskState::Ready
        };

        self.tasks.insert(TaskRecord {
            domain,
            quota: spec.quota(),
            lifecycle: TaskLifecycle {
                state: initial_state,
                window_end,
            },
            account: CpuAccount::new(),
        })?;

        if self.active.is_none() {
            self.active = Some(domain);
            Ok(ScheduleDecision::SwitchTo(domain))
        } else {
            self.ready.push_back(domain);
            Ok(ScheduleDecision::Unchanged(self.current_domain()))
        }
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        let prior_domain = self.current_domain();
        let mut slice_expired_runner: Option<DomainId> = None;

        // 1. Charge elapsed work [t - delta_ns .. t] against the currently running task:
        if let Some(running) = self.active {
            let verdict = self
                .tasks
                .get_mut(running)
                .map(|rec| rec.account.charge(delta_ns, rec.quota))
                .unwrap_or(SliceVerdict::Continue);

            match verdict {
                SliceVerdict::Continue => {}
                SliceVerdict::PreemptSlice => {
                    slice_expired_runner = Some(running);
                    self.active = None;
                }
                SliceVerdict::ThrottleQuota => {
                    if let Some(rec) = self.tasks.get_mut(running) {
                        rec.lifecycle.state = TaskState::Throttled;
                    }
                    self.active = None;
                }
            }
        }

        // 2. Advance monotonic clock to t and wake newly replenished / unblocked peers first:
        self.clock.advance(delta_ns);
        self.replenish_and_wake_deadlines();

        // 3. Rotate the slice-expired runner to the tail of Ready behind woken peers:
        if let Some(preempted) = slice_expired_runner {
            if let Some(rec) = self.tasks.get_mut(preempted) {
                rec.lifecycle.state = TaskState::Ready;
            }
            self.ready.push_back(preempted);
        }

        // 4. Keep running current task if still active, else select next Ready task or KERNEL:
        match self.active {
            Some(still_running) => ScheduleDecision::Unchanged(still_running),
            None => self.dispatch_next_or_idle(prior_domain),
        }
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        if domain == DomainId::KERNEL {
            return Err(ScheduleFault::KernelDomainForbidden);
        }
        let prior_domain = self.current_domain();

        match action {
            TaskTransition::Yield => {
                let state = self
                    .tasks
                    .get(domain)
                    .ok_or(ScheduleFault::UnknownDomain)?
                    .lifecycle
                    .state;
                match state {
                    TaskState::Running => {
                        let rec = self.tasks.get_mut(domain).expect("verified domain");
                        rec.account.reset_slice();
                        rec.lifecycle.state = TaskState::Ready;
                        self.ready.push_back(domain);
                        self.active = None;
                        Ok(self.dispatch_next_or_idle(prior_domain))
                    }
                    TaskState::Ready => Ok(ScheduleDecision::Unchanged(prior_domain)),
                    TaskState::Blocked(_) | TaskState::Throttled => {
                        Err(ScheduleFault::InvalidStateTransition)
                    }
                }
            }
            TaskTransition::Block(reason) => {
                let state = self
                    .tasks
                    .get(domain)
                    .ok_or(ScheduleFault::UnknownDomain)?
                    .lifecycle
                    .state;
                match state {
                    TaskState::Running => {
                        let rec = self.tasks.get_mut(domain).expect("verified domain");
                        rec.account.reset_slice();
                        rec.lifecycle.state = TaskState::Blocked(reason);
                        self.active = None;
                        Ok(self.dispatch_next_or_idle(prior_domain))
                    }
                    TaskState::Ready => {
                        self.ready.remove(domain);
                        let rec = self.tasks.get_mut(domain).expect("verified domain");
                        rec.account.reset_slice();
                        rec.lifecycle.state = TaskState::Blocked(reason);
                        Ok(ScheduleDecision::Unchanged(prior_domain))
                    }
                    TaskState::Blocked(_) | TaskState::Throttled => {
                        Err(ScheduleFault::InvalidStateTransition)
                    }
                }
            }
            TaskTransition::Wake => {
                let rec = self
                    .tasks
                    .get_mut(domain)
                    .ok_or(ScheduleFault::UnknownDomain)?;
                if !matches!(rec.lifecycle.state, TaskState::Blocked(_)) {
                    return Err(ScheduleFault::InvalidStateTransition);
                }
                if self.active.is_none() {
                    rec.lifecycle.state = TaskState::Running;
                    self.active = Some(domain);
                    Ok(ScheduleDecision::SwitchTo(domain))
                } else {
                    rec.lifecycle.state = TaskState::Ready;
                    self.ready.push_back(domain);
                    Ok(ScheduleDecision::Unchanged(prior_domain))
                }
            }
            TaskTransition::Terminate(_reason) => {
                let removed = self.tasks.remove(domain)?;
                if removed.lifecycle.state == TaskState::Ready {
                    self.ready.remove(domain);
                }
                if self.active == Some(domain) {
                    self.active = None;
                    Ok(self.dispatch_next_or_idle(prior_domain))
                } else {
                    Ok(ScheduleDecision::Unchanged(prior_domain))
                }
            }
        }
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        let culprit = self.active?;
        let decision = self
            .transition_task(culprit, TaskTransition::Terminate(ExitReason::Fault(kind)))
            .expect("verified active task must terminate cleanly");
        Some(FaultOutcome::new(culprit, decision))
    }
}

/// Inclusive `[min, max]` [`TimerQuantum`] window guarding admissible scheduling slices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuantumWindow {
    min: TimerQuantum,
    max: TimerQuantum,
}

impl QuantumWindow {
    const fn from_parts(min: TimerQuantum, max: TimerQuantum) -> Self {
        Self { min, max }
    }

    /// Constructs a [`QuantumWindow`] if and only if `min <= max`.
    #[must_use]
    pub const fn new(min: TimerQuantum, max: TimerQuantum) -> Option<Self> {
        if min.nanos().get() <= max.nanos().get() {
            Some(Self::from_parts(min, max))
        } else {
            None
        }
    }

    /// Verifies that `quantum` lies inclusively within `[self.min, self.max]` (*Tell, Don't Ask*).
    pub const fn validate(self, quantum: TimerQuantum) -> Result<(), ScheduleFault> {
        if quantum.within(self.min, self.max) {
            Ok(())
        } else {
            Err(ScheduleFault::InvalidQuota)
        }
    }
}

/// [`Schedule`] decorator validating domain ceilings and admissible time-slice bounds.
pub struct BoundedSchedule<S> {
    max_domains: u16,
    slice_window: QuantumWindow,
    origin: S,
}

impl<S> BoundedSchedule<S> {
    /// Code-free constructor guarding `origin` with `max_domains` and `slice_window`.
    #[must_use]
    pub const fn new(max_domains: u16, slice_window: QuantumWindow, origin: S) -> Self {
        Self {
            max_domains,
            slice_window,
            origin,
        }
    }
}

impl<S: Schedule> Schedule for BoundedSchedule<S> {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        if spec.domain() == DomainId::KERNEL {
            return Err(ScheduleFault::KernelDomainForbidden);
        }
        if spec.domain().raw() >= self.max_domains {
            return Err(ScheduleFault::InvalidDomain);
        }
        self.slice_window.validate(spec.quota().slice())?;
        self.origin.admit(spec)
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        self.origin.on_tick(delta_ns)
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        if domain == DomainId::KERNEL {
            return Err(ScheduleFault::KernelDomainForbidden);
        }
        if domain.raw() >= self.max_domains {
            return Err(ScheduleFault::InvalidDomain);
        }
        self.origin.transition_task(domain, action)
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        self.origin.fault_active(kind)
    }
}

/// [`Schedule`] decorator enforcing a minimum guaranteed [`crate::CpuQuota`] budget floor so
/// misconfigured manifests cannot admit starvation-prone sub-quantum tasks.
pub struct MinBudgetSchedule<S> {
    floor: TimerQuantum,
    origin: S,
}

impl<S> MinBudgetSchedule<S> {
    /// Code-free constructor rejecting tasks whose `CpuQuota::budget` falls below `floor`.
    #[must_use]
    pub const fn new(floor: TimerQuantum, origin: S) -> Self {
        Self { floor, origin }
    }
}

impl<S: Schedule> Schedule for MinBudgetSchedule<S> {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        if spec.quota().cpu().budget().nanos().get() < self.floor.nanos().get() {
            return Err(ScheduleFault::InvalidQuota);
        }
        self.origin.admit(spec)
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        self.origin.on_tick(delta_ns)
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        self.origin.transition_task(domain, action)
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        self.origin.fault_active(kind)
    }
}

/// [`Schedule`] decorator enforcing a dynamic concurrency ceiling `max_tasks` on admitted tasks.
pub struct CappedTaskSchedule<S> {
    max_tasks: u16,
    admitted: u16,
    origin: S,
}

impl<S> CappedTaskSchedule<S> {
    const fn with_admitted(max_tasks: u16, admitted: u16, origin: S) -> Self {
        Self {
            max_tasks,
            admitted,
            origin,
        }
    }

    /// Secondary code-free constructor capping concurrent tasks in `origin` to `max_tasks`.
    #[must_use]
    pub const fn new(max_tasks: u16, origin: S) -> Self {
        Self::with_admitted(max_tasks, 0, origin)
    }
}

impl<S: Schedule> Schedule for CappedTaskSchedule<S> {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        if self.admitted >= self.max_tasks {
            return Err(ScheduleFault::TaskTableFull);
        }
        let decision = self.origin.admit(spec)?;
        self.admitted += 1;
        Ok(decision)
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        self.origin.on_tick(delta_ns)
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        let decision = self.origin.transition_task(domain, action)?;
        if matches!(action, TaskTransition::Terminate(_)) {
            self.admitted = self.admitted.saturating_sub(1);
        }
        Ok(decision)
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        let outcome = self.origin.fault_active(kind)?;
        self.admitted = self.admitted.saturating_sub(1);
        Some(outcome)
    }
}

/// [`Schedule`] decorator clamping single-tick `delta_ns` spikes to `ceiling` so debugger or
/// hypervisor pauses cannot exhaust an entire process [`crate::CpuQuota`] in one tick.
pub struct ClampedTickSchedule<S> {
    ceiling: TimerQuantum,
    origin: S,
}

impl<S> ClampedTickSchedule<S> {
    /// Code-free constructor capping single `on_tick` deltas forwarded into `origin` at `ceiling`.
    #[must_use]
    pub const fn new(ceiling: TimerQuantum, origin: S) -> Self {
        Self { ceiling, origin }
    }
}

impl<S: Schedule> Schedule for ClampedTickSchedule<S> {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        self.origin.admit(spec)
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        self.origin
            .on_tick(delta_ns.min(self.ceiling.nanos().get()))
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        self.origin.transition_task(domain, action)
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        self.origin.fault_active(kind)
    }
}

/// Structural [`Schedule`] decorator locking down post-boot [`Schedule::admit`] admissions
/// (`Err(ScheduleFault::ScheduleSealed)`) once static partition tasks are initialized.
pub struct SealedSchedule<S> {
    origin: S,
}

impl<S> SealedSchedule<S> {
    /// Code-free constructor sealing `origin` against dynamic task admissions.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self { origin }
    }
}

impl<S: Schedule> Schedule for SealedSchedule<S> {
    fn admit(&mut self, _spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        Err(ScheduleFault::ScheduleSealed)
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        self.origin.on_tick(delta_ns)
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        self.origin.transition_task(domain, action)
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        self.origin.fault_active(kind)
    }
}

/// [`Schedule`] decorator tallying actual [`ScheduleDecision::SwitchTo`] context switches into `switches`.
pub struct CountedSchedule<'a, S> {
    switches: &'a mut usize,
    origin: S,
}

impl<'a, S> CountedSchedule<'a, S> {
    /// Code-free constructor incrementing `switches` whenever `origin` returns `SwitchTo`.
    #[must_use]
    pub const fn new(switches: &'a mut usize, origin: S) -> Self {
        Self { switches, origin }
    }

    fn observe(&mut self, decision: ScheduleDecision) -> ScheduleDecision {
        if matches!(decision, ScheduleDecision::SwitchTo(_)) {
            *self.switches = self.switches.saturating_add(1);
        }
        decision
    }
}

impl<S: Schedule> Schedule for CountedSchedule<'_, S> {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        let decision = self.origin.admit(spec)?;
        Ok(self.observe(decision))
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        let decision = self.origin.on_tick(delta_ns);
        self.observe(decision)
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        let decision = self.origin.transition_task(domain, action)?;
        Ok(self.observe(decision))
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        let outcome = self.origin.fault_active(kind)?;
        let _ = self.observe(outcome.decision());
        Some(outcome)
    }
}

/// Diagnostic [`Schedule`] decorator logging admissions, transitions, faults, and switches onto `console`.
pub struct TracedSchedule<S, C> {
    origin: S,
    console: C,
}

impl<S, C> TracedSchedule<S, C> {
    /// Code-free constructor wrapping `origin` with `[SCHED]` diagnostics onto `console`.
    #[must_use]
    pub const fn new(origin: S, console: C) -> Self {
        Self { origin, console }
    }
}

impl<S: Schedule, C: Console> Schedule for TracedSchedule<S, C> {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        let outcome = self.origin.admit(spec);
        Scribe::new(TaggedConsole::new(&mut self.console, "[SCHED] "))
            .inscribe_line(format_args!("admit({spec}) -> {outcome:?}"));
        outcome
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        let decision = self.origin.on_tick(delta_ns);
        if let ScheduleDecision::SwitchTo(target) = decision {
            Scribe::new(TaggedConsole::new(&mut self.console, "[SCHED] ")).inscribe_line(
                format_args!("tick({delta_ns}ns) -> SwitchTo(dom={})", target.raw()),
            );
        }
        decision
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        let outcome = self.origin.transition_task(domain, action);
        Scribe::new(TaggedConsole::new(&mut self.console, "[SCHED] ")).inscribe_line(format_args!(
            "transition(dom={}, {action}) -> {outcome:?}",
            domain.raw()
        ));
        outcome
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        let outcome = self.origin.fault_active(kind);
        if let Some(faulted) = outcome {
            Scribe::new(TaggedConsole::new(&mut self.console, "[SCHED] ")).inscribe_line(
                format_args!(
                    "fault(dom={}, {kind}) -> {}",
                    faulted.culprit().raw(),
                    faulted.decision()
                ),
            );
        }
        outcome
    }
}

/// Envelope composing [`BoundedSchedule`], [`CappedTaskSchedule`], and [`ClampedTickSchedule`]
/// around any raw [`Schedule`].
pub struct SafeSchedule<S> {
    inner: BoundedSchedule<CappedTaskSchedule<ClampedTickSchedule<S>>>,
}

impl<S> SafeSchedule<S> {
    const fn from_inner(
        inner: BoundedSchedule<CappedTaskSchedule<ClampedTickSchedule<S>>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary code-free constructor wrapping `raw` with domain bounds, task ceiling,
    /// slice window validation, and tick spike clamping.
    #[must_use]
    pub const fn new(
        max_domains: u16,
        max_tasks: u16,
        slice_window: QuantumWindow,
        tick_ceiling: TimerQuantum,
        raw: S,
    ) -> Self {
        Self::from_inner(BoundedSchedule::new(
            max_domains,
            slice_window,
            CappedTaskSchedule::new(max_tasks, ClampedTickSchedule::new(tick_ceiling, raw)),
        ))
    }
}

impl<S: Schedule> Schedule for SafeSchedule<S> {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        self.inner.admit(spec)
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        self.inner.on_tick(delta_ns)
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        self.inner.transition_task(domain, action)
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        self.inner.fault_active(kind)
    }
}

struct ScheduleTally {
    ticks: usize,
    switches: usize,
}

impl ScheduleTally {
    const fn new() -> Self {
        Self {
            ticks: 0,
            switches: 0,
        }
    }
}

/// First-class deterministic `no_std` fake [`Schedule`] (`FakeSchedule`) for unit testing.
pub struct FakeSchedule<const MAX_TASKS: usize> {
    inner: RoundRobinSchedule<MAX_TASKS>,
    tally: ScheduleTally,
}

impl<const MAX_TASKS: usize> FakeSchedule<MAX_TASKS> {
    /// Code-free constructor creating an empty fake schedule.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: RoundRobinSchedule::new(),
            tally: ScheduleTally::new(),
        }
    }

    /// Returns the total count of `on_tick` invocations observed.
    #[must_use]
    pub const fn tick_count(&self) -> usize {
        self.tally.ticks
    }

    /// Returns the total count of `SwitchTo` decisions emitted.
    #[must_use]
    pub const fn switch_count(&self) -> usize {
        self.tally.switches
    }

    fn record_decision(&mut self, decision: ScheduleDecision) -> ScheduleDecision {
        if matches!(decision, ScheduleDecision::SwitchTo(_)) {
            self.tally.switches += 1;
        }
        decision
    }
}

impl<const MAX_TASKS: usize> Default for FakeSchedule<MAX_TASKS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_TASKS: usize> Schedule for FakeSchedule<MAX_TASKS> {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, ScheduleFault> {
        let decision = self.inner.admit(spec)?;
        Ok(self.record_decision(decision))
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        self.tally.ticks += 1;
        let decision = self.inner.on_tick(delta_ns);
        self.record_decision(decision)
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, ScheduleFault> {
        let decision = self.inner.transition_task(domain, action)?;
        Ok(self.record_decision(decision))
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<FaultOutcome> {
        let outcome = self.inner.fault_active(kind)?;
        let _ = self.record_decision(outcome.decision());
        Some(outcome)
    }
}

struct ScheduleDispatch<'a, S> {
    schedule: &'a mut S,
}

impl<P: Platform, S: Schedule> EventTarget<P> for ScheduleDispatch<'_, S> {
    fn on_page_fault(&mut self, fault: PageFaultRecord, platform: &mut P) {
        if let Some(outcome) = self.schedule.fault_active(fault.kind()) {
            outcome
                .enact_containment(platform)
                .expect("failed to activate replacement domain after EL0 fault containment");
        }
    }

    fn on_timer_tick(&mut self, delta_ns: u64, platform: &mut P) {
        self.schedule
            .on_tick(delta_ns)
            .enact(platform)
            .expect("failed to enact preemptive domain switch on timer tick");
    }
}

/// Combined failure returned by [`ScheduledReaction::spawn_on`], preserving both architectural
/// [`PlatformFault`]s and [`ScheduleFault`]s without lossy error flattening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnFault {
    /// Hardware [`Platform`] rejected `SpawnTask`, `ActivateDomain`, or rollback `RetireTask`.
    Platform(PlatformFault),
    /// [`Schedule`] rejected task admission.
    Schedule(ScheduleFault),
}

/// [`Reaction`] decorator driving preemptive [`Schedule`] context switches on [`KernelEvent::TimerTick`]
/// and containing unprivileged user crashes on [`KernelEvent::PageFault`] without panicking the kernel.
///
/// Exposes zero internal getters (*Tell, Don't Ask*).
pub struct ScheduledReaction<S, R> {
    schedule: S,
    origin: R,
}

impl<S, R> ScheduledReaction<S, R> {
    /// Code-free constructor wrapping `origin` with preemptive `schedule` dispatch.
    #[must_use]
    pub const fn new(schedule: S, origin: R) -> Self {
        Self { schedule, origin }
    }
}

impl<S: Schedule, R> ScheduledReaction<S, R> {
    /// Spawns `spec` on `platform` (`SpawnTask`), admits it into `schedule`, and enacts any switch.
    pub fn spawn_on<P: Platform>(
        &mut self,
        spec: ProcessSpec,
        platform: &mut P,
    ) -> Result<ScheduleDecision, SpawnFault> {
        platform
            .apply(KernelIntent::SpawnTask(spec.bootstrap()))
            .map_err(SpawnFault::Platform)?;
        match self.schedule.admit(spec) {
            Ok(decision) => {
                decision.enact(platform).map_err(SpawnFault::Platform)?;
                Ok(decision)
            }
            Err(sched_fault) => {
                platform
                    .apply(KernelIntent::RetireTask(spec.domain()))
                    .map_err(SpawnFault::Platform)?;
                Err(SpawnFault::Schedule(sched_fault))
            }
        }
    }
}

impl<S: Schedule, R: Reaction> Reaction for ScheduledReaction<S, R> {
    fn react<P: Platform>(&mut self, event: KernelEvent, platform: &mut P) {
        self.origin.react(event, platform);
        event.deliver(
            platform,
            &mut ScheduleDispatch {
                schedule: &mut self.schedule,
            },
        );
    }
}

impl<S, R: TimeSource> TimeSource for ScheduledReaction<S, R> {
    fn uptime(&self) -> MonotonicClock {
        self.origin.uptime()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{AsidSupport, HardwareCapabilities, IommuSupport, PacSupport};
    use crate::console::FakeConsole;
    use crate::event::AccessAttempt;
    use crate::platform::FakePlatform;
    use crate::quota::{CpuQuota, RamQuota};
    use crate::reaction::CoreReaction;

    fn sample_spec(
        domain: u16,
        slice_ms: u64,
        budget_ms: u64,
        period_ms: u64,
        ram_pages: u16,
    ) -> ProcessSpec {
        let dom = DomainId::new(domain);
        let boot = TaskBootstrap::new(dom, 0x0040_0000, 0x0040_2000, u64::from(domain)).unwrap();
        let slice = TimerQuantum::from_millis(slice_ms).unwrap();
        let budget = TimerQuantum::from_millis(budget_ms).unwrap();
        let period = TimerQuantum::from_millis(period_ms).unwrap();
        let quota = ProcessQuota::new(
            slice,
            CpuQuota::new(budget, period).unwrap(),
            RamQuota::from_pages(ram_pages).unwrap(),
        )
        .unwrap();
        ProcessSpec::new(boot, quota)
    }

    #[test]
    fn round_robin_schedule_preempts_slices_enforces_cpu_quotas_and_replenishes_exact_windows() {
        let mut sched = RoundRobinSchedule::<4>::new();
        // Task 1: 40% CPU cap (20ms budget per 50ms window, 10ms slice)
        let spec1 = sample_spec(1, 10, 20, 50, 4);
        // Task 2: 100% unbounded CPU share (50ms budget per 50ms window, 10ms slice)
        let spec2 = sample_spec(2, 10, 50, 50, 4);

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);

        assert_eq!(sched.admit(spec1), Ok(ScheduleDecision::SwitchTo(dom1)));
        assert_eq!(sched.admit(spec2), Ok(ScheduleDecision::Unchanged(dom1)));

        // t=0..10ms: dom1 uses 10ms (1st slice) -> preempted to dom2:
        assert_eq!(sched.on_tick(10_000_000), ScheduleDecision::SwitchTo(dom2));
        // t=10..20ms: dom2 uses 10ms (1st slice) -> preempted back to dom1:
        assert_eq!(sched.on_tick(10_000_000), ScheduleDecision::SwitchTo(dom1));
        // t=20..30ms: dom1 uses 2nd 10ms (20ms/20ms budget exhausted!) -> Throttled, switches to dom2:
        assert_eq!(sched.on_tick(10_000_000), ScheduleDecision::SwitchTo(dom2));
        assert_eq!(sched.state_of(dom1), Some(TaskState::Throttled));

        // t=30..40ms: dom2 runs alone because dom1 is Throttled -> stays on dom2:
        assert_eq!(sched.on_tick(10_000_000), ScheduleDecision::Unchanged(dom2));
        assert_eq!(sched.state_of(dom1), Some(TaskState::Throttled));

        // t=40..50ms: clock reaches 50ms replenishment boundary! dom1 unthrottles -> Ready,
        // and dom2's slice expires -> rotates cleanly to newly unthrottled dom1!
        assert_eq!(sched.on_tick(10_000_000), ScheduleDecision::SwitchTo(dom1));
        assert_eq!(sched.state_of(dom1), Some(TaskState::Running));
        assert_eq!(sched.cpu_nanos_of(dom1), Some(20_000_000));
        assert_eq!(sched.cpu_nanos_of(dom2), Some(30_000_000));
    }

    #[test]
    fn all_throttled_tasks_drop_to_kernel_idle_and_resume_on_replenishment() {
        let mut sched = RoundRobinSchedule::<2>::new();
        let dom1 = DomainId::new(1);
        // 10ms budget in 30ms period:
        sched.admit(sample_spec(1, 10, 10, 30, 2)).unwrap();

        // t=0..10ms -> exhausts 10ms budget -> drops to DomainId::KERNEL:
        assert_eq!(
            sched.on_tick(10_000_000),
            ScheduleDecision::SwitchTo(DomainId::KERNEL)
        );
        assert_eq!(sched.fault_active(FaultKind::Unmapped), None);

        // t=10..20ms -> still throttled in KERNEL idle:
        assert_eq!(
            sched.on_tick(10_000_000),
            ScheduleDecision::Unchanged(DomainId::KERNEL)
        );

        // t=20..30ms -> reaches 30ms period -> automatically wakes and switches back to dom1!
        assert_eq!(sched.on_tick(10_000_000), ScheduleDecision::SwitchTo(dom1));
        assert_eq!(sched.state_of(dom1), Some(TaskState::Running));
    }

    #[test]
    fn safe_min_budget_sealed_counted_and_traced_schedule_decorators_compose() {
        let min_q = TimerQuantum::from_millis(1).unwrap();
        let max_q = TimerQuantum::from_millis(100).unwrap();
        let budget_floor = TimerQuantum::from_millis(5).unwrap();
        let spike_cap = TimerQuantum::from_millis(20).unwrap();
        let window = QuantumWindow::new(min_q, max_q).unwrap();

        let mut log = FakeConsole::<1024>::new();
        let mut switches = 0;

        {
            let mut safe = MinBudgetSchedule::new(
                budget_floor,
                SafeSchedule::new(
                    8,
                    2,
                    window,
                    spike_cap,
                    CountedSchedule::new(
                        &mut switches,
                        TracedSchedule::new(RoundRobinSchedule::<4>::new(), &mut log),
                    ),
                ),
            );

            // Out-of-bounds domain (9 >= 8), sub-floor CPU budget (2ms < 5ms), and excessive slice rejected:
            assert_eq!(
                safe.admit(sample_spec(9, 10, 10, 50, 2)),
                Err(ScheduleFault::InvalidDomain)
            );
            assert_eq!(
                safe.admit(sample_spec(1, 2, 2, 50, 2)),
                Err(ScheduleFault::InvalidQuota)
            );
            assert_eq!(
                safe.admit(sample_spec(1, 500, 500, 500, 2)),
                Err(ScheduleFault::InvalidQuota)
            );

            let dom1 = DomainId::new(1);
            let dom2 = DomainId::new(2);
            safe.admit(sample_spec(1, 10, 50, 50, 2)).unwrap();
            safe.admit(sample_spec(2, 10, 50, 50, 2)).unwrap();

            // Task cap of 2 reached:
            assert_eq!(
                safe.admit(sample_spec(3, 10, 50, 50, 2)),
                Err(ScheduleFault::TaskTableFull)
            );

            // Put dom1 to sleep until 25ms -> switches immediately to dom2:
            assert_eq!(
                safe.transition_task(
                    dom1,
                    TaskTransition::Block(BlockReason::SleepUntil(MonotonicClock::from_nanos(
                        25_000_000
                    )))
                ),
                Ok(ScheduleDecision::SwitchTo(dom2))
            );

            // 100ms spike is clamped to 20ms (< 25ms deadline, so dom1 remains asleep!):
            assert_eq!(safe.on_tick(100_000_000), ScheduleDecision::Unchanged(dom2));

            // Next 10ms brings clock to 30ms >= 25ms -> wakes dom1 and preempts dom2 -> dom1!
            assert_eq!(safe.on_tick(10_000_000), ScheduleDecision::SwitchTo(dom1));

            // Faulting active dom1 frees task cap slot so dom3 can now be admitted:
            assert_eq!(
                safe.fault_active(FaultKind::IllegalInstruction),
                Some(FaultOutcome::new(dom1, ScheduleDecision::SwitchTo(dom2)))
            );
            assert!(safe.admit(sample_spec(3, 10, 50, 50, 2)).is_ok());

            // SealedSchedule locks down further admissions while preserving ticks:
            let mut sealed = SealedSchedule::new(&mut safe);
            assert_eq!(
                sealed.admit(sample_spec(4, 10, 50, 50, 2)),
                Err(ScheduleFault::ScheduleSealed)
            );
            assert_eq!(
                sealed.on_tick(10_000_000),
                ScheduleDecision::SwitchTo(DomainId::new(3))
            );
        }

        assert!(switches >= 5);
        assert!(log.text().unwrap().contains("[SCHED] admit("));
    }

    #[test]
    fn scheduled_reaction_preempts_on_ticks_and_isolates_faulting_user_process() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut platform = FakePlatform::<8, 16>::new("aarch64", "EL1", caps);
        let mut sched = FakeSchedule::<4>::new();
        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);

        {
            let mut reaction = ScheduledReaction::new(&mut sched, CoreReaction::new());
            reaction
                .spawn_on(sample_spec(1, 10, 50, 50, 2), &mut platform)
                .unwrap();
            reaction
                .spawn_on(sample_spec(2, 10, 50, 50, 2), &mut platform)
                .unwrap();

            // TimerTick preempts dom1 -> dom2:
            reaction.react(
                KernelEvent::TimerTick {
                    delta_ns: 10_000_000,
                },
                &mut platform,
            );
            assert_eq!(reaction.uptime().nanos(), 10_000_000);

            // Fault while dom2 is running retires ONLY dom2 and switches cleanly back to dom1:
            reaction.react(
                KernelEvent::PageFault(PageFaultRecord::new(
                    0xdead,
                    AccessAttempt::InstructionFetch,
                    FaultKind::PrivilegeViolation,
                )),
                &mut platform,
            );
        }

        assert_eq!(sched.tick_count(), 1);
        assert!(platform
            .recorded_intents()
            .contains(&KernelIntent::RetireTask(dom2)));
        assert_eq!(
            platform.recorded_intents().last(),
            Some(&KernelIntent::ActivateDomain(dom1))
        );
    }
}
