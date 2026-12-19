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

pub use badger_abi::{DefaultLocalized, FallbackLocalized, LanguageEntry, LanguageTag, Localized};
pub use badger_intent::{AppCommandSpec, CommandText, StandardVerb};
use badger_workspace::{TaskId, TaskKind};

use crate::scene::{KeyHint, ShortcutSheet};
use crate::ui::{
    BoundedUiTree, CapabilityGatedUiTree, FakeUiTreeSource, FrozenUiTree, SurfaceGrant, UiFault,
    UiLimits, UiTree, UiTreeSource,
};

/// Default fixed capacity of [`RingAppAuditLog`].
pub const DEFAULT_APP_AUDIT_CAP: usize = 16;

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
        let verified = match raw {
            Ok(tree) => CapabilityGatedUiTree::new(
                BoundedUiTree::new(FrozenUiTree::new(FakeUiTreeSource::new(tree)), self.limits),
                self.grant,
            )
            .ui_tree(),
            Err(fault) => Err(fault),
        };
        Some(verified)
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
}
