//! Brokered Sensor & Media Access for Microphone and Camera (§7.5).
//!
//! Architecture invariants:
//! - **Network-Blind Drivers:** Hardware drivers may hold only hardware capabilities
//!   (`MmioCap`, `IrqCap`, `DmaCap`) and **zero** network or storage capabilities, enforced by
//!   [`DriverCapProfile::verify_network_blind`] and the [`NetworkBlindDriver`] decorator.
//! - **Ephemeral Session Capabilities:** Applications receive a revocable, linear
//!   [`MediaSessionCap`] (carrying a scoped [`ChannelHandle`]) only after explicit user consent
//!   attested by a [`TrustedPathSeal`].
//! - **Non-Spoofable Indicator & Instant Cut-Off:** [`CaptureIndicator`] reflects live capture
//!   state exclusively from the broker; muting, revoking a session, or closing a window
//!   immediately severs access and powers down sensor DMA.
//! - **Zero-Copy Streaming:** Audio/video frames flow strictly as read-only [`FrozenPage`]
//!   capabilities without writable shared memory.

use core::fmt;

use badger_abi::{CapSlot, ChannelHandle, FrozenPage};
use badger_storage::AppId;

use crate::audit::{AuditEvent, AuditSink};
use crate::clipboard::WindowId;
use crate::trusted_path::TrustedPathSeal;

/// Default maximum concurrent media capture sessions (`8`).
pub const DEFAULT_MAX_MEDIA_SESSIONS: usize = 8;

/// Typed failure raised by Media/Sensor Broker and driver-isolation operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaFault {
    /// Sensor driver holds forbidden network or storage capabilities (violates network-blind rule).
    DriverNotIsolated { net_caps: u8, storage_caps: u8 },
    /// Sensor driver lacks any hardware capability (`mmio_caps == 0 && dma_caps == 0`).
    DriverMissingHardwareCaps,
    /// Sensor driver does not match the expected [`SensorKind`].
    SensorMismatch {
        expected: SensorKind,
        provided: SensorKind,
    },
    /// Supplied [`TrustedPathSeal`] user consent did not originate from this console or was replayed.
    InvalidConsentSeal,
    /// Media session table reached its fixed capacity.
    SessionTableFull,
    /// Session identifier or capability is invalid, revoked, or belongs to a closed window.
    SessionRevoked(u64),
    /// Sensor is currently disabled by a physical [`HardwareMuteSwitch`] kill-switch.
    HardwareMuted(SensorKind),
    /// Driver attempted to capture a frame while DMA was powered down.
    DmaPoweredDown(SensorKind),
}

impl fmt::Display for MediaFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DriverNotIsolated {
                net_caps,
                storage_caps,
            } => write!(
                f,
                "sensor driver not isolated: net_caps={net_caps}, storage_caps={storage_caps}"
            ),
            Self::DriverMissingHardwareCaps => {
                write!(
                    f,
                    "sensor driver must hold at least one hardware capability"
                )
            }
            Self::SensorMismatch { expected, provided } => {
                write!(
                    f,
                    "sensor driver mismatch: expected {expected:?}, got {provided:?}"
                )
            }
            Self::InvalidConsentSeal => write!(f, "trusted path media consent seal rejected"),
            Self::SessionTableFull => write!(f, "media broker session table is full"),
            Self::SessionRevoked(id) => write!(f, "media session {id} is revoked or invalid"),
            Self::HardwareMuted(s) => write!(f, "sensor {s:?} is disabled by hardware mute switch"),
            Self::DmaPoweredDown(s) => write!(f, "sensor {s:?} DMA engine is powered down"),
        }
    }
}

/// Sensitive capture peripheral mediated by [`MediaBroker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SensorKind {
    Microphone,
    Camera,
}

/// Declarative capability profile of a user-space sensor driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DriverCapProfile {
    mmio_caps: u8,
    irq_caps: u8,
    dma_caps: u8,
    net_caps: u8,
    storage_caps: u8,
}

impl DriverCapProfile {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        mmio_caps: u8,
        irq_caps: u8,
        dma_caps: u8,
        net_caps: u8,
        storage_caps: u8,
    ) -> Self {
        Self {
            mmio_caps,
            irq_caps,
            dma_caps,
            net_caps,
            storage_caps,
        }
    }

    /// Secondary constructor for a compliant network-blind & storage-blind hardware driver.
    #[must_use]
    pub const fn isolated_hardware(mmio_caps: u8, irq_caps: u8, dma_caps: u8) -> Self {
        Self::new(mmio_caps, irq_caps, dma_caps, 0, 0)
    }

    /// Verifies that the driver holds hardware caps and **zero** network or storage capabilities.
    pub const fn verify_network_blind(self) -> Result<(), MediaFault> {
        if self.net_caps > 0 || self.storage_caps > 0 {
            return Err(MediaFault::DriverNotIsolated {
                net_caps: self.net_caps,
                storage_caps: self.storage_caps,
            });
        }
        if self.mmio_caps == 0 && self.dma_caps == 0 {
            return Err(MediaFault::DriverMissingHardwareCaps);
        }
        Ok(())
    }
}

/// Hardware-side contract implemented by isolated Microphone and Camera user-space drivers.
pub trait SensorDriver {
    /// Sensor peripheral controlled by this driver.
    fn sensor(&self) -> SensorKind;

    /// Capability profile granted to this driver by `init`.
    fn cap_profile(&self) -> DriverCapProfile;

    /// Powers on the sensor's DMA capture engine.
    fn power_on_dma(&mut self) -> Result<(), MediaFault>;

    /// Immediately halts and powers down the sensor's DMA capture engine.
    fn power_off_dma(&mut self);

    /// Returns `true` while the sensor's DMA capture engine is actively powered on.
    fn is_dma_active(&self) -> bool;

    /// Captures one zero-copy audio/video buffer as an immutable [`FrozenPage`].
    fn capture_frame(&mut self) -> Result<FrozenPage, MediaFault>;
}

/// Decorator wrapping any [`SensorDriver`] to enforce the network-blind & storage-blind
/// capability invariant on every DMA activation and frame capture.
#[derive(Debug)]
pub struct NetworkBlindDriver<D> {
    inner: D,
}

impl<D> NetworkBlindDriver<D> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: D) -> Self {
        Self { inner }
    }

    /// Borrows the underlying sensor driver.
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.inner
    }
}

impl<D: SensorDriver> SensorDriver for NetworkBlindDriver<D> {
    fn sensor(&self) -> SensorKind {
        self.inner.sensor()
    }

    fn cap_profile(&self) -> DriverCapProfile {
        self.inner.cap_profile()
    }

    fn power_on_dma(&mut self) -> Result<(), MediaFault> {
        self.inner.cap_profile().verify_network_blind()?;
        self.inner.power_on_dma()
    }

    fn power_off_dma(&mut self) {
        self.inner.power_off_dma();
    }

    fn is_dma_active(&self) -> bool {
        self.inner.is_dma_active()
    }

    fn capture_frame(&mut self) -> Result<FrozenPage, MediaFault> {
        self.inner.cap_profile().verify_network_blind()?;
        self.inner.capture_frame()
    }
}

/// Deterministic in-memory [`SensorDriver`] for host unit tests and `adapter-linux-sim`.
#[derive(Debug)]
pub struct FakeSensorDriver {
    sensor: SensorKind,
    profile: DriverCapProfile,
    dma_active: bool,
    base_slot: u16,
    frames_captured: u64,
    power_off_count: u64,
}

impl FakeSensorDriver {
    /// Code-free primary constructor.
    const fn from_parts(
        sensor: SensorKind,
        profile: DriverCapProfile,
        dma_active: bool,
        base_slot: u16,
        frames_captured: u64,
        power_off_count: u64,
    ) -> Self {
        Self {
            sensor,
            profile,
            dma_active,
            base_slot,
            frames_captured,
            power_off_count,
        }
    }

    /// Secondary constructor creating an idle sensor driver with `profile`.
    #[must_use]
    pub const fn new(sensor: SensorKind, profile: DriverCapProfile, base_slot: u16) -> Self {
        Self::from_parts(sensor, profile, false, base_slot, 0, 0)
    }

    /// Number of times DMA was powered down by the broker.
    #[must_use]
    pub const fn power_off_count(&self) -> u64 {
        self.power_off_count
    }

    /// Total zero-copy frames emitted by this driver.
    #[must_use]
    pub const fn frames_captured(&self) -> u64 {
        self.frames_captured
    }
}

impl SensorDriver for FakeSensorDriver {
    fn sensor(&self) -> SensorKind {
        self.sensor
    }

    fn cap_profile(&self) -> DriverCapProfile {
        self.profile
    }

    fn power_on_dma(&mut self) -> Result<(), MediaFault> {
        self.dma_active = true;
        Ok(())
    }

    fn power_off_dma(&mut self) {
        if self.dma_active {
            self.dma_active = false;
            self.power_off_count = self.power_off_count.saturating_add(1);
        }
    }

    fn is_dma_active(&self) -> bool {
        self.dma_active
    }

    fn capture_frame(&mut self) -> Result<FrozenPage, MediaFault> {
        if !self.dma_active {
            return Err(MediaFault::DmaPoweredDown(self.sensor));
        }
        let offset = (self.frames_captured % 64) as u16;
        self.frames_captured = self.frames_captured.saturating_add(1);
        Ok(FrozenPage::new(CapSlot::new(
            self.base_slot.saturating_add(offset),
        )))
    }
}

/// Non-spoofable active-capture indicator state controlled strictly by the Media Broker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureIndicator {
    mic_active: bool,
    camera_active: bool,
    active_sessions: usize,
}

impl CaptureIndicator {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(mic_active: bool, camera_active: bool, active_sessions: usize) -> Self {
        Self {
            mic_active,
            camera_active,
            active_sessions,
        }
    }

    /// Returns `true` when the microphone indicator LED / Compositor badge is lit.
    #[must_use]
    pub const fn mic_active(self) -> bool {
        self.mic_active
    }

    /// Returns `true` when the camera indicator LED / Compositor badge is lit.
    #[must_use]
    pub const fn camera_active(self) -> bool {
        self.camera_active
    }

    /// Total number of currently live capture sessions across all sensors.
    #[must_use]
    pub const fn active_sessions(self) -> usize {
        self.active_sessions
    }
}

/// Linear, revocable ephemeral media session capability granted to an authorized app.
#[derive(Debug, PartialEq, Eq)]
pub struct MediaSessionCap {
    session_id: u64,
    sensor: SensorKind,
    app: AppId,
    window: WindowId,
    channel: ChannelHandle,
    generation: u64,
}

impl MediaSessionCap {
    const fn new(
        session_id: u64,
        sensor: SensorKind,
        app: AppId,
        window: WindowId,
        channel: ChannelHandle,
        generation: u64,
    ) -> Self {
        Self {
            session_id,
            sensor,
            app,
            window,
            channel,
            generation,
        }
    }

    /// Unique session identifier.
    #[must_use]
    pub const fn session_id(&self) -> u64 {
        self.session_id
    }

    /// Sensor bound to this session.
    #[must_use]
    pub const fn sensor(&self) -> SensorKind {
        self.sensor
    }

    /// Authorized application holding this session.
    #[must_use]
    pub const fn app(&self) -> AppId {
        self.app
    }

    /// Compositor window bound to this session (closing it severs capture immediately).
    #[must_use]
    pub const fn window(&self) -> WindowId {
        self.window
    }

    /// Scoped IPC channel capability bound to this session.
    #[must_use]
    pub const fn channel(&self) -> ChannelHandle {
        self.channel
    }
}

/// Contract for user-consented, revocable, zero-copy Microphone and Camera mediation.
pub trait MediaGate {
    /// Opens an ephemeral [`MediaSessionCap`] after verifying a hardware [`TrustedPathSeal`].
    fn open_session(
        &mut self,
        consent: TrustedPathSeal,
        sensor: SensorKind,
        app: AppId,
        window: WindowId,
        channel: ChannelHandle,
    ) -> Result<MediaSessionCap, MediaFault>;

    /// Delivers one zero-copy [`FrozenPage`] frame to an active, unrevoked session.
    fn deliver_frame(&mut self, session: &MediaSessionCap) -> Result<FrozenPage, MediaFault>;

    /// Immediately revokes one session and powers down DMA if no sessions remain on that sensor.
    fn revoke_session(&mut self, session_id: u64) -> Result<SensorKind, MediaFault>;

    /// Immediately severs all sessions for `sensor` and powers down its DMA engine.
    fn revoke_sensor(&mut self, sensor: SensorKind) -> usize;

    /// Immediately severs all sessions bound to `window` and powers down idle sensor DMA engines.
    fn close_window(&mut self, window: WindowId) -> usize;

    /// Returns the non-spoofable [`CaptureIndicator`] state.
    fn indicator(&self) -> CaptureIndicator;
}

#[derive(Clone, Copy, Debug)]
struct SessionEntry {
    session_id: u64,
    sensor: SensorKind,
    app: AppId,
    window: WindowId,
    generation: u64,
}

/// Core System Media Broker mediating isolated Microphone and Camera drivers.
#[derive(Debug)]
pub struct MediaBroker<M, C, const MAX_SESSIONS: usize = DEFAULT_MAX_MEDIA_SESSIONS> {
    console_id: u64,
    last_consent_seq: u64,
    next_session_id: u64,
    next_generation: u64,
    mic: M,
    camera: C,
    sessions: [Option<SessionEntry>; MAX_SESSIONS],
}

impl<M: SensorDriver, C: SensorDriver, const MAX_SESSIONS: usize> MediaBroker<M, C, MAX_SESSIONS> {
    /// Code-free primary constructor.
    const fn from_parts(
        console_id: u64,
        last_consent_seq: u64,
        next_session_id: u64,
        next_generation: u64,
        mic: M,
        camera: C,
        sessions: [Option<SessionEntry>; MAX_SESSIONS],
    ) -> Self {
        Self {
            console_id,
            last_consent_seq,
            next_session_id,
            next_generation,
            mic,
            camera,
            sessions,
        }
    }

    /// Secondary constructor validating that `mic` and `camera` drivers match their sensor roles
    /// and satisfy the network-blind & storage-blind isolation invariant.
    pub fn new(console_id: u64, mic: M, camera: C) -> Result<Self, MediaFault> {
        if mic.sensor() != SensorKind::Microphone {
            return Err(MediaFault::SensorMismatch {
                expected: SensorKind::Microphone,
                provided: mic.sensor(),
            });
        }
        if camera.sensor() != SensorKind::Camera {
            return Err(MediaFault::SensorMismatch {
                expected: SensorKind::Camera,
                provided: camera.sensor(),
            });
        }
        mic.cap_profile().verify_network_blind()?;
        camera.cap_profile().verify_network_blind()?;
        Ok(Self::from_parts(
            console_id,
            0,
            1,
            1,
            mic,
            camera,
            [None; MAX_SESSIONS],
        ))
    }

    /// Borrows the microphone driver.
    #[must_use]
    pub const fn mic_driver(&self) -> &M {
        &self.mic
    }

    /// Borrows the camera driver.
    #[must_use]
    pub const fn camera_driver(&self) -> &C {
        &self.camera
    }

    fn count_for(&self, sensor: SensorKind) -> usize {
        self.sessions
            .iter()
            .flatten()
            .filter(|s| s.sensor == sensor)
            .count()
    }

    fn sync_dma_power(&mut self) {
        if self.count_for(SensorKind::Microphone) == 0 {
            self.mic.power_off_dma();
        }
        if self.count_for(SensorKind::Camera) == 0 {
            self.camera.power_off_dma();
        }
    }
}

impl<M: SensorDriver, C: SensorDriver, const MAX_SESSIONS: usize> MediaGate
    for MediaBroker<M, C, MAX_SESSIONS>
{
    fn open_session(
        &mut self,
        consent: TrustedPathSeal,
        sensor: SensorKind,
        app: AppId,
        window: WindowId,
        channel: ChannelHandle,
    ) -> Result<MediaSessionCap, MediaFault> {
        if consent.console_id() != self.console_id || consent.sequence() <= self.last_consent_seq {
            return Err(MediaFault::InvalidConsentSeal);
        }
        let empty = self
            .sessions
            .iter()
            .position(Option::is_none)
            .ok_or(MediaFault::SessionTableFull)?;
        match sensor {
            SensorKind::Microphone => self.mic.power_on_dma()?,
            SensorKind::Camera => self.camera.power_on_dma()?,
        }
        self.last_consent_seq = consent.sequence();
        let session_id = self.next_session_id;
        self.next_session_id = self.next_session_id.saturating_add(1);
        let generation = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1);
        self.sessions[empty] = Some(SessionEntry {
            session_id,
            sensor,
            app,
            window,
            generation,
        });
        Ok(MediaSessionCap::new(
            session_id, sensor, app, window, channel, generation,
        ))
    }

    fn deliver_frame(&mut self, session: &MediaSessionCap) -> Result<FrozenPage, MediaFault> {
        let valid = self.sessions.iter().flatten().any(|e| {
            e.session_id == session.session_id
                && e.sensor == session.sensor
                && e.app == session.app
                && e.window == session.window
                && e.generation == session.generation
        });
        if !valid {
            return Err(MediaFault::SessionRevoked(session.session_id));
        }
        match session.sensor {
            SensorKind::Microphone => self.mic.capture_frame(),
            SensorKind::Camera => self.camera.capture_frame(),
        }
    }

    fn revoke_session(&mut self, session_id: u64) -> Result<SensorKind, MediaFault> {
        let idx = self
            .sessions
            .iter()
            .position(|slot| matches!(slot, Some(e) if e.session_id == session_id))
            .ok_or(MediaFault::SessionRevoked(session_id))?;
        let removed = self.sessions[idx]
            .take()
            .ok_or(MediaFault::SessionRevoked(session_id))?;
        self.sync_dma_power();
        Ok(removed.sensor)
    }

    fn revoke_sensor(&mut self, sensor: SensorKind) -> usize {
        let mut severed = 0;
        for slot in &mut self.sessions {
            if matches!(slot, Some(e) if e.sensor == sensor) {
                *slot = None;
                severed += 1;
            }
        }
        self.sync_dma_power();
        severed
    }

    fn close_window(&mut self, window: WindowId) -> usize {
        let mut severed = 0;
        for slot in &mut self.sessions {
            if matches!(slot, Some(e) if e.window == window) {
                *slot = None;
                severed += 1;
            }
        }
        self.sync_dma_power();
        severed
    }

    fn indicator(&self) -> CaptureIndicator {
        let mic_count = self.count_for(SensorKind::Microphone);
        let cam_count = self.count_for(SensorKind::Camera);
        CaptureIndicator::new(
            mic_count > 0 && self.mic.is_dma_active(),
            cam_count > 0 && self.camera.is_dma_active(),
            mic_count + cam_count,
        )
    }
}

/// Decorator wrapping any [`MediaGate`] with physical per-sensor hardware mute kill-switches.
///
/// Engaging mute immediately severs all active sessions on that sensor (powering down DMA)
/// and blocks any new session open or frame delivery until unmuted.
#[derive(Debug)]
pub struct HardwareMuteSwitch<G> {
    inner: G,
    mic_muted: bool,
    camera_muted: bool,
}

impl<G> HardwareMuteSwitch<G> {
    /// Code-free primary constructor.
    const fn from_parts(inner: G, mic_muted: bool, camera_muted: bool) -> Self {
        Self {
            inner,
            mic_muted,
            camera_muted,
        }
    }

    /// Secondary constructor starting with both sensors unmuted.
    #[must_use]
    pub const fn new(inner: G) -> Self {
        Self::from_parts(inner, false, false)
    }

    /// Returns `true` if `sensor` is physically muted.
    #[must_use]
    pub const fn is_muted(&self, sensor: SensorKind) -> bool {
        match sensor {
            SensorKind::Microphone => self.mic_muted,
            SensorKind::Camera => self.camera_muted,
        }
    }

    /// Borrows the underlying decorated [`MediaGate`].
    #[must_use]
    pub const fn inner(&self) -> &G {
        &self.inner
    }
}

impl<G: MediaGate> HardwareMuteSwitch<G> {
    /// Engages the physical kill-switch for `sensor`, immediately severing all active sessions
    /// and powering down DMA. Returns the number of severed sessions.
    pub fn mute(&mut self, sensor: SensorKind) -> usize {
        match sensor {
            SensorKind::Microphone => self.mic_muted = true,
            SensorKind::Camera => self.camera_muted = true,
        }
        self.inner.revoke_sensor(sensor)
    }

    /// Releases the physical kill-switch for `sensor`.
    pub fn unmute(&mut self, sensor: SensorKind) {
        match sensor {
            SensorKind::Microphone => self.mic_muted = false,
            SensorKind::Camera => self.camera_muted = false,
        }
    }
}

impl<G: MediaGate> MediaGate for HardwareMuteSwitch<G> {
    fn open_session(
        &mut self,
        consent: TrustedPathSeal,
        sensor: SensorKind,
        app: AppId,
        window: WindowId,
        channel: ChannelHandle,
    ) -> Result<MediaSessionCap, MediaFault> {
        if self.is_muted(sensor) {
            return Err(MediaFault::HardwareMuted(sensor));
        }
        self.inner
            .open_session(consent, sensor, app, window, channel)
    }

    fn deliver_frame(&mut self, session: &MediaSessionCap) -> Result<FrozenPage, MediaFault> {
        if self.is_muted(session.sensor()) {
            return Err(MediaFault::HardwareMuted(session.sensor()));
        }
        self.inner.deliver_frame(session)
    }

    fn revoke_session(&mut self, session_id: u64) -> Result<SensorKind, MediaFault> {
        self.inner.revoke_session(session_id)
    }

    fn revoke_sensor(&mut self, sensor: SensorKind) -> usize {
        self.inner.revoke_sensor(sensor)
    }

    fn close_window(&mut self, window: WindowId) -> usize {
        self.inner.close_window(window)
    }

    fn indicator(&self) -> CaptureIndicator {
        let ind = self.inner.indicator();
        CaptureIndicator::new(
            ind.mic_active() && !self.mic_muted,
            ind.camera_active() && !self.camera_muted,
            ind.active_sessions(),
        )
    }
}

/// Decorator wrapping any [`MediaGate`] to emit [`AuditEvent`] records on session open,
/// revocation, frame delivery, and denied capture attempts.
#[derive(Debug)]
pub struct AuditedMediaGate<G, A> {
    inner: G,
    audit: A,
}

impl<G, A> AuditedMediaGate<G, A> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: G, audit: A) -> Self {
        Self { inner, audit }
    }

    /// Borrows the underlying decorated [`MediaGate`].
    #[must_use]
    pub const fn inner(&self) -> &G {
        &self.inner
    }

    /// Mutably borrows the underlying decorated [`MediaGate`] (e.g. to toggle a mute switch).
    pub fn inner_mut(&mut self) -> &mut G {
        &mut self.inner
    }

    /// Borrows the attached audit sink.
    #[must_use]
    pub const fn audit(&self) -> &A {
        &self.audit
    }
}

impl<G: MediaGate, A: AuditSink> MediaGate for AuditedMediaGate<G, A> {
    fn open_session(
        &mut self,
        consent: TrustedPathSeal,
        sensor: SensorKind,
        app: AppId,
        window: WindowId,
        channel: ChannelHandle,
    ) -> Result<MediaSessionCap, MediaFault> {
        match self
            .inner
            .open_session(consent, sensor, app, window, channel)
        {
            Ok(cap) => {
                self.audit.record(AuditEvent::MediaSessionOpened {
                    session_id: cap.session_id(),
                    sensor,
                    app,
                });
                Ok(cap)
            }
            Err(fault) => {
                self.audit
                    .record(AuditEvent::MediaCaptureDenied { sensor, app });
                Err(fault)
            }
        }
    }

    fn deliver_frame(&mut self, session: &MediaSessionCap) -> Result<FrozenPage, MediaFault> {
        match self.inner.deliver_frame(session) {
            Ok(page) => {
                self.audit.record(AuditEvent::MediaFrameDelivered {
                    session_id: session.session_id(),
                    sensor: session.sensor(),
                    page_slot: page.slot().index(),
                });
                Ok(page)
            }
            Err(fault) => {
                self.audit.record(AuditEvent::MediaCaptureDenied {
                    sensor: session.sensor(),
                    app: session.app(),
                });
                Err(fault)
            }
        }
    }

    fn revoke_session(&mut self, session_id: u64) -> Result<SensorKind, MediaFault> {
        let sensor = self.inner.revoke_session(session_id)?;
        self.audit
            .record(AuditEvent::MediaSessionRevoked { session_id, sensor });
        Ok(sensor)
    }

    fn revoke_sensor(&mut self, sensor: SensorKind) -> usize {
        let count = self.inner.revoke_sensor(sensor);
        if count > 0 {
            self.audit
                .record(AuditEvent::MediaSensorSevered { sensor, count });
        }
        count
    }

    fn close_window(&mut self, window: WindowId) -> usize {
        let count = self.inner.close_window(window);
        if count > 0 {
            self.audit
                .record(AuditEvent::MediaWindowClosed { window, count });
        }
        count
    }

    fn indicator(&self) -> CaptureIndicator {
        self.inner.indicator()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::RingAuditLog;
    use crate::trusted_path::SecureAttentionKey;

    #[test]
    fn rejects_driver_with_network_or_storage_capabilities() {
        let leaky_mic = FakeSensorDriver::new(
            SensorKind::Microphone,
            DriverCapProfile::new(1, 1, 1, 1, 0),
            100,
        );
        let ok_cam = FakeSensorDriver::new(
            SensorKind::Camera,
            DriverCapProfile::isolated_hardware(1, 1, 1),
            200,
        );
        assert_eq!(
            MediaBroker::<_, _, 4>::new(1, leaky_mic, ok_cam).unwrap_err(),
            MediaFault::DriverNotIsolated {
                net_caps: 1,
                storage_caps: 0
            }
        );
    }

    #[test]
    fn media_broker_enforces_consent_indicator_zero_copy_and_instant_dma_cutoff() {
        let mic = NetworkBlindDriver::new(FakeSensorDriver::new(
            SensorKind::Microphone,
            DriverCapProfile::isolated_hardware(1, 1, 1),
            100,
        ));
        let cam = NetworkBlindDriver::new(FakeSensorDriver::new(
            SensorKind::Camera,
            DriverCapProfile::isolated_hardware(1, 1, 1),
            200,
        ));
        let broker: MediaBroker<_, _, 4> = MediaBroker::new(0xA0D1, mic, cam).unwrap();
        let mut gate =
            AuditedMediaGate::new(HardwareMuteSwitch::new(broker), RingAuditLog::<16>::new());

        let mut sak = SecureAttentionKey::new(0xA0D1);
        let app = AppId::new(11).unwrap();
        let win = WindowId::new(5).unwrap();
        let ch_mic = ChannelHandle::new(CapSlot::new(10));
        let ch_cam = ChannelHandle::new(CapSlot::new(11));

        assert!(!gate.indicator().mic_active());
        assert!(!gate.indicator().camera_active());

        // Open mic & camera sessions with Trusted Path consent.
        let mic_cap = gate
            .open_session(sak.press(), SensorKind::Microphone, app, win, ch_mic)
            .unwrap();
        let cam_cap = gate
            .open_session(sak.press(), SensorKind::Camera, app, win, ch_cam)
            .unwrap();
        assert!(gate.indicator().mic_active());
        assert!(gate.indicator().camera_active());
        assert_eq!(gate.indicator().active_sessions(), 2);

        // Zero-copy FrozenPage streaming works while authorized.
        let f1 = gate.deliver_frame(&mic_cap).unwrap();
        let f2 = gate.deliver_frame(&cam_cap).unwrap();
        assert_eq!(f1.slot().index(), 100);
        assert_eq!(f2.slot().index(), 200);

        // Hardware mute immediately severs mic session & powers down mic DMA.
        assert_eq!(gate.inner_mut().mute(SensorKind::Microphone), 1);
        assert!(!gate.indicator().mic_active());
        assert!(!gate.inner().inner().mic_driver().inner().is_dma_active());
        assert_eq!(
            gate.inner().inner().mic_driver().inner().power_off_count(),
            1
        );
        assert_eq!(
            gate.deliver_frame(&mic_cap),
            Err(MediaFault::HardwareMuted(SensorKind::Microphone))
        );

        // Even after unmuting, the old mic session stays permanently revoked (fresh consent required).
        gate.inner_mut().unmute(SensorKind::Microphone);
        assert_eq!(
            gate.deliver_frame(&mic_cap),
            Err(MediaFault::SessionRevoked(mic_cap.session_id()))
        );

        // Closing the window immediately severs camera session & powers down camera DMA.
        assert_eq!(gate.close_window(win), 1);
        assert!(!gate.indicator().camera_active());
        assert!(!gate.inner().inner().camera_driver().inner().is_dma_active());
        assert_eq!(
            gate.deliver_frame(&cam_cap),
            Err(MediaFault::SessionRevoked(cam_cap.session_id()))
        );
        assert!(gate.audit().total_recorded() >= 7);
    }
}
