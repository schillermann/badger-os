//! ADR-001 declarative [`UiTreeSource`] and bilingual (`EN`/`DE`) shortcut sheets for
//! [`BombermanSession`].

use core::fmt::{self, Write};

use badger_abi::{DefaultLocalized, LanguageEntry, LanguageTag};
use badger_compositor::{KeyHint, ShortcutSheet, UiFault, UiNode, UiTree, UiTreeSource};

use crate::arena::{SURFACE_HEIGHT, SURFACE_WIDTH};
use crate::engine::{
    BombermanSession, GamePhase, ACTION_NEXT_ROUND, ACTION_RESET_MATCH, ACTION_START_PAUSE,
    ACTION_TOGGLE_MUTE,
};
use crate::entity::ControllerKind;
use crate::render::BOMBERMAN_SURFACE_ID;

const EN_HINTS: &[KeyHint] = &[
    KeyHint::new("D-Pad / Arrows", "Move"),
    KeyHint::new("B1-B4 / Space", "Drop Bomb"),
    KeyHint::new("B10 / Enter", "Start / Pause"),
    KeyHint::new("B9 / R", "Reset Match"),
    KeyHint::new("L1/R1 / M", "Sound On/Off"),
];

const DE_HINTS: &[KeyHint] = &[
    KeyHint::new("Steuerkreuz / Pfeile", "Bewegen"),
    KeyHint::new("B1-B4 / Leertaste", "Bombe legen"),
    KeyHint::new("B10 / Enter", "Start / Pause"),
    KeyHint::new("B9 / R", "Neues Match"),
    KeyHint::new("L1/R1 / M", "Ton Ein/Aus"),
];

/// Localized button labels (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
struct ButtonCopy {
    start: &'static str,
    pause: &'static str,
    resume: &'static str,
    next_round: &'static str,
    reset_match: &'static str,
}

/// Localized phase status lines (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
struct StatusCopy {
    ready: &'static str,
    playing: &'static str,
    paused: &'static str,
    draw: &'static str,
    wins_suffix: &'static str,
}

/// Localized roster & sound labels (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
struct RosterCopy {
    arena_title: &'static str,
    ko_tag: &'static str,
    key_tag: &'static str,
    cpu_tag: &'static str,
    color_names: [&'static str; 4],
}

/// Immutable localized UI copy for Bomberman (`EN` default + `DE` translation, 5 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub struct BombermanStrings {
    round_label: &'static str,
    buttons: ButtonCopy,
    status: StatusCopy,
    roster: RosterCopy,
    sound_and_sheet: (&'static str, &'static str, ShortcutSheet),
}

impl BombermanStrings {
    /// English strings (default fallback).
    pub const EN: Self = Self {
        round_label: "ROUND",
        buttons: ButtonCopy {
            start: "Start",
            pause: "Pause",
            resume: "Resume",
            next_round: "Next Round",
            reset_match: "Reset Match",
        },
        status: StatusCopy {
            ready: "READY - PRESS START OR BOMB",
            playing: "BATTLE!",
            paused: "PAUSED",
            draw: "DRAW!",
            wins_suffix: "WINS!",
        },
        roster: RosterCopy {
            arena_title: "BATTLE ARENA",
            ko_tag: "KO",
            key_tag: "KEY",
            cpu_tag: "CPU",
            color_names: ["WHT", "BLK", "RED", "BLU"],
        },
        sound_and_sheet: (
            "Sound: On",
            "Sound: Off",
            ShortcutSheet::new("BOMBERMAN", EN_HINTS),
        ),
    };

    /// German strings (`DE`).
    pub const DE: Self = Self {
        round_label: "RUNDE",
        buttons: ButtonCopy {
            start: "Start",
            pause: "Pause",
            resume: "Weiter",
            next_round: "Neue Runde",
            reset_match: "Neues Match",
        },
        status: StatusCopy {
            ready: "BEREIT - START ODER BOMBE",
            playing: "KAMPF!",
            paused: "PAUSIERT",
            draw: "UNENTSCHIEDEN!",
            wins_suffix: "GEWINNT!",
        },
        roster: RosterCopy {
            arena_title: "KAMPFARENA",
            ko_tag: "KO",
            key_tag: "TAST",
            cpu_tag: "CPU",
            color_names: ["WSS", "SCH", "ROT", "BLA"],
        },
        sound_and_sheet: (
            "Ton: Ein",
            "Ton: Aus",
            ShortcutSheet::new("BOMBERMAN", DE_HINTS),
        ),
    };

    /// Resolves localized strings for `language` (`DE` or `EN` default).
    #[must_use]
    pub fn for_language(language: LanguageTag) -> Self {
        DefaultLocalized::new(LanguageEntry::new(LanguageTag::DE, Self::DE), Self::EN)
            .resolve(language)
    }

    /// Returns bottom command bar hints for `language`.
    #[must_use]
    pub fn command_hints(language: LanguageTag) -> &'static [KeyHint] {
        Self::for_language(language).sound_and_sheet.2.entries()
    }

    /// Returns the `Alt+?` shortcut sheet for `language`.
    #[must_use]
    pub fn shortcut_sheet(language: LanguageTag) -> ShortcutSheet {
        Self::for_language(language).sound_and_sheet.2
    }
}

/// Small zero-heap stack string formatter (`N` bytes).
struct StackBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for StackBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let avail = N.saturating_sub(self.len);
        let take = bytes.len().min(avail);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        Ok(())
    }
}

/// Declarative ADR-001 UI adapter for [`BombermanSession`].
pub struct BombermanUi<'a> {
    session: &'a BombermanSession,
}

impl<'a> BombermanUi<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(session: &'a BombermanSession) -> Self {
        Self { session }
    }
}

impl UiTreeSource for BombermanUi<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let strings = BombermanStrings::for_language(self.session.language());

        let mut heading = StackBuf::<48>::new();
        let _ = write!(
            heading,
            "BOMBERMAN  {} {}",
            strings.round_label,
            self.session.round_number(),
        );

        let mut status_buf = StackBuf::<48>::new();
        match self.session.phase() {
            GamePhase::Ready => {
                let _ = write!(status_buf, "{}", strings.status.ready);
            }
            GamePhase::Playing => {
                let _ = write!(status_buf, "{}", strings.status.playing);
            }
            GamePhase::Paused => {
                let _ = write!(status_buf, "{}", strings.status.paused);
            }
            GamePhase::RoundOver { winner: None } => {
                let _ = write!(status_buf, "{}", strings.status.draw);
            }
            GamePhase::RoundOver { winner: Some(id) } => {
                let _ = write!(status_buf, "P{} {}", id + 1, strings.status.wins_suffix);
            }
        }

        let sound_label = if self.session.is_sound_muted() {
            strings.sound_and_sheet.1
        } else {
            strings.sound_and_sheet.0
        };

        let mut tree = UiTree::empty()
            .with(0, UiNode::heading(heading.as_str())?)?
            .with(
                0,
                UiNode::MediaSurface {
                    width: SURFACE_WIDTH as u16,
                    height: SURFACE_HEIGHT as u16,
                    surface_id: BOMBERMAN_SURFACE_ID,
                },
            )?
            .with(0, UiNode::list(strings.roster.arena_title)?)?
            .with(1, UiNode::text(status_buf.as_str())?)?;

        for (idx, player) in self.session.players().iter().enumerate() {
            let mut row = StackBuf::<48>::new();
            let _ = write!(row, "P{} {} [", idx + 1, strings.roster.color_names[idx]);
            match player.controller() {
                ControllerKind::Gamepad(pad) => {
                    let _ = write!(row, "PAD {}", pad + 1);
                }
                ControllerKind::Keyboard => {
                    let _ = write!(row, "{}", strings.roster.key_tag);
                }
                ControllerKind::Cpu => {
                    let _ = write!(row, "{}", strings.roster.cpu_tag);
                }
            }
            let _ = write!(row, "] W:{}", player.stats().wins());
            if !player.is_alive() {
                let _ = write!(row, " ({})", strings.roster.ko_tag);
            }
            tree = tree.with(1, UiNode::text(row.as_str())?)?;
        }

        tree = match self.session.phase() {
            GamePhase::Ready => tree
                .with(
                    1,
                    UiNode::action(strings.buttons.start, ACTION_START_PAUSE)?,
                )?
                .with(
                    1,
                    UiNode::action(strings.buttons.next_round, ACTION_NEXT_ROUND)?,
                )?,
            GamePhase::Playing => tree
                .with(
                    1,
                    UiNode::action(strings.buttons.pause, ACTION_START_PAUSE)?,
                )?
                .with(
                    1,
                    UiNode::action(strings.buttons.next_round, ACTION_NEXT_ROUND)?,
                )?,
            GamePhase::Paused => tree
                .with(
                    1,
                    UiNode::action(strings.buttons.resume, ACTION_START_PAUSE)?,
                )?
                .with(
                    1,
                    UiNode::action(strings.buttons.next_round, ACTION_NEXT_ROUND)?,
                )?,
            GamePhase::RoundOver { .. } => tree.with(
                1,
                UiNode::action(strings.buttons.next_round, ACTION_NEXT_ROUND)?,
            )?,
        };

        tree.with(
            1,
            UiNode::action(strings.buttons.reset_match, ACTION_RESET_MATCH)?,
        )?
        .with(1, UiNode::action(sound_label, ACTION_TOGGLE_MUTE)?)
    }
}
