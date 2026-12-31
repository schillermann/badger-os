//! Hardware-blind `#![no_std]`, `#![forbid(unsafe_code)]` desktop orchestration service for
//! Badger OS (`services/desktop`, Plan 02).
//!
//! Unifies desktop focus state ([`DesktopFocus`]), Intent Search ([`DesktopSession`]),
//! ADR-002 versioned app hosting ([`HostedApps`], [`MountedDesktop`]), System Settings
//! ([`SettingsState`], [`KeyboardLayout`]), Content Library, and Trusted-Path sign-in/power
//! ([`GatedDesktop`], [`DesktopAuthority`]) so `adapter-aarch64`, `adapter-x86_64`, and
//! `adapter-linux-sim` execute the exact same tested desktop engine (`R10`, `R15`, `R16`).

#![no_std]
#![forbid(unsafe_code)]

pub mod accounts;
pub mod apps;
pub mod focus;
pub mod gate;
pub mod installer;
pub mod intent;
pub mod library;
pub mod operator;
pub mod session;
pub mod settings;
pub mod setup;
#[cfg(test)]
mod tests;

use badger_compositor::Rect;
pub use badger_privacy::UserSession;

pub use accounts::{
    AccountEntry, AccountFault, AccountName, AccountRegistry, AccountVault, EphemeralDemoSecret,
    LiveDemoProvision, ACCOUNTS_MAX_WIRE_BYTES, DEFAULT_REALM_QUOTA, DEVICE_ACCOUNTS_ROOT,
    LIVE_DEMO_OWNER_NAME, MAX_ACCOUNT_NAME_LEN, MAX_DESKTOP_ACCOUNTS, REALM_KDF_ROUNDS,
};
pub use apps::{
    AppSlot, AutoSavedHost, ChromedNoteHost, DesktopHostSlot, DesktopNoteArchive,
    DesktopStorageSlots, HostedApps, LocalAppHost, MountedDesktop, StoreBodySearch,
    BADGER_MAZE_DATA_ROOT, BOMBER_BADGER_DATA_ROOT, NOTE_CATALOG_ROOT, NOTE_VERSION_ROOT,
};
pub use gate::{
    DesktopAuth, DesktopAuthority, GatedDesktop, OperatorAuth, RealmGate, SessionAuth, WelcomeNote,
};
pub use installer::{InstallerOutcome, InstallerProbe, InstallerWizard};
pub use operator::OperatorNotice;
pub use session::{DesktopOutcome, DesktopSession};
pub use settings::{
    AudioControl, ChangedOnlySettingsStore, DevicePrefsStore, DisplayPreservingSettings,
    FakeSettingsStore, KeyboardLayout, MirroredSettingsStore, NullSettingsStore,
    RealmSettingsStore, SettingsItem, SettingsRecord, SettingsState, SettingsStore,
    SettingsStoreFault, SharedSettings, AUDIO_VOLUME_STEP, DEVICE_PREFS_ROOT,
    SETTINGS_FORMAT_VERSION, SETTINGS_MAGIC, SETTINGS_WIRE_BYTES, USER_SETTINGS_ROOT,
};
pub use setup::{FirstBootCredentials, FirstBootGate, FirstBootOutcome};

/// Immutable hardware-blind display dimensions in pixels (`width × height`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScreenSize {
    width: u32,
    height: u32,
}

impl ScreenSize {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// Horizontal resolution in pixels.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// Vertical resolution in pixels.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }

    /// Bounding [`Rect`] covering `(0, 0, width, height)`.
    #[must_use]
    pub const fn bounds(self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }
}
