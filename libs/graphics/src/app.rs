//! ADR-001 hardware-blind, per-`TaskId` application host boundary in Elegant Objects style:
//! - Value objects: [`AppInput`] (semantic input without raw scancodes or workspace references),
//!   [`AppAuditEvent`].
//! - Small polymorphic contracts: [`AppHost`] and [`AppAuditLog`].
//! - Deterministic fakes: [`FakeAppHost`] and [`RingAppAuditLog`].
//! - Composable decorators:
//!   - [`VerifiedAppHost`] enforces the full ADR-001 compositor policy stack
//!     (`CapabilityGatedUiTree(BoundedUiTree(FrozenUiTree(...)))`) on every published tree.
//!   - [`AuditedAppHost`] records lifecycle and input events into a [`AppAuditLog`].
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap. When isolated `EL0` app processes
//! arrive via `ChannelCap` + `FrozenUiPage`, only the [`AppHost`] implementation is swapped;
//! desktop and compositor code remain unchanged.

use core::cell::Cell;

pub use badger_abi::{DefaultLocalized, FallbackLocalized, LanguageEntry, LanguageTag, Localized};
pub use badger_intent::{AppCommandSpec, CommandText, StandardVerb};
pub use badger_workspace::{TaskId, TaskKind};

use crate::scene::{KeyHint, ShortcutSheet};
use crate::ui::{
    FakeUiTreeSource, SurfaceGrant, UiFault, UiLimits, UiTree, UiTreeSource, ValidatedUiTree,
};

/// Default fixed capacity of [`RingAppAuditLog`].
pub const DEFAULT_APP_AUDIT_CAP: usize = 16;

/// Default idle delay in milliseconds before [`AutoSaveHost`] triggers an automatic save (`3000 ms`).
pub const DEFAULT_AUTO_SAVE_IDLE_MS: u64 = 3_000;

/// Default maximum simultaneously tracked dirty tasks inside [`AutoSaveHost`].
pub const DEFAULT_AUTO_SAVE_SLOTS: usize = 16;

/// Closed repaint scope produced by a monotonic live-app tick (`R14`, zero naked booleans).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickEffect {
    /// No visible state changed.
    Idle,
    /// Only the focused app's granted `MediaSurface` pixels changed; surrounding UI chrome and
    /// declarative tree nodes are unchanged.
    MediaOnly,
    /// Declarative UI tree or desktop chrome changed; full viewport repaint is required.
    FullViewport,
}

impl TickEffect {
    /// Combines two tick outcomes, preserving the wider repaint scope.
    #[must_use]
    pub const fn merge(self, next: Self) -> Self {
        match (self, next) {
            (Self::FullViewport, _) | (_, Self::FullViewport) => Self::FullViewport,
            (Self::MediaOnly, _) | (_, Self::MediaOnly) => Self::MediaOnly,
            (Self::Idle, Self::Idle) => Self::Idle,
        }
    }

    /// Returns `true` when any visible pixel update is required.
    #[must_use]
    pub const fn is_changed(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// Minimal 1-method polymorphic monotonic clock contract (in milliseconds) injected into
/// time-aware [`AppHost`] decorators (eliminating mutable `set_clock` setters).
pub trait HostClock {
    /// Current monotonic timestamp in milliseconds.
    fn now_ms(&self) -> u64;
}

impl<C: HostClock + ?Sized> HostClock for &C {
    fn now_ms(&self) -> u64 {
        (**self).now_ms()
    }
}

/// Deterministic constant [`HostClock`] for unit tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedClock {
    now_ms: u64,
}

impl FixedClock {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(now_ms: u64) -> Self {
        Self { now_ms }
    }
}

impl HostClock for FixedClock {
    fn now_ms(&self) -> u64 {
        self.now_ms
    }
}

/// Safe `#![no_std]` shared monotonic [`HostClock`] advancing in place across multiple decorators
/// without mutable setters or borrowing through decorator layers.
#[derive(Debug)]
pub struct SharedClock {
    now_ms: Cell<u64>,
}

impl SharedClock {
    /// Code-free primary constructor seeded at `initial_ms`.
    #[must_use]
    pub const fn new(initial_ms: u64) -> Self {
        Self {
            now_ms: Cell::new(initial_ms),
        }
    }

    /// Advances the clock monotonically to `now_ms`.
    pub fn advance(&self, now_ms: u64) {
        if now_ms > self.now_ms.get() {
            self.now_ms.set(now_ms);
        }
    }
}

impl HostClock for SharedClock {
    fn now_ms(&self) -> u64 {
        self.now_ms.get()
    }
}

/// Semantic, scancode-free input delivered from the trusted desktop to one focused app task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppInput {
    /// Printable character typed while the app card has typing focus.
    Char(char),
    /// Backspace key (delete backward).
    Backspace,
    /// Delete key (delete forward).
    Delete,
    /// Enter / confirm key.
    Enter,
    /// Tab key (cycle form fields inside focused app).
    Tab,
    /// Escape key (e.g. toggling an app-internal Write/Navigate mode).
    Escape,
    /// Home key (jump to line start).
    Home,
    /// End key (jump to line end).
    End,
    /// Directional arrow keys delivered while the app card has typing focus.
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    /// Triggered [`crate::UiNode::Action`] identifier (e.g. from clicking a tactile button).
    Action(u16),
    /// Digital state transition from one connected USB or virtual gamepad (`pad_id` in `0..4`).
    Gamepad(crate::scene::GamepadState),
}

/// Small polymorphic contract binding each open [`TaskId`] to its isolated app instance.
///
/// Every method crosses a strict value-only boundary (no `&mut Workspace`, no framebuffer, no raw
/// hardware scancodes) so an `EL0` IPC proxy can later replace any in-process host seamlessly.
pub trait AppHost {
    /// Creates an isolated app instance for `task_id` seeded with `seed`.
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str);

    /// Deterministically destroys and releases the app instance bound to `task_id`.
    fn despawn(&mut self, task_id: TaskId);

    /// Delivers one semantic [`AppInput`] to `task_id`; returns `true` if the app state changed.
    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool;

    /// Returns the latest declarative [`UiTree`] published by `task_id`, if hosted.
    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>>;

    /// Contextual shortcut hints published by `task_id` for the bottom command bar (empty when none).
    fn command_hints(&self, _task_id: TaskId) -> &'static [KeyHint] {
        &[]
    }

    /// Complete mode-specific shortcut reference sheet published by `task_id` for the `Alt+?` popup.
    fn shortcut_sheet(&self, _task_id: TaskId) -> Option<ShortcutSheet> {
        None
    }

    /// Executable app commands discoverable through Intent Search for `task_id` (empty when none).
    fn commands(&self, _task_id: TaskId) -> &'static [AppCommandSpec] {
        &[]
    }

    /// Notifies hosted apps of the active OS BCP-47 [`LanguageTag`] so UI trees and shortcut
    /// sheets update live without restarting tasks.
    fn set_language(&mut self, _language: LanguageTag) {}

    /// Triggers a rolling automatic save for `task_id` at monotonic OS timestamp `now_ms`.
    fn auto_save(&mut self, _task_id: TaskId, _now_ms: u64) -> bool {
        false
    }
}

impl<H: AppHost + ?Sized> AppHost for &mut H {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        (**self).spawn(task_id, kind, seed);
    }

    fn despawn(&mut self, task_id: TaskId) {
        (**self).despawn(task_id);
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        (**self).deliver(task_id, input)
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        (**self).ui_tree(task_id)
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        (**self).command_hints(task_id)
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        (**self).shortcut_sheet(task_id)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        (**self).commands(task_id)
    }

    fn set_language(&mut self, language: LanguageTag) {
        (**self).set_language(language);
    }

    fn auto_save(&mut self, task_id: TaskId, now_ms: u64) -> bool {
        (**self).auto_save(task_id, now_ms)
    }
}

/// Deterministic fake [`AppHost`] for unit tests (Elegant Objects style).
#[derive(Clone, Copy, Debug)]
pub struct FakeAppHost {
    tree: Option<Result<UiTree, UiFault>>,
    accept_input: bool,
    spawns: u32,
    despawns: u32,
    language: LanguageTag,
}

impl FakeAppHost {
    /// Code-free primary constructor returning a fixed `tree` outcome and input acceptance flag.
    #[must_use]
    pub const fn new(tree: Option<Result<UiTree, UiFault>>, accept_input: bool) -> Self {
        Self {
            tree,
            accept_input,
            spawns: 0,
            despawns: 0,
            language: LanguageTag::EN,
        }
    }

    /// Number of recorded [`AppHost::spawn`] calls.
    #[must_use]
    pub const fn spawns(&self) -> u32 {
        self.spawns
    }

    /// Number of recorded [`AppHost::despawn`] calls.
    #[must_use]
    pub const fn despawns(&self) -> u32 {
        self.despawns
    }

    /// Most recently propagated [`LanguageTag`].
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }
}

impl AppHost for FakeAppHost {
    fn spawn(&mut self, _task_id: TaskId, _kind: TaskKind, _seed: &str) {
        self.spawns = self.spawns.saturating_add(1);
    }

    fn despawn(&mut self, _task_id: TaskId) {
        self.despawns = self.despawns.saturating_add(1);
    }

    fn deliver(&mut self, _task_id: TaskId, _input: AppInput) -> bool {
        self.accept_input
    }

    fn ui_tree(&self, _task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        self.tree
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.language = language;
    }
}

/// [`AppHost`] decorator enforcing ADR-001 on every published [`UiTree`]:
/// `CapabilityGatedUiTree(BoundedUiTree(FrozenUiTree(origin)))`.
///
/// Guarantees that every app — even before `EL0` process separation — passes through the exact
/// 4 KiB frozen-page wire round-trip, node/depth/text budgets, and `MediaSurface` capability gate.
#[derive(Clone, Copy, Debug)]
pub struct VerifiedAppHost<H> {
    origin: H,
    limits: UiLimits,
    grant: SurfaceGrant,
}

impl<H> VerifiedAppHost<H> {
    /// Code-free primary constructor wrapping `origin` with `limits` and `grant`.
    #[must_use]
    pub const fn new(origin: H, limits: UiLimits, grant: SurfaceGrant) -> Self {
        Self {
            origin,
            limits,
            grant,
        }
    }

    /// Secondary constructor enforcing [`UiLimits::compositor_default`] and
    /// [`SurfaceGrant::DeclarativeOnly`].
    #[must_use]
    pub const fn declarative_default(origin: H) -> Self {
        Self::new(
            origin,
            UiLimits::compositor_default(),
            SurfaceGrant::DeclarativeOnly,
        )
    }

    /// Borrows the wrapped host (e.g. for trusted system broker state).
    #[must_use]
    pub const fn inner(&self) -> &H {
        &self.origin
    }

    /// Mutably borrows the wrapped host.
    pub fn inner_mut(&mut self) -> &mut H {
        &mut self.origin
    }

    /// Consumes the decorator and returns the wrapped host.
    #[must_use]
    pub fn into_inner(self) -> H {
        self.origin
    }

    /// Verifies a standalone [`UiTree`] outcome through this host's ADR-001 frozen-page, budget,
    /// and capability gate.
    pub fn verify_tree(&self, raw: Result<UiTree, UiFault>) -> Result<UiTree, UiFault> {
        verify_ui_tree(raw, self.limits, self.grant)
    }
}

#[inline(never)]
fn verify_ui_tree(
    raw: Result<UiTree, UiFault>,
    limits: UiLimits,
    grant: SurfaceGrant,
) -> Result<UiTree, UiFault> {
    match raw {
        Ok(tree) => ValidatedUiTree::new(FakeUiTreeSource::new(tree), limits, grant).ui_tree(),
        Err(fault) => Err(fault),
    }
}

impl<H: AppHost> AppHost for VerifiedAppHost<H> {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        self.origin.spawn(task_id, kind, seed);
    }

    fn despawn(&mut self, task_id: TaskId) {
        self.origin.despawn(task_id);
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        self.origin.deliver(task_id, input)
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        let raw = self.origin.ui_tree(task_id)?;
        Some(verify_ui_tree(raw, self.limits, self.grant))
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        self.origin.command_hints(task_id)
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        self.origin.shortcut_sheet(task_id)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        self.origin.commands(task_id)
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.origin.set_language(language);
    }

    fn auto_save(&mut self, task_id: TaskId, now_ms: u64) -> bool {
        self.origin.auto_save(task_id, now_ms)
    }
}

/// Immutable audit event emitted by [`AuditedAppHost`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppAuditEvent {
    /// App instance created for `task_id`.
    Spawned { task_id: TaskId, kind: TaskKind },
    /// App instance destroyed for `task_id`.
    Despawned { task_id: TaskId },
    /// Semantic input delivered to `task_id`.
    InputDelivered {
        task_id: TaskId,
        input: AppInput,
        changed: bool,
    },
    /// Active OS language propagated to hosted apps.
    LanguageChanged { language: LanguageTag },
}

/// Sink contract recording [`AppAuditEvent`]s.
pub trait AppAuditLog {
    /// Records one event.
    fn record(&mut self, event: AppAuditEvent);
}

/// Fixed-capacity, zero-heap ring buffer implementing [`AppAuditLog`].
#[derive(Clone, Copy, Debug)]
pub struct RingAppAuditLog<const N: usize = DEFAULT_APP_AUDIT_CAP> {
    slots: [Option<AppAuditEvent>; N],
    head: usize,
    total: u64,
}

impl<const N: usize> RingAppAuditLog<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; N],
            head: 0,
            total: 0,
        }
    }

    /// Total number of recorded events.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.total
    }

    /// Most recently recorded event, if any.
    #[must_use]
    pub fn latest(&self) -> Option<AppAuditEvent> {
        if N == 0 || self.total == 0 {
            return None;
        }
        let idx = (self.head + N - 1) % N;
        self.slots[idx]
    }
}

impl<const N: usize> Default for RingAppAuditLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> AppAuditLog for RingAppAuditLog<N> {
    fn record(&mut self, event: AppAuditEvent) {
        self.total = self.total.saturating_add(1);
        if N == 0 {
            return;
        }
        self.slots[self.head] = Some(event);
        self.head = (self.head + 1) % N;
    }
}

/// [`AppHost`] decorator recording lifecycle and input delivery into an [`AppAuditLog`].
#[derive(Clone, Copy, Debug)]
pub struct AuditedAppHost<H, L> {
    origin: H,
    log: L,
}

impl<H, L> AuditedAppHost<H, L> {
    /// Code-free primary constructor binding `origin` and `log`.
    #[must_use]
    pub const fn new(origin: H, log: L) -> Self {
        Self { origin, log }
    }

    /// Borrows the underlying audit log.
    #[must_use]
    pub const fn log(&self) -> &L {
        &self.log
    }
}

impl<H: AppHost, L: AppAuditLog> AppHost for AuditedAppHost<H, L> {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        self.origin.spawn(task_id, kind, seed);
        self.log.record(AppAuditEvent::Spawned { task_id, kind });
    }

    fn despawn(&mut self, task_id: TaskId) {
        self.origin.despawn(task_id);
        self.log.record(AppAuditEvent::Despawned { task_id });
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        let changed = self.origin.deliver(task_id, input);
        self.log.record(AppAuditEvent::InputDelivered {
            task_id,
            input,
            changed,
        });
        changed
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        self.origin.ui_tree(task_id)
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        self.origin.command_hints(task_id)
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        self.origin.shortcut_sheet(task_id)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        self.origin.commands(task_id)
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.origin.set_language(language);
        self.log.record(AppAuditEvent::LanguageChanged { language });
    }

    fn auto_save(&mut self, task_id: TaskId, now_ms: u64) -> bool {
        self.origin.auto_save(task_id, now_ms)
    }
}

/// Per-task dirty timestamp tracked by [`AutoSaveHost`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DirtyTask {
    task_id: TaskId,
    last_edit_ms: u64,
}

impl DirtyTask {
    const fn new(task_id: TaskId, last_edit_ms: u64) -> Self {
        Self {
            task_id,
            last_edit_ms,
        }
    }
}

/// App-agnostic [`AppHost`] decorator providing OS-wide automatic saving for any app publishing
/// [`StandardVerb::Save`] via [`AppHost::commands`], reading monotonic time from an injected
/// [`HostClock`]:
/// - Saves automatically after `idle_ms` (default [`DEFAULT_AUTO_SAVE_IDLE_MS`] = `3000 ms`) of
///   inactivity via [`Self::tick`].
/// - Saves automatically before closing a dirty task inside [`AppHost::despawn`].
/// - Flushes dirty tasks on demand (focus switch, logout) via [`Self::flush_task`] /
///   [`Self::flush_all`].
#[derive(Clone, Copy, Debug)]
pub struct AutoSaveHost<H, C = FixedClock, const SLOTS: usize = DEFAULT_AUTO_SAVE_SLOTS> {
    origin: H,
    clock: C,
    idle_ms: u64,
    dirty: [Option<DirtyTask>; SLOTS],
}

impl<H, C, const SLOTS: usize> AutoSaveHost<H, C, SLOTS> {
    /// Code-free primary constructor.
    const fn from_parts(
        origin: H,
        clock: C,
        idle_ms: u64,
        dirty: [Option<DirtyTask>; SLOTS],
    ) -> Self {
        Self {
            origin,
            clock,
            idle_ms,
            dirty,
        }
    }

    /// Secondary constructor wrapping `origin` and `clock` with a custom `idle_ms` debounce delay.
    #[must_use]
    pub const fn with_idle_ms(origin: H, clock: C, idle_ms: u64) -> Self {
        Self::from_parts(origin, clock, idle_ms, [None; SLOTS])
    }

    /// Secondary constructor wrapping `origin` and `clock` with [`DEFAULT_AUTO_SAVE_IDLE_MS`]
    /// (`3000 ms`).
    #[must_use]
    pub const fn new(origin: H, clock: C) -> Self {
        Self::with_idle_ms(origin, clock, DEFAULT_AUTO_SAVE_IDLE_MS)
    }

    /// Borrows the wrapped host.
    #[must_use]
    pub const fn inner(&self) -> &H {
        &self.origin
    }

    /// Mutably borrows the wrapped host.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut H {
        &mut self.origin
    }

    /// Consumes the decorator and returns the wrapped host.
    #[must_use]
    pub fn into_inner(self) -> H {
        self.origin
    }

    /// Returns `true` when `task_id` has pending edits scheduled for auto-save.
    #[must_use]
    pub fn has_pending(&self, task_id: TaskId) -> bool {
        self.dirty
            .iter()
            .flatten()
            .any(|entry| entry.task_id == task_id)
    }

    /// Clears all pending dirty timers without invoking auto-save (e.g. after session teardown).
    pub fn clear_pending(&mut self) {
        self.dirty.fill(None);
    }

    fn take_dirty(&mut self, task_id: TaskId) -> bool {
        for slot in &mut self.dirty {
            if slot.is_some_and(|entry| entry.task_id == task_id) {
                *slot = None;
                return true;
            }
        }
        false
    }
}

impl<H: AppHost, C: HostClock, const SLOTS: usize> AutoSaveHost<H, C, SLOTS> {
    fn mark_dirty(&mut self, task_id: TaskId) {
        let updated = DirtyTask::new(task_id, self.clock.now_ms());
        if let Some(existing) = self
            .dirty
            .iter_mut()
            .flatten()
            .find(|entry| entry.task_id == task_id)
        {
            *existing = updated;
            return;
        }
        if let Some(empty) = self.dirty.iter_mut().find(|slot| slot.is_none()) {
            *empty = Some(updated);
        }
    }

    fn supports_save(&self, task_id: TaskId) -> bool {
        self.origin
            .commands(task_id)
            .iter()
            .any(|spec| spec.text() == CommandText::Verb(StandardVerb::Save))
    }

    fn is_persistence_action(&self, task_id: TaskId, input: AppInput) -> bool {
        let AppInput::Action(action_id) = input else {
            return false;
        };
        self.origin.commands(task_id).iter().any(|spec| {
            spec.action_id() == action_id
                && matches!(
                    spec.text(),
                    CommandText::Verb(StandardVerb::Save | StandardVerb::PreviousVersion)
                )
        })
    }

    /// Auto-saves any dirty task that has been idle for at least `idle_ms` according to the
    /// injected [`HostClock`]. Returns `true` if any task updated its saved state.
    pub fn tick(&mut self) -> bool {
        let now_ms = self.clock.now_ms();
        let mut saved_any = false;
        for idx in 0..SLOTS {
            let Some(entry) = self.dirty[idx] else {
                continue;
            };
            if now_ms.saturating_sub(entry.last_edit_ms) >= self.idle_ms {
                self.dirty[idx] = None;
                if self.origin.auto_save(entry.task_id, now_ms) {
                    saved_any = true;
                }
            }
        }
        saved_any
    }

    /// Immediately auto-saves `task_id` if it has pending edits (e.g. on focus switch).
    pub fn flush_task(&mut self, task_id: TaskId) -> bool {
        if !self.take_dirty(task_id) {
            return false;
        }
        self.origin.auto_save(task_id, self.clock.now_ms())
    }

    /// Immediately auto-saves all dirty tasks (e.g. before logout or shutdown).
    pub fn flush_all(&mut self) -> bool {
        let now_ms = self.clock.now_ms();
        let mut saved_any = false;
        for idx in 0..SLOTS {
            let Some(entry) = self.dirty[idx].take() else {
                continue;
            };
            if self.origin.auto_save(entry.task_id, now_ms) {
                saved_any = true;
            }
        }
        saved_any
    }
}

impl<H: AppHost, C: HostClock, const SLOTS: usize> AppHost for AutoSaveHost<H, C, SLOTS> {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        let _ = self.take_dirty(task_id);
        self.origin.spawn(task_id, kind, seed);
    }

    fn despawn(&mut self, task_id: TaskId) {
        let _ = self.flush_task(task_id);
        self.origin.despawn(task_id);
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        let persistence = self.is_persistence_action(task_id, input);
        let changed = self.origin.deliver(task_id, input);
        if persistence {
            let _ = self.take_dirty(task_id);
        } else if changed && self.supports_save(task_id) {
            self.mark_dirty(task_id);
        }
        changed
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        self.origin.ui_tree(task_id)
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        self.origin.command_hints(task_id)
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        self.origin.shortcut_sheet(task_id)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        self.origin.commands(task_id)
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.origin.set_language(language);
    }

    fn auto_save(&mut self, task_id: TaskId, now_ms: u64) -> bool {
        let _ = self.take_dirty(task_id);
        self.origin.auto_save(task_id, now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::UiNode;

    #[test]
    fn verified_app_host_enforces_frozen_roundtrip_and_rejects_ungranted_media() {
        let ok_tree = UiTree::empty()
            .with(0, UiNode::heading("Calc").unwrap())
            .unwrap();
        let ok_host =
            VerifiedAppHost::declarative_default(FakeAppHost::new(Some(Ok(ok_tree)), true));
        assert_eq!(ok_host.ui_tree(TaskId::new(1)), Some(Ok(ok_tree)));

        let media_tree = UiTree::empty()
            .with(
                0,
                UiNode::MediaSurface {
                    surface_id: 7,
                    width: 64,
                    height: 64,
                },
            )
            .unwrap();
        let gated_host =
            VerifiedAppHost::declarative_default(FakeAppHost::new(Some(Ok(media_tree)), false));
        assert_eq!(
            gated_host.ui_tree(TaskId::new(2)),
            Some(Err(UiFault::MediaSurfaceDenied { surface_id: 7 }))
        );

        let tight_host = VerifiedAppHost::new(
            FakeAppHost::new(Some(Ok(ok_tree)), false),
            UiLimits::new(0, 3, 512),
            SurfaceGrant::DeclarativeOnly,
        );
        assert_eq!(
            tight_host.ui_tree(TaskId::new(3)),
            Some(Err(UiFault::TooManyNodes { count: 1, limit: 0 }))
        );
    }

    #[test]
    fn audited_app_host_records_spawn_input_and_despawn_lifecycle() {
        let fake = FakeAppHost::new(None, true);
        let mut host = AuditedAppHost::new(
            VerifiedAppHost::declarative_default(fake),
            RingAppAuditLog::<8>::new(),
        );
        let id = TaskId::new(5);
        host.spawn(id, TaskKind::Calculator, "42 * 13");
        host.set_language(LanguageTag::DE_DE);
        assert!(host.deliver(id, AppInput::Enter));
        host.despawn(id);

        assert_eq!(host.log().total(), 4);
        assert_eq!(
            host.log().latest(),
            Some(AppAuditEvent::Despawned { task_id: id })
        );
    }

    #[test]
    fn auto_save_host_debounces_idle_saves_cancels_on_explicit_save_and_flushes_on_despawn() {
        const SAVE_CMDS: [AppCommandSpec; 1] = [AppCommandSpec::verb(42, StandardVerb::Save, "F")];

        struct SaveableFakeHost {
            auto_saves: u32,
            explicit_saves: u32,
            despawns: u32,
        }

        impl AppHost for SaveableFakeHost {
            fn spawn(&mut self, _task_id: TaskId, _kind: TaskKind, _seed: &str) {}

            fn despawn(&mut self, _task_id: TaskId) {
                self.despawns += 1;
            }

            fn deliver(&mut self, _task_id: TaskId, input: AppInput) -> bool {
                if input == AppInput::Action(42) {
                    self.explicit_saves += 1;
                }
                true
            }

            fn ui_tree(&self, _task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
                None
            }

            fn commands(&self, _task_id: TaskId) -> &'static [AppCommandSpec] {
                &SAVE_CMDS
            }

            fn auto_save(&mut self, _task_id: TaskId, _now_ms: u64) -> bool {
                self.auto_saves += 1;
                true
            }
        }

        let clock = SharedClock::new(0);
        let mut host = AutoSaveHost::<_, _, 4>::with_idle_ms(
            SaveableFakeHost {
                auto_saves: 0,
                explicit_saves: 0,
                despawns: 0,
            },
            &clock,
            3_000,
        );
        let id = TaskId::new(1);
        host.spawn(id, TaskKind::Note, "");
        assert!(!host.has_pending(id));

        // Edit at t=1000 -> not due at t=3999, fires at t=4000.
        clock.advance(1_000);
        assert!(!host.tick());
        assert!(host.deliver(id, AppInput::Char('a')));
        assert!(host.has_pending(id));
        clock.advance(3_999);
        assert!(!host.tick());
        assert_eq!(host.inner().auto_saves, 0);
        clock.advance(4_000);
        assert!(host.tick());
        assert_eq!(host.inner().auto_saves, 1);
        assert!(!host.has_pending(id));

        // Edit at t=5000 then explicit Save clears pending timer -> no idle auto-save at t=9000.
        clock.advance(5_000);
        assert!(!host.tick());
        assert!(host.deliver(id, AppInput::Char('b')));
        assert!(host.has_pending(id));
        assert!(host.deliver(id, AppInput::Action(42)));
        assert_eq!(host.inner().explicit_saves, 1);
        assert!(!host.has_pending(id));
        clock.advance(9_000);
        assert!(!host.tick());
        assert_eq!(host.inner().auto_saves, 1);

        // Edit then despawn -> automatically saves BEFORE despawn!
        assert!(host.deliver(id, AppInput::Char('c')));
        assert!(host.has_pending(id));
        host.despawn(id);
        assert_eq!(host.inner().auto_saves, 2);
        assert_eq!(host.inner().despawns, 1);
        assert!(!host.has_pending(id));
    }
}
