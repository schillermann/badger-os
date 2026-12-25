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

pub mod apps;
pub mod focus;
pub mod gate;
pub mod intent;
pub mod library;
pub mod session;
pub mod settings;
#[cfg(test)]
mod tests;

use badger_compositor::Rect;

pub use apps::{
    AppSlot, AutoSavedHost, ChromedNoteHost, DesktopHostSlot, DesktopNoteArchive,
    DesktopStorageSlots, HostedApps, LocalAppHost, MountedDesktop, StoreBodySearch,
    NOTE_CATALOG_ROOT, NOTE_VERSION_ROOT,
};
pub use gate::{
    DesktopAccount, DesktopAuth, DesktopAuthority, GatedDesktop, ProvisionedAuthority, RealmGate,
};
pub use session::{DesktopOutcome, DesktopSession};
pub use settings::{KeyboardLayout, SettingsItem, SettingsState, SharedSettings};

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
