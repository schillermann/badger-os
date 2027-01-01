//! Badger Arcade TV desktop session state machine (`Launcher` ↔ `Playing`), edge-triggered
//! gamepad & keyboard navigation, and active game hosting (`badger-maze`, `bomber-badger`, `badger-fall`).

use astro_badger::AstroBadgerSession;
use badger_abi::{AudioSource, AudioVolume, LanguageTag};
use badger_alpine::BadgerAlpineSession;
use badger_compositor::{
    AppInput, ArcadeGame, GamepadState, MediaSurfaceSource, TickEffect, MAX_GAMEPADS,
};
use badger_cycles::BadgerCyclesSession;
use badger_dig::BadgerDigSession;
use badger_fall::BadgerFallSession;
use badger_kart::{BadgerKartSession, GamePhase as KartPhase};
use badger_maze::{BadgerMazeSession, HighScoreTable, PlayerName};
use badger_smash::BadgerSmashSession;
use badger_sunset::BadgerSunsetSession;
use badger_zero::BadgerZeroSession;
use bomber_badger::BomberBadgerSession;
use burnt_badger::{BurntBadgerSession, CampaignProgress};
use super_badger::SuperBadgerSession;
use tomb_badger::TombBadgerSession;

use crate::catalog::{GameId, GameMetadata, GamePreviewReel, SCREENSHOT_COUNT};
use crate::layout::{GRID_COLUMNS, GRID_VISIBLE_ROWS};
use crate::screensaver::{ArcadeScreensaver, ScreensaverKind, ScreensaverTick};

/// Total slides cycled inside the selected square tile (`Cover` + `SCREENSHOT_COUNT` screenshots).
pub const SLIDESHOW_FRAME_COUNT: usize = 1 + SCREENSHOT_COUNT;
/// Duration (ms) each slide stays visible in the selected square tile before advancing.
pub const SLIDESHOW_INTERVAL_MS: u64 = 2_500;

/// Granular screen damage region so the Pi Zero compositor only repaints what actually changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderDirty {
    /// No redraw needed.
    None,
    /// Only the currently selected square tile changed (in-tile cover/screenshot slideshow).
    SelectedTile,
    /// Selection moved within the same scroll page (redraw old tile, new tile, and info band).
    LauncherSelection { prev: usize, next: usize },
    /// Centered modal overlay opened, navigated, or live-updated (draw only the modal overlay).
    Modal,
    /// Full screen redraw required (mode change, scroll row change, modal closed, gameplay frame).
    Full,
}

impl RenderDirty {
    /// Combines two pending damage regions conservatively without losing any dirty pixels.
    #[must_use]
    pub const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::None, x) | (x, Self::None) => x,
            (Self::Full, _) | (_, Self::Full) => Self::Full,
            (Self::SelectedTile, Self::SelectedTile) => Self::SelectedTile,
            (Self::Modal, Self::Modal) => Self::Modal,
            (Self::LauncherSelection { prev, .. }, Self::LauncherSelection { next, .. }) => {
                Self::LauncherSelection { prev, next }
            }
            _ => Self::Full,
        }
    }
}

/// Active high-level screen mode of the Badger Arcade TV desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleMode {
    /// Black-background tile launcher with cover art & 3 screenshots of the selected game.
    Launcher,
    /// Fullscreen TV gameplay for the launched [`GameId`].
    Playing(GameId),
}

/// Action represented by a button inside the Badger Arcade `Select` menu modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    /// Adjust master HDMI audio volume (`Left/Right` ±10%, `B3` / `Confirm` closes the modal).
    Sound,
    /// Open the centered Controller Guide (`CONTROLS`) diagram.
    Controls,
    /// Open the centered system version & live diagnostics (`ABOUT`) modal.
    About,
    /// Immediately start the retro disco & New Year's Eve fireworks screensaver (`SCREENSAVER`).
    Screensaver,
    /// Exit the currently running game and return to the Badger Arcade launcher.
    ExitGame,
    /// Shut down peripherals, blank HDMI, and halt the console hardware (`POWER OFF`).
    PowerOff,
}

impl MenuAction {
    /// English button label rendered inside the centered menu modal.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sound => "SOUND",
            Self::Controls => "CONTROLS",
            Self::About => "ABOUT",
            Self::Screensaver => "SCREENSAVER",
            Self::ExitGame => "EXIT GAME",
            Self::PowerOff => "POWER OFF",
        }
    }
}

/// Active centered modal overlay (at most one modal can be open at a time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleModal {
    /// No modal overlay is open.
    None,
    /// Action menu modal opened via `Select` (`B9`), with the focused button index.
    Menu { selected: usize },
    /// Controller Guide diagram (`CONTROLS`), remembering whether to return to the menu on Back.
    Controls { return_to_menu: bool },
    /// System version and live diagnostic data (`ABOUT`), returning to the menu on Back (`B2`).
    About,
}

/// Menu actions offered when pressing `Select` in the Badger Arcade launcher.
pub const LAUNCHER_MENU_ACTIONS: [MenuAction; 5] = [
    MenuAction::Sound,
    MenuAction::Controls,
    MenuAction::About,
    MenuAction::Screensaver,
    MenuAction::PowerOff,
];

/// Menu actions offered when pressing `Select` during active gameplay.
pub const GAME_MENU_ACTIONS: [MenuAction; 5] = [
    MenuAction::Sound,
    MenuAction::Controls,
    MenuAction::About,
    MenuAction::Screensaver,
    MenuAction::ExitGame,
];

/// Hardware-blind input events accepted by [`ConsoleSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleInput {
    /// Move selection one tile to the left (launcher) or steer left (in-game).
    Left,
    /// Move selection one tile to the right (launcher) or steer right (in-game).
    Right,
    /// Move focus up (modal) or steer up (in-game).
    Up,
    /// Move focus down (modal) or steer down (in-game).
    Down,
    /// Confirm / launch selected game (launcher), activate modal button, or primary action (in-game).
    Confirm,
    /// Return from gameplay back to the console tile launcher (or close active modal).
    MenuBack,
    /// Toggle the centered `Select` menu modal (available in both launcher and gameplay).
    ToggleMenu,
    /// Toggle the centered Controller Guide modal (available in both launcher and gameplay).
    ToggleHelp,
    /// Deliver a raw semantic [`AppInput`] directly to the active game.
    App(AppInput),
    /// Digital state update from one connected USB gamepad (`pad_id` in `0..4`).
    Gamepad(GamepadState),
}

#[allow(clippy::large_enum_variant)]
enum ActiveGame {
    None,
    BadgerMaze(BadgerMazeSession),
    BomberBadger(BomberBadgerSession),
    BadgerFall(BadgerFallSession),
    BadgerKart(BadgerKartSession),
    AstroBadger(AstroBadgerSession),
    BadgerDig(BadgerDigSession),
    BadgerCycles(BadgerCyclesSession),
    BadgerSmash(BadgerSmashSession),
    SuperBadger(SuperBadgerSession),
    BadgerAlpine(BadgerAlpineSession),
    BurntBadger(BurntBadgerSession),
    BadgerSunset(BadgerSunsetSession),
    TombBadger(TombBadgerSession),
    BadgerZero(BadgerZeroSession),
}

impl ActiveGame {
    fn as_game_mut(&mut self) -> Option<&mut dyn ArcadeGame> {
        match self {
            Self::None => None,
            Self::BadgerMaze(session) => Some(session),
            Self::BomberBadger(session) => Some(session),
            Self::BadgerFall(session) => Some(session),
            Self::BadgerKart(session) => Some(session),
            Self::AstroBadger(session) => Some(session),
            Self::BadgerDig(session) => Some(session),
            Self::BadgerCycles(session) => Some(session),
            Self::BadgerSmash(session) => Some(session),
            Self::SuperBadger(session) => Some(session),
            Self::BadgerAlpine(session) => Some(session),
            Self::BurntBadger(session) => Some(session),
            Self::BadgerSunset(session) => Some(session),
            Self::TombBadger(session) => Some(session),
            Self::BadgerZero(session) => Some(session),
        }
    }

    fn surface(&self) -> Option<(&dyn MediaSurfaceSource, GameMetadata)> {
        match self {
            Self::None => None,
            Self::BadgerMaze(session) => Some((session, GameId::BadgerMaze.metadata())),
            Self::BomberBadger(session) => Some((
                session,
                GameId::BomberBadger
                    .metadata()
                    .with_dimensions(session.surface_width(), session.surface_height()),
            )),
            Self::BadgerFall(session) => Some((session, GameId::BadgerFall.metadata())),
            Self::BadgerKart(session) => Some((session, GameId::BadgerKart.metadata())),
            Self::AstroBadger(session) => Some((session, GameId::AstroBadger.metadata())),
            Self::BadgerDig(session) => Some((session, GameId::BadgerDig.metadata())),
            Self::BadgerCycles(session) => Some((session, GameId::BadgerCycles.metadata())),
            Self::BadgerSmash(session) => Some((session, GameId::BadgerSmash.metadata())),
            Self::SuperBadger(session) => Some((session, GameId::SuperBadger.metadata())),
            Self::BadgerAlpine(session) => Some((session, GameId::BadgerAlpine.metadata())),
            Self::BurntBadger(session) => Some((session, GameId::BurntBadger.metadata())),
            Self::BadgerSunset(session) => Some((session, GameId::BadgerSunset.metadata())),
            Self::TombBadger(session) => Some((session, GameId::TombBadger.metadata())),
            Self::BadgerZero(session) => Some((session, GameId::BadgerZero.metadata())),
        }
    }
}

/// Duration in milliseconds that holding `Start` returns from gameplay to the launcher.
const EXIT_HOLD_DURATION_MS: u64 = 800;

/// USB HID gamepad button number (`1`-indexed) exiting/closing Badger Arcade modals
/// (right face button `B2`, matching PlayStation Circle).
pub const BACK_GAMEPAD_BUTTON: u8 = 2;

/// USB HID gamepad button number (`1`-indexed) confirming buttons in Badger Arcade modals
/// and launching the selected game in the launcher (bottom face button `B3`, matching PlayStation Cross).
pub const CONFIRM_GAMEPAD_BUTTON: u8 = 3;

/// Reserved USB HID gamepad button number (`1`-indexed) opening the Badger Arcade menu modal
/// (`Select` / `B9` on the Hama USB controller).
pub const MENU_GAMEPAD_BUTTON: u8 = 9;

/// USB HID gamepad button number (`1`-indexed) for the controller `Start` button (`B10` on the
/// Hama USB controller, used in-game and for exit chords; does not launch games from the launcher).
pub const START_GAMEPAD_BUTTON: u8 = 10;

/// USB HID gamepad button number (`1`-indexed) for the controller `Home`/`Guide` exit button.
const HOME_GAMEPAD_BUTTON: u8 = 13;

/// Returns `true` when `button` transitioned from released (`prev`) to pressed (`pad`).
fn button_pressed(pad: GamepadState, prev: GamepadState, button: u8) -> bool {
    pad.button(button) && !prev.button(button)
}

/// Returns `true` when any directional or button bit on `pad` transitioned from released to pressed.
const fn gamepad_pressed_any(pad: GamepadState, prev: GamepadState) -> bool {
    (pad.dirs() & !prev.dirs()) != 0
        || (pad.right_dirs() & !prev.right_dirs()) != 0
        || (pad.buttons() & !prev.buttons()) != 0
}

/// Returns `true` when any directional or button bit on `pad` changed relative to `prev`.
const fn gamepad_changed(pad: GamepadState, prev: GamepadState) -> bool {
    pad.dirs() != prev.dirs()
        || pad.right_dirs() != prev.right_dirs()
        || pad.buttons() != prev.buttons()
}

/// Returns `true` when `pad` carries active user input (any held direction/button or state change),
/// filtering out 62.5 Hz neutral idle USB polls.
const fn gamepad_has_activity(pad: GamepadState, prev: GamepadState) -> bool {
    pad.dirs() != 0 || pad.right_dirs() != 0 || pad.buttons() != 0 || gamepad_changed(pad, prev)
}

/// Returns `true` when the gamepad holds the instant-exit chord (`Select + Start` or `Home`).
fn is_exit_chord(pad: GamepadState) -> bool {
    (pad.button(MENU_GAMEPAD_BUTTON) && pad.button(START_GAMEPAD_BUTTON))
        || pad.button(HOME_GAMEPAD_BUTTON)
}

/// Cohesive hold-to-exit timer tracking whether `Start` (B10) has been held
/// continuously for [`EXIT_HOLD_DURATION_MS`] during gameplay.
#[derive(Clone, Copy, Debug, Default)]
struct ExitHoldTimer {
    now_ms: u64,
    held_since: Option<(u8, u64)>,
}

impl ExitHoldTimer {
    const fn new() -> Self {
        Self {
            now_ms: 0,
            held_since: None,
        }
    }

    fn reset(&mut self) {
        self.held_since = None;
    }

    fn observe(&mut self, pad: GamepadState) {
        if pad.button(START_GAMEPAD_BUTTON) {
            if self.held_since.is_none() {
                self.held_since = Some((pad.pad_id(), self.now_ms));
            }
        } else if matches!(self.held_since, Some((id, _)) if id == pad.pad_id()) {
            self.held_since = None;
        }
    }

    fn tick(&mut self, now_ms: u64) -> bool {
        self.now_ms = now_ms;
        matches!(
            self.held_since,
            Some((_, since_ms)) if now_ms.saturating_sub(since_ms) >= EXIT_HOLD_DURATION_MS
        )
    }
}

/// Default Badger Arcade semantic version shown in the launcher footer when the kernel adapter
/// does not supply a git-stamped build identifier.
pub const DEFAULT_BUILD_VERSION: &str = concat!("V", env!("CARGO_PKG_VERSION"));

/// Negotiated USB gamepad link speed reported to the launcher status bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UsbLinkSpeed {
    /// No USB device bound.
    #[default]
    None,
    /// USB 1.1 Low-Speed (`1.5 Mbps`).
    Low,
    /// USB 1.1 Full-Speed (`12 Mbps`).
    Full,
    /// USB 2.0 High-Speed (`480 Mbps`).
    High,
}

impl UsbLinkSpeed {
    /// Compact 2-character uppercase tag for the TV footer status bar.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::None => "--",
            Self::Low => "LS",
            Self::Full => "FS",
            Self::High => "HS",
        }
    }
}

/// Immutable snapshot of live USB HID gamepad polling counters and last raw report bytes for
/// headless HDMI TV diagnostics (zero-heap).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsbPollDiag {
    ep_num: u8,
    speed: UsbLinkSpeed,
    ok_count: u32,
    nak_count: u32,
    err_count: u32,
    last_err: u32,
    last_report: [u8; 8],
    last_report_len: u8,
}

impl UsbPollDiag {
    /// Code-free primary constructor.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub const fn new(
        ep_num: u8,
        speed: UsbLinkSpeed,
        ok_count: u32,
        nak_count: u32,
        err_count: u32,
        last_err: u32,
        last_report: [u8; 8],
        last_report_len: u8,
    ) -> Self {
        Self {
            ep_num,
            speed,
            ok_count,
            nak_count,
            err_count,
            last_err,
            last_report,
            last_report_len,
        }
    }

    /// Active Interrupt-IN endpoint number (`0` when disconnected).
    #[must_use]
    pub const fn endpoint_num(self) -> u8 {
        self.ep_num
    }

    /// Negotiated USB speed.
    #[must_use]
    pub const fn speed(self) -> UsbLinkSpeed {
        self.speed
    }

    /// Number of completed Interrupt-IN HID reports.
    #[must_use]
    pub const fn ok_count(self) -> u32 {
        self.ok_count
    }

    /// Number of Interrupt-IN NAK / idle polls.
    #[must_use]
    pub const fn nak_count(self) -> u32 {
        self.nak_count
    }

    /// Number of Interrupt-IN errors.
    #[must_use]
    pub const fn err_count(self) -> u32 {
        self.err_count
    }

    /// Encoded last error (`0 = none`, `1 = timeout`, `2 = stall`, `0x1_0000 | hcint = transaction`).
    #[must_use]
    pub const fn last_err(self) -> u32 {
        self.last_err
    }

    /// First up to 8 bytes of the most recent HID report.
    #[must_use]
    pub const fn last_report(self) -> [u8; 8] {
        self.last_report
    }

    /// Number of valid bytes in [`Self::last_report`] (`0..=8`).
    #[must_use]
    pub const fn last_report_len(self) -> u8 {
        self.last_report_len
    }
}

/// Immutable launcher footer status bar data (build version, live uptime heartbeat, and optional
/// USB gamepad polling telemetry).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleStatusBar {
    build_version: &'static str,
    uptime_secs: u32,
    usb: Option<UsbPollDiag>,
}

impl ConsoleStatusBar {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        build_version: &'static str,
        uptime_secs: u32,
        usb: Option<UsbPollDiag>,
    ) -> Self {
        Self {
            build_version,
            uptime_secs,
            usb,
        }
    }

    /// Secondary constructor carrying only the default build version.
    #[must_use]
    pub const fn version_only(build_version: &'static str) -> Self {
        Self::new(build_version, 0, None)
    }

    /// Human-readable build version label (e.g. `V0.1.0-9A3F1C2`).
    #[must_use]
    pub const fn build_version(self) -> &'static str {
        self.build_version
    }

    /// Monotonic uptime in whole seconds (`0` when not supplied).
    #[must_use]
    pub const fn uptime_secs(self) -> u32 {
        self.uptime_secs
    }

    /// Optional live USB HID polling telemetry.
    #[must_use]
    pub const fn usb(self) -> Option<UsbPollDiag> {
        self.usb
    }
}

impl Default for ConsoleStatusBar {
    fn default() -> Self {
        Self::version_only(DEFAULT_BUILD_VERSION)
    }
}

/// Cohesive master volume state separating live audio preview from SD-persisted confirmation.
#[derive(Clone, Copy, Debug)]
struct ConsoleVolume {
    current: AudioVolume,
    saved: AudioVolume,
    pending: Option<AudioVolume>,
}

impl ConsoleVolume {
    const fn new(initial: AudioVolume) -> Self {
        Self {
            current: initial,
            saved: initial,
            pending: None,
        }
    }

    const fn current(self) -> AudioVolume {
        self.current
    }

    fn restore(&mut self, volume: AudioVolume) -> bool {
        self.saved = volume;
        self.pending = None;
        let changed = self.current != volume;
        self.current = volume;
        changed
    }

    fn adjust(&mut self, delta: i8) -> bool {
        let next = if delta >= 0 {
            self.current.step_up(delta.unsigned_abs())
        } else {
            self.current.step_down(delta.unsigned_abs())
        };
        if self.current == next {
            return false;
        }
        self.current = next;
        true
    }

    fn confirm(&mut self) {
        if self.current != self.saved {
            self.saved = self.current;
            self.pending = Some(self.current);
        }
    }

    fn take_pending_save(&mut self) -> Option<AudioVolume> {
        self.pending.take()
    }
}

/// Hardware-blind Badger Arcade TV desktop controller (`#![no_std]`, zero-heap).
pub struct ConsoleSession {
    mode: ConsoleMode,
    selected_index: usize,
    scroll_row: usize,
    slideshow_frame: usize,
    slideshow_last_ms: Option<u64>,
    connected_gamepads: u8,
    prev_pads: [GamepadState; MAX_GAMEPADS],
    preview_reel: GamePreviewReel,
    active_game: ActiveGame,
    exit_hold: ExitHoldTimer,
    status_bar: ConsoleStatusBar,
    modal: ConsoleModal,
    audio_volume: ConsoleVolume,
    power_off_requested: bool,
    badger_maze_scores: HighScoreTable,
    badger_maze_scores_dirty: bool,
    burnt_badger_progress: CampaignProgress,
    burnt_badger_progress_dirty: bool,
    badger_maze_last_name: Option<PlayerName>,
    screen_size: (u32, u32),
    screensaver: ArcadeScreensaver,
    dirty: RenderDirty,
}

impl ConsoleSession {
    /// Creates a fresh English Badger Arcade console session starting on the console tile launcher
    /// with the first game selected and its 3 gameplay screenshots ready.
    #[must_use]
    pub fn new() -> Self {
        Self::with_screen_size(0, 0)
    }

    /// Creates a fresh console session aware of the physical monitor resolution `(width, height)`
    /// so newly launched games lock onto a matching arena size at startup.
    #[must_use]
    pub fn with_screen_size(width: u32, height: u32) -> Self {
        let initial_game = GameId::ALL[0];
        Self {
            mode: ConsoleMode::Launcher,
            selected_index: 0,
            scroll_row: 0,
            slideshow_frame: 0,
            slideshow_last_ms: None,
            connected_gamepads: 0,
            prev_pads: [GamepadState::default(); MAX_GAMEPADS],
            preview_reel: GamePreviewReel::for_game(initial_game),
            active_game: ActiveGame::None,
            exit_hold: ExitHoldTimer::new(),
            status_bar: ConsoleStatusBar::default(),
            modal: ConsoleModal::None,
            audio_volume: ConsoleVolume::new(AudioVolume::DEFAULT),
            power_off_requested: false,
            badger_maze_scores: HighScoreTable::empty(),
            badger_maze_scores_dirty: false,
            burnt_badger_progress: CampaignProgress::new(),
            burnt_badger_progress_dirty: false,
            badger_maze_last_name: None,
            screen_size: (width, height),
            screensaver: ArcadeScreensaver::new(),
            dirty: RenderDirty::Full,
        }
    }

    /// Returns `true` when the 5-minute idle screensaver is currently active.
    #[must_use]
    pub const fn is_screensaver_active(&self) -> bool {
        self.screensaver.is_active()
    }

    /// Currently selected [`ScreensaverKind`] (`Auto`, `Disco`, `Miami`, `Dj`, `Midnight`,
    /// `Ukulele`, `Tokyo`, `Circus`, `Kirmes`, `Subway`, `Highrise`, `Bollywood`, or `Rhine`).
    #[must_use]
    pub const fn screensaver_kind(&self) -> ScreensaverKind {
        self.screensaver.kind()
    }

    /// Concrete scene currently running (`Some(Disco)` or `Some(Miami)`), or `None` when idle.
    #[must_use]
    pub const fn active_screensaver_scene(&self) -> Option<ScreensaverKind> {
        self.screensaver.active_scene_kind()
    }

    /// Crate-internal read-only access to the screensaver simulation state for rendering.
    #[must_use]
    pub(crate) const fn screensaver(&self) -> &ArcadeScreensaver {
        &self.screensaver
    }

    /// Current console screen mode (`Launcher` or `Playing(game)`).
    #[must_use]
    pub const fn mode(&self) -> ConsoleMode {
        self.mode
    }

    /// Zero-based index of the currently selected game tile in [`GameId::ALL`].
    #[must_use]
    pub const fn selected_index(&self) -> usize {
        self.selected_index
    }

    /// Top visible grid row in the scrollable launcher tile grid.
    #[must_use]
    pub const fn scroll_row(&self) -> usize {
        self.scroll_row
    }

    /// Active slideshow frame inside the selected square tile (`0` = cover art, `1..=3` = live
    /// gameplay screenshots `0..3`).
    #[must_use]
    pub const fn slideshow_frame(&self) -> usize {
        self.slideshow_frame
    }

    /// Currently selected [`GameId`] in the launcher.
    #[must_use]
    pub const fn selected_game(&self) -> GameId {
        GameId::ALL[self.selected_index]
    }

    /// Metadata of the currently selected game tile.
    #[must_use]
    pub const fn selected_metadata(&self) -> GameMetadata {
        self.selected_game().metadata()
    }

    /// Bitmask of currently connected USB gamepads (`bit i` = controller `i`).
    #[must_use]
    pub const fn connected_gamepads(&self) -> u8 {
        self.connected_gamepads
    }

    /// Number of currently connected USB gamepads (`0..=4`).
    #[must_use]
    pub const fn connected_gamepad_count(&self) -> u32 {
        self.connected_gamepads.count_ones()
    }

    /// Updates the connected USB gamepad bitmask (propagated live to any running [`ArcadeGame`]).
    pub fn set_connected_gamepads(&mut self, mask: u8) {
        let masked = mask & 0x0F;
        if self.connected_gamepads != masked {
            self.connected_gamepads = masked;
            if let Some(game) = self.active_game.as_game_mut() {
                game.set_connected_gamepads(masked);
            }
            self.dirty = RenderDirty::Full;
        }
    }

    /// Read-only access to the 3 live-stepped gameplay screenshots for the currently selected tile.
    #[must_use]
    pub fn preview_reel(&self) -> &GamePreviewReel {
        &self.preview_reel
    }

    /// Returns the active gameplay [`MediaSurfaceSource`] and its [`GameMetadata`] while playing.
    #[must_use]
    pub fn active_game_surface(&self) -> Option<(&dyn MediaSurfaceSource, GameMetadata)> {
        self.active_game.surface()
    }

    /// Returns the immutable launcher footer version and live diagnostic snapshot.
    #[must_use]
    pub const fn status_bar(&self) -> ConsoleStatusBar {
        self.status_bar
    }

    /// Sets the build version label displayed in the `ABOUT` modal (e.g. `V0.1.0-9A3F1C2`).
    pub fn set_build_version(&mut self, version: &'static str) {
        if self.status_bar.build_version != version {
            self.status_bar.build_version = version;
            if self.is_about_open() && !self.screensaver.is_active() {
                self.dirty = self.dirty.merge(RenderDirty::Modal);
            }
        }
    }

    /// Updates the system version and live diagnostic snapshot (uptime heartbeat, USB telemetry)
    /// and schedules a modal-only redraw when the `ABOUT` modal is open and visible values changed.
    pub fn update_status_bar(&mut self, status: ConsoleStatusBar) {
        if self.status_bar != status {
            self.status_bar = status;
            if self.is_about_open() && !self.screensaver.is_active() {
                self.dirty = self.dirty.merge(RenderDirty::Modal);
            }
        }
    }

    /// Returns the pending [`RenderDirty`] region and resets it to [`RenderDirty::None`].
    pub fn take_render_dirty(&mut self) -> RenderDirty {
        let was_dirty = self.dirty;
        self.dirty = RenderDirty::None;
        was_dirty
    }

    /// Returns `true` when any display region should be redrawn, and clears the dirty flag.
    pub fn take_dirty(&mut self) -> bool {
        self.take_render_dirty() != RenderDirty::None
    }

    /// Consumes a pending hardware shutdown request triggered via [`MenuAction::PowerOff`].
    pub fn take_power_off_request(&mut self) -> bool {
        let requested = self.power_off_requested;
        self.power_off_requested = false;
        requested
    }

    /// Current Badger Maze Hall-of-Fame table kept across game launches.
    #[must_use]
    pub const fn badger_maze_high_scores(&self) -> HighScoreTable {
        self.badger_maze_scores
    }

    /// Loads a persisted Badger Maze Hall-of-Fame table (e.g., from the Raspberry Pi SD card).
    pub fn set_badger_maze_high_scores(&mut self, table: HighScoreTable) {
        self.badger_maze_scores = table;
        if let ActiveGame::BadgerMaze(ref mut session) = self.active_game {
            session.set_high_scores(table);
            self.dirty = RenderDirty::Full;
        }
    }

    /// Consumes a pending Badger Maze high-score snapshot whenever a player commits a new
    /// Hall-of-Fame entry so the host adapter can persist it to SD storage.
    pub fn take_dirty_badger_maze_scores(&mut self) -> Option<HighScoreTable> {
        self.sync_badger_maze_scores();
        if self.badger_maze_scores_dirty {
            self.badger_maze_scores_dirty = false;
            Some(self.badger_maze_scores)
        } else {
            None
        }
    }

    fn sync_badger_maze_scores(&mut self) {
        if let ActiveGame::BadgerMaze(ref mut session) = self.active_game {
            if let Some(name) = session.last_player_name() {
                self.badger_maze_last_name = Some(name);
            }
            if let Some(updated) = session.take_dirty_high_scores() {
                self.badger_maze_scores = updated;
                self.badger_maze_scores_dirty = true;
            }
        }
        if let ActiveGame::BurntBadger(ref mut session) = self.active_game {
            if let Some(updated) = session.take_dirty_progress() {
                self.burnt_badger_progress = updated;
                self.burnt_badger_progress_dirty = true;
            }
        }
    }

    /// Current Burnt Badger campaign progress kept across game launches.
    #[must_use]
    pub const fn burnt_badger_progress(&self) -> CampaignProgress {
        self.burnt_badger_progress
    }

    /// Loads persisted Burnt Badger campaign progress (e.g., from the Raspberry Pi SD card).
    pub fn set_burnt_badger_progress(&mut self, progress: CampaignProgress) {
        self.burnt_badger_progress = progress;
        if let ActiveGame::BurntBadger(ref mut session) = self.active_game {
            session.set_progress(progress);
            self.dirty = RenderDirty::Full;
        }
    }

    /// Consumes a pending Burnt Badger campaign progress snapshot whenever a shift improves stars
    /// or best score so the host adapter can persist it to `badger-store`.
    pub fn take_dirty_burnt_badger_progress(&mut self) -> Option<CampaignProgress> {
        self.sync_badger_maze_scores();
        if self.burnt_badger_progress_dirty {
            self.burnt_badger_progress_dirty = false;
            Some(self.burnt_badger_progress)
        } else {
            None
        }
    }

    /// Currently active centered modal overlay (`None`, `Menu`, or `Controls`).
    #[must_use]
    pub const fn modal(&self) -> ConsoleModal {
        self.modal
    }

    /// Current master console [`AudioVolume`] (`0%..=100%`, default `75%`).
    #[must_use]
    pub const fn audio_volume(&self) -> AudioVolume {
        self.audio_volume.current()
    }

    /// Restores a persisted master console [`AudioVolume`] (e.g. from the Raspberry Pi SD card)
    /// without marking it pending for re-save.
    pub fn restore_audio_volume(&mut self, volume: AudioVolume) {
        if self.audio_volume.restore(volume) && self.is_menu_open() {
            self.dirty = self.dirty.merge(RenderDirty::Modal);
        }
    }

    /// Consumes a pending master console [`AudioVolume`] confirmed via Button 3 (`Confirm`) on
    /// [`MenuAction::Sound`] so the host adapter can persist it to SD storage.
    pub fn take_dirty_audio_volume(&mut self) -> Option<AudioVolume> {
        self.audio_volume.take_pending_save()
    }

    /// Returns `true` when any centered modal overlay is open.
    #[must_use]
    pub const fn is_modal_open(&self) -> bool {
        !matches!(self.modal, ConsoleModal::None)
    }

    /// Returns `true` when the centered `Select` menu modal is currently displayed.
    #[must_use]
    pub const fn is_menu_open(&self) -> bool {
        matches!(self.modal, ConsoleModal::Menu { .. })
    }

    /// Returns `true` when the centered Controller Guide modal is currently displayed.
    #[must_use]
    pub const fn is_help_open(&self) -> bool {
        matches!(self.modal, ConsoleModal::Controls { .. })
    }

    /// Returns `true` when the centered `ABOUT` version & diagnostics modal is currently displayed.
    #[must_use]
    pub const fn is_about_open(&self) -> bool {
        matches!(self.modal, ConsoleModal::About)
    }

    /// Returns the ordered [`MenuAction`] buttons available in the current [`ConsoleMode`].
    #[must_use]
    pub const fn menu_actions(&self) -> &'static [MenuAction] {
        match self.mode {
            ConsoleMode::Launcher => &LAUNCHER_MENU_ACTIONS,
            ConsoleMode::Playing(_) => &GAME_MENU_ACTIONS,
        }
    }

    fn open_modal(&mut self, modal: ConsoleModal, dirty: RenderDirty) -> bool {
        if let Some(game) = self.active_game.as_game_mut() {
            game.suspend_clock();
        }
        self.modal = modal;
        self.exit_hold.reset();
        self.dirty = self.dirty.merge(dirty);
        true
    }

    /// Opens the centered `Select` menu modal (freezes gameplay ticks while open).
    pub fn open_menu(&mut self) -> bool {
        self.open_modal(ConsoleModal::Menu { selected: 0 }, RenderDirty::Modal)
    }

    /// Opens or closes the centered `Select` menu modal (freezes gameplay ticks while open).
    pub fn toggle_menu(&mut self) -> bool {
        if matches!(self.modal, ConsoleModal::None) {
            return self.open_menu();
        }
        self.modal = ConsoleModal::None;
        self.exit_hold.reset();
        self.dirty = RenderDirty::Full;
        true
    }

    /// Toggles the centered Controller Guide modal (freezes gameplay ticks while open).
    pub fn toggle_help(&mut self) -> bool {
        if matches!(self.modal, ConsoleModal::None) {
            if let Some(game) = self.active_game.as_game_mut() {
                game.suspend_clock();
            }
        }
        self.modal = match self.modal {
            ConsoleModal::Controls { .. } => ConsoleModal::None,
            ConsoleModal::None => ConsoleModal::Controls {
                return_to_menu: false,
            },
            ConsoleModal::Menu { .. } | ConsoleModal::About => ConsoleModal::Controls {
                return_to_menu: true,
            },
        };
        self.exit_hold.reset();
        self.dirty = RenderDirty::Full;
        true
    }

    /// Returns `true` when a redraw is pending.
    #[must_use]
    pub const fn is_dirty(&self) -> bool {
        !matches!(self.dirty, RenderDirty::None)
    }

    /// Selects a specific tile index (clamped to `GameId::ALL.len()`), resets the in-tile
    /// slideshow back to the cover art, updates vertical scroll if needed, and schedules the
    /// minimal redraw region (`LauncherSelection` on the same scroll page, `Full` if scrolled).
    pub fn select_index(&mut self, index: usize) -> bool {
        let count = GameId::ALL.len();
        let next = if index >= count { count - 1 } else { index };
        if next == self.selected_index {
            return false;
        }
        let prev = self.selected_index;
        self.selected_index = next;
        self.slideshow_frame = 0;
        self.slideshow_last_ms = None;

        let next_row = next / GRID_COLUMNS;
        let old_scroll = self.scroll_row;
        if next_row < self.scroll_row {
            self.scroll_row = next_row;
        } else if next_row >= self.scroll_row + GRID_VISIBLE_ROWS {
            self.scroll_row = next_row + 1 - GRID_VISIBLE_ROWS;
        }

        let game = GameId::ALL[next];
        if self.preview_reel.game() != game {
            self.preview_reel = GamePreviewReel::for_game(game);
        }
        let region = if self.scroll_row != old_scroll {
            RenderDirty::Full
        } else {
            RenderDirty::LauncherSelection { prev, next }
        };
        self.dirty = self.dirty.merge(region);
        true
    }

    /// Launches the currently selected game fullscreen.
    pub fn launch_selected(&mut self) {
        let game = self.selected_game();
        self.active_game = match game {
            GameId::BadgerMaze => ActiveGame::BadgerMaze(
                BadgerMazeSession::with_language_and_high_scores(
                    LanguageTag::EN,
                    self.badger_maze_scores,
                )
                .with_last_player_name(self.badger_maze_last_name),
            ),
            GameId::BomberBadger => {
                ActiveGame::BomberBadger(BomberBadgerSession::with_monitor_size(
                    LanguageTag::EN,
                    self.connected_gamepads,
                    self.screen_size.0,
                    self.screen_size.1,
                ))
            }
            GameId::BadgerFall => {
                ActiveGame::BadgerFall(BadgerFallSession::with_language(LanguageTag::EN))
            }
            GameId::BadgerKart => {
                ActiveGame::BadgerKart(BadgerKartSession::with_language_and_gamepads(
                    LanguageTag::EN,
                    self.connected_gamepads,
                ))
            }
            GameId::AstroBadger => {
                ActiveGame::AstroBadger(AstroBadgerSession::with_language_and_gamepads(
                    LanguageTag::EN,
                    self.connected_gamepads,
                ))
            }
            GameId::BadgerDig => {
                ActiveGame::BadgerDig(BadgerDigSession::with_language(LanguageTag::EN))
            }
            GameId::BadgerCycles => {
                ActiveGame::BadgerCycles(BadgerCyclesSession::with_language_and_gamepads(
                    LanguageTag::EN,
                    self.connected_gamepads,
                ))
            }
            GameId::BadgerSmash => {
                ActiveGame::BadgerSmash(BadgerSmashSession::with_language_and_gamepads(
                    LanguageTag::EN,
                    self.connected_gamepads,
                ))
            }
            GameId::SuperBadger => {
                ActiveGame::SuperBadger(SuperBadgerSession::with_language(LanguageTag::EN))
            }
            GameId::BadgerAlpine => {
                ActiveGame::BadgerAlpine(BadgerAlpineSession::with_language(LanguageTag::EN))
            }
            GameId::BurntBadger => {
                let mut session =
                    BurntBadgerSession::with_progress(LanguageTag::EN, self.burnt_badger_progress);
                session.set_connected_gamepads(self.connected_gamepads);
                ActiveGame::BurntBadger(session)
            }
            GameId::BadgerSunset => {
                ActiveGame::BadgerSunset(BadgerSunsetSession::with_language_and_gamepads(
                    LanguageTag::EN,
                    self.connected_gamepads,
                ))
            }
            GameId::TombBadger => {
                ActiveGame::TombBadger(TombBadgerSession::with_language(LanguageTag::EN))
            }
            GameId::BadgerZero => {
                ActiveGame::BadgerZero(BadgerZeroSession::with_language_and_gamepads(
                    LanguageTag::EN,
                    self.connected_gamepads,
                ))
            }
        };
        self.mode = ConsoleMode::Playing(game);
        self.exit_hold.reset();
        self.modal = ConsoleModal::None;
        self.dirty = RenderDirty::Full;
    }

    /// Exits any running game and returns to the console tile launcher.
    pub fn return_to_launcher(&mut self) {
        self.sync_badger_maze_scores();
        self.exit_hold.reset();
        let was_modal = self.is_modal_open();
        self.modal = ConsoleModal::None;
        if self.mode != ConsoleMode::Launcher {
            self.active_game = ActiveGame::None;
            self.mode = ConsoleMode::Launcher;
            self.slideshow_frame = 0;
            self.slideshow_last_ms = None;
            self.dirty = RenderDirty::Full;
        } else if was_modal {
            self.dirty = RenderDirty::Full;
        }
    }

    /// Processes one hardware-blind [`ConsoleInput`]; returns `true` when the screen needs redraw.
    pub fn handle_input(&mut self, input: ConsoleInput) -> bool {
        if self.screensaver.is_active() {
            return self.handle_screensaver_input(input);
        }
        if self.input_has_activity(input) {
            self.screensaver.note_activity();
        }
        if matches!(input, ConsoleInput::ToggleHelp) {
            return self.toggle_help();
        }
        if matches!(input, ConsoleInput::ToggleMenu) {
            return self.toggle_menu();
        }
        match self.modal {
            ConsoleModal::Menu { selected } => self.handle_menu_modal_input(selected, input),
            ConsoleModal::Controls { return_to_menu } => {
                self.handle_sub_modal_input(return_to_menu.then_some(MenuAction::Controls), input)
            }
            ConsoleModal::About => self.handle_sub_modal_input(Some(MenuAction::About), input),
            ConsoleModal::None => match self.mode {
                ConsoleMode::Launcher => self.handle_launcher_input(input),
                ConsoleMode::Playing(_) => self.handle_playing_input(input),
            },
        }
    }

    fn input_has_activity(&self, input: ConsoleInput) -> bool {
        match input {
            ConsoleInput::Gamepad(pad) => {
                let slot = usize::from(pad.pad_id());
                slot < MAX_GAMEPADS && gamepad_has_activity(pad, self.prev_pads[slot])
            }
            _ => true,
        }
    }

    fn suspend_active_game_clock(&mut self) {
        if matches!(self.mode, ConsoleMode::Playing(_)) && !self.is_modal_open() {
            if let Some(game) = self.active_game.as_game_mut() {
                game.suspend_clock();
            }
        }
    }

    /// Manually starts the retro disco & New Year's Eve fireworks screensaver immediately, closing
    /// any open modal and suspending active gameplay until woken by user input.
    pub fn start_screensaver(&mut self) {
        self.suspend_active_game_clock();
        self.modal = ConsoleModal::None;
        self.exit_hold.reset();
        self.screensaver.activate_now();
        self.dirty = RenderDirty::Full;
    }

    fn handle_screensaver_input(&mut self, input: ConsoleInput) -> bool {
        match input {
            ConsoleInput::Gamepad(pad) => {
                if usize::from(pad.pad_id()) >= MAX_GAMEPADS {
                    return false;
                }
                let prev = self.latch_pad(pad);
                if gamepad_pressed_any(pad, prev) {
                    self.screensaver.dismiss();
                    self.dirty = RenderDirty::Full;
                    true
                } else {
                    false
                }
            }
            _ => {
                self.screensaver.dismiss();
                self.dirty = RenderDirty::Full;
                true
            }
        }
    }

    /// Advances the idle screensaver, active game simulation, or selected launcher tile's in-tile
    /// slideshow at monotonic OS timestamp `now_ms`. Returns `true` when a new frame should be
    /// rendered.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        match self.screensaver.tick(now_ms) {
            ScreensaverTick::Activated => {
                self.suspend_active_game_clock();
                self.exit_hold.reset();
                self.dirty = RenderDirty::Full;
                return true;
            }
            ScreensaverTick::FrameAdvanced => {
                self.dirty = RenderDirty::Full;
                return true;
            }
            ScreensaverTick::ActiveWaiting => return false,
            ScreensaverTick::Inactive => {}
        }
        if self.is_modal_open() {
            return false;
        }
        if self.mode == ConsoleMode::Launcher {
            match self.slideshow_last_ms {
                None => {
                    self.slideshow_last_ms = Some(now_ms);
                    return false;
                }
                Some(prev) if now_ms.saturating_sub(prev) >= SLIDESHOW_INTERVAL_MS => {
                    self.slideshow_last_ms = Some(now_ms);
                    self.slideshow_frame = (self.slideshow_frame + 1) % SLIDESHOW_FRAME_COUNT;
                    self.dirty = self.dirty.merge(RenderDirty::SelectedTile);
                    return true;
                }
                Some(_) => return false,
            }
        }
        let hold_expired = self.exit_hold.tick(now_ms);
        if matches!(self.mode, ConsoleMode::Playing(_)) && hold_expired {
            self.return_to_launcher();
            return true;
        }
        let changed = self
            .active_game
            .as_game_mut()
            .is_some_and(|game| game.tick_effect(now_ms) != TickEffect::Idle);
        if changed {
            self.dirty = RenderDirty::Full;
        }
        changed
    }

    fn latch_pad(&mut self, pad: GamepadState) -> GamepadState {
        let slot = pad.pad_id() as usize;
        if slot < MAX_GAMEPADS {
            let prev = self.prev_pads[slot];
            self.prev_pads[slot] = pad;
            prev
        } else {
            GamepadState::default()
        }
    }

    fn adjust_audio_volume(&mut self, delta: i8) -> bool {
        if !self.audio_volume.adjust(delta) {
            return false;
        }
        if self.is_menu_open() {
            self.dirty = self.dirty.merge(RenderDirty::Modal);
        }
        true
    }

    fn close_modal(&mut self) -> bool {
        self.modal = ConsoleModal::None;
        self.exit_hold.reset();
        self.dirty = RenderDirty::Full;
        true
    }

    fn activate_menu_action(&mut self, selected: usize) -> bool {
        let actions = self.menu_actions();
        let action = actions[selected.min(actions.len().saturating_sub(1))];
        match action {
            MenuAction::Sound => {
                self.audio_volume.confirm();
                self.close_modal()
            }
            MenuAction::Controls => {
                self.modal = ConsoleModal::Controls {
                    return_to_menu: true,
                };
                self.dirty = RenderDirty::Full;
                true
            }
            MenuAction::About => {
                self.modal = ConsoleModal::About;
                self.dirty = RenderDirty::Full;
                true
            }
            MenuAction::Screensaver => {
                self.start_screensaver();
                true
            }
            MenuAction::ExitGame => {
                self.return_to_launcher();
                true
            }
            MenuAction::PowerOff => {
                self.modal = ConsoleModal::None;
                self.power_off_requested = true;
                self.dirty = RenderDirty::Full;
                true
            }
        }
    }

    fn move_menu_selection(&mut self, selected: usize, delta: isize) -> bool {
        let count = self.menu_actions().len();
        if count <= 1 {
            return false;
        }
        let next = if delta < 0 {
            if selected == 0 {
                count - 1
            } else {
                selected - 1
            }
        } else {
            (selected + 1) % count
        };
        if next == selected {
            return false;
        }
        self.modal = ConsoleModal::Menu { selected: next };
        self.dirty = self.dirty.merge(RenderDirty::Modal);
        true
    }

    fn adjust_focused_menu_action(&mut self, focused: MenuAction, delta: i8) -> bool {
        match focused {
            MenuAction::Sound => self.adjust_audio_volume(delta * 10),
            MenuAction::Screensaver => {
                self.screensaver.cycle_kind(delta);
                if self.is_menu_open() {
                    self.dirty = self.dirty.merge(RenderDirty::Modal);
                }
                true
            }
            _ => false,
        }
    }

    fn handle_menu_modal_input(&mut self, selected: usize, input: ConsoleInput) -> bool {
        let actions = self.menu_actions();
        let focused = actions[selected.min(actions.len().saturating_sub(1))];
        match input {
            ConsoleInput::Up | ConsoleInput::App(AppInput::ArrowUp) => {
                self.move_menu_selection(selected, -1)
            }
            ConsoleInput::Down | ConsoleInput::App(AppInput::ArrowDown) => {
                self.move_menu_selection(selected, 1)
            }
            ConsoleInput::Left | ConsoleInput::App(AppInput::ArrowLeft) => {
                self.adjust_focused_menu_action(focused, -1)
            }
            ConsoleInput::Right | ConsoleInput::App(AppInput::ArrowRight) => {
                self.adjust_focused_menu_action(focused, 1)
            }
            ConsoleInput::Confirm | ConsoleInput::App(AppInput::Enter | AppInput::Char(' ')) => {
                self.activate_menu_action(selected)
            }
            ConsoleInput::MenuBack | ConsoleInput::App(AppInput::Escape) => self.close_modal(),
            ConsoleInput::Gamepad(pad) => {
                let prev = self.latch_pad(pad);

                // Allow exiting gameplay directly via Start+Select or Home even while menu is open.
                if matches!(self.mode, ConsoleMode::Playing(_)) && is_exit_chord(pad) {
                    self.return_to_launcher();
                    return true;
                }

                if pad.up() && !prev.up() {
                    return self.move_menu_selection(selected, -1);
                }
                if pad.down() && !prev.down() {
                    return self.move_menu_selection(selected, 1);
                }
                if pad.left() && !prev.left() {
                    return self.adjust_focused_menu_action(focused, -1);
                }
                if pad.right() && !prev.right() {
                    return self.adjust_focused_menu_action(focused, 1);
                }

                // Select (B9) or B2 (right face button, PS4 Circle) closes the modal.
                if button_pressed(pad, prev, MENU_GAMEPAD_BUTTON)
                    || button_pressed(pad, prev, BACK_GAMEPAD_BUTTON)
                {
                    return self.close_modal();
                }

                // B3 (bottom face button, PS4 Cross) confirms the focused modal button.
                if button_pressed(pad, prev, CONFIRM_GAMEPAD_BUTTON) {
                    return self.activate_menu_action(selected);
                }
                false
            }
            _ => false,
        }
    }

    fn close_sub_modal(&mut self, return_action: Option<MenuAction>) -> bool {
        if let Some(action) = return_action {
            let selected = self
                .menu_actions()
                .iter()
                .position(|&a| a == action)
                .unwrap_or(0);
            self.modal = ConsoleModal::Menu { selected };
        } else {
            self.modal = ConsoleModal::None;
        }
        self.dirty = RenderDirty::Full;
        true
    }

    fn handle_sub_modal_input(
        &mut self,
        return_action: Option<MenuAction>,
        input: ConsoleInput,
    ) -> bool {
        match input {
            ConsoleInput::MenuBack | ConsoleInput::App(AppInput::Escape) => {
                self.close_sub_modal(return_action)
            }
            ConsoleInput::Gamepad(pad) => {
                let prev = self.latch_pad(pad);

                // Allow exiting gameplay directly via Start+Select or Home even while a sub-modal is open.
                if matches!(self.mode, ConsoleMode::Playing(_)) && is_exit_chord(pad) {
                    self.return_to_launcher();
                    return true;
                }

                // Pressing Select (B9) while any modal is open closes the modal completely.
                if button_pressed(pad, prev, MENU_GAMEPAD_BUTTON) {
                    return self.close_modal();
                }

                // B2 (right face button, PS4 Circle) exits/returns from sub-modals.
                if button_pressed(pad, prev, BACK_GAMEPAD_BUTTON) {
                    return self.close_sub_modal(return_action);
                }
                false
            }
            _ => false,
        }
    }

    fn handle_launcher_input(&mut self, input: ConsoleInput) -> bool {
        match input {
            ConsoleInput::Left => {
                let count = GameId::ALL.len();
                let prev = if self.selected_index == 0 {
                    count - 1
                } else {
                    self.selected_index - 1
                };
                self.select_index(prev)
            }
            ConsoleInput::Right => {
                let next = (self.selected_index + 1) % GameId::ALL.len();
                self.select_index(next)
            }
            ConsoleInput::Up => {
                if self.selected_index >= GRID_COLUMNS {
                    self.select_index(self.selected_index - GRID_COLUMNS)
                } else {
                    false
                }
            }
            ConsoleInput::Down => {
                let next = self.selected_index.saturating_add(GRID_COLUMNS);
                if next < GameId::ALL.len() {
                    self.select_index(next)
                } else {
                    false
                }
            }
            ConsoleInput::Confirm => {
                self.launch_selected();
                true
            }
            ConsoleInput::Gamepad(pad) => self.handle_launcher_gamepad(pad),
            ConsoleInput::App(AppInput::ArrowLeft) => {
                self.handle_launcher_input(ConsoleInput::Left)
            }
            ConsoleInput::App(AppInput::ArrowRight) => {
                self.handle_launcher_input(ConsoleInput::Right)
            }
            ConsoleInput::App(AppInput::ArrowUp) => self.handle_launcher_input(ConsoleInput::Up),
            ConsoleInput::App(AppInput::ArrowDown) => {
                self.handle_launcher_input(ConsoleInput::Down)
            }
            ConsoleInput::App(AppInput::Enter | AppInput::Char(' ')) => {
                self.launch_selected();
                true
            }
            ConsoleInput::MenuBack
            | ConsoleInput::ToggleMenu
            | ConsoleInput::ToggleHelp
            | ConsoleInput::App(_) => false,
        }
    }

    fn step_slideshow(&mut self, delta: isize) -> bool {
        if SLIDESHOW_FRAME_COUNT <= 1 {
            return false;
        }
        self.slideshow_frame = if delta < 0 {
            if self.slideshow_frame == 0 {
                SLIDESHOW_FRAME_COUNT - 1
            } else {
                self.slideshow_frame - 1
            }
        } else {
            (self.slideshow_frame + 1) % SLIDESHOW_FRAME_COUNT
        };
        self.slideshow_last_ms = None;
        self.dirty = self.dirty.merge(RenderDirty::SelectedTile);
        true
    }

    fn handle_launcher_gamepad(&mut self, pad: GamepadState) -> bool {
        if usize::from(pad.pad_id()) >= MAX_GAMEPADS {
            return false;
        }
        let prev = self.latch_pad(pad);

        if button_pressed(pad, prev, MENU_GAMEPAD_BUTTON) {
            return self.open_menu();
        }

        let left_edge = pad.left() && !prev.left();
        let right_edge = pad.right() && !prev.right();
        let up_edge = pad.up() && !prev.up();
        let down_edge = pad.down() && !prev.down();
        let confirm_edge = button_pressed(pad, prev, CONFIRM_GAMEPAD_BUTTON);
        let rstick_left_edge = pad.right_stick_left() && !prev.right_stick_left();
        let rstick_right_edge = pad.right_stick_right() && !prev.right_stick_right();

        if left_edge {
            self.handle_launcher_input(ConsoleInput::Left)
        } else if right_edge {
            self.handle_launcher_input(ConsoleInput::Right)
        } else if up_edge {
            self.handle_launcher_input(ConsoleInput::Up)
        } else if down_edge {
            self.handle_launcher_input(ConsoleInput::Down)
        } else if confirm_edge {
            self.launch_selected();
            true
        } else if rstick_left_edge {
            self.step_slideshow(-1)
        } else if rstick_right_edge {
            self.step_slideshow(1)
        } else {
            false
        }
    }

    fn handle_playing_input(&mut self, input: ConsoleInput) -> bool {
        match input {
            ConsoleInput::MenuBack | ConsoleInput::App(AppInput::Escape) => {
                self.return_to_launcher();
                true
            }
            ConsoleInput::ToggleMenu | ConsoleInput::ToggleHelp => false,
            ConsoleInput::Gamepad(pad) => {
                let prev = self.latch_pad(pad);
                // Classic console exit chord: Select (B9) + Start (B10), or Home/Guide (B13).
                if is_exit_chord(pad) {
                    self.return_to_launcher();
                    return true;
                }
                // Select (B9) opens the centered Game Menu modal and freezes gameplay.
                if button_pressed(pad, prev, MENU_GAMEPAD_BUTTON) {
                    return self.open_menu();
                }
                // Right analog stick is strictly a launcher screenshot-switcher and does nothing in-game.
                if pad.dirs() == prev.dirs() && pad.buttons() == prev.buttons() {
                    return false;
                }
                let sanitized = pad.without_right_stick();
                self.exit_hold.observe(sanitized);
                self.deliver_to_active_game(AppInput::Gamepad(sanitized))
            }
            ConsoleInput::Left => self.deliver_to_active_game(AppInput::ArrowLeft),
            ConsoleInput::Right => self.deliver_to_active_game(AppInput::ArrowRight),
            ConsoleInput::Up => self.deliver_to_active_game(AppInput::ArrowUp),
            ConsoleInput::Down => self.deliver_to_active_game(AppInput::ArrowDown),
            ConsoleInput::Confirm => {
                let changed = self
                    .active_game
                    .as_game_mut()
                    .is_some_and(ArcadeGame::handle_confirm);
                self.finish_active_game_input(changed)
            }
            ConsoleInput::App(app_in) => self.deliver_to_active_game(app_in),
        }
    }

    fn deliver_to_active_game(&mut self, input: AppInput) -> bool {
        let changed = self
            .active_game
            .as_game_mut()
            .is_some_and(|game| game.handle_input(input));
        self.finish_active_game_input(changed)
    }

    fn finish_active_game_input(&mut self, changed: bool) -> bool {
        self.sync_badger_maze_scores();
        if let ActiveGame::BadgerKart(ref mut kart) = self.active_game {
            if kart.phase() == KartPhase::Controls {
                let _ = kart.handle_input(AppInput::Escape);
                return self.open_modal(
                    ConsoleModal::Controls {
                        return_to_menu: false,
                    },
                    RenderDirty::Full,
                );
            }
        }
        if changed {
            self.dirty = RenderDirty::Full;
        }
        changed
    }
}

impl Default for ConsoleSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for ConsoleSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        let vol = self.audio_volume.current();
        if vol.is_silent() {
            out.fill([0, 0]);
            return;
        }
        let active = if self.screensaver.is_active() {
            self.screensaver.mix_stereo_i16(out);
            true
        } else if matches!(self.mode, ConsoleMode::Playing(_)) && self.modal == ConsoleModal::None {
            if let Some(game) = self.active_game.as_game_mut() {
                game.mix_stereo_i16(out);
                true
            } else {
                false
            }
        } else {
            false
        };
        if !active {
            out.fill([0, 0]);
        } else if vol != AudioVolume::FULL {
            for frame in out.iter_mut() {
                *frame = vol.scale_frame(*frame);
            }
        }
    }
}
