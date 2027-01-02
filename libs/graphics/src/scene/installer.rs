//! Hardware-blind System Installer immutable scene model, localized strings, deterministic
//! layout geometry, and keyboard/pointer input controls (`R10`, `R14`).
//!
//! Models the 3-step Badger OS USB Installer & Updater flow with illegal states made
//! unrepresentable via [`InstallerView`]:
//! 1. **Language** ([`InstallerView::Language`]) — defaults to English (`EN`), decouples keyboard
//!    focus from active selection so `Tab` never clobbers English, and synchronizes the keyboard
//!    layout (`QWERTY` / `QWERTZ`) on selection.
//! 2. **Review** ([`InstallerView::Review`] / [`InstallerView::PreFlightError`]) — localized
//!    summary of Fresh Install (explicit data-loss warning) or non-destructive A/B Slot Update.
//! 3. **Install & Outcome** ([`InstallerView::Installing`], [`InstallerView::Complete`],
//!    [`InstallerView::WriteError`]) — non-interactive progress bar followed by localized
//!    completion or honest failure recovery.

use core::fmt::{self, Write};

use badger_abi::{DefaultLocalized, LanguageEntry, LanguageTag};

use crate::scene::{
    ClampedListNav, CyclicListNav, DesktopStrings, InputEvent, KeyCode, KeyHint, KeyStroke,
    NavDirection, PowerAction, PowerModalCopy, PowerModalGeometry, VerticalDirection, VerticalStep,
};
use crate::surface::Rect;
use crate::theme::DesktopTheme;

/// Maximum formatted bytes for a stack-allocated [`DiskSizeLabel`] (`"1024 GiB"`).
const DISK_SIZE_BUF_LEN: usize = 24;
/// Maximum UTF-8 bytes for a single-line technical diagnostic shown on installer error screens
/// (for COM1-less PCs such as the Asus Eee PC Seashell).
pub const INSTALLER_DETAIL_MAX_BYTES: usize = 64;

/// UTF-8-safe, zero-heap fixed-capacity text buffer advancing strictly on Unicode scalar (`char`)
/// boundaries so multi-byte characters (`Ä`/`Ö`/`Ü`/`ß`) can never be split mid-sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedText<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> FixedText<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    /// Borrowed valid UTF-8 slice written so far.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Default for FixedText<N> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<const N: usize> Write for FixedText<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            let mut enc = [0u8; 4];
            let encoded = ch.encode_utf8(&mut enc).as_bytes();
            if self.len.saturating_add(encoded.len()) > N {
                break;
            }
            self.buf[self.len..self.len + encoded.len()].copy_from_slice(encoded);
            self.len += encoded.len();
        }
        Ok(())
    }
}

/// Immutable single-line technical diagnostic detail displayed in muted typography on installer
/// error screens so users on COM1-less hardware (e.g. Asus Eee PC Seashell) can see hardware
/// fault snapshots without leaving the graphical wizard (`R14`, zero heap).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct InstallerDetail {
    text: FixedText<INSTALLER_DETAIL_MAX_BYTES>,
}

impl InstallerDetail {
    /// Code-free primary constructor from a pre-populated [`FixedText`].
    #[must_use]
    pub const fn new(text: FixedText<INSTALLER_DETAIL_MAX_BYTES>) -> Self {
        Self { text }
    }

    /// Empty diagnostic (renders no technical detail line).
    #[must_use]
    pub const fn empty() -> Self {
        Self::new(FixedText::empty())
    }

    /// Formats `args` into a UTF-8-safe single-line diagnostic (sanitizing control/newline chars).
    #[must_use]
    pub fn from_args(args: fmt::Arguments<'_>) -> Self {
        struct SingleLineWriter<'a>(&'a mut FixedText<INSTALLER_DETAIL_MAX_BYTES>);
        impl Write for SingleLineWriter<'_> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                for ch in s.chars() {
                    let clean = if ch == '\r' || ch == '\n' || ch == '\t' {
                        ' '
                    } else {
                        ch
                    };
                    let mut enc = [0u8; 4];
                    let _ = self.0.write_str(clean.encode_utf8(&mut enc));
                }
                Ok(())
            }
        }
        let mut text = FixedText::empty();
        let _ = write!(SingleLineWriter(&mut text), "{args}");
        Self::new(text)
    }

    /// Borrowed UTF-8 diagnostic line (empty when absent).
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.text.as_str()
    }

    /// Returns `true` when no technical detail line is present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.as_str().is_empty()
    }
}

/// Hardware-blind operation mode determined by inspecting the target internal disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallerMode {
    /// Fresh GPT A/B installation erasing existing contents on the target internal disk.
    FreshInstall,
    /// Non-destructive A/B update writing into `to_slot` while keeping `from_slot` and encrypted
    /// user storage completely intact.
    SlotUpdate {
        from_slot: &'static str,
        to_slot: &'static str,
    },
}

/// Visual role of one A/B system slot inside the Review step's disk partition bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SlotVisualRole {
    /// Fresh installation target slot receiving the initial OS image (Slot A).
    InstallTarget,
    /// Inactive reserve slot kept ready for future atomic A/B updates (Slot B).
    Standby,
    /// Previously active slot preserved intact as an automatic rollback safety net.
    UpdateKept,
    /// Inactive slot receiving the verified new OS image during an A/B update.
    UpdateTarget,
}

impl InstallerMode {
    /// Returns `true` when this operation performs a non-destructive A/B slot update.
    #[must_use]
    pub const fn is_update(self) -> bool {
        matches!(self, Self::SlotUpdate { .. })
    }

    /// Resolves the visual `(slot_a, slot_b)` roles for the Review step's A/B partition diagram.
    #[must_use]
    pub fn slot_roles(self) -> (SlotVisualRole, SlotVisualRole) {
        match self {
            Self::FreshInstall => (SlotVisualRole::InstallTarget, SlotVisualRole::Standby),
            Self::SlotUpdate { to_slot, .. } => {
                if matches!(to_slot.trim().as_bytes().last(), Some(b'A' | b'a')) {
                    (SlotVisualRole::UpdateTarget, SlotVisualRole::UpdateKept)
                } else {
                    (SlotVisualRole::UpdateKept, SlotVisualRole::UpdateTarget)
                }
            }
        }
    }
}

/// Immutable value object formatting a MiB capacity as a clean human-readable label (`GiB` when
/// `>= 1024 MiB`, otherwise `MiB`) with zero heap allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskSizeLabel {
    text: FixedText<DISK_SIZE_BUF_LEN>,
}

impl DiskSizeLabel {
    const fn new(text: FixedText<DISK_SIZE_BUF_LEN>) -> Self {
        Self { text }
    }

    /// Secondary constructor formatting `mib` into `"N GiB"` (whole GiB) or `"N MiB"`.
    #[must_use]
    pub fn from_mib(mib: u64) -> Self {
        let mut text = FixedText::empty();
        if mib >= 1024 {
            let _ = write!(text, "{} GiB", mib / 1024);
        } else {
            let _ = write!(text, "{mib} MiB");
        }
        Self::new(text)
    }

    /// Borrowed UTF-8 label slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.text.as_str()
    }
}

/// Immutable semantic version triple displayed on the installer Review step (`vMAJOR.MINOR.PATCH`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstallerVersion {
    major: u16,
    minor: u16,
    patch: u16,
}

impl InstallerVersion {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Major version component.
    #[must_use]
    pub const fn major(self) -> u16 {
        self.major
    }

    /// Minor version component.
    #[must_use]
    pub const fn minor(self) -> u16 {
        self.minor
    }

    /// Patch version component.
    #[must_use]
    pub const fn patch(self) -> u16 {
        self.patch
    }
}

impl fmt::Display for InstallerVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Immutable target summary presented on the Review & Installing steps (4 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallerTarget {
    version: InstallerVersion,
    disk_mib: u64,
    store_mib: u64,
    mode: InstallerMode,
}

impl InstallerTarget {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        version: InstallerVersion,
        disk_mib: u64,
        store_mib: u64,
        mode: InstallerMode,
    ) -> Self {
        Self {
            version,
            disk_mib,
            store_mib,
            mode,
        }
    }

    /// Semantic release version carried by the verified update package.
    #[must_use]
    pub const fn version(self) -> InstallerVersion {
        self.version
    }

    /// Total capacity of the target internal disk in MiB.
    #[must_use]
    pub const fn disk_mib(self) -> u64 {
        self.disk_mib
    }

    /// Capacity reserved for encrypted persistent user storage in MiB.
    #[must_use]
    pub const fn store_mib(self) -> u64 {
        self.store_mib
    }

    /// Fresh install vs. non-destructive A/B slot update mode.
    #[must_use]
    pub const fn mode(self) -> InstallerMode {
        self.mode
    }
}

/// Hardware-blind installation progress phase displayed during disk flashing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallerPhase {
    /// Writing Limine boot loader stage into Partition 1.
    PreparingBootloader,
    /// Streaming verified system slot image to the inactive partition.
    WritingSystem,
    /// Reading back written sectors and verifying SHA-256 integrity.
    VerifyingIntegrity,
    /// Atomically switching the active GPT boot slot.
    ActivatingSlot,
}

/// Immutable progress snapshot rendered on Step 3 (`percent` clamped to `0..=100`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstallerProgress {
    phase: InstallerPhase,
    percent: u8,
}

impl InstallerProgress {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(phase: InstallerPhase, percent: u8) -> Self {
        Self { phase, percent }
    }

    /// Active installation phase.
    #[must_use]
    pub const fn phase(self) -> InstallerPhase {
        self.phase
    }

    /// Clamped completion percentage (`0..=100`).
    #[must_use]
    pub const fn percent(self) -> u8 {
        if self.percent > 100 {
            100
        } else {
            self.percent
        }
    }
}

/// Typed human-facing installer problem mapped at the hardware boundary to calm localized copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallerIssue {
    /// USB update package was missing, corrupt, or failed SHA-256 verification.
    InvalidPackage,
    /// No supported internal SATA AHCI disk was detected.
    NoTargetDisk,
    /// Target internal disk is too small for the Badger OS GPT A/B layout.
    DiskTooSmall,
    /// Writing to the internal disk reported a hardware I/O error.
    WriteFailed,
    /// Post-write SHA-256 readback verification did not match the update package.
    VerifyFailed,
}

/// Canonical 3-step header indicator slots (`1` Language, `2` Review, `3` Install / Outcome).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallerStep {
    Language,
    Review,
    Install,
}

impl InstallerStep {
    /// Ordered step sequence painted in the installer header.
    pub const ALL: [Self; 3] = [Self::Language, Self::Review, Self::Install];

    /// Single-digit badge label (`"1"`, `"2"`, `"3"`).
    #[must_use]
    pub const fn digit(self) -> &'static str {
        match self {
            Self::Language => "1",
            Self::Review => "2",
            Self::Install => "3",
        }
    }
}

/// Visual state of one header step pill (`Pending`, `Active`, `Done`, `Failed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StepBadgeState {
    Pending,
    Active,
    Done,
    Failed,
}

/// Canonical installer language value object owning `EN`/`DE` normalization, toggle, badge code,
/// and [`LanguageTag`] projection in one place (zero scattered `matches_base` checks).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InstallerLanguage {
    /// English (US · QWERTY).
    #[default]
    English,
    /// Deutsch (DE · QWERTZ).
    German,
}

impl InstallerLanguage {
    /// Normalizes any OS [`LanguageTag`] into a supported [`InstallerLanguage`].
    #[must_use]
    pub fn from_tag(tag: LanguageTag) -> Self {
        if tag.matches_base(LanguageTag::DE) {
            Self::German
        } else {
            Self::English
        }
    }

    /// Canonical [`LanguageTag`] for this language.
    #[must_use]
    pub const fn tag(self) -> LanguageTag {
        match self {
            Self::English => LanguageTag::EN,
            Self::German => LanguageTag::DE,
        }
    }

    /// Short uppercase 2-letter Status Pill badge (`"EN"` or `"DE"`).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::English => "EN",
            Self::German => "DE",
        }
    }

    /// Toggles between [`Self::English`] and [`Self::German`].
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::English => Self::German,
            Self::German => Self::English,
        }
    }
}

/// Honest 3-variant Trusted-Path power action valid inside the standalone System Installer
/// (no user session exists, so `LogOut` is unrepresentable at compile time).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InstallerPowerAction {
    /// Reboot the machine cleanly via ACPI.
    #[default]
    Restart,
    /// Power off the machine cleanly via ACPI.
    ShutDown,
    /// Dismiss the Trusted-Path Power modal without changing machine state.
    Cancel,
}

impl InstallerPowerAction {
    /// Canonical vertical display order inside the installer's centered Power modal.
    pub const ALL: [Self; 3] = [Self::Restart, Self::ShutDown, Self::Cancel];
    /// Matching [`PowerAction`] slice shared with the desktop [`PowerModalCard`] renderer.
    pub const POWER_ACTIONS: [PowerAction; 3] = [
        PowerAction::Restart,
        PowerAction::ShutDown,
        PowerAction::Cancel,
    ];

    /// Zero-based vertical index inside [`Self::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Restart => 0,
            Self::ShutDown => 1,
            Self::Cancel => 2,
        }
    }

    /// Maps a 0-based vertical list index to its [`InstallerPowerAction`].
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Restart),
            1 => Some(Self::ShutDown),
            2 => Some(Self::Cancel),
            _ => None,
        }
    }

    /// Steps vertically with wrap-around across [`Self::ALL`].
    #[must_use]
    pub fn step(self, direction: VerticalDirection) -> Self {
        let nav = CyclicListNav::new(ClampedListNav::new());
        let next = nav
            .step(self.index(), direction, Self::ALL.len())
            .unwrap_or(self.index());
        Self::from_index(next).unwrap_or(self)
    }
}

/// Interactive trigger selectable horizontally (`A`/`D` or `ArrowLeft`/`ArrowRight` + `Enter`)
/// inside the installer's top-left Status Pill (restricted to installer-relevant actions).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InstallerPillAction {
    /// Toggle installer language & keyboard layout (`EN` <-> `DE`).
    Language,
    /// Open the centered Trusted-Path Power modal (`⏻`).
    #[default]
    Power,
}

impl InstallerPillAction {
    /// Canonical left-to-right selection order inside the installer Status Pill.
    pub const ALL: [Self; 2] = [Self::Language, Self::Power];

    /// Initial action highlighted upon entering the Status Pill via `Alt+S` (matches desktop
    /// `StatusPillAction::initial()`).
    #[must_use]
    pub const fn initial() -> Self {
        Self::Power
    }

    /// Steps horizontally between [`Self::Language`] and [`Self::Power`] with wrap-around.
    #[must_use]
    pub const fn step(self, _direction: NavDirection) -> Self {
        match self {
            Self::Language => Self::Power,
            Self::Power => Self::Language,
        }
    }
}

/// Top-level chrome overlay & focus region for the System Installer (zero boolean flags and zero
/// raw `usize` indices, making invalid modal selections unrepresentable at compile time).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InstallerChrome {
    /// Keyboard focus rests on the centered installer card.
    #[default]
    Card,
    /// Keyboard focus rests on the top-left Status Pill (`Alt+S`), highlighting `action`.
    StatusPill(InstallerPillAction),
    /// Centered, focus-locked Trusted-Path Power modal is open on `selected`.
    PowerModal(InstallerPowerAction),
}

impl InstallerChrome {
    /// Enters the top-left Status Pill with its default trigger (`Power`) highlighted.
    #[must_use]
    pub const fn focus_status_pill() -> Self {
        Self::StatusPill(InstallerPillAction::initial())
    }

    /// Opens the centered Trusted-Path Power modal with the first entry (`Restart`) highlighted.
    #[must_use]
    pub const fn open_power_modal() -> Self {
        Self::PowerModal(InstallerPowerAction::Restart)
    }

    /// Returns `true` when focus rests on the centered installer card.
    #[must_use]
    pub const fn is_card(self) -> bool {
        matches!(self, Self::Card)
    }

    /// Returns `true` when the top-left Status Pill holds keyboard focus (`Alt+S`).
    #[must_use]
    pub const fn is_status_pill(self) -> bool {
        matches!(self, Self::StatusPill(_))
    }

    /// Returns the highlighted [`InstallerPillAction`] when the Status Pill holds focus.
    #[must_use]
    pub const fn pill_action(self) -> Option<InstallerPillAction> {
        match self {
            Self::StatusPill(action) => Some(action),
            Self::Card | Self::PowerModal(_) => None,
        }
    }

    /// Returns `true` while the centered Trusted-Path Power modal holds exclusive focus.
    #[must_use]
    pub const fn is_power_modal(self) -> bool {
        matches!(self, Self::PowerModal(_))
    }

    /// Highlighted [`InstallerPowerAction`] while the centered Power modal is open.
    #[must_use]
    pub const fn selected_power_action(self) -> Option<InstallerPowerAction> {
        match self {
            Self::PowerModal(action) => Some(action),
            Self::Card | Self::StatusPill(_) => None,
        }
    }

    /// Steps horizontally inside the Status Pill when focused.
    #[must_use]
    pub const fn step_pill(self, direction: NavDirection) -> Self {
        match self {
            Self::StatusPill(action) => Self::StatusPill(action.step(direction)),
            other => other,
        }
    }

    /// Steps vertically with wrap-around inside the centered Power modal when open.
    #[must_use]
    pub fn step_power_modal(self, direction: VerticalDirection) -> Self {
        match self {
            Self::PowerModal(action) => Self::PowerModal(action.step(direction)),
            other => other,
        }
    }
}

/// Keyboard focus targets inside the Step 1 (Language Selection) card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LanguageFocus {
    /// English (US · QWERTY) option card.
    #[default]
    English,
    /// Deutsch (DE · QWERTZ) option card.
    German,
    /// Primary `Continue` action button.
    Continue,
}

impl LanguageFocus {
    /// Advances focus cyclically across Step 1 card controls without altering active selection.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::English => Self::German,
            Self::German => Self::Continue,
            Self::Continue => Self::English,
        }
    }

    /// Steps focus vertically across Step 1 card controls.
    #[must_use]
    pub const fn step(self, dir: VerticalDirection) -> Self {
        match (self, dir) {
            (Self::English, VerticalDirection::Down) => Self::German,
            (Self::German, VerticalDirection::Down) => Self::Continue,
            (Self::Continue, VerticalDirection::Down) => Self::English,
            (Self::English, VerticalDirection::Up) => Self::Continue,
            (Self::German, VerticalDirection::Up) => Self::English,
            (Self::Continue, VerticalDirection::Up) => Self::German,
        }
    }

    /// Language associated with this focus target when it rests on a radio option card.
    #[must_use]
    pub const fn option_language(self) -> Option<LanguageTag> {
        match self {
            Self::English => Some(LanguageTag::EN),
            Self::German => Some(LanguageTag::DE),
            Self::Continue => None,
        }
    }

    /// Focus target corresponding to the currently selected language.
    #[must_use]
    pub const fn for_installer_language(lang: InstallerLanguage) -> Self {
        match lang {
            InstallerLanguage::English => Self::English,
            InstallerLanguage::German => Self::German,
        }
    }

    /// Focus target corresponding to the currently selected [`LanguageTag`].
    #[must_use]
    pub fn for_language(lang: LanguageTag) -> Self {
        Self::for_installer_language(InstallerLanguage::from_tag(lang))
    }
}

/// Keyboard focus targets inside the Step 2 (Review & Confirm) card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReviewFocus {
    /// Primary `Install Now` / `Update Now` button.
    #[default]
    Confirm,
    /// Secondary `Back` button returning to Language Selection.
    Back,
}

impl ReviewFocus {
    /// Advances focus cyclically across Step 2 card controls.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Confirm => Self::Back,
            Self::Back => Self::Confirm,
        }
    }

    /// Toggles focus between card buttons.
    #[must_use]
    pub const fn step(self) -> Self {
        self.next()
    }
}

/// Keyboard focus targets inside the Step 2 Pre-Flight Error card (all three actions visible).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PreFlightErrorFocus {
    /// `Back` button returning to Language Selection.
    Back,
    /// `Shut Down` button powering off immediately via ACPI.
    ShutDown,
    /// Primary `Restart` button rebooting immediately via ACPI.
    #[default]
    Restart,
}

impl PreFlightErrorFocus {
    /// Advances focus left-to-right across all Pre-Flight Error card buttons (`Back -> ShutDown -> Restart`).
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Back => Self::ShutDown,
            Self::ShutDown => Self::Restart,
            Self::Restart => Self::Back,
        }
    }

    /// Steps focus across the three card action buttons.
    #[must_use]
    pub const fn step(self, dir: VerticalDirection) -> Self {
        match (self, dir) {
            (Self::Back, VerticalDirection::Down) => Self::ShutDown,
            (Self::ShutDown, VerticalDirection::Down) => Self::Restart,
            (Self::Restart, VerticalDirection::Down) => Self::Back,
            (Self::Back, VerticalDirection::Up) => Self::Restart,
            (Self::ShutDown, VerticalDirection::Up) => Self::Back,
            (Self::Restart, VerticalDirection::Up) => Self::ShutDown,
        }
    }
}

/// Keyboard focus targets inside Step 3 completion or post-write failure (`Restart` / `Shut Down`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OutcomeFocus {
    /// Primary `Restart` button.
    #[default]
    Restart,
    /// Secondary `Shut Down` button.
    ShutDown,
}

impl OutcomeFocus {
    /// Advances focus cyclically across Step 3 outcome card controls.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Restart => Self::ShutDown,
            Self::ShutDown => Self::Restart,
        }
    }

    /// Toggles focus between `Restart` and `Shut Down`.
    #[must_use]
    pub const fn step(self) -> Self {
        self.next()
    }
}

/// Honest algebraic view state for the 3-step installer wizard (zero boolean flags, making
/// cross-step invalid focus, progress, or error combinations unrepresentable at compile time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallerView {
    /// Step 1: Choose installer language and active keyboard layout.
    Language {
        selected: LanguageTag,
        focus: LanguageFocus,
    },
    /// Step 2: Review target disk, version, and Fresh Install / Update impact before confirming.
    Review {
        target: InstallerTarget,
        focus: ReviewFocus,
    },
    /// Step 2 (Error): Pre-flight package/disk issue before any sector was written.
    PreFlightError {
        issue: InstallerIssue,
        detail: InstallerDetail,
        focus: PreFlightErrorFocus,
    },
    /// Step 3: Non-interactive disk write & SHA-256 verification progress.
    Installing {
        target: InstallerTarget,
        progress: InstallerProgress,
    },
    /// Step 3 (Success): Verified install/update completed cleanly.
    Complete {
        active_slot: &'static str,
        mode: InstallerMode,
        focus: OutcomeFocus,
    },
    /// Step 3 (Failure): Disk write or SHA-256 readback verification failed.
    WriteError {
        issue: InstallerIssue,
        mode: InstallerMode,
        detail: InstallerDetail,
        focus: OutcomeFocus,
    },
}

impl InstallerView {
    /// Visual state of header pill `step` for this view (`Tell, don't ask`).
    #[must_use]
    pub const fn step_state(self, step: InstallerStep) -> StepBadgeState {
        match (self, step) {
            (Self::Language { .. }, InstallerStep::Language) => StepBadgeState::Active,
            (Self::Language { .. }, _) => StepBadgeState::Pending,
            (Self::Review { .. }, InstallerStep::Language) => StepBadgeState::Done,
            (Self::Review { .. }, InstallerStep::Review) => StepBadgeState::Active,
            (Self::Review { .. }, InstallerStep::Install) => StepBadgeState::Pending,
            (Self::PreFlightError { .. }, InstallerStep::Language) => StepBadgeState::Done,
            (Self::PreFlightError { .. }, InstallerStep::Review) => StepBadgeState::Failed,
            (Self::PreFlightError { .. }, InstallerStep::Install) => StepBadgeState::Pending,
            (Self::Installing { .. }, InstallerStep::Install) => StepBadgeState::Active,
            (Self::Installing { .. }, _) => StepBadgeState::Done,
            (Self::Complete { .. }, _) => StepBadgeState::Done,
            (Self::WriteError { .. }, InstallerStep::Install) => StepBadgeState::Failed,
            (Self::WriteError { .. }, _) => StepBadgeState::Done,
        }
    }

    /// Returns `true` while disk writes are actively in flight and interactive power actions
    /// must remain locked out.
    #[must_use]
    pub const fn is_busy(self) -> bool {
        matches!(self, Self::Installing { .. })
    }

    /// Returns a copy advancing focus cyclically (`Tab`) without altering active selection.
    #[must_use]
    pub const fn cycle_focus(self) -> Self {
        match self {
            Self::Language { selected, focus } => Self::Language {
                selected,
                focus: focus.next(),
            },
            Self::Review { target, focus } => Self::Review {
                target,
                focus: focus.next(),
            },
            Self::PreFlightError {
                issue,
                detail,
                focus,
            } => Self::PreFlightError {
                issue,
                detail,
                focus: focus.next(),
            },
            Self::Complete {
                active_slot,
                mode,
                focus,
            } => Self::Complete {
                active_slot,
                mode,
                focus: focus.next(),
            },
            Self::WriteError {
                issue,
                mode,
                detail,
                focus,
            } => Self::WriteError {
                issue,
                mode,
                detail,
                focus: focus.next(),
            },
            Self::Installing { .. } => self,
        }
    }

    /// Returns a copy stepping focus across card controls (`Arrow` / `W` / `S`) without
    /// clobbering active selection.
    #[must_use]
    pub const fn step_focus(self, dir: VerticalDirection) -> Self {
        match self {
            Self::Language { selected, focus } => Self::Language {
                selected,
                focus: focus.step(dir),
            },
            Self::Review { target, focus } => Self::Review {
                target,
                focus: focus.step(),
            },
            Self::PreFlightError {
                issue,
                detail,
                focus,
            } => Self::PreFlightError {
                issue,
                detail,
                focus: focus.step(dir),
            },
            Self::Complete {
                active_slot,
                mode,
                focus,
            } => Self::Complete {
                active_slot,
                mode,
                focus: focus.step(),
            },
            Self::WriteError {
                issue,
                mode,
                detail,
                focus,
            } => Self::WriteError {
                issue,
                mode,
                detail,
                focus: focus.step(),
            },
            Self::Installing { .. } => self,
        }
    }

    /// Synchronizes the Step 1 selected language badge when toggled from the top-left Status Pill.
    #[must_use]
    pub const fn with_language_selection(self, selected: LanguageTag) -> Self {
        match self {
            Self::Language { focus, .. } => Self::Language { selected, focus },
            other => other,
        }
    }
}

/// Cohesive 2-field banner copy (`title` + `detail`) rendered inside callout boxes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BannerCopy {
    title: &'static str,
    detail: &'static str,
}

impl BannerCopy {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(title: &'static str, detail: &'static str) -> Self {
        Self { title, detail }
    }

    /// Callout heading line.
    #[must_use]
    pub const fn title(self) -> &'static str {
        self.title
    }

    /// Supporting explanation line.
    #[must_use]
    pub const fn detail(self) -> &'static str {
        self.detail
    }
}

/// Cohesive 2-field language option label (`title` + keyboard layout `detail`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageOptionCopy {
    title: &'static str,
    detail: &'static str,
}

impl LanguageOptionCopy {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(title: &'static str, detail: &'static str) -> Self {
        Self { title, detail }
    }

    /// Option card title (e.g. `"English (US)"`).
    #[must_use]
    pub const fn title(self) -> &'static str {
        self.title
    }

    /// Keyboard layout subtitle (e.g. `"QWERTY keyboard layout"`).
    #[must_use]
    pub const fn detail(self) -> &'static str {
        self.detail
    }
}

/// Cohesive 5-field copy bundle for Step 1 (Header subtitle & Language Selection).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageStepCopy {
    subtitle: &'static str,
    heading: &'static str,
    prompt: &'static str,
    layout_note: &'static str,
    continue_btn: &'static str,
}

impl LanguageStepCopy {
    const fn new(
        subtitle: &'static str,
        heading: &'static str,
        prompt: &'static str,
        layout_note: &'static str,
        continue_btn: &'static str,
    ) -> Self {
        Self {
            subtitle,
            heading,
            prompt,
            layout_note,
            continue_btn,
        }
    }

    /// Header subtitle (`"SYSTEM INSTALLER"` / `"SYSTEM-INSTALLER"`).
    #[must_use]
    pub const fn subtitle(self) -> &'static str {
        self.subtitle
    }

    /// Step 1 primary heading.
    #[must_use]
    pub const fn heading(self) -> &'static str {
        self.heading
    }

    /// Step 1 prompt line.
    #[must_use]
    pub const fn prompt(self) -> &'static str {
        self.prompt
    }

    /// Active keyboard layout summary line.
    #[must_use]
    pub const fn layout_note(self) -> &'static str {
        self.layout_note
    }

    /// Primary `Continue` button label.
    #[must_use]
    pub const fn continue_btn(self) -> &'static str {
        self.continue_btn
    }
}

/// Cohesive 5-field metadata prefix labels for the Review step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReviewFieldLabels {
    version: &'static str,
    target: &'static str,
    disk_name: &'static str,
    storage: &'static str,
    slots: &'static str,
}

impl ReviewFieldLabels {
    const fn new(
        version: &'static str,
        target: &'static str,
        disk_name: &'static str,
        storage: &'static str,
        slots: &'static str,
    ) -> Self {
        Self {
            version,
            target,
            disk_name,
            storage,
            slots,
        }
    }

    /// `"VERSION: "` label prefix.
    #[must_use]
    pub const fn version(self) -> &'static str {
        self.version
    }

    /// `"TARGET: "` / `"ZIEL: "` label prefix.
    #[must_use]
    pub const fn target(self) -> &'static str {
        self.target
    }

    /// Human-readable internal disk name.
    #[must_use]
    pub const fn disk_name(self) -> &'static str {
        self.disk_name
    }

    /// `"STORAGE: "` / `"SPEICHER: "` label prefix.
    #[must_use]
    pub const fn storage(self) -> &'static str {
        self.storage
    }

    /// `"SLOTS: "` label prefix.
    #[must_use]
    pub const fn slots(self) -> &'static str {
        self.slots
    }
}

/// Resolved, mode-specific Review step presentation (5 cohesive fields — zero `if is_update`
/// branching left in rendering layers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReviewPresentation {
    heading: &'static str,
    confirm_btn: &'static str,
    back_btn: &'static str,
    banner: BannerCopy,
    fields: ReviewFieldLabels,
}

impl ReviewPresentation {
    const fn new(
        heading: &'static str,
        confirm_btn: &'static str,
        back_btn: &'static str,
        banner: BannerCopy,
        fields: ReviewFieldLabels,
    ) -> Self {
        Self {
            heading,
            confirm_btn,
            back_btn,
            banner,
            fields,
        }
    }

    /// Mode-resolved Review heading (`FRESH INSTALLATION` or `SYSTEM UPDATE (A/B)`).
    #[must_use]
    pub const fn heading(self) -> &'static str {
        self.heading
    }

    /// Mode-resolved primary confirm button label (`INSTALL NOW` or `UPDATE NOW`).
    #[must_use]
    pub const fn confirm_btn(self) -> &'static str {
        self.confirm_btn
    }

    /// Secondary `Back` button label.
    #[must_use]
    pub const fn back_btn(self) -> &'static str {
        self.back_btn
    }

    /// Mode-resolved impact banner (warning on Fresh Install, safe reassurance on Update).
    #[must_use]
    pub const fn banner(self) -> BannerCopy {
        self.banner
    }

    /// Metadata row label prefixes.
    #[must_use]
    pub const fn fields(self) -> ReviewFieldLabels {
        self.fields
    }
}

/// Cohesive 3-field action button labels for completion and error screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutcomeActions {
    restart: &'static str,
    shutdown: &'static str,
    back: &'static str,
}

impl OutcomeActions {
    const fn new(restart: &'static str, shutdown: &'static str, back: &'static str) -> Self {
        Self {
            restart,
            shutdown,
            back,
        }
    }

    /// Primary `Restart` button label.
    #[must_use]
    pub const fn restart(self) -> &'static str {
        self.restart
    }

    /// `Shut Down` button label.
    #[must_use]
    pub const fn shutdown(self) -> &'static str {
        self.shutdown
    }

    /// `Back` button label.
    #[must_use]
    pub const fn back(self) -> &'static str {
        self.back
    }
}

/// Localized segment labels for the Review step's visual A/B disk partition bar (5 fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartitionBarCopy {
    slot_install: &'static str,
    slot_standby: &'static str,
    slot_update_kept: &'static str,
    slot_update_new: &'static str,
    data_label: &'static str,
}

impl PartitionBarCopy {
    const fn new(
        slot_install: &'static str,
        slot_standby: &'static str,
        slot_update_kept: &'static str,
        slot_update_new: &'static str,
        data_label: &'static str,
    ) -> Self {
        Self {
            slot_install,
            slot_standby,
            slot_update_kept,
            slot_update_new,
            data_label,
        }
    }

    /// Resolves the concise localized role tag (`OS`, `STANDBY`/`RESERVE`, `SAFE`/`SICHER`,
    /// `NEW`/`NEU`) for `role`.
    #[must_use]
    pub const fn role_tag(self, role: SlotVisualRole) -> &'static str {
        match role {
            SlotVisualRole::InstallTarget => self.slot_install,
            SlotVisualRole::Standby => self.slot_standby,
            SlotVisualRole::UpdateKept => self.slot_update_kept,
            SlotVisualRole::UpdateTarget => self.slot_update_new,
        }
    }

    /// Localized label for the encrypted user storage partition (`Data` / `Daten`).
    #[must_use]
    pub const fn data_label(self) -> &'static str {
        self.data_label
    }
}

/// Localized single-line legend explaining the A/B partition layout beneath the disk bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PartitionLegendCopy {
    fresh: &'static str,
    update: &'static str,
}

impl PartitionLegendCopy {
    const fn new(fresh: &'static str, update: &'static str) -> Self {
        Self { fresh, update }
    }

    const fn for_mode(self, mode: InstallerMode) -> &'static str {
        match mode {
            InstallerMode::FreshInstall => self.fresh,
            InstallerMode::SlotUpdate { .. } => self.update,
        }
    }
}

/// Internal encapsulated locale table resolved once at the OS language boundary (`<= 5` fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReviewTable {
    fresh: ReviewPresentation,
    update: ReviewPresentation,
    fresh_storage_summary: &'static str,
    partition_bar: PartitionBarCopy,
    partition_legend: PartitionLegendCopy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProgressTable {
    installing_heading: &'static str,
    updating_heading: &'static str,
    phases: [&'static str; 4],
    do_not_power_off: &'static str,
}

/// Honest algebraic footer content rendered along the bottom of the installer card:
/// either interactive shortcut hints (keys painted in accent blue like the desktop command bar),
/// a non-interactive busy notice while writing sectors to disk, or hidden behind an exclusive modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallerFooter {
    /// Structured `(key, action)` pairs painted with accent-blue keys and neutral action labels.
    Hints(&'static [KeyHint]),
    /// Plain muted status notice shown while disk flashing is actively running.
    Notice(&'static str),
    /// Footer suppressed while the focus-locked Trusted-Path Power modal is open.
    Hidden,
}

/// Named footer copy table replacing magic array indices (`card`, `status_pill`, `busy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InstallerFooters {
    card: &'static [KeyHint],
    status_pill: &'static [KeyHint],
    busy: &'static str,
}

impl InstallerFooters {
    const fn new(
        card: &'static [KeyHint],
        status_pill: &'static [KeyHint],
        busy: &'static str,
    ) -> Self {
        Self {
            card,
            status_pill,
            busy,
        }
    }

    const fn resolve(self, view: InstallerView, chrome: InstallerChrome) -> InstallerFooter {
        if view.is_busy() {
            InstallerFooter::Notice(self.busy)
        } else {
            match chrome {
                InstallerChrome::Card => InstallerFooter::Hints(self.card),
                InstallerChrome::StatusPill(_) => InstallerFooter::Hints(self.status_pill),
                InstallerChrome::PowerModal(_) => InstallerFooter::Hidden,
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OutcomeTable {
    install_done: BannerCopy,
    update_done: BannerCopy,
    active_slot_prefix: &'static str,
    actions: OutcomeActions,
    footers: InstallerFooters,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ErrorTable {
    preflight_title: &'static str,
    write_failed_title: &'static str,
    update_slot_safe: &'static str,
    fresh_retry_hint: &'static str,
    issues: [&'static str; 5],
}

/// Immutable localized installer copy bundle resolved once at the OS language boundary so
/// [`crate::InstallerCompositor`] stays 100% language-agnostic (strictly 5 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallerStrings {
    language: LanguageStepCopy,
    review: ReviewTable,
    progress: ProgressTable,
    outcome: OutcomeTable,
    errors: ErrorTable,
}

impl InstallerStrings {
    /// Fixed language option cards shown identically in Step 1 regardless of active locale.
    pub const ENGLISH_OPTION: LanguageOptionCopy =
        LanguageOptionCopy::new("English (US)", "QWERTY keyboard layout");
    pub const GERMAN_OPTION: LanguageOptionCopy =
        LanguageOptionCopy::new("Deutsch (DE)", "QWERTZ-Tastaturlayout");

    const EN_FIELDS: ReviewFieldLabels = ReviewFieldLabels::new(
        "VERSION: ",
        "TARGET:  ",
        "Internal SATA Disk",
        "STORAGE: ",
        "SLOTS:   ",
    );

    const DE_FIELDS: ReviewFieldLabels = ReviewFieldLabels::new(
        "VERSION:  ",
        "ZIEL:     ",
        "Interne SATA-Platte",
        "SPEICHER: ",
        "SLOTS:    ",
    );

    const EN_CARD_HINTS: [KeyHint; 4] = [
        KeyHint::new("ARROWS/TAB", "MOVE"),
        KeyHint::new("ENTER", "OK"),
        KeyHint::new("ALT+S", "STATUS"),
        KeyHint::new("ALT+P", "POWER"),
    ];
    const EN_STATUS_HINTS: [KeyHint; 5] = [
        KeyHint::new("A/D/TAB", "PICK"),
        KeyHint::new("ENTER", "OPEN"),
        KeyHint::new("L", "LANG"),
        KeyHint::new("H", "THEME"),
        KeyHint::new("ESC", "BACK"),
    ];
    const DE_CARD_HINTS: [KeyHint; 4] = [
        KeyHint::new("PFEILE/TAB", "FOKUS"),
        KeyHint::new("ENTER", "OK"),
        KeyHint::new("ALT+S", "STATUS"),
        KeyHint::new("ALT+P", "ENERGIE"),
    ];
    const DE_STATUS_HINTS: [KeyHint; 5] = [
        KeyHint::new("A/D/TAB", "WÄHLEN"),
        KeyHint::new("ENTER", "ÖFFNEN"),
        KeyHint::new("L", "SPRACHE"),
        KeyHint::new("H", "DESIGN"),
        KeyHint::new("ESC", "ZURÜCK"),
    ];

    const EN: Self = Self {
        language: LanguageStepCopy::new(
            "SYSTEM INSTALLER",
            "CHOOSE YOUR LANGUAGE",
            "Select language and keyboard layout for installation.",
            "Active keyboard layout: English (US - QWERTY)",
            "CONTINUE",
        ),
        review: ReviewTable {
            fresh: ReviewPresentation::new(
                "FRESH INSTALLATION",
                "INSTALL NOW",
                "BACK",
                BannerCopy::new(
                    "ALL EXISTING DATA WILL BE ERASED",
                    "The internal SATA disk will be formatted for Badger OS.",
                ),
                Self::EN_FIELDS,
            ),
            update: ReviewPresentation::new(
                "SYSTEM UPDATE (A/B)",
                "UPDATE NOW",
                "BACK",
                BannerCopy::new(
                    "PERSONAL DATA REMAINS INTACT",
                    "Encrypted user storage and previous slot stay untouched.",
                ),
                Self::EN_FIELDS,
            ),
            fresh_storage_summary: "System A/B + Encrypted User Data",
            partition_bar: PartitionBarCopy::new("OS", "STANDBY", "SAFE", "NEW", "Data"),
            partition_legend: PartitionLegendCopy::new(
                "A: active OS | B: standby for safe updates | Data: encrypted",
                "Previous slot stays bootable | Encrypted data stays untouched",
            ),
        },
        progress: ProgressTable {
            installing_heading: "INSTALLING BADGER OS",
            updating_heading: "UPDATING BADGER OS",
            phases: [
                "Preparing boot loader...",
                "Writing system image to internal disk...",
                "Verifying integrity (SHA-256)...",
                "Activating new boot slot...",
            ],
            do_not_power_off: "Please do not turn off your computer.",
        },
        outcome: OutcomeTable {
            install_done: BannerCopy::new(
                "INSTALLATION COMPLETE",
                "Please remove the USB stick before restarting.",
            ),
            update_done: BannerCopy::new(
                "UPDATE COMPLETE",
                "Please remove the USB stick before restarting.",
            ),
            active_slot_prefix: "Active boot slot: ",
            actions: OutcomeActions::new("RESTART", "SHUT DOWN", "BACK"),
            footers: InstallerFooters::new(
                &Self::EN_CARD_HINTS,
                &Self::EN_STATUS_HINTS,
                "INSTALLING - DO NOT REMOVE USB STICK OR POWER OFF",
            ),
        },
        errors: ErrorTable {
            preflight_title: "INSTALLATION CANNOT CONTINUE",
            write_failed_title: "INSTALLATION FAILED",
            update_slot_safe: "Previous active boot slot was left unchanged.",
            fresh_retry_hint: "Restart from the USB stick to retry installation.",
            issues: [
                "The installation package on the USB stick is invalid.",
                "No internal SATA disk was detected on this machine.",
                "The internal SATA disk is too small for Badger OS.",
                "Writing to the internal SATA disk failed.",
                "SHA-256 integrity check failed after writing.",
            ],
        },
    };

    const DE: Self = Self {
        language: LanguageStepCopy::new(
            "SYSTEM-INSTALLER",
            "SPRACHE WÄHLEN",
            "Sprache und Tastaturlayout für die Installation wählen.",
            "Aktives Tastaturlayout: Deutsch (DE - QWERTZ)",
            "WEITER",
        ),
        review: ReviewTable {
            fresh: ReviewPresentation::new(
                "ERSTINSTALLATION",
                "JETZT INSTALLIEREN",
                "ZURÜCK",
                BannerCopy::new(
                    "ALLE BESTEHENDEN DATEN WERDEN GELÖSCHT",
                    "Die interne SATA-Platte wird für Badger OS formatiert.",
                ),
                Self::DE_FIELDS,
            ),
            update: ReviewPresentation::new(
                "SYSTEM-UPDATE (A/B)",
                "JETZT AKTUALISIEREN",
                "ZURÜCK",
                BannerCopy::new(
                    "PERSÖNLICHE DATEN BLEIBEN ERHALTEN",
                    "Nutzerdaten und bisheriger Slot bleiben unverändert.",
                ),
                Self::DE_FIELDS,
            ),
            fresh_storage_summary: "System A/B + Verschlüsselte Daten",
            partition_bar: PartitionBarCopy::new("OS", "RESERVE", "SICHER", "NEU", "Daten"),
            partition_legend: PartitionLegendCopy::new(
                "A: aktives OS | B: Reserve für Updates | Daten: verschlüsselt",
                "Alter Slot bleibt bootbar | Verschlüsselte Daten unverändert",
            ),
        },
        progress: ProgressTable {
            installing_heading: "BADGER OS WIRD INSTALLIERT",
            updating_heading: "BADGER OS WIRD AKTUALISIERT",
            phases: [
                "Bootloader wird vorbereitet...",
                "Systemabbild wird auf interne Platte geschrieben...",
                "Integrität wird geprüft (SHA-256)...",
                "Neuer Boot-Slot wird aktiviert...",
            ],
            do_not_power_off: "Computer jetzt bitte nicht ausschalten.",
        },
        outcome: OutcomeTable {
            install_done: BannerCopy::new(
                "INSTALLATION ABGESCHLOSSEN",
                "Bitte USB-Stick vor dem Neustart entfernen.",
            ),
            update_done: BannerCopy::new(
                "UPDATE ABGESCHLOSSEN",
                "Bitte USB-Stick vor dem Neustart entfernen.",
            ),
            active_slot_prefix: "Aktiver Boot-Slot: ",
            actions: OutcomeActions::new("NEU STARTEN", "AUSSCHALTEN", "ZURÜCK"),
            footers: InstallerFooters::new(
                &Self::DE_CARD_HINTS,
                &Self::DE_STATUS_HINTS,
                "INSTALLATION LÄUFT - USB-STICK NICHT ENTFERNEN",
            ),
        },
        errors: ErrorTable {
            preflight_title: "INSTALLATION NICHT MÖGLICH",
            write_failed_title: "INSTALLATION FEHLGESCHLAGEN",
            update_slot_safe: "Der bisherige aktive Boot-Slot blieb unverändert.",
            fresh_retry_hint: "Bitte vom USB-Stick neu starten, um es erneut zu versuchen.",
            issues: [
                "Das Installationspaket auf dem USB-Stick ist ungültig.",
                "Keine interne SATA-Platte gefunden.",
                "Die interne SATA-Platte ist zu klein für Badger OS.",
                "Schreiben auf die interne SATA-Platte fehlgeschlagen.",
                "SHA-256-Prüfung nach dem Schreiben fehlgeschlagen.",
            ],
        },
    };

    /// Resolves installer strings for `language` (defaults to English for unknown tags).
    #[must_use]
    pub fn for_language(language: LanguageTag) -> Self {
        DefaultLocalized::new(LanguageEntry::new(LanguageTag::DE, Self::DE), Self::EN)
            .resolve(language)
    }

    /// Resolves compact localized copy for the shared centered Trusted-Path Power modal.
    #[must_use]
    pub fn power_modal_copy_for(language: LanguageTag) -> PowerModalCopy {
        let title = match InstallerLanguage::from_tag(language) {
            InstallerLanguage::English => "POWER",
            InstallerLanguage::German => "ENERGIE",
        };
        DesktopStrings::for_language(language)
            .power_modal_copy()
            .with_title(title)
    }

    /// Step 1 header & language copy.
    #[must_use]
    pub const fn language(&self) -> LanguageStepCopy {
        self.language
    }

    /// Mode-resolved Review step copy (`Tell, don't ask`).
    #[must_use]
    pub const fn review_for(&self, mode: InstallerMode) -> ReviewPresentation {
        match mode {
            InstallerMode::FreshInstall => self.review.fresh,
            InstallerMode::SlotUpdate { .. } => self.review.update,
        }
    }

    /// Storage summary phrase shown on Fresh Install review rows.
    #[must_use]
    pub const fn fresh_storage_summary(&self) -> &'static str {
        self.review.fresh_storage_summary
    }

    /// Localized segment labels for the Review step's visual A/B disk partition bar.
    #[must_use]
    pub const fn partition_bar(&self) -> PartitionBarCopy {
        self.review.partition_bar
    }

    /// Mode-resolved single-line legend explaining the A/B partition layout beneath the disk bar.
    #[must_use]
    pub const fn partition_legend(&self, mode: InstallerMode) -> &'static str {
        self.review.partition_legend.for_mode(mode)
    }

    /// Mode-resolved Step 3 progress heading.
    #[must_use]
    pub const fn progress_heading(&self, mode: InstallerMode) -> &'static str {
        match mode {
            InstallerMode::FreshInstall => self.progress.installing_heading,
            InstallerMode::SlotUpdate { .. } => self.progress.updating_heading,
        }
    }

    /// Localized label for active [`InstallerPhase`].
    #[must_use]
    pub const fn phase_label(&self, phase: InstallerPhase) -> &'static str {
        match phase {
            InstallerPhase::PreparingBootloader => self.progress.phases[0],
            InstallerPhase::WritingSystem => self.progress.phases[1],
            InstallerPhase::VerifyingIntegrity => self.progress.phases[2],
            InstallerPhase::ActivatingSlot => self.progress.phases[3],
        }
    }

    /// Calm warning displayed below the active progress bar.
    #[must_use]
    pub const fn do_not_power_off(&self) -> &'static str {
        self.progress.do_not_power_off
    }

    /// Mode-resolved Step 3 completion banner.
    #[must_use]
    pub const fn completion_banner(&self, mode: InstallerMode) -> BannerCopy {
        match mode {
            InstallerMode::FreshInstall => self.outcome.install_done,
            InstallerMode::SlotUpdate { .. } => self.outcome.update_done,
        }
    }

    /// Prefix preceding the newly activated boot slot label (`"Active boot slot: "`).
    #[must_use]
    pub const fn active_slot_prefix(&self) -> &'static str {
        self.outcome.active_slot_prefix
    }

    /// Localized pre-flight error banner for `issue`.
    #[must_use]
    pub const fn preflight_error_banner(&self, issue: InstallerIssue) -> BannerCopy {
        BannerCopy::new(self.errors.preflight_title, self.issue_label(issue))
    }

    /// Localized write-failure banner for `issue`.
    #[must_use]
    pub const fn write_error_banner(&self, issue: InstallerIssue) -> BannerCopy {
        BannerCopy::new(self.errors.write_failed_title, self.issue_label(issue))
    }

    /// Honest post-failure note (guarantees previous slot safety strictly on A/B updates).
    #[must_use]
    pub const fn write_error_note(&self, mode: InstallerMode) -> &'static str {
        match mode {
            InstallerMode::FreshInstall => self.errors.fresh_retry_hint,
            InstallerMode::SlotUpdate { .. } => self.errors.update_slot_safe,
        }
    }

    /// Localized outcome action button labels (`Restart`, `Shut Down`, `Back`).
    #[must_use]
    pub const fn actions(&self) -> OutcomeActions {
        self.outcome.actions
    }

    /// View- and chrome-resolved footer content (accent-blue shortcuts, busy notice, or hidden).
    #[must_use]
    pub const fn footer_for(
        &self,
        view: InstallerView,
        chrome: InstallerChrome,
    ) -> InstallerFooter {
        self.outcome.footers.resolve(view, chrome)
    }

    const fn issue_label(&self, issue: InstallerIssue) -> &'static str {
        match issue {
            InstallerIssue::InvalidPackage => self.errors.issues[0],
            InstallerIssue::NoTargetDisk => self.errors.issues[1],
            InstallerIssue::DiskTooSmall => self.errors.issues[2],
            InstallerIssue::WriteFailed => self.errors.issues[3],
            InstallerIssue::VerifyFailed => self.errors.issues[4],
        }
    }
}

/// Honest algebraic layout mode for the top-left Installer Status Pill (zero `bool` flags, zero
/// empty voids or stray dividers when clock or actions are absent).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallerPillLayout {
    /// Interactive Status Pill with live `HH:MM` clock, hairline divider, `EN/DE`, and `⏻`.
    ClockAndActions,
    /// Interactive Status Pill without wall clock (`EN/DE` and `⏻` tightly packed, no divider).
    ActionsOnly,
    /// Non-interactive Status Pill during disk flashing showing only the live `HH:MM` clock.
    ClockOnly,
    /// Non-interactive disk flashing with no wall clock available (pill omitted cleanly).
    Hidden,
}

impl InstallerPillLayout {
    /// Resolves the interactive pill layout from optional `HH:MM` wall-clock text (shared by
    /// non-busy Installer screens and First-Boot Setup).
    #[must_use]
    pub fn for_clock(clock: &str) -> Self {
        if clock.is_empty() {
            Self::ActionsOnly
        } else {
            Self::ClockAndActions
        }
    }

    /// Resolves the exact pill layout from the active `view` and wall-clock text.
    #[must_use]
    pub fn for_state(view: InstallerView, clock: &str) -> Self {
        match (view.is_busy(), clock.is_empty()) {
            (false, false) => Self::ClockAndActions,
            (false, true) => Self::ActionsOnly,
            (true, false) => Self::ClockOnly,
            (true, true) => Self::Hidden,
        }
    }
}

/// Deterministic top-left Status Pill geometry for the System Installer (matches the installed
/// desktop's flush-left `y = 12, h = 30` Status Pill; tightly sized per [`InstallerPillLayout`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallerPillGeometry {
    bounds: Rect,
    divider_x: Option<u32>,
    language_button: Option<Rect>,
    power_button: Option<Rect>,
}

impl InstallerPillGeometry {
    /// Bottom Y clearance (`y = 12 + h = 30 + 8 px gap`) reserved above short-screen cards.
    pub const TOP_CLEARANCE: u32 = 50;
    const FULL_WIDTH: u32 = 112;
    const ACTIONS_ONLY_WIDTH: u32 = 58;
    const CLOCK_ONLY_WIDTH: u32 = 50;
    const PILL_HEIGHT: u32 = 30;
    const TOP_OFFSET: u32 = 12;

    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        bounds: Rect,
        divider_x: Option<u32>,
        language_button: Option<Rect>,
        power_button: Option<Rect>,
    ) -> Self {
        Self {
            bounds,
            divider_x,
            language_button,
            power_button,
        }
    }

    /// Secondary constructor computing flush-left top-corner Status Pill bounds for `screen` and
    /// `layout` (`None` when [`InstallerPillLayout::Hidden`]).
    #[must_use]
    pub const fn compute(screen: Rect, layout: InstallerPillLayout) -> Option<Self> {
        let target_w = match layout {
            InstallerPillLayout::ClockAndActions => Self::FULL_WIDTH,
            InstallerPillLayout::ActionsOnly => Self::ACTIONS_ONLY_WIDTH,
            InstallerPillLayout::ClockOnly => Self::CLOCK_ONLY_WIDTH,
            InstallerPillLayout::Hidden => return None,
        };
        let pill_w = if screen.width() < target_w {
            screen.width()
        } else {
            target_w
        };
        let bounds = Rect::new(
            screen.x(),
            screen.y().saturating_add(Self::TOP_OFFSET),
            pill_w,
            Self::PILL_HEIGHT,
        );
        let btn_y = bounds.y().saturating_add(3);
        let btn_h = bounds.height().saturating_sub(6);
        match layout {
            InstallerPillLayout::ClockAndActions => {
                let lang = Rect::new(bounds.right().saturating_sub(52), btn_y, 26, btn_h);
                let power = Rect::new(bounds.right().saturating_sub(24), btn_y, 22, btn_h);
                Some(Self::new(
                    bounds,
                    Some(lang.x().saturating_sub(4)),
                    Some(lang),
                    Some(power),
                ))
            }
            InstallerPillLayout::ActionsOnly => {
                let lang = Rect::new(bounds.right().saturating_sub(52), btn_y, 26, btn_h);
                let power = Rect::new(bounds.right().saturating_sub(24), btn_y, 22, btn_h);
                Some(Self::new(bounds, None, Some(lang), Some(power)))
            }
            InstallerPillLayout::ClockOnly => Some(Self::new(bounds, None, None, None)),
            InstallerPillLayout::Hidden => None,
        }
    }

    /// Outer flush-left Status Pill rectangle.
    #[must_use]
    pub const fn bounds(self) -> Rect {
        self.bounds
    }

    /// X coordinate of the 1 px vertical hairline divider (`None` when clock or actions are absent).
    #[must_use]
    pub const fn divider_x(self) -> Option<u32> {
        self.divider_x
    }

    /// `EN` / `DE` Language toggle trigger bounds inside the Status Pill (`None` while busy).
    #[must_use]
    pub const fn language_button(self) -> Option<Rect> {
        self.language_button
    }

    /// `⏻` Power modal trigger bounds inside the Status Pill (`None` while busy).
    #[must_use]
    pub const fn power_button(self) -> Option<Rect> {
        self.power_button
    }
}

/// Deterministic layout geometry for the centered Badger OS Installer card (5 cohesive rects;
/// anchors cleanly below the top-left Status Pill on short displays without ever overlapping it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallerGeometry {
    card: Rect,
    option_a: Rect,
    option_b: Rect,
    secondary_button: Rect,
    primary_button: Rect,
}

impl InstallerGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        card: Rect,
        option_a: Rect,
        option_b: Rect,
        secondary_button: Rect,
        primary_button: Rect,
    ) -> Self {
        Self {
            card,
            option_a,
            option_b,
            secondary_button,
            primary_button,
        }
    }

    /// Secondary constructor computing responsive centered installer bounds for `screen`,
    /// guaranteed to stay cleanly below [`InstallerPillGeometry::TOP_CLEARANCE`] on short displays.
    #[must_use]
    pub const fn compute(screen: Rect) -> Self {
        let card_w = if screen.width() > 40 {
            let avail = screen.width() - 40;
            if avail < 480 {
                avail
            } else {
                480
            }
        } else {
            screen.width()
        };
        let top_min = screen
            .y()
            .saturating_add(InstallerPillGeometry::TOP_CLEARANCE);
        let centered_y = screen
            .y()
            .saturating_add(screen.height().saturating_sub(316) / 2);
        let (card_y, card_h) = if screen.height() >= 316 + 40 && centered_y >= top_min {
            (centered_y, 316)
        } else {
            let avail_h = screen.bottom().saturating_sub(top_min).saturating_sub(12);
            let h = if avail_h < 316 { avail_h } else { 316 };
            let y = top_min.saturating_add(avail_h.saturating_sub(h) / 2);
            (y, h)
        };
        let card_x = screen
            .x()
            .saturating_add(screen.width().saturating_sub(card_w) / 2);
        let card = Rect::new(card_x, card_y, card_w, card_h);

        let inner_x = card.x().saturating_add(18);
        let inner_w = card.width().saturating_sub(36);
        let option_a = Rect::new(inner_x, card.y().saturating_add(100), inner_w, 40);
        let option_b = Rect::new(inner_x, card.y().saturating_add(148), inner_w, 40);

        let gap = 12;
        let btn_h = 32;
        let btn_y = card.bottom().saturating_sub(62);
        let secondary_w = inner_w.saturating_sub(gap) * 2 / 5;
        let primary_w = inner_w.saturating_sub(gap).saturating_sub(secondary_w);
        let secondary_button = Rect::new(inner_x, btn_y, secondary_w, btn_h);
        let primary_button = Rect::new(
            inner_x.saturating_add(secondary_w).saturating_add(gap),
            btn_y,
            primary_w,
            btn_h,
        );

        Self::new(card, option_a, option_b, secondary_button, primary_button)
    }

    /// Centered installer card rectangle.
    #[must_use]
    pub const fn card(self) -> Rect {
        self.card
    }

    /// First selectable option row (English on Step 1).
    #[must_use]
    pub const fn option_a(self) -> Rect {
        self.option_a
    }

    /// Second selectable option row (Deutsch on Step 1).
    #[must_use]
    pub const fn option_b(self) -> Rect {
        self.option_b
    }

    /// Left secondary action button (`Back` or `Shut Down` in 2-button layouts).
    #[must_use]
    pub const fn secondary_button(self) -> Rect {
        self.secondary_button
    }

    /// Right primary action button (`Install Now`, `Update Now`, or `Restart` in 2-button layouts).
    #[must_use]
    pub const fn primary_button(self) -> Rect {
        self.primary_button
    }

    /// Compact right-aligned `Continue` / `Weiter` button for the single-button Step 1 card.
    #[must_use]
    pub const fn continue_button(self) -> Rect {
        let inner_x = self.card.x().saturating_add(18);
        let inner_w = self.card.width().saturating_sub(36);
        let btn_w = if inner_w < 136 { inner_w } else { 136 };
        let btn_x = inner_x.saturating_add(inner_w.saturating_sub(btn_w));
        Rect::new(
            btn_x,
            self.primary_button.y(),
            btn_w,
            self.primary_button.height(),
        )
    }

    /// Three-button action row (`0` = Back, `1` = Shut Down, `2` = Restart) for Pre-Flight Error.
    #[must_use]
    pub const fn tri_button(self, index: u32) -> Rect {
        let inner_x = self.card.x().saturating_add(18);
        let inner_w = self.card.width().saturating_sub(36);
        let gap = 10;
        let btn_w = inner_w.saturating_sub(gap * 2) / 3;
        let btn_y = self.primary_button.y();
        let btn_h = self.primary_button.height();
        let clamped = if index > 2 { 2 } else { index };
        Rect::new(
            inner_x.saturating_add(clamped.saturating_mul(btn_w + gap)),
            btn_y,
            btn_w,
            btn_h,
        )
    }

    /// Horizontal progress bar bounds derived cleanly from the centered card.
    #[must_use]
    pub const fn progress_bar(self) -> Rect {
        Rect::new(
            self.card.x().saturating_add(18),
            self.card.y().saturating_add(130),
            self.card.width().saturating_sub(36),
            28,
        )
    }
}

/// Immutable top-left status-bar snapshot pairing [`InstallerChrome`], active [`InstallerLanguage`],
/// and optional `HH:MM` wall-clock text (`FixedText<8>`, zero heap).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InstallerStatusBar {
    chrome: InstallerChrome,
    language: InstallerLanguage,
    clock: FixedText<8>,
}

impl InstallerStatusBar {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        chrome: InstallerChrome,
        language: InstallerLanguage,
        clock: FixedText<8>,
    ) -> Self {
        Self {
            chrome,
            language,
            clock,
        }
    }

    /// Secondary constructor formatting `clock_str` into a UTF-8-safe fixed clock buffer.
    #[must_use]
    pub fn with_clock(
        chrome: InstallerChrome,
        language: InstallerLanguage,
        clock_str: &str,
    ) -> Self {
        let mut clock = FixedText::<8>::empty();
        let _ = clock.write_str(clock_str);
        Self::new(chrome, language, clock)
    }

    /// Returns a copy with `chrome` updated.
    #[must_use]
    pub const fn with_chrome(self, chrome: InstallerChrome) -> Self {
        Self::new(chrome, self.language, self.clock)
    }

    /// Returns a copy with `language` updated.
    #[must_use]
    pub const fn with_language(self, language: InstallerLanguage) -> Self {
        Self::new(self.chrome, language, self.clock)
    }

    /// Active top-level chrome focus / overlay state.
    #[must_use]
    pub const fn chrome(self) -> InstallerChrome {
        self.chrome
    }

    /// Active normalized [`InstallerLanguage`].
    #[must_use]
    pub const fn language(self) -> InstallerLanguage {
        self.language
    }

    /// Wall-clock text (`"HH:MM"` or empty when unavailable).
    #[must_use]
    pub fn clock(&self) -> &str {
        self.clock.as_str()
    }
}

/// Immutable per-frame snapshot rendered by [`crate::InstallerCompositor`] (5 cohesive fields,
/// lean Ring-0 stack footprint with zero full `DesktopStrings` copy).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallerScene {
    view: InstallerView,
    status: InstallerStatusBar,
    strings: InstallerStrings,
    power_copy: PowerModalCopy,
    theme: DesktopTheme,
}

impl InstallerScene {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        view: InstallerView,
        status: InstallerStatusBar,
        strings: InstallerStrings,
        power_copy: PowerModalCopy,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            view,
            status,
            strings,
            power_copy,
            theme,
        }
    }

    /// Secondary constructor resolving localized installer & Power-modal strings from `language`
    /// with explicit `clock` text (`"HH:MM"` or `""`).
    #[must_use]
    pub fn for_language(
        view: InstallerView,
        chrome: InstallerChrome,
        clock: &str,
        language: LanguageTag,
        theme: DesktopTheme,
    ) -> Self {
        let lang = InstallerLanguage::from_tag(language);
        Self::new(
            view,
            InstallerStatusBar::with_clock(chrome, lang, clock),
            InstallerStrings::for_language(lang.tag()),
            InstallerStrings::power_modal_copy_for(lang.tag()),
            theme,
        )
    }

    /// Current installer step view and card focus state.
    #[must_use]
    pub const fn view(&self) -> InstallerView {
        self.view
    }

    /// Active top-level chrome region / modal state.
    #[must_use]
    pub const fn chrome(&self) -> InstallerChrome {
        self.status.chrome()
    }

    /// Short uppercase 2-letter language badge (`"EN"` or `"DE"`) for the top-left Status Pill.
    #[must_use]
    pub const fn language_code(&self) -> &'static str {
        self.status.language().code()
    }

    /// Optional `HH:MM` wall-clock label painted inside the top-left Status Pill.
    #[must_use]
    pub fn clock(&self) -> &str {
        self.status.clock()
    }

    /// Resolved localized installer strings.
    #[must_use]
    pub const fn strings(&self) -> &InstallerStrings {
        &self.strings
    }

    /// Compact localized copy for the shared centered Trusted-Path Power modal.
    #[must_use]
    pub const fn power_copy(&self) -> PowerModalCopy {
        self.power_copy
    }

    /// Active Badger OS visual palette.
    #[must_use]
    pub const fn theme(&self) -> DesktopTheme {
        self.theme
    }
}

/// Semantic user command decoded for the graphical Badger OS Installer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallerCommand {
    /// Select installer language immediately without leaving Step 1 (`Enter` on a list row).
    SelectLanguage(InstallerLanguage),
    /// Toggle installer language (`EN` <-> `DE`) from the top-left Status Pill (`EN/DE` or `L`).
    CycleLanguage,
    /// Cycle the visual color theme ([`crate::ThemeMode`], `Alt+H` or `H`).
    CycleTheme,
    /// Activate the primary action button on the current step (`Continue` / `Install` / `Restart`).
    ActivatePrimary,
    /// Return to Step 1 (`Back`).
    GoBack,
    /// Request immediate ACPI Shut Down (`Shut Down` card button).
    RequestPowerOff,
    /// Cycle focus cyclically across the current card's controls (`Tab`).
    CycleFocus,
    /// Step focus across card controls without changing selection.
    StepFocus(VerticalDirection),
    /// Focus the top-left Status Pill (`Alt+S`, identical to the installed desktop).
    FocusStatusPill,
    /// Return keyboard focus to the centered installer card (`Alt+A`, `Escape`, or outside click).
    FocusCard,
    /// Step horizontally between triggers inside the top-left Status Pill (`A`/`D` or arrows).
    StepStatusPill(NavDirection),
    /// Activate the currently highlighted trigger inside the top-left Status Pill (`Enter`).
    ConfirmStatusPill,
    /// Open the centered, focus-locked Trusted-Path Power modal (`Alt+P`, `P`, or `⏻`).
    OpenPowerModal,
    /// Move highlight vertically inside the centered Power modal (`W`/`S` or arrows).
    StepPowerModal(VerticalDirection),
    /// Execute the highlighted [`InstallerPowerAction`] inside the centered Power modal (`Enter`).
    ConfirmPowerModal,
    /// Dismiss the centered Power modal (`Escape`).
    DismissPowerModal,
    /// Execute a specific [`InstallerPowerAction`] directly via pointer click inside the Power modal.
    SelectPowerAction(InstallerPowerAction),
}

/// Minimal 1-method polymorphic contract decoding raw [`InputEvent`]s into [`InstallerCommand`]s.
pub trait InstallerControls {
    /// Decodes `event` against `view`, returning `Some(InstallerCommand)` when handled.
    #[must_use]
    fn command(&self, view: InstallerView, event: InputEvent) -> Option<InstallerCommand>;
}

/// Terminal [`InstallerControls`] returning `None` for every event.
#[derive(Clone, Copy, Debug, Default)]
pub struct AbsentInstallerControls;

impl AbsentInstallerControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl InstallerControls for AbsentInstallerControls {
    fn command(&self, _view: InstallerView, _event: InputEvent) -> Option<InstallerCommand> {
        None
    }
}

/// [`InstallerControls`] decorator locking out all keyboard and pointer input while disk flashing
/// is actively running (`InstallerView::Installing`).
#[derive(Clone, Copy, Debug)]
pub struct BusyLockControls<C> {
    origin: C,
}

impl<C> BusyLockControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: InstallerControls> InstallerControls for BusyLockControls<C> {
    fn command(&self, view: InstallerView, event: InputEvent) -> Option<InstallerCommand> {
        if view.is_busy() {
            return None;
        }
        self.origin.command(view, event)
    }
}

/// [`InstallerControls`] decorator enforcing exclusive Trusted-Path keyboard & pointer lock while
/// [`InstallerChrome::PowerModal`] is open.
#[derive(Clone, Copy, Debug)]
pub struct InstallerPowerModalControls<C> {
    origin: C,
    power_modal: PowerModalGeometry,
    chrome: InstallerChrome,
}

impl<C> InstallerPowerModalControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, power_modal: PowerModalGeometry, chrome: InstallerChrome) -> Self {
        Self {
            origin,
            power_modal,
            chrome,
        }
    }
}

impl<C: InstallerControls> InstallerControls for InstallerPowerModalControls<C> {
    fn command(&self, view: InstallerView, event: InputEvent) -> Option<InstallerCommand> {
        if !self.chrome.is_power_modal() {
            return self.origin.command(view, event);
        }
        match event {
            InputEvent::PointerClick { x, y } => self
                .power_modal
                .option_index_at(x, y)
                .and_then(InstallerPowerAction::from_index)
                .map(InstallerCommand::SelectPowerAction),
            InputEvent::Key(stroke) => {
                if stroke.is_plain_ascii('w') || stroke.is_plain_code(KeyCode::ArrowUp) {
                    Some(InstallerCommand::StepPowerModal(VerticalDirection::Up))
                } else if stroke.is_plain_ascii('s') || stroke.is_plain_code(KeyCode::ArrowDown) {
                    Some(InstallerCommand::StepPowerModal(VerticalDirection::Down))
                } else if let Some(dir) = stroke.tab_vertical() {
                    Some(InstallerCommand::StepPowerModal(dir))
                } else if stroke.is_plain_code(KeyCode::Enter) {
                    Some(InstallerCommand::ConfirmPowerModal)
                } else if stroke.is_plain_code(KeyCode::Escape) {
                    Some(InstallerCommand::DismissPowerModal)
                } else {
                    None
                }
            }
            InputEvent::Gamepad(_) => None,
        }
    }
}

/// [`InstallerControls`] decorator handling desktop-matching global `Alt` shortcuts (`Alt+S`,
/// `Alt+A`, `Alt+P`, `Alt+H`), Status Pill pointer triggers, and focused Status Pill navigation.
#[derive(Clone, Copy, Debug)]
pub struct InstallerStatusPillControls<C> {
    origin: C,
    pill: Option<InstallerPillGeometry>,
    chrome: InstallerChrome,
}

impl<C> InstallerStatusPillControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        origin: C,
        pill: Option<InstallerPillGeometry>,
        chrome: InstallerChrome,
    ) -> Self {
        Self {
            origin,
            pill,
            chrome,
        }
    }

    fn pill_click(&self, x: u32, y: u32) -> Option<InstallerCommand> {
        let pill = self.pill?;
        if pill.language_button().is_some_and(|r| r.contains(x, y)) {
            Some(InstallerCommand::CycleLanguage)
        } else if pill.power_button().is_some_and(|r| r.contains(x, y)) {
            Some(InstallerCommand::OpenPowerModal)
        } else if pill.bounds().contains(x, y) {
            Some(InstallerCommand::FocusStatusPill)
        } else {
            None
        }
    }

    fn focused_pill_key(stroke: KeyStroke) -> Option<InstallerCommand> {
        if let Some(action) = super::controls::StatusPillKeyAction::from_stroke(stroke) {
            return Some(match action {
                super::controls::StatusPillKeyAction::Step(dir) => {
                    InstallerCommand::StepStatusPill(dir)
                }
                super::controls::StatusPillKeyAction::Confirm => {
                    InstallerCommand::ConfirmStatusPill
                }
            });
        }
        if stroke.is_plain_ascii('l') {
            Some(InstallerCommand::CycleLanguage)
        } else if stroke.is_plain_ascii('h') {
            Some(InstallerCommand::CycleTheme)
        } else if stroke.is_plain_ascii('p') {
            Some(InstallerCommand::OpenPowerModal)
        } else if stroke.is_plain_code(KeyCode::Escape) {
            Some(InstallerCommand::FocusCard)
        } else {
            None
        }
    }
}

impl<C: InstallerControls> InstallerControls for InstallerStatusPillControls<C> {
    fn command(&self, view: InstallerView, event: InputEvent) -> Option<InstallerCommand> {
        match event {
            InputEvent::PointerClick { x, y } => {
                if let Some(cmd) = self.pill_click(x, y) {
                    return Some(cmd);
                }
                let card_cmd = self.origin.command(view, event);
                if card_cmd.is_some() {
                    card_cmd
                } else if self.chrome.is_status_pill() {
                    Some(InstallerCommand::FocusCard)
                } else {
                    None
                }
            }
            InputEvent::Key(stroke) => {
                if stroke.is_alt_symbol('s') {
                    return Some(InstallerCommand::FocusStatusPill);
                }
                if stroke.is_alt_symbol('a') {
                    return Some(InstallerCommand::FocusCard);
                }
                if stroke.is_alt_symbol('p') {
                    return Some(InstallerCommand::OpenPowerModal);
                }
                if stroke.is_alt_symbol('h') {
                    return Some(InstallerCommand::CycleTheme);
                }
                if stroke.modifiers().is_alt_shortcut() {
                    return None;
                }
                if self.chrome.is_status_pill() {
                    return Self::focused_pill_key(stroke);
                }
                self.origin.command(view, event)
            }
            InputEvent::Gamepad(_) => None,
        }
    }
}

/// Base [`InstallerControls`] decoding card keyboard (`Tab`, `WASD`/arrows, `Enter`, `Escape`)
/// and card pointer clicks (`option_a`, `option_b`, `continue_button`, step action buttons).
#[derive(Clone, Copy, Debug)]
pub struct InstallerCardControls {
    geom: InstallerGeometry,
}

impl InstallerCardControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(geom: InstallerGeometry) -> Self {
        Self { geom }
    }

    fn pointer_command(&self, view: InstallerView, x: u32, y: u32) -> Option<InstallerCommand> {
        match view {
            InstallerView::Language { .. } => {
                if self.geom.option_a().contains(x, y) {
                    Some(InstallerCommand::SelectLanguage(InstallerLanguage::English))
                } else if self.geom.option_b().contains(x, y) {
                    Some(InstallerCommand::SelectLanguage(InstallerLanguage::German))
                } else if self.geom.continue_button().contains(x, y) {
                    Some(InstallerCommand::ActivatePrimary)
                } else {
                    None
                }
            }
            InstallerView::Review { .. } => {
                if self.geom.primary_button().contains(x, y) {
                    Some(InstallerCommand::ActivatePrimary)
                } else if self.geom.secondary_button().contains(x, y) {
                    Some(InstallerCommand::GoBack)
                } else {
                    None
                }
            }
            InstallerView::PreFlightError { .. } => {
                if self.geom.tri_button(0).contains(x, y) {
                    Some(InstallerCommand::GoBack)
                } else if self.geom.tri_button(1).contains(x, y) {
                    Some(InstallerCommand::RequestPowerOff)
                } else if self.geom.tri_button(2).contains(x, y) {
                    Some(InstallerCommand::ActivatePrimary)
                } else {
                    None
                }
            }
            InstallerView::Complete { .. } | InstallerView::WriteError { .. } => {
                if self.geom.primary_button().contains(x, y) {
                    Some(InstallerCommand::ActivatePrimary)
                } else if self.geom.secondary_button().contains(x, y) {
                    Some(InstallerCommand::RequestPowerOff)
                } else {
                    None
                }
            }
            InstallerView::Installing { .. } => None,
        }
    }

    fn confirm_command(view: InstallerView) -> Option<InstallerCommand> {
        match view {
            InstallerView::Language { focus, .. } => match focus {
                LanguageFocus::English => {
                    Some(InstallerCommand::SelectLanguage(InstallerLanguage::English))
                }
                LanguageFocus::German => {
                    Some(InstallerCommand::SelectLanguage(InstallerLanguage::German))
                }
                LanguageFocus::Continue => Some(InstallerCommand::ActivatePrimary),
            },
            InstallerView::Review { focus, .. } => match focus {
                ReviewFocus::Confirm => Some(InstallerCommand::ActivatePrimary),
                ReviewFocus::Back => Some(InstallerCommand::GoBack),
            },
            InstallerView::PreFlightError { focus, .. } => match focus {
                PreFlightErrorFocus::Back => Some(InstallerCommand::GoBack),
                PreFlightErrorFocus::ShutDown => Some(InstallerCommand::RequestPowerOff),
                PreFlightErrorFocus::Restart => Some(InstallerCommand::ActivatePrimary),
            },
            InstallerView::Complete { focus, .. } | InstallerView::WriteError { focus, .. } => {
                match focus {
                    OutcomeFocus::Restart => Some(InstallerCommand::ActivatePrimary),
                    OutcomeFocus::ShutDown => Some(InstallerCommand::RequestPowerOff),
                }
            }
            InstallerView::Installing { .. } => None,
        }
    }
}

impl InstallerControls for InstallerCardControls {
    fn command(&self, view: InstallerView, event: InputEvent) -> Option<InstallerCommand> {
        match event {
            InputEvent::PointerClick { x, y } => self.pointer_command(view, x, y),
            InputEvent::Key(stroke) => {
                if stroke.is_plain_code(KeyCode::Tab) {
                    return if stroke.modifiers().shift() {
                        Some(InstallerCommand::StepFocus(VerticalDirection::Up))
                    } else {
                        Some(InstallerCommand::CycleFocus)
                    };
                }
                let horizontal_row = !matches!(view, InstallerView::Language { .. });
                if stroke.is_plain_code(KeyCode::ArrowUp)
                    || stroke.is_plain_code(KeyCode::ArrowLeft)
                    || stroke.is_plain_ascii('w')
                    || (horizontal_row && stroke.is_plain_ascii('a'))
                {
                    return Some(InstallerCommand::StepFocus(VerticalDirection::Up));
                }
                if stroke.is_plain_code(KeyCode::ArrowDown)
                    || stroke.is_plain_code(KeyCode::ArrowRight)
                    || stroke.is_plain_ascii('s')
                    || (horizontal_row && stroke.is_plain_ascii('d'))
                {
                    return Some(InstallerCommand::StepFocus(VerticalDirection::Down));
                }
                if stroke.is_plain_code(KeyCode::Escape) {
                    return if matches!(
                        view,
                        InstallerView::Review { .. } | InstallerView::PreFlightError { .. }
                    ) {
                        Some(InstallerCommand::GoBack)
                    } else {
                        None
                    };
                }
                if stroke.is_plain_code(KeyCode::Enter) {
                    return Self::confirm_command(view);
                }
                None
            }
            InputEvent::Gamepad(_) => None,
        }
    }
}

/// Facade envelope composing the installer's polymorphic [`InstallerControls`] decorators over a
/// flat `#![no_std]` trait-object boundary (`R15`, zero generic tower, 4 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub struct InstallerInputControls {
    geom: InstallerGeometry,
    pill: Option<InstallerPillGeometry>,
    power_modal: PowerModalGeometry,
    chrome: InstallerChrome,
}

impl InstallerInputControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        geom: InstallerGeometry,
        pill: Option<InstallerPillGeometry>,
        power_modal: PowerModalGeometry,
        chrome: InstallerChrome,
    ) -> Self {
        Self {
            geom,
            pill,
            power_modal,
            chrome,
        }
    }

    /// Secondary constructor computing deterministic geometries directly from `screen`, `pill_layout`,
    /// and `chrome`.
    #[must_use]
    pub const fn for_screen(
        screen: Rect,
        pill_layout: InstallerPillLayout,
        chrome: InstallerChrome,
    ) -> Self {
        Self::new(
            InstallerGeometry::compute(screen),
            InstallerPillGeometry::compute(screen, pill_layout),
            PowerModalGeometry::compute(screen, InstallerPowerAction::ALL.len()),
            chrome,
        )
    }

    /// Decodes `event` against `view` through the composed [`InstallerControls`] chain.
    #[must_use]
    pub fn command(&self, view: InstallerView, event: InputEvent) -> Option<InstallerCommand> {
        let card = InstallerCardControls::new(self.geom);
        let status = InstallerStatusPillControls::new(
            &card as &dyn InstallerControls,
            self.pill,
            self.chrome,
        );
        let modal = InstallerPowerModalControls::new(
            &status as &dyn InstallerControls,
            self.power_modal,
            self.chrome,
        );
        BusyLockControls::new(&modal as &dyn InstallerControls).command(view, event)
    }
}

impl<C: InstallerControls + ?Sized> InstallerControls for &C {
    fn command(&self, view: InstallerView, event: InputEvent) -> Option<InstallerCommand> {
        (**self).command(view, event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_text_never_splits_multibyte_utf8_characters_at_capacity() {
        // "ÄÖÜ" is 6 bytes (2 bytes per umlaut). Capacity 5 must hold "ÄÖ" (4 bytes), never corrupt.
        let mut text = FixedText::<5>::empty();
        let _ = write!(text, "ÄÖÜ");
        assert_eq!(text.as_str(), "ÄÖ");
    }

    #[test]
    fn disk_size_label_formats_mib_and_gib_cleanly() {
        assert_eq!(DiskSizeLabel::from_mib(512).as_str(), "512 MiB");
        assert_eq!(DiskSizeLabel::from_mib(1024).as_str(), "1 GiB");
        assert_eq!(DiskSizeLabel::from_mib(244_198).as_str(), "238 GiB");
    }

    #[test]
    fn step_badge_states_reflect_preflight_error_write_error_and_completion_honestly() {
        let preflight = InstallerView::PreFlightError {
            issue: InstallerIssue::NoTargetDisk,
            detail: InstallerDetail::from_args(format_args!("AHCI timeout ci=0x1 tfd=0x80")),
            focus: PreFlightErrorFocus::Restart,
        };
        assert_eq!(
            preflight.step_state(InstallerStep::Language),
            StepBadgeState::Done
        );
        assert_eq!(
            preflight.step_state(InstallerStep::Review),
            StepBadgeState::Failed
        );
        assert_eq!(
            preflight.step_state(InstallerStep::Install),
            StepBadgeState::Pending
        );

        let complete = InstallerView::Complete {
            active_slot: "Slot A",
            mode: InstallerMode::FreshInstall,
            focus: OutcomeFocus::Restart,
        };
        for step in InstallerStep::ALL {
            assert_eq!(complete.step_state(step), StepBadgeState::Done);
        }

        let write_err = InstallerView::WriteError {
            issue: InstallerIssue::WriteFailed,
            mode: InstallerMode::FreshInstall,
            detail: InstallerDetail::empty(),
            focus: OutcomeFocus::Restart,
        };
        assert_eq!(
            write_err.step_state(InstallerStep::Install),
            StepBadgeState::Failed
        );
    }

    #[test]
    fn installer_strings_resolve_mode_specific_copy_and_suppress_footer_under_power_modal() {
        let en = InstallerStrings::for_language(LanguageTag::EN);
        let de = InstallerStrings::for_language(LanguageTag::DE);
        let fallback = InstallerStrings::for_language(LanguageTag::parse("fr").unwrap());
        let lang_view = InstallerView::Language {
            selected: LanguageTag::EN,
            focus: LanguageFocus::English,
        };

        assert_eq!(en.language().heading(), "CHOOSE YOUR LANGUAGE");
        assert_eq!(fallback.language().heading(), en.language().heading());
        assert_eq!(de.language().heading(), "SPRACHE WÄHLEN");
        assert_eq!(
            de.review_for(InstallerMode::FreshInstall).back_btn(),
            "ZURÜCK"
        );
        assert_eq!(
            de.review_for(InstallerMode::FreshInstall).banner().title(),
            "ALLE BESTEHENDEN DATEN WERDEN GELÖSCHT"
        );
        assert_ne!(
            en.write_error_note(InstallerMode::FreshInstall),
            en.write_error_note(InstallerMode::SlotUpdate {
                from_slot: "Slot A",
                to_slot: "Slot B",
            })
        );
        assert_eq!(
            InstallerStrings::power_modal_copy_for(LanguageTag::EN).title(),
            "POWER"
        );
        assert_eq!(
            InstallerStrings::power_modal_copy_for(LanguageTag::DE).title(),
            "ENERGIE"
        );
        assert_eq!(
            en.footer_for(lang_view, InstallerChrome::open_power_modal()),
            InstallerFooter::Hidden
        );
    }

    #[test]
    fn continue_button_is_compact_and_short_screens_never_collide_with_status_pill() {
        let screen = Rect::new(0, 0, 1024, 600);
        let geom = InstallerGeometry::compute(screen);
        assert!(geom.continue_button().width() < geom.primary_button().width());
        assert_eq!(geom.continue_button().right(), geom.option_a().right());

        for short in [Rect::new(0, 0, 520, 360), Rect::new(0, 0, 480, 320)] {
            let pill = InstallerPillGeometry::compute(short, InstallerPillLayout::ClockAndActions)
                .unwrap();
            let short_geom = InstallerGeometry::compute(short);
            assert!(
                short_geom.card().y() >= pill.bounds().bottom() + 8,
                "card must never overlap top-left status pill on short screens"
            );
            assert!(
                short_geom.continue_button().bottom()
                    <= short_geom.card().bottom().saturating_sub(24)
            );
        }

        // Empty clock hides divider and tightens pill width cleanly.
        let actions_only =
            InstallerPillGeometry::compute(screen, InstallerPillLayout::ActionsOnly).unwrap();
        assert_eq!(actions_only.divider_x(), None);
        assert!(actions_only.bounds().width() < 70);
        assert_eq!(
            InstallerPillGeometry::compute(screen, InstallerPillLayout::Hidden),
            None
        );
    }

    #[test]
    fn language_list_uses_enter_for_selection_and_status_pill_matches_desktop_shortcuts() {
        let screen = Rect::new(0, 0, 1024, 600);
        let controls = InstallerInputControls::for_screen(
            screen,
            InstallerPillLayout::ClockAndActions,
            InstallerChrome::Card,
        );
        let view = InstallerView::Language {
            selected: LanguageTag::EN,
            focus: LanguageFocus::German,
        };
        assert_eq!(
            controls.command(view, InputEvent::plain(KeyCode::Enter)),
            Some(InstallerCommand::SelectLanguage(InstallerLanguage::German))
        );
        assert_eq!(controls.command(view, InputEvent::typed(' ')), None);
        assert_eq!(
            controls.command(view, InputEvent::alt('s')),
            Some(InstallerCommand::FocusStatusPill)
        );
        assert_eq!(
            controls.command(view, InputEvent::alt('p')),
            Some(InstallerCommand::OpenPowerModal)
        );

        let pill_controls = InstallerInputControls::for_screen(
            screen,
            InstallerPillLayout::ClockAndActions,
            InstallerChrome::focus_status_pill(),
        );
        assert_eq!(
            pill_controls.command(view, InputEvent::typed('a')),
            Some(InstallerCommand::StepStatusPill(NavDirection::Left))
        );
        assert_eq!(
            pill_controls.command(view, InputEvent::plain(KeyCode::Tab)),
            Some(InstallerCommand::StepStatusPill(NavDirection::Right))
        );
        assert_eq!(
            pill_controls.command(
                view,
                InputEvent::Key(KeyStroke::new(
                    KeyCode::Tab,
                    super::super::controls::Modifiers::SHIFT,
                    None,
                ))
            ),
            Some(InstallerCommand::StepStatusPill(NavDirection::Left))
        );
        assert_eq!(
            pill_controls.command(view, InputEvent::plain(KeyCode::Enter)),
            Some(InstallerCommand::ConfirmStatusPill)
        );
        assert_eq!(
            pill_controls.command(view, InputEvent::plain(KeyCode::Escape)),
            Some(InstallerCommand::FocusCard)
        );
        // Clicking open canvas outside Status Pill returns focus to card.
        assert_eq!(
            pill_controls.command(view, InputEvent::click(900, 50)),
            Some(InstallerCommand::FocusCard)
        );
    }

    #[test]
    fn horizontal_card_rows_support_ad_navigation_and_left_to_right_tab_order() {
        let screen = Rect::new(0, 0, 1024, 600);
        let controls = InstallerInputControls::for_screen(
            screen,
            InstallerPillLayout::ClockAndActions,
            InstallerChrome::Card,
        );
        let err_view = InstallerView::PreFlightError {
            issue: InstallerIssue::NoTargetDisk,
            detail: InstallerDetail::empty(),
            focus: PreFlightErrorFocus::Back,
        };
        assert_eq!(
            controls.command(err_view, InputEvent::typed('d')),
            Some(InstallerCommand::StepFocus(VerticalDirection::Down))
        );
        assert_eq!(
            controls.command(err_view, InputEvent::typed('a')),
            Some(InstallerCommand::StepFocus(VerticalDirection::Up))
        );
        assert_eq!(
            PreFlightErrorFocus::Back.next(),
            PreFlightErrorFocus::ShutDown
        );
        assert_eq!(
            PreFlightErrorFocus::ShutDown.next(),
            PreFlightErrorFocus::Restart
        );
        assert_eq!(
            PreFlightErrorFocus::Restart.next(),
            PreFlightErrorFocus::Back
        );
    }

    #[test]
    fn centered_power_modal_locks_input_and_exposes_only_installer_actions() {
        let screen = Rect::new(0, 0, 1024, 600);
        let modal = PowerModalGeometry::compute(screen, InstallerPowerAction::ALL.len());
        let controls = InstallerInputControls::for_screen(
            screen,
            InstallerPillLayout::ClockAndActions,
            InstallerChrome::open_power_modal(),
        );
        let view = InstallerView::Language {
            selected: LanguageTag::EN,
            focus: LanguageFocus::English,
        };

        assert_eq!(
            InstallerPowerAction::POWER_ACTIONS,
            [
                PowerAction::Restart,
                PowerAction::ShutDown,
                PowerAction::Cancel
            ]
        );
        assert_eq!(
            controls.command(view, InputEvent::alt('s')),
            None,
            "Trusted-Path Power modal must lock desktop Alt shortcuts"
        );
        assert_eq!(
            controls.command(view, InputEvent::click(5, 5)),
            None,
            "Clicks outside the centered Power modal must stay locked"
        );
        let shutdown_row = modal.option_rect(1).expect("shutdown row");
        assert_eq!(
            controls.command(
                view,
                InputEvent::click(shutdown_row.x() + 4, shutdown_row.y() + 4),
            ),
            Some(InstallerCommand::SelectPowerAction(
                InstallerPowerAction::ShutDown
            ))
        );
    }

    #[test]
    fn input_controls_ignore_all_events_while_installing() {
        let screen = Rect::new(0, 0, 1024, 600);
        let controls = InstallerInputControls::for_screen(
            screen,
            InstallerPillLayout::ClockOnly,
            InstallerChrome::Card,
        );
        let busy = InstallerView::Installing {
            target: InstallerTarget::new(
                InstallerVersion::new(0, 1, 1),
                1024,
                800,
                InstallerMode::FreshInstall,
            ),
            progress: InstallerProgress::new(InstallerPhase::WritingSystem, 50),
        };
        assert_eq!(
            controls.command(busy, InputEvent::Key(KeyStroke::plain(KeyCode::Enter))),
            None
        );
    }

    #[test]
    fn preflight_error_pointer_clicks_reach_back_shutdown_and_restart_buttons() {
        let screen = Rect::new(0, 0, 1024, 600);
        let geom = InstallerGeometry::compute(screen);
        let controls = InstallerInputControls::for_screen(
            screen,
            InstallerPillLayout::ClockAndActions,
            InstallerChrome::Card,
        );
        let view = InstallerView::PreFlightError {
            issue: InstallerIssue::NoTargetDisk,
            detail: InstallerDetail::empty(),
            focus: PreFlightErrorFocus::Restart,
        };
        assert_eq!(
            controls.command(
                view,
                InputEvent::PointerClick {
                    x: geom.tri_button(0).x() + 5,
                    y: geom.tri_button(0).y() + 5,
                },
            ),
            Some(InstallerCommand::GoBack)
        );
        assert_eq!(
            controls.command(
                view,
                InputEvent::PointerClick {
                    x: geom.tri_button(1).x() + 5,
                    y: geom.tri_button(1).y() + 5,
                },
            ),
            Some(InstallerCommand::RequestPowerOff)
        );
        assert_eq!(
            controls.command(
                view,
                InputEvent::PointerClick {
                    x: geom.tri_button(2).x() + 5,
                    y: geom.tri_button(2).y() + 5,
                },
            ),
            Some(InstallerCommand::ActivatePrimary)
        );
    }

    #[test]
    fn slot_roles_and_partition_copy_accurately_reflect_fresh_and_ab_update_modes() {
        assert_eq!(
            InstallerMode::FreshInstall.slot_roles(),
            (SlotVisualRole::InstallTarget, SlotVisualRole::Standby)
        );
        assert_eq!(
            InstallerMode::SlotUpdate {
                from_slot: "Slot A",
                to_slot: "Slot B",
            }
            .slot_roles(),
            (SlotVisualRole::UpdateKept, SlotVisualRole::UpdateTarget)
        );
        assert_eq!(
            InstallerMode::SlotUpdate {
                from_slot: "Slot B",
                to_slot: "Slot A",
            }
            .slot_roles(),
            (SlotVisualRole::UpdateTarget, SlotVisualRole::UpdateKept)
        );

        let en = InstallerStrings::for_language(LanguageTag::EN);
        let de = InstallerStrings::for_language(LanguageTag::DE);
        assert_eq!(
            en.partition_bar().role_tag(SlotVisualRole::Standby),
            "STANDBY"
        );
        assert_eq!(
            de.partition_bar().role_tag(SlotVisualRole::Standby),
            "RESERVE"
        );
        assert_eq!(en.partition_bar().data_label(), "Data");
        assert_eq!(de.partition_bar().data_label(), "Daten");
        assert_ne!(
            en.partition_legend(InstallerMode::FreshInstall),
            de.partition_legend(InstallerMode::FreshInstall)
        );
        assert_ne!(
            en.partition_legend(InstallerMode::FreshInstall),
            en.partition_legend(InstallerMode::SlotUpdate {
                from_slot: "Slot A",
                to_slot: "Slot B",
            })
        );
    }
}
