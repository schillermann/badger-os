//! # `badger-privacy`
//!
//! `sudo`-free multi-user session & privacy broker services for Badger OS, pure `#![no_std]`,
//! `#![forbid(unsafe_code)]`, and zero-heap in Elegant Objects style:
//! - **Multi-User Login & Trusted Path System Operator Console** ([`OperatorConsole`],
//!   [`SessionAuthority`], [`SecureAttentionKey`], [`TrustedPathSeal`], [`UserSession`],
//!   [`UserAdminCap`], [`AuditedConsole`], [`LockoutConsole`]).
//! - **Protected System Settings Service** ([`SettingsVault`], [`SettingsCatalog`],
//!   [`FrozenSettingsSnapshot`], [`SettingProposal`], [`AuditedSettings`],
//!   [`PolicyLockedSettings`]).
//! - **Gesture-Only Compositor Clipboard** ([`GestureClipboard`], [`ClipboardChannel`],
//!   [`CompositorInput`], [`HardwareGesture`], [`SameRealmClipboard`],
//!   [`SingleConsumeClipboard`], [`AuditedClipboard`]).
//! - **Media & Sensor Broker** ([`SessionMediaGate`], [`MediaGate`], [`Sensor`],
//!   [`NetworkBlindSensor`], [`HardwareMuteSwitch`], [`AuditedMediaGate`],
//!   [`CaptureIndicator`], [`MediaSessionCap`]).

#![no_std]
#![forbid(unsafe_code)]

pub mod audit;
pub mod clipboard;
pub mod media;
pub mod settings;
pub mod trusted_path;

pub use audit::{AuditEvent, AuditSink, RingAuditLog, DEFAULT_AUDIT_CAPACITY};
pub use badger_abi::{LanguageTag, LanguageTagFault};
pub use clipboard::{
    AuditedClipboard, ClipboardChannel, ClipboardDelivery, ClipboardFault, ClipboardReceipt,
    CompositorInput, GestureClipboard, GestureKind, HardwareGesture, SameRealmClipboard,
    SingleConsumeClipboard, WindowId,
};
pub use media::{
    AuditedMediaGate, CaptureIndicator, DriverCapProfile, FakeSensor, HardwareMuteSwitch,
    MediaFault, MediaGate, MediaSessionCap, NetworkBlindSensor, Sensor, SensorKind,
    SessionMediaGate, DEFAULT_MAX_MEDIA_SESSIONS,
};
pub use settings::{
    AuditedSettings, FrozenSettingsSnapshot, Locale, PolicyLockedSettings, ProposalId, SettingKey,
    SettingProposal, SettingValue, SettingsCatalog, SettingsFault, SettingsVault, Theme,
    TimeFormat, DEFAULT_MAX_PROPOSALS,
};
pub use trusted_path::{
    AuditedConsole, AuthFault, LocalShareGrant, LockoutConsole, OperatorConsole, OsUpdateState,
    PassphraseDigest, PersistedUserRecord, SecureAttentionKey, SessionAuthority, TrustedPathSeal,
    UserAdminCap, UserId, UserSession, DEFAULT_MAX_SHARES, DEFAULT_MAX_USERS,
};
