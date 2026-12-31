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
    BadgerMazeSession, PlayMode, StatusKind, ACTION_NEW_GAME, ACTION_TOGGLE_MUTE, MAX_LIVES,
};
use crate::gamepad_sketch::{GAMEPAD_SURFACE_HEIGHT, GAMEPAD_SURFACE_ID, GAMEPAD_SURFACE_WIDTH};
use crate::maze::{SURFACE_HEIGHT, SURFACE_WIDTH};
use crate::render::BADGER_MAZE_SURFACE_ID;

const EN_HINTS: &[KeyHint] = &[
    KeyHint::new("Arrows / WASD", "Move"),
    KeyHint::new("M", "Sound On/Off"),
    KeyHint::new("R", "New Game"),
    KeyHint::new("Enter", "Start / Restart"),
];

const DE_HINTS: &[KeyHint] = &[
    KeyHint::new("Pfeile / WASD", "Bewegen"),
    KeyHint::new("M", "Ton Ein/Aus"),
    KeyHint::new("R", "Neues Spiel"),
    KeyHint::new("Enter", "Start / Neustart"),
];

/// Immutable localized UI copy for Badger Maze (`EN` default + `DE` translation).
#[derive(Clone, Copy, Debug)]
pub struct BadgerMazeStrings {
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
    status_dying: &'static str,
    status_level_clear: &'static str,
    status_game_over: &'static str,
    hud_score: &'static str,
    hud_high_score: &'static str,
    hud_level: &'static str,
    hud_lives: &'static str,
    entry_title: &'static str,
    entry_prompt: &'static str,
    entry_hint: &'static str,
    hall_title: &'static str,
    player_you: &'static str,
    restart_hint: &'static str,
    sheet: ShortcutSheet,
}

impl BadgerMazeStrings {
    /// English strings (default fallback).
    pub const EN: Self = Self {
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
        status_power: "POWER MODE - SQUASH THE BUGS!",
        status_dying: "CAUGHT BY A BUG!",
        status_level_clear: "LEVEL CLEAR! NEXT MAZE...",
        status_game_over: "GAME OVER",
        hud_score: "SCORE",
        hud_high_score: "HIGH SCORE",
        hud_level: "LVL",
        hud_lives: "LIVES",
        entry_title: "NEW HIGH SCORE!",
        entry_prompt: "ENTER YOUR NAME",
        entry_hint: "B3/ENTER: OK  B2: CANCEL",
        hall_title: "HIGH SCORES",
        player_you: "YOU",
        restart_hint: "START / ENTER",
        sheet: ShortcutSheet::new("BADGER MAZE", EN_HINTS),
    };

    /// German strings (`de`).
    pub const DE: Self = Self {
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
        status_power: "POWER-MODUS - SCHNAPP DIE BUGS!",
        status_dying: "VON EINEM BUG ERWISCHT!",
        status_level_clear: "LEVEL GESCHAFFT! NAECHSTES...",
        status_game_over: "GAME OVER",
        hud_score: "PUNKTE",
        hud_high_score: "HIGH SCORE",
        hud_level: "LVL",
        hud_lives: "LEBEN",
        entry_title: "NEUER REKORD!",
        entry_prompt: "NAME EINGEBEN",
        entry_hint: "B3/ENTER: OK  B2: ABBRECHEN",
        hall_title: "HIGH SCORES",
        player_you: "DU",
        restart_hint: "START / ENTER",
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

    /// Localized Game Over overlay title.
    #[must_use]
    pub const fn game_over_title(self) -> &'static str {
        self.status_game_over
    }

    pub(crate) const fn hud_score(self) -> &'static str {
        self.hud_score
    }

    pub(crate) const fn hud_high_score(self) -> &'static str {
        self.hud_high_score
    }

    pub(crate) const fn hud_level(self) -> &'static str {
        self.hud_level
    }

    pub(crate) const fn hud_lives(self) -> &'static str {
        self.hud_lives
    }

    pub(crate) const fn entry_title(self) -> &'static str {
        self.entry_title
    }

    pub(crate) const fn entry_prompt(self) -> &'static str {
        self.entry_prompt
    }

    pub(crate) const fn entry_hint(self) -> &'static str {
        self.entry_hint
    }

    pub(crate) const fn hall_title(self) -> &'static str {
        self.hall_title
    }

    pub(crate) const fn player_you(self) -> &'static str {
        self.player_you
    }

    pub(crate) const fn restart_hint(self) -> &'static str {
        self.restart_hint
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
            StatusKind::NameEntry | StatusKind::GameOver => None,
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
/// progress sidebar (without a bottom status strip beneath the maze; `GAME OVER`
/// renders centered directly over the game surface).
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

        let mut score_line = LineBuf::<48>::empty();
        let _ = write!(
            score_line,
            "{}: {:06}",
            strings.hud_score,
            self.session.score()
        );

        let mut high_line = LineBuf::<48>::empty();
        let _ = write!(
            high_line,
            "{}: {:06}",
            strings.hud_high_score,
            self.session.high_score()
        );
        if let Some(top) = self.session.high_scores().top_entry() {
            if self.session.high_score() == top.score() {
                let _ = write!(high_line, " {}", top.name().as_str());
            }
        }

        let mut stats_line = LineBuf::<48>::empty();
        let _ = write!(
            stats_line,
            "{}: {:02}  {}: {}",
            strings.hud_level,
            self.session.level(),
            strings.hud_lives,
            self.session.lives().min(MAX_LIVES)
        );

        let mut dots_line = LineBuf::<48>::empty();
        let _ = write!(
            dots_line,
            "{}{}",
            strings.dots_prefix,
            self.session.pellets().remaining()
        );

        let sound_label = if self.session.is_sound_muted() {
            strings.sound_off_btn
        } else {
            strings.sound_on_btn
        };

        // Keep the 304×336 MediaSurface pure playfield (with modal phase overlays only); all
        // arcade indicators (score, high score, level, lives, progress, and live ranking) sit in
        // the right-hand sidebar next to the map.
        let tree = UiTree::empty()
            .with(0, UiNode::heading("BADGER MAZE")?)?
            .with(
                0,
                UiNode::MediaSurface {
                    width: SURFACE_WIDTH,
                    height: SURFACE_HEIGHT,
                    surface_id: BADGER_MAZE_SURFACE_ID,
                },
            )?
            .with(0, UiNode::list(strings.sidebar_title)?)?
            .with(1, UiNode::text(score_line.as_str())?)?
            .with(1, UiNode::text(high_line.as_str())?)?
            .with(1, UiNode::text(stats_line.as_str())?)?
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

        let mut tree = tree.with(0, UiNode::list(strings.hall_title)?)?;
        let ranking = self.session.live_leaderboard();
        for row in ranking.rows().iter().flatten() {
            let mut line = LineBuf::<48>::empty();
            let marker = if row.is_current_player() { "> " } else { "  " };
            let _ = write!(
                line,
                "{}{}. {:<6}  {:06}",
                marker,
                row.rank(),
                row.name().as_str(),
                row.score()
            );
            tree = tree.with(1, UiNode::text(line.as_str())?)?;
        }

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
