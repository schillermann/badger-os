//! # `badger-console`
//!
//! Hardware-blind, pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap TV console
//! desktop (`Badger Arcade`) for Badger OS (designed for Raspberry Pi Zero Rev 1.3 HDMI TV output as well
//! as deterministic host/QEMU verification):
//! - Pure black OLED-style background (`#000000`)
//! - Horizontal game preview tiles with procedural zero-heap cover art ([`BuiltinCoverArt`])
//! - Live gameplay screenshot preview strip (3 real stepped snapshots of the selected game via
//!   [`GamePreviewReel`])
//! - Fullscreen aspect-ratio-preserving game mode for `badger-maze`, `bomber-badger`, and
//!   `badger-fall` with uniform `Start + Select` / `Esc` return to the tile launcher.

#![no_std]
#![forbid(unsafe_code)]

pub mod catalog;
mod circus_audio;
mod circus_screensaver;
mod dj_audio;
mod dj_screensaver;
pub mod help;
mod kirmes_audio;
mod kirmes_screensaver;
pub mod layout;
mod miami_audio;
mod miami_screensaver;
mod midnight_audio;
mod midnight_screensaver;
pub mod screen;
mod screensaver;
mod screensaver_audio;
pub mod session;
pub mod storage;
mod tokyo_audio;
mod tokyo_screensaver;
mod ukulele_audio;
mod ukulele_screensaver;

pub use badger_maze::{
    HighScoreEntry, HighScoreTable, PlayerName, HIGH_SCORE_SLOTS, HIGH_SCORE_WIRE_BYTES,
};
pub use burnt_badger::{CampaignProgress, PROGRESS_WIRE_BYTES};
pub use catalog::{
    BuiltinCoverArt, GameId, GameMetadata, GamePreviewReel, ASTRO_BADGER_COVER_ID,
    BADGER_ALPINE_COVER_ID, BADGER_CYCLES_COVER_ID, BADGER_DIG_COVER_ID, BADGER_FALL_COVER_ID,
    BADGER_KART_COVER_ID, BADGER_MAZE_COVER_ID, BADGER_SMASH_COVER_ID, BADGER_SUNSET_COVER_ID,
    BADGER_ZERO_COVER_ID, BOMBER_BADGER_COVER_ID, BURNT_BADGER_COVER_ID, COVER_HEIGHT, COVER_WIDTH,
    SCREENSHOT_COUNT, SUPER_BADGER_COVER_ID, TOMB_BADGER_COVER_ID,
};
pub use help::{
    ControllerHelpArt, ControllerHelpContext, CONTROLLER_HELP_HEIGHT, CONTROLLER_HELP_SURFACE_ID,
    CONTROLLER_HELP_WIDTH,
};
pub use layout::{
    ConsoleLayout, TilePlacement, GRID_COLUMNS, GRID_VISIBLE_ROWS, MAX_VISIBLE_TILES,
};
pub use screen::ConsoleCompositor;
pub use screensaver::{
    ScreensaverKind, SCREENSAVER_ALTERNATE_FRAMES, SCREENSAVER_FRAME_MS, SCREENSAVER_IDLE_MS,
};
pub use session::{
    ConsoleInput, ConsoleModal, ConsoleMode, ConsoleSession, ConsoleStatusBar, MenuAction,
    RenderDirty, UsbLinkSpeed, UsbPollDiag, BACK_GAMEPAD_BUTTON, CONFIRM_GAMEPAD_BUTTON,
    DEFAULT_BUILD_VERSION, GAME_MENU_ACTIONS, LAUNCHER_MENU_ACTIONS, MENU_GAMEPAD_BUTTON,
    SLIDESHOW_FRAME_COUNT, SLIDESHOW_INTERVAL_MS, START_GAMEPAD_BUTTON,
};
pub use storage::{
    ConsoleGameStore, ConsoleSettings, ASTRO_BADGER_DATA_ROOT, BADGER_ALPINE_DATA_ROOT,
    BADGER_CYCLES_DATA_ROOT, BADGER_DIG_DATA_ROOT, BADGER_FALL_DATA_ROOT, BADGER_KART_DATA_ROOT,
    BADGER_MAZE_DATA_ROOT, BADGER_SMASH_DATA_ROOT, BADGER_SUNSET_DATA_ROOT, BADGER_ZERO_DATA_ROOT,
    BOMBER_BADGER_DATA_ROOT, BURNT_BADGER_DATA_ROOT, CONSOLE_SETTINGS_ROOT, SUPER_BADGER_DATA_ROOT,
    TOMB_BADGER_DATA_ROOT,
};
