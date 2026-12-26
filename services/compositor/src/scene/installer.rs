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
    GateGeometry, GatePowerMenuState, GatePowerOption, InputEvent, KeyCode, KeyStroke,
    VerticalDirection,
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

impl InstallerMode {
    /// Returns `true` when this operation performs a non-destructive A/B slot update.
    #[must_use]
    pub const fn is_update(self) -> bool {
        matches!(self, Self::SlotUpdate { .. })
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

/// Keyboard focus targets on Step 1 (Language Selection).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LanguageFocus {
    /// English (US · QWERTY) option card.
    #[default]
    English,
    /// Deutsch (DE · QWERTZ) option card.
    German,
    /// Primary `Continue` action button.
    Continue,
    /// Top-left `⏻ POWER` corner trigger.
    PowerTrigger,
}

impl LanguageFocus {
    /// Advances focus cyclically across Step 1 controls without altering active selection.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::English => Self::German,
            Self::German => Self::Continue,
            Self::Continue => Self::PowerTrigger,
            Self::PowerTrigger => Self::English,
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
            (Self::PowerTrigger, _) => Self::English,
        }
    }

    /// Language associated with this focus target when it rests on a radio option card.
    #[must_use]
    pub const fn option_language(self) -> Option<LanguageTag> {
        match self {
            Self::English => Some(LanguageTag::EN),
            Self::German => Some(LanguageTag::DE),
            Self::Continue | Self::PowerTrigger => None,
        }
    }

    /// Focus target corresponding to the currently selected language.
    #[must_use]
    pub fn for_language(lang: LanguageTag) -> Self {
        if lang.matches_base(LanguageTag::DE) {
            Self::German
        } else {
            Self::English
        }
    }
}

/// Keyboard focus targets on Step 2 (Review & Confirm).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReviewFocus {
    /// Primary `Install Now` / `Update Now` button.
    #[default]
    Confirm,
    /// Secondary `Back` button returning to Language Selection.
    Back,
    /// Top-left `⏻ POWER` corner trigger.
    PowerTrigger,
}

impl ReviewFocus {
    /// Advances focus cyclically across Step 2 controls.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Confirm => Self::Back,
            Self::Back => Self::PowerTrigger,
            Self::PowerTrigger => Self::Confirm,
        }
    }

    /// Toggles focus between card buttons.
    #[must_use]
    pub const fn step(self) -> Self {
        match self {
            Self::Confirm => Self::Back,
            Self::Back | Self::PowerTrigger => Self::Confirm,
        }
    }
}

/// Keyboard focus targets on Step 2 Pre-Flight Error (all three actions visible on the card).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PreFlightErrorFocus {
    /// `Back` button returning to Language Selection.
    Back,
    /// `Shut Down` button powering off immediately via ACPI.
    ShutDown,
    /// Primary `Restart` button rebooting immediately via ACPI.
    #[default]
    Restart,
    /// Top-left `⏻ POWER` corner trigger.
    PowerTrigger,
}

impl PreFlightErrorFocus {
    /// Advances focus cyclically across all Pre-Flight Error controls.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Restart => Self::ShutDown,
            Self::ShutDown => Self::Back,
            Self::Back => Self::PowerTrigger,
            Self::PowerTrigger => Self::Restart,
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
            (Self::PowerTrigger, _) => Self::Restart,
        }
    }
}

/// Keyboard focus targets on Step 3 completion or post-write failure (`Restart` / `Shut Down`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OutcomeFocus {
    /// Primary `Restart` button.
    #[default]
    Restart,
    /// Secondary `Shut Down` button.
    ShutDown,
    /// Top-left `⏻ POWER` corner trigger.
    PowerTrigger,
}

impl OutcomeFocus {
    /// Advances focus cyclically across Step 3 outcome controls.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Restart => Self::ShutDown,
            Self::ShutDown => Self::PowerTrigger,
            Self::PowerTrigger => Self::Restart,
        }
    }

    /// Toggles focus between `Restart` and `Shut Down`.
    #[must_use]
    pub const fn step(self) -> Self {
        match self {
            Self::Restart => Self::ShutDown,
            Self::ShutDown | Self::PowerTrigger => Self::Restart,
        }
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

    /// Returns `true` when the top-left `⏻ POWER` corner trigger currently holds focus.
    #[must_use]
    pub const fn is_power_focused(self) -> bool {
        matches!(
            self,
            Self::Language {
                focus: LanguageFocus::PowerTrigger,
                ..
            } | Self::Review {
                focus: ReviewFocus::PowerTrigger,
                ..
            } | Self::PreFlightError {
                focus: PreFlightErrorFocus::PowerTrigger,
                ..
            } | Self::Complete {
                focus: OutcomeFocus::PowerTrigger,
                ..
            } | Self::WriteError {
                focus: OutcomeFocus::PowerTrigger,
                ..
            }
        )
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

    /// Returns a copy toggling focus between the active card control and the top-left Power pill.
    #[must_use]
    pub fn toggle_power_focus(self) -> Self {
        match self {
            Self::Language { selected, focus } => Self::Language {
                selected,
                focus: if focus == LanguageFocus::PowerTrigger {
                    LanguageFocus::for_language(selected)
                } else {
                    LanguageFocus::PowerTrigger
                },
            },
            Self::Review { target, focus } => Self::Review {
                target,
                focus: if focus == ReviewFocus::PowerTrigger {
                    ReviewFocus::Confirm
                } else {
                    ReviewFocus::PowerTrigger
                },
            },
            Self::PreFlightError {
                issue,
                detail,
                focus,
            } => Self::PreFlightError {
                issue,
                detail,
                focus: if focus == PreFlightErrorFocus::PowerTrigger {
                    PreFlightErrorFocus::Restart
                } else {
                    PreFlightErrorFocus::PowerTrigger
                },
            },
            Self::Complete {
                active_slot,
                mode,
                focus,
            } => Self::Complete {
                active_slot,
                mode,
                focus: if focus == OutcomeFocus::PowerTrigger {
                    OutcomeFocus::Restart
                } else {
                    OutcomeFocus::PowerTrigger
                },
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
                focus: if focus == OutcomeFocus::PowerTrigger {
                    OutcomeFocus::Restart
                } else {
                    OutcomeFocus::PowerTrigger
                },
            },
            Self::Installing { .. } => self,
        }
    }

    /// Returns a copy moving keyboard focus onto the top-left `⏻ POWER` corner trigger.
    #[must_use]
    pub const fn focus_power_trigger(self) -> Self {
        match self {
            Self::Language { selected, .. } => Self::Language {
                selected,
                focus: LanguageFocus::PowerTrigger,
            },
            Self::Review { target, .. } => Self::Review {
                target,
                focus: ReviewFocus::PowerTrigger,
            },
            Self::PreFlightError { issue, detail, .. } => Self::PreFlightError {
                issue,
                detail,
                focus: PreFlightErrorFocus::PowerTrigger,
            },
            Self::Complete {
                active_slot, mode, ..
            } => Self::Complete {
                active_slot,
                mode,
                focus: OutcomeFocus::PowerTrigger,
            },
            Self::WriteError {
                issue,
                mode,
                detail,
                ..
            } => Self::WriteError {
                issue,
                mode,
                detail,
                focus: OutcomeFocus::PowerTrigger,
            },
            Self::Installing { .. } => self,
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

/// Cohesive 4-field localized labels for the top-left corner `⏻ POWER` pill & popover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerMenuCopy {
    trigger: &'static str,
    restart: &'static str,
    shutdown: &'static str,
    cancel: &'static str,
}

impl PowerMenuCopy {
    const fn new(
        trigger: &'static str,
        restart: &'static str,
        shutdown: &'static str,
        cancel: &'static str,
    ) -> Self {
        Self {
            trigger,
            restart,
            shutdown,
            cancel,
        }
    }

    /// Corner pill label (`"POWER"` / `"ENERGIE"`).
    #[must_use]
    pub const fn trigger(self) -> &'static str {
        self.trigger
    }

    /// Popover Restart option label.
    #[must_use]
    pub const fn restart(self) -> &'static str {
        self.restart
    }

    /// Popover Shut Down option label.
    #[must_use]
    pub const fn shutdown(self) -> &'static str {
        self.shutdown
    }

    /// Popover Cancel option label.
    #[must_use]
    pub const fn cancel(self) -> &'static str {
        self.cancel
    }
}

/// Internal encapsulated locale table resolved once at the OS language boundary (`<= 5` fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReviewTable {
    fresh: ReviewPresentation,
    update: ReviewPresentation,
    fresh_storage_summary: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProgressTable {
    installing_heading: &'static str,
    updating_heading: &'static str,
    phases: [&'static str; 4],
    do_not_power_off: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OutcomeTable {
    install_done: BannerCopy,
    update_done: BannerCopy,
    active_slot_prefix: &'static str,
    actions: OutcomeActions,
    footers: [&'static str; 2],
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

    const EN_POWER: PowerMenuCopy = PowerMenuCopy::new("POWER", "RESTART", "SHUT DOWN", "CANCEL");
    const DE_POWER: PowerMenuCopy =
        PowerMenuCopy::new("ENERGIE", "NEU STARTEN", "AUSSCHALTEN", "ABBRECHEN");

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
            footers: [
                "[ARROWS/TAB] FOCUS  [SPACE] SELECT  [ENTER] OK  [ALT+A/D] POWER",
                "INSTALLING - DO NOT REMOVE USB STICK OR POWER OFF",
            ],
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
            footers: [
                "[PFEILE/TAB] FOKUS  [LEERTASTE] WÄHLEN  [ENTER] OK  [ALT+A/D] ENERGIE",
                "INSTALLATION LÄUFT - USB-STICK NICHT ENTFERNEN",
            ],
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

    /// Resolves localized corner `⏻ POWER` pill & popover labels for `language`.
    #[must_use]
    pub fn power_menu_for(language: LanguageTag) -> PowerMenuCopy {
        DefaultLocalized::new(
            LanguageEntry::new(LanguageTag::DE, Self::DE_POWER),
            Self::EN_POWER,
        )
        .resolve(language)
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

    /// View-resolved footer key-hint strip.
    #[must_use]
    pub const fn footer_for(&self, view: InstallerView) -> &'static str {
        if view.is_busy() {
            self.outcome.footers[1]
        } else {
            self.outcome.footers[0]
        }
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

/// Deterministic layout geometry for the centered Badger OS Installer card (5 cohesive rects;
/// bottom action buttons anchor cleanly relative to `card.bottom()` on short displays).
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

    /// Secondary constructor computing responsive centered installer bounds for `screen`.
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
        let card_h = if screen.height() > 40 {
            let avail = screen.height() - 40;
            if avail < 316 {
                avail
            } else {
                316
            }
        } else {
            screen.height()
        };
        let card_x = screen
            .x()
            .saturating_add(screen.width().saturating_sub(card_w) / 2);
        let card_y = screen
            .y()
            .saturating_add(screen.height().saturating_sub(card_h) / 2);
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

    /// Right primary action button (`Continue`, `Install Now`, `Update Now`, or `Restart`).
    #[must_use]
    pub const fn primary_button(self) -> Rect {
        self.primary_button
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

/// Immutable per-frame snapshot rendered by [`crate::InstallerCompositor`] (5 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallerScene {
    view: InstallerView,
    power_menu: GatePowerMenuState,
    strings: InstallerStrings,
    power_copy: PowerMenuCopy,
    theme: DesktopTheme,
}

impl InstallerScene {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        view: InstallerView,
        power_menu: GatePowerMenuState,
        strings: InstallerStrings,
        power_copy: PowerMenuCopy,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            view,
            power_menu,
            strings,
            power_copy,
            theme,
        }
    }

    /// Secondary constructor resolving localized strings & Power menu copy from `language`.
    #[must_use]
    pub fn for_language(
        view: InstallerView,
        power_menu: GatePowerMenuState,
        language: LanguageTag,
        theme: DesktopTheme,
    ) -> Self {
        Self::new(
            view,
            power_menu,
            InstallerStrings::for_language(language),
            InstallerStrings::power_menu_for(language),
            theme,
        )
    }

    /// Current installer step view and focus state.
    #[must_use]
    pub const fn view(&self) -> InstallerView {
        self.view
    }

    /// Top-left corner Power popover state.
    #[must_use]
    pub const fn power_menu(&self) -> GatePowerMenuState {
        self.power_menu
    }

    /// Resolved localized installer strings.
    #[must_use]
    pub const fn strings(&self) -> &InstallerStrings {
        &self.strings
    }

    /// Resolved localized top-left Power pill & popover copy.
    #[must_use]
    pub const fn power_copy(&self) -> PowerMenuCopy {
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
    /// Select installer language immediately without leaving Step 1.
    SelectLanguage(LanguageTag),
    /// Select the radio option currently holding keyboard focus on Step 1 (`Space`).
    SelectFocusedLanguage,
    /// Activate the primary action button on the current step (`Continue` / `Install` / `Restart`).
    ActivatePrimary,
    /// Return to Step 1 (`Back`).
    GoBack,
    /// Request immediate ACPI Shut Down (`Shut Down` card button).
    RequestPowerOff,
    /// Cycle focus cyclically across the current step's controls (`Tab`).
    CycleFocus,
    /// Step focus vertically or horizontally across card controls without changing selection.
    StepFocus(VerticalDirection),
    /// Toggle between the installer card and the top-left `⏻ POWER` corner trigger (`Alt+A`/`Alt+D`).
    TogglePowerRegion,
    /// Open the top-left corner Power menu popover.
    OpenPowerMenu,
    /// Move highlight vertically inside the open Power menu.
    StepPowerMenu(VerticalDirection),
    /// Execute the highlighted [`GatePowerOption`].
    ConfirmPowerMenu,
    /// Dismiss the open Power menu.
    DismissPowerMenu,
    /// Execute a specific [`GatePowerOption`] directly via pointer click.
    SelectPowerOption(GatePowerOption),
}

/// Pure, zero-heap decoder translating raw [`InputEvent`]s into [`InstallerCommand`]s across
/// keyboard and pointer/touchpad interactions (3 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub struct InstallerInputControls {
    geom: InstallerGeometry,
    gate_geom: GateGeometry,
    menu: GatePowerMenuState,
}

impl InstallerInputControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        geom: InstallerGeometry,
        gate_geom: GateGeometry,
        menu: GatePowerMenuState,
    ) -> Self {
        Self {
            geom,
            gate_geom,
            menu,
        }
    }

    /// Secondary constructor computing deterministic geometries directly from `screen`.
    #[must_use]
    pub const fn for_screen(screen: Rect, menu: GatePowerMenuState) -> Self {
        Self::new(
            InstallerGeometry::compute(screen),
            GateGeometry::compute(screen),
            menu,
        )
    }

    /// Decodes `event` against `view` into a semantic [`InstallerCommand`].
    #[must_use]
    pub fn command(&self, view: InstallerView, event: InputEvent) -> Option<InstallerCommand> {
        if view.is_busy() {
            return None;
        }
        match event {
            InputEvent::PointerClick { x, y } => self.pointer_command(view, x, y),
            InputEvent::Key(stroke) => self.key_command(view, stroke),
        }
    }

    fn pointer_command(&self, view: InstallerView, x: u32, y: u32) -> Option<InstallerCommand> {
        if self.menu.is_open() {
            return match self.gate_geom.power_option_at(x, y) {
                Some(opt) => Some(InstallerCommand::SelectPowerOption(opt)),
                None => Some(InstallerCommand::DismissPowerMenu),
            };
        }
        if self.gate_geom.power_trigger().contains(x, y) {
            return Some(InstallerCommand::OpenPowerMenu);
        }
        match view {
            InstallerView::Language { .. } => {
                if self.geom.option_a().contains(x, y) {
                    Some(InstallerCommand::SelectLanguage(LanguageTag::EN))
                } else if self.geom.option_b().contains(x, y) {
                    Some(InstallerCommand::SelectLanguage(LanguageTag::DE))
                } else if self.geom.primary_button().contains(x, y) {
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

    fn key_command(&self, view: InstallerView, stroke: KeyStroke) -> Option<InstallerCommand> {
        if self.menu.is_open() {
            return self.power_menu_command(stroke);
        }
        if stroke.is_plain_code(KeyCode::Tab) {
            return Some(InstallerCommand::CycleFocus);
        }
        if stroke.is_alt_symbol('a') || stroke.is_alt_symbol('d') {
            return Some(InstallerCommand::TogglePowerRegion);
        }
        if stroke.modifiers().is_alt_shortcut() {
            return None;
        }
        if stroke.is_plain_code(KeyCode::ArrowUp)
            || stroke.is_plain_code(KeyCode::ArrowLeft)
            || stroke.is_plain_ascii('w')
        {
            return Some(InstallerCommand::StepFocus(VerticalDirection::Up));
        }
        if stroke.is_plain_code(KeyCode::ArrowDown)
            || stroke.is_plain_code(KeyCode::ArrowRight)
            || stroke.is_plain_ascii('s')
        {
            return Some(InstallerCommand::StepFocus(VerticalDirection::Down));
        }
        if matches!(view, InstallerView::Language { .. }) {
            if stroke.is_plain_ascii('1') {
                return Some(InstallerCommand::SelectLanguage(LanguageTag::EN));
            }
            if stroke.is_plain_ascii('2') {
                return Some(InstallerCommand::SelectLanguage(LanguageTag::DE));
            }
            if stroke.is_plain_ascii(' ') {
                return Some(InstallerCommand::SelectFocusedLanguage);
            }
        }
        if stroke.is_plain_code(KeyCode::Escape) {
            return if view.is_power_focused() {
                Some(InstallerCommand::TogglePowerRegion)
            } else if matches!(
                view,
                InstallerView::Review { .. } | InstallerView::PreFlightError { .. }
            ) {
                Some(InstallerCommand::GoBack)
            } else {
                None
            };
        }
        if stroke.is_plain_code(KeyCode::Enter) || stroke.is_plain_ascii(' ') {
            return self.confirm_command(view);
        }
        None
    }

    fn power_menu_command(&self, stroke: KeyStroke) -> Option<InstallerCommand> {
        if stroke.is_plain_ascii('w') || stroke.is_plain_code(KeyCode::ArrowUp) {
            Some(InstallerCommand::StepPowerMenu(VerticalDirection::Up))
        } else if stroke.is_plain_ascii('s') || stroke.is_plain_code(KeyCode::ArrowDown) {
            Some(InstallerCommand::StepPowerMenu(VerticalDirection::Down))
        } else if stroke.is_plain_code(KeyCode::Enter) {
            Some(InstallerCommand::ConfirmPowerMenu)
        } else if stroke.is_plain_code(KeyCode::Escape) {
            Some(InstallerCommand::DismissPowerMenu)
        } else {
            None
        }
    }

    fn confirm_command(&self, view: InstallerView) -> Option<InstallerCommand> {
        match view {
            InstallerView::Language { selected, focus } => match focus {
                LanguageFocus::English | LanguageFocus::German => {
                    let focused_lang = focus.option_language()?;
                    if focused_lang == selected {
                        Some(InstallerCommand::ActivatePrimary)
                    } else {
                        Some(InstallerCommand::SelectLanguage(focused_lang))
                    }
                }
                LanguageFocus::Continue => Some(InstallerCommand::ActivatePrimary),
                LanguageFocus::PowerTrigger => Some(InstallerCommand::OpenPowerMenu),
            },
            InstallerView::Review { focus, .. } => match focus {
                ReviewFocus::Confirm => Some(InstallerCommand::ActivatePrimary),
                ReviewFocus::Back => Some(InstallerCommand::GoBack),
                ReviewFocus::PowerTrigger => Some(InstallerCommand::OpenPowerMenu),
            },
            InstallerView::PreFlightError { focus, .. } => match focus {
                PreFlightErrorFocus::Back => Some(InstallerCommand::GoBack),
                PreFlightErrorFocus::ShutDown => Some(InstallerCommand::RequestPowerOff),
                PreFlightErrorFocus::Restart => Some(InstallerCommand::ActivatePrimary),
                PreFlightErrorFocus::PowerTrigger => Some(InstallerCommand::OpenPowerMenu),
            },
            InstallerView::Complete { focus, .. } | InstallerView::WriteError { focus, .. } => {
                match focus {
                    OutcomeFocus::Restart => Some(InstallerCommand::ActivatePrimary),
                    OutcomeFocus::ShutDown => Some(InstallerCommand::RequestPowerOff),
                    OutcomeFocus::PowerTrigger => Some(InstallerCommand::OpenPowerMenu),
                }
            }
            InstallerView::Installing { .. } => None,
        }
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
    fn installer_strings_resolve_mode_specific_copy_and_localized_power_labels() {
        let en = InstallerStrings::for_language(LanguageTag::EN);
        let de = InstallerStrings::for_language(LanguageTag::DE);
        let fallback = InstallerStrings::for_language(LanguageTag::parse("fr").unwrap());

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
            InstallerStrings::power_menu_for(LanguageTag::DE).trigger(),
            "ENERGIE"
        );
    }

    #[test]
    fn short_screen_geometry_keeps_buttons_above_footer_without_overlap() {
        let geom = InstallerGeometry::compute(Rect::new(0, 0, 480, 320));
        assert!(geom.primary_button().bottom() <= geom.card().bottom().saturating_sub(24));
    }

    #[test]
    fn input_controls_ignore_all_events_while_installing() {
        let screen = Rect::new(0, 0, 1024, 600);
        let controls = InstallerInputControls::for_screen(screen, GatePowerMenuState::Closed);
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
        let controls = InstallerInputControls::for_screen(screen, GatePowerMenuState::Closed);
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
}
