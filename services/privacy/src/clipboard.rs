//! Gesture-Only Compositor Clipboard (§7.3).
//!
//! Architecture invariants:
//! - Ambient background clipboard access does not exist: no method exposes clipboard contents
//!   without consuming a linear, single-use [`HardwareGesture`] minted by [`CompositorInput`].
//! - Copy/paste (`Copy` → `Paste`) and drag-and-drop (`DragStart` → `Drop`) transfer strictly
//!   read-only [`FrozenPage`] capabilities (never writable shared memory).
//! - Composable decorators add strict realm-boundary isolation ([`SameRealmClipboard`]),
//!   one-shot ephemeral consumption ([`SingleConsumeClipboard`]), and audit logging
//!   ([`AuditedClipboard`]).

use core::fmt;

use badger_abi::{FrozenPage, PAGE_SIZE};
use badger_storage::RealmId;

use crate::audit::{AuditEvent, AuditSink};

/// Typed failure raised by Gesture-Only Compositor Clipboard operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardFault {
    /// Window identifier `0` is reserved and forbidden.
    InvalidWindowId,
    /// Supplied [`HardwareGesture`] did not originate from this Compositor or was replayed.
    InvalidGestureOrigin,
    /// Supplied [`HardwareGesture`] kind is invalid for this operation (e.g. `Paste` on `stage`
    /// or `Drop` against a `Copy`-staged buffer).
    GestureKindMismatch {
        expected: GestureKind,
        provided: GestureKind,
    },
    /// Payload length must be within `1..=PAGE_SIZE`.
    InvalidPayloadLen { provided: usize, max: usize },
    /// No `FrozenPage` is currently staged in the Compositor clipboard.
    ClipboardEmpty,
    /// Cross-realm paste/drop was blocked by [`SameRealmClipboard`] isolation policy.
    CrossRealmDenied { source: RealmId, target: RealmId },
}

impl fmt::Display for ClipboardFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWindowId => write!(f, "window id 0 is reserved"),
            Self::InvalidGestureOrigin => write!(f, "hardware gesture origin or sequence rejected"),
            Self::GestureKindMismatch { expected, provided } => {
                write!(
                    f,
                    "gesture kind mismatch: expected {expected:?}, got {provided:?}"
                )
            }
            Self::InvalidPayloadLen { provided, max } => {
                write!(f, "clipboard payload length {provided} outside 1..={max}")
            }
            Self::ClipboardEmpty => write!(f, "no frozen page staged in compositor clipboard"),
            Self::CrossRealmDenied { source, target } => {
                write!(
                    f,
                    "cross-realm clipboard transfer denied (realm {} -> realm {})",
                    source.raw(),
                    target.raw()
                )
            }
        }
    }
}

/// Non-zero immutable compositor window identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowId(u32);

impl WindowId {
    /// Code-free primary constructor from a validated non-zero id.
    const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Secondary constructor rejecting the reserved `0` sentinel.
    pub const fn new(raw: u32) -> Result<Self, ClipboardFault> {
        if raw == 0 {
            return Err(ClipboardFault::InvalidWindowId);
        }
        Ok(Self::from_raw(raw))
    }

    /// Underlying non-zero numeric window identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Hardware user gesture category recognized by the trusted Compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureKind {
    /// Explicit copy shortcut/button in the focused source window.
    Copy,
    /// Explicit paste shortcut/button in the focused target window.
    Paste,
    /// Explicit pointer/touch drag initiation from a source window.
    DragStart,
    /// Explicit pointer/touch drop release onto a target window.
    Drop,
}

impl GestureKind {
    const fn matching_transfer(self) -> Option<Self> {
        match self {
            Self::Copy => Some(Self::Paste),
            Self::DragStart => Some(Self::Drop),
            Self::Paste | Self::Drop => None,
        }
    }
}

/// Trusted Compositor hardware-input emitter minting linear [`HardwareGesture`] tokens.
#[derive(Debug)]
pub struct CompositorInput {
    compositor_id: u64,
    next_sequence: u64,
}

impl CompositorInput {
    /// Code-free primary constructor.
    const fn from_parts(compositor_id: u64, next_sequence: u64) -> Self {
        Self {
            compositor_id,
            next_sequence,
        }
    }

    /// Secondary constructor creating a fresh hardware-input gesture emitter.
    #[must_use]
    pub const fn new(compositor_id: u64) -> Self {
        Self::from_parts(compositor_id, 1)
    }

    /// Compositor instance identifier bound to all emitted gestures.
    #[must_use]
    pub const fn compositor_id(&self) -> u64 {
        self.compositor_id
    }

    /// Mints a linear, single-use [`HardwareGesture`] for `window` in `realm`.
    pub fn emit(&mut self, kind: GestureKind, window: WindowId, realm: RealmId) -> HardwareGesture {
        let seq = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        HardwareGesture::new(self.compositor_id, seq, kind, window, realm)
    }
}

/// Linear, single-use hardware user gesture attestation minted exclusively by [`CompositorInput`].
///
/// Intentionally neither `Copy` nor `Clone` so gestures cannot be duplicated, replayed, or
/// redirected by background apps.
#[derive(Debug, PartialEq, Eq)]
pub struct HardwareGesture {
    compositor_id: u64,
    sequence: u64,
    kind: GestureKind,
    window: WindowId,
    realm: RealmId,
}

impl HardwareGesture {
    const fn new(
        compositor_id: u64,
        sequence: u64,
        kind: GestureKind,
        window: WindowId,
        realm: RealmId,
    ) -> Self {
        Self {
            compositor_id,
            sequence,
            kind,
            window,
            realm,
        }
    }

    /// Gesture kind (`Copy`, `Paste`, `DragStart`, `Drop`).
    #[must_use]
    pub const fn kind(&self) -> GestureKind {
        self.kind
    }

    /// Focused window that received the hardware input event.
    #[must_use]
    pub const fn window(&self) -> WindowId {
        self.window
    }

    /// User realm owning the focused window.
    #[must_use]
    pub const fn realm(&self) -> RealmId {
        self.realm
    }
}

/// Immutable receipt returned when a `FrozenPage` is staged by a `Copy` or `DragStart` gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardReceipt {
    source_window: WindowId,
    source_realm: RealmId,
    page: FrozenPage,
    payload_len: usize,
    kind: GestureKind,
}

impl ClipboardReceipt {
    const fn new(
        source_window: WindowId,
        source_realm: RealmId,
        page: FrozenPage,
        payload_len: usize,
        kind: GestureKind,
    ) -> Self {
        Self {
            source_window,
            source_realm,
            page,
            payload_len,
            kind,
        }
    }

    /// Source window that staged the frozen page.
    #[must_use]
    pub const fn source_window(self) -> WindowId {
        self.source_window
    }

    /// Source user realm.
    #[must_use]
    pub const fn source_realm(self) -> RealmId {
        self.source_realm
    }

    /// Read-only `FrozenPage` staged in the Compositor.
    #[must_use]
    pub const fn page(self) -> FrozenPage {
        self.page
    }

    /// Validated payload byte length (`1..=PAGE_SIZE`).
    #[must_use]
    pub const fn payload_len(self) -> usize {
        self.payload_len
    }

    /// Staging gesture kind (`Copy` or `DragStart`).
    #[must_use]
    pub const fn kind(self) -> GestureKind {
        self.kind
    }
}

/// Immutable delivery returned strictly upon a matching `Paste` or `Drop` hardware gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardDelivery {
    source_window: WindowId,
    source_realm: RealmId,
    target_window: WindowId,
    target_realm: RealmId,
    page: FrozenPage,
    payload_len: usize,
}

impl ClipboardDelivery {
    const fn new(
        source_window: WindowId,
        source_realm: RealmId,
        target_window: WindowId,
        target_realm: RealmId,
        page: FrozenPage,
        payload_len: usize,
    ) -> Self {
        Self {
            source_window,
            source_realm,
            target_window,
            target_realm,
            page,
            payload_len,
        }
    }

    /// Window from which the data originated.
    #[must_use]
    pub const fn source_window(self) -> WindowId {
        self.source_window
    }

    /// User realm from which the data originated.
    #[must_use]
    pub const fn source_realm(self) -> RealmId {
        self.source_realm
    }

    /// Target window receiving the `FrozenPage`.
    #[must_use]
    pub const fn target_window(self) -> WindowId {
        self.target_window
    }

    /// Target user realm.
    #[must_use]
    pub const fn target_realm(self) -> RealmId {
        self.target_realm
    }

    /// Transferred read-only `FrozenPage` capability.
    #[must_use]
    pub const fn page(self) -> FrozenPage {
        self.page
    }

    /// Validated payload byte length (`1..=PAGE_SIZE`).
    #[must_use]
    pub const fn payload_len(self) -> usize {
        self.payload_len
    }
}

/// Contract for gesture-gated Compositor clipboard & drag-and-drop `FrozenPage` transfer.
pub trait ClipboardChannel {
    /// Stages a read-only [`FrozenPage`] strictly on a `Copy` or `DragStart` hardware gesture.
    fn stage(
        &mut self,
        gesture: HardwareGesture,
        page: FrozenPage,
        payload_len: usize,
    ) -> Result<ClipboardReceipt, ClipboardFault>;

    /// Transfers the staged [`FrozenPage`] strictly on a matching `Paste` or `Drop` gesture.
    fn transfer(&mut self, gesture: HardwareGesture) -> Result<ClipboardDelivery, ClipboardFault>;

    /// Clears any currently staged clipboard entry.
    fn clear(&mut self);

    /// Returns `true` if a `FrozenPage` is currently staged.
    fn has_staged(&self) -> bool;
}

impl<C: ClipboardChannel + ?Sized> ClipboardChannel for &mut C {
    fn stage(
        &mut self,
        gesture: HardwareGesture,
        page: FrozenPage,
        payload_len: usize,
    ) -> Result<ClipboardReceipt, ClipboardFault> {
        (**self).stage(gesture, page, payload_len)
    }

    fn transfer(&mut self, gesture: HardwareGesture) -> Result<ClipboardDelivery, ClipboardFault> {
        (**self).transfer(gesture)
    }

    fn clear(&mut self) {
        (**self).clear();
    }

    fn has_staged(&self) -> bool {
        (**self).has_staged()
    }
}

/// Core gesture-only Compositor clipboard implementing [`ClipboardChannel`].
#[derive(Debug)]
pub struct GestureClipboard {
    compositor_id: u64,
    last_gesture_seq: u64,
    staged: Option<ClipboardReceipt>,
}

impl GestureClipboard {
    /// Code-free primary constructor.
    const fn from_parts(
        compositor_id: u64,
        last_gesture_seq: u64,
        staged: Option<ClipboardReceipt>,
    ) -> Self {
        Self {
            compositor_id,
            last_gesture_seq,
            staged,
        }
    }

    /// Secondary constructor creating an empty gesture clipboard bound to `compositor_id`.
    #[must_use]
    pub const fn new(compositor_id: u64) -> Self {
        Self::from_parts(compositor_id, 0, None)
    }

    fn verify_gesture(&mut self, gesture: &HardwareGesture) -> Result<(), ClipboardFault> {
        if gesture.compositor_id != self.compositor_id || gesture.sequence <= self.last_gesture_seq
        {
            return Err(ClipboardFault::InvalidGestureOrigin);
        }
        self.last_gesture_seq = gesture.sequence;
        Ok(())
    }
}

impl ClipboardChannel for GestureClipboard {
    fn stage(
        &mut self,
        gesture: HardwareGesture,
        page: FrozenPage,
        payload_len: usize,
    ) -> Result<ClipboardReceipt, ClipboardFault> {
        self.verify_gesture(&gesture)?;
        if !matches!(gesture.kind, GestureKind::Copy | GestureKind::DragStart) {
            return Err(ClipboardFault::GestureKindMismatch {
                expected: GestureKind::Copy,
                provided: gesture.kind,
            });
        }
        if payload_len == 0 || payload_len > PAGE_SIZE {
            return Err(ClipboardFault::InvalidPayloadLen {
                provided: payload_len,
                max: PAGE_SIZE,
            });
        }
        let receipt = ClipboardReceipt::new(
            gesture.window,
            gesture.realm,
            page,
            payload_len,
            gesture.kind,
        );
        self.staged = Some(receipt);
        Ok(receipt)
    }

    fn transfer(&mut self, gesture: HardwareGesture) -> Result<ClipboardDelivery, ClipboardFault> {
        self.verify_gesture(&gesture)?;
        let staged = self.staged.ok_or(ClipboardFault::ClipboardEmpty)?;
        let expected = staged
            .kind
            .matching_transfer()
            .ok_or(ClipboardFault::ClipboardEmpty)?;
        if gesture.kind != expected {
            return Err(ClipboardFault::GestureKindMismatch {
                expected,
                provided: gesture.kind,
            });
        }
        Ok(ClipboardDelivery::new(
            staged.source_window,
            staged.source_realm,
            gesture.window,
            gesture.realm,
            staged.page,
            staged.payload_len,
        ))
    }

    fn clear(&mut self) {
        self.staged = None;
    }

    fn has_staged(&self) -> bool {
        self.staged.is_some()
    }
}

/// Decorator enforcing strict same-realm isolation on any [`ClipboardChannel`]: cross-realm
/// paste/drop attempts are denied before the staged `FrozenPage` is delivered.
#[derive(Debug)]
pub struct SameRealmClipboard<C> {
    inner: C,
}

impl<C> SameRealmClipboard<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: C) -> Self {
        Self { inner }
    }

    /// Borrows the underlying decorated clipboard.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.inner
    }
}

impl<C: ClipboardChannel> ClipboardChannel for SameRealmClipboard<C> {
    fn stage(
        &mut self,
        gesture: HardwareGesture,
        page: FrozenPage,
        payload_len: usize,
    ) -> Result<ClipboardReceipt, ClipboardFault> {
        self.inner.stage(gesture, page, payload_len)
    }

    fn transfer(&mut self, gesture: HardwareGesture) -> Result<ClipboardDelivery, ClipboardFault> {
        let delivery = self.inner.transfer(gesture)?;
        if delivery.source_realm() != delivery.target_realm() {
            return Err(ClipboardFault::CrossRealmDenied {
                source: delivery.source_realm(),
                target: delivery.target_realm(),
            });
        }
        Ok(delivery)
    }

    fn clear(&mut self) {
        self.inner.clear();
    }

    fn has_staged(&self) -> bool {
        self.inner.has_staged()
    }
}

/// Decorator turning any [`ClipboardChannel`] into a one-shot ephemeral clipboard that clears
/// the staged `FrozenPage` immediately after a single successful paste/drop.
#[derive(Debug)]
pub struct SingleConsumeClipboard<C> {
    inner: C,
}

impl<C> SingleConsumeClipboard<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: C) -> Self {
        Self { inner }
    }

    /// Borrows the underlying decorated clipboard.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.inner
    }
}

impl<C: ClipboardChannel> ClipboardChannel for SingleConsumeClipboard<C> {
    fn stage(
        &mut self,
        gesture: HardwareGesture,
        page: FrozenPage,
        payload_len: usize,
    ) -> Result<ClipboardReceipt, ClipboardFault> {
        self.inner.stage(gesture, page, payload_len)
    }

    fn transfer(&mut self, gesture: HardwareGesture) -> Result<ClipboardDelivery, ClipboardFault> {
        let delivery = self.inner.transfer(gesture)?;
        self.inner.clear();
        Ok(delivery)
    }

    fn clear(&mut self) {
        self.inner.clear();
    }

    fn has_staged(&self) -> bool {
        self.inner.has_staged()
    }
}

/// Decorator wrapping any [`ClipboardChannel`] to emit [`AuditEvent`] records on stage, transfer,
/// and denied transfers.
#[derive(Debug)]
pub struct AuditedClipboard<C, A> {
    inner: C,
    audit: A,
}

impl<C, A> AuditedClipboard<C, A> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: C, audit: A) -> Self {
        Self { inner, audit }
    }

    /// Borrows the underlying decorated clipboard.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.inner
    }

    /// Borrows the attached audit sink.
    #[must_use]
    pub const fn audit(&self) -> &A {
        &self.audit
    }
}

impl<C: ClipboardChannel, A: AuditSink> ClipboardChannel for AuditedClipboard<C, A> {
    fn stage(
        &mut self,
        gesture: HardwareGesture,
        page: FrozenPage,
        payload_len: usize,
    ) -> Result<ClipboardReceipt, ClipboardFault> {
        let receipt = self.inner.stage(gesture, page, payload_len)?;
        self.audit.record(AuditEvent::ClipboardStaged {
            source_window: receipt.source_window(),
            page_slot: receipt.page().slot().index(),
        });
        Ok(receipt)
    }

    fn transfer(&mut self, gesture: HardwareGesture) -> Result<ClipboardDelivery, ClipboardFault> {
        let target_window = gesture.window();
        match self.inner.transfer(gesture) {
            Ok(delivery) => {
                self.audit.record(AuditEvent::ClipboardTransferred {
                    source_window: delivery.source_window(),
                    target_window: delivery.target_window(),
                    page_slot: delivery.page().slot().index(),
                });
                Ok(delivery)
            }
            Err(fault) => {
                self.audit
                    .record(AuditEvent::ClipboardDenied { target_window });
                Err(fault)
            }
        }
    }

    fn clear(&mut self) {
        self.inner.clear();
    }

    fn has_staged(&self) -> bool {
        self.inner.has_staged()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::RingAuditLog;
    use badger_abi::CapSlot;

    #[test]
    fn gesture_clipboard_enforces_gesture_pairing_realm_boundary_and_one_shot_consume() {
        let realm_a = RealmId::new(1).unwrap();
        let realm_b = RealmId::new(2).unwrap();
        let win1 = WindowId::new(10).unwrap();
        let win2 = WindowId::new(20).unwrap();
        let win_b = WindowId::new(30).unwrap();
        let page = FrozenPage::new(CapSlot::new(42));

        let mut input = CompositorInput::new(0xC0DE);
        let mut rogue_input = CompositorInput::new(0xBAD);

        let mut gesture_clip = GestureClipboard::new(0xC0DE);
        let mut same_realm =
            SameRealmClipboard::new(&mut gesture_clip as &mut dyn ClipboardChannel);
        let mut single = SingleConsumeClipboard::new(&mut same_realm as &mut dyn ClipboardChannel);
        let mut clip = AuditedClipboard::new(
            &mut single as &mut dyn ClipboardChannel,
            RingAuditLog::<8>::new(),
        );

        // Foreign compositor gesture is rejected.
        assert_eq!(
            clip.stage(
                rogue_input.emit(GestureKind::Copy, win1, realm_a),
                page,
                128
            ),
            Err(ClipboardFault::InvalidGestureOrigin)
        );

        // Genuine Copy gesture stages FrozenPage.
        let receipt = clip
            .stage(input.emit(GestureKind::Copy, win1, realm_a), page, 128)
            .unwrap();
        assert_eq!(receipt.page().slot().index(), 42);
        assert!(clip.has_staged());

        // Mismatched Drop gesture against Copy-staged buffer is rejected.
        assert_eq!(
            clip.transfer(input.emit(GestureKind::Drop, win2, realm_a)),
            Err(ClipboardFault::GestureKindMismatch {
                expected: GestureKind::Paste,
                provided: GestureKind::Drop
            })
        );

        // Forged cross-realm Paste gesture must NOT leak source realm!
        assert_eq!(
            clip.transfer(rogue_input.emit(GestureKind::Paste, win_b, realm_b)),
            Err(ClipboardFault::InvalidGestureOrigin)
        );

        // Cross-realm Paste gesture is denied by SameRealmClipboard decorator.
        assert_eq!(
            clip.transfer(input.emit(GestureKind::Paste, win_b, realm_b)),
            Err(ClipboardFault::CrossRealmDenied {
                source: realm_a,
                target: realm_b
            })
        );

        // Same-realm Paste gesture succeeds and SingleConsumeClipboard clears the buffer.
        let delivery = clip
            .transfer(input.emit(GestureKind::Paste, win2, realm_a))
            .unwrap();
        assert_eq!(delivery.source_window(), win1);
        assert_eq!(delivery.target_window(), win2);
        assert_eq!(delivery.page().slot().index(), 42);
        assert!(!clip.has_staged());

        // Second paste fails because buffer was cleared after single consume.
        assert_eq!(
            clip.transfer(input.emit(GestureKind::Paste, win2, realm_a)),
            Err(ClipboardFault::ClipboardEmpty)
        );
        assert_eq!(clip.audit().total_recorded(), 6);
    }

    #[test]
    fn drag_start_and_drop_transfer_frozen_page() {
        let realm = RealmId::new(1).unwrap();
        let src = WindowId::new(1).unwrap();
        let dst = WindowId::new(2).unwrap();
        let page = FrozenPage::new(CapSlot::new(9));

        let mut input = CompositorInput::new(7);
        let mut clip = GestureClipboard::new(7);
        clip.stage(input.emit(GestureKind::DragStart, src, realm), page, 64)
            .unwrap();
        let d = clip
            .transfer(input.emit(GestureKind::Drop, dst, realm))
            .unwrap();
        assert_eq!(d.payload_len(), 64);
        assert_eq!(d.page().slot().index(), 9);
    }
}
