//! ADR-001 declarative [`UiTreeSource`] and bilingual (`EN`/`DE`) shortcut sheets for
//! [`BadgerMazeSession`].
//!
//! Keeps keyboard shortcuts strictly in the trusted bottom command bar + `Alt+?` sheet (zero
//! duplicate shortcut prose inside the card), dedicating the sidebar purely to touch/pointer
//! actions and live level progress.

use core::fmt::{self, Write};

use badger_abi::{DefaultLocalized, LanguageEntry, LanguageTag};
use badger_compositor::{KeyHint, ShortcutSheet, UiFault, UiNode, UiTree, UiTreeSource};

use crate::engine::{
    BadgerMazeSession, GamePhase, PlayMode, StatusKind, ACTION_NEW_GAME, ACTION_TOGGLE_MUTE,
    ACTION_TOGGLE_PAUSE,
};
use crate::gamepad_sketch::{GAMEPAD_SURFACE_HEIGHT, GAMEPAD_SURFACE_ID, GAMEPAD_SURFACE_WIDTH};
use crate::maze::{SURFACE_HEIGHT, SURFACE_WIDTH};
use crate::render::BADGER_MAZE_SURFACE_ID;

const EN_HINTS: &[KeyHint] = &[
    KeyHint::new("Arrows / WASD", "Move"),
    KeyHint::new("Space / P", "Pause / Resume"),
    KeyHint::new("M", "Sound On/Off"),
    KeyHint::new("R", "New Game"),
    KeyHint::new("Enter", "Start / Restart"),
];

const DE_HINTS: &[KeyHint] = &[
    KeyHint::new("Pfeile / WASD", "Bewegen"),
    KeyHint::new("Leertaste / P", "Pause / Weiter"),
    KeyHint::new("M", "Ton Ein/Aus"),
    KeyHint::new("R", "Neues Spiel"),
    KeyHint::new("Enter", "Start / Neustart"),
];

/// Immutable localized UI copy for Badger Maze (`EN` default + `DE` translation).
#[derive(Clone, Copy, Debug)]
pub struct BadgerMazeStrings {
    score_label: &'static str,
    best_label: &'static str,
    level_label: &'static str,
    lives_label: &'static str,
    pause_btn: &'static str,
    resume_btn: &'static str,
    new_game_btn: &'static str,
    sound_on_btn: &'static str,
    sound_off_btn: &'static str,
    sidebar_title: &'static str,
    dots_prefix: &'static str,
    mode_power: &'static str,
    mode_scatter: &'static str,
    mode_chase: &'static str,
    status_ready: &'static str,
    status_playing: &'static str,
    status_power: &'static str,
    status_paused: &'static str,
    status_dying: &'static str,
    status_level_clear: &'static str,
    status_game_over: &'static str,
    sheet: ShortcutSheet,
}

impl BadgerMazeStrings {
    /// English strings (default fallback).
    pub const EN: Self = Self {
        score_label: "SCORE",
        best_label: "BEST",
        level_label: "LVL",
        lives_label: "LIVES",
        pause_btn: "Pause",
        resume_btn: "Resume",
        new_game_btn: "New Game",
        sound_on_btn: "Sound: On",
        sound_off_btn: "Sound: Off",
        sidebar_title: "ARCADE",
        dots_prefix: "Dots left: ",
        mode_power: "Mode: POWER!",
        mode_scatter: "Mode: SCATTER",
        mode_chase: "Mode: CHASE",
        status_ready: "READY",
        status_playing: "PLAYING",
        status_power: "POWER MODE - EAT THE GHOSTS!",
        status_paused: "PAUSED",
        status_dying: "CAUGHT BY A GHOST!",
        status_level_clear: "LEVEL CLEAR! NEXT MAZE...",
        status_game_over: "GAME OVER",
        sheet: ShortcutSheet::new("BADGER MAZE", EN_HINTS),
    };

    /// German strings (`de`).
    pub const DE: Self = Self {
        score_label: "PUNKTE",
        best_label: "REKORD",
        level_label: "LVL",
        lives_label: "LEBEN",
        pause_btn: "Pause",
        resume_btn: "Weiter",
        new_game_btn: "Neues Spiel",
        sound_on_btn: "Ton: Ein",
        sound_off_btn: "Ton: Aus",
        sidebar_title: "SPIEL",
        dots_prefix: "Punkte offen: ",
        mode_power: "Modus: POWER!",
        mode_scatter: "Modus: STREUEN",
        mode_chase: "Modus: JAGD",
        status_ready: "BEREIT",
        status_playing: "SPIEL LAEUFT",
        status_power: "POWER-MODUS - FRISS DIE GEISTER!",
        status_paused: "PAUSIERT",
        status_dying: "VON EINEM GEIST ERWISCHT!",
        status_level_clear: "LEVEL GESCHAFFT! NAECHSTES...",
        status_game_over: "GAME OVER",
        sheet: ShortcutSheet::new("BADGER MAZE", DE_HINTS),
    };

    /// Resolves localized strings for `language` with deterministic English fallback.
    #[must_use]
    pub fn for_language(language: LanguageTag) -> Self {
        DefaultLocalized::new(LanguageEntry::new(LanguageTag::DE, Self::DE), Self::EN)
            .resolve(language)
    }

    /// Mode-specific shortcut reference sheet for `Alt+?` and the bottom command bar.
    #[must_use]
    pub const fn shortcut_sheet(self) -> ShortcutSheet {
        self.sheet
    }

    /// Localized centered banner text rendered directly over the maze for overlay phases
    /// (`Paused` / `GameOver`), or `None` during active play.
    #[must_use]
    pub const fn overlay_label(self, phase: GamePhase) -> Option<&'static str> {
        match phase {
            GamePhase::Paused => Some(self.status_paused),
            GamePhase::GameOver => Some(self.status_game_over),
            _ => None,
        }
    }

    const fn mode_label(self, mode: PlayMode) -> &'static str {
        match mode {
            PlayMode::Power => self.mode_power,
            PlayMode::Scatter => self.mode_scatter,
            PlayMode::Chase => self.mode_chase,
        }
    }

    const fn sidebar_status(self, status: StatusKind) -> Option<&'static str> {
        match status {
            StatusKind::Ready => Some(self.status_ready),
            StatusKind::Playing => Some(self.status_playing),
            StatusKind::Power => Some(self.status_power),
            StatusKind::Dying => Some(self.status_dying),
            StatusKind::LevelClear => Some(self.status_level_clear),
            StatusKind::Paused | StatusKind::GameOver => None,
        }
    }
}

/// Zero-heap stack text writer for bounded UI strings.
struct LineBuf<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> LineBuf<N> {
    const fn empty() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for LineBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let avail = N.saturating_sub(self.len);
        let mut take = s.len().min(avail);
        while take > 0 && !s.is_char_boundary(take) {
            take -= 1;
        }
        self.bytes[self.len..self.len + take].copy_from_slice(&s.as_bytes()[..take]);
        self.len += take;
        Ok(())
    }
}

/// ADR-001 declarative [`UiTreeSource`] presenting [`BadgerMazeSession`] with its full-height
/// capability-gated `304×336` [`UiNode::MediaSurface`] and tactile touch controls + live
/// progress sidebar (without a bottom status strip beneath the maze; `PAUSED` / `GAME OVER`
/// render centered directly over the game surface).
#[derive(Clone, Copy)]
pub struct BadgerMazeUi<'a> {
    session: &'a BadgerMazeSession,
}

impl<'a> BadgerMazeUi<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(session: &'a BadgerMazeSession) -> Self {
        Self { session }
    }
}

impl UiTreeSource for BadgerMazeUi<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let strings = BadgerMazeStrings::for_language(self.session.language());

        let mut header = LineBuf::<96>::empty();
        let _ = write!(
            header,
            "{} {:05}  {} {:05}  {} {}  {} {}",
            strings.score_label,
            self.session.score(),
            strings.best_label,
            self.session.high_score(),
            strings.level_label,
            self.session.level(),
            strings.lives_label,
            self.session.lives(),
        );

        let mut dots_line = LineBuf::<48>::empty();
        let _ = write!(
            dots_line,
            "{}{}",
            strings.dots_prefix,
            self.session.pellets().remaining()
        );

        let pause_label = if self.session.phase() == GamePhase::Paused {
            strings.resume_btn
        } else {
            strings.pause_btn
        };
        let sound_label = if self.session.is_sound_muted() {
            strings.sound_off_btn
        } else {
            strings.sound_on_btn
        };

        let tree = UiTree::empty()
            .with(0, UiNode::heading(header.as_str())?)?
            .with(
                0,
                UiNode::MediaSurface {
                    width: SURFACE_WIDTH,
                    height: SURFACE_HEIGHT,
                    surface_id: BADGER_MAZE_SURFACE_ID,
                },
            )?
            .with(0, UiNode::list(strings.sidebar_title)?)?
            .with(1, UiNode::action(pause_label, ACTION_TOGGLE_PAUSE)?)?
            .with(1, UiNode::action(strings.new_game_btn, ACTION_NEW_GAME)?)?
            .with(1, UiNode::action(sound_label, ACTION_TOGGLE_MUTE)?)?
            .with(
                1,
                UiNode::Progress {
                    done: self.session.pellets().progress_tenths(),
                    total: 10,
                },
            )?
            .with(1, UiNode::text(dots_line.as_str())?)?
            .with(
                1,
                UiNode::text(strings.mode_label(self.session.play_mode()))?,
            )?;

        let tree = match strings.sidebar_status(self.session.status_kind()) {
            Some(status) => tree.with(1, UiNode::text(status)?)?,
            None => tree,
        };

        tree.with(
            1,
            UiNode::MediaSurface {
                width: GAMEPAD_SURFACE_WIDTH,
                height: GAMEPAD_SURFACE_HEIGHT,
                surface_id: GAMEPAD_SURFACE_ID,
            },
        )
    }
}

impl BadgerMazeSession {
    /// Builds the declarative ADR-001 [`UiTree`] for the current game frame.
    pub fn ui_tree(&self) -> Result<UiTree, UiFault> {
        BadgerMazeUi::new(self).ui_tree()
    }

    /// Contextual shortcut hints for the compositor bottom command bar.
    #[must_use]
    pub fn command_hints(&self) -> &'static [KeyHint] {
        BadgerMazeStrings::for_language(self.language())
            .shortcut_sheet()
            .entries()
    }

    /// Complete shortcut reference sheet for `Alt+?`.
    #[must_use]
    pub fn shortcut_sheet(&self) -> ShortcutSheet {
        BadgerMazeStrings::for_language(self.language()).shortcut_sheet()
    }
}
