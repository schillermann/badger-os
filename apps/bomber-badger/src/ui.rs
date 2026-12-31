//! ADR-001 declarative [`UiTreeSource`] and bilingual (`EN`/`DE`) shortcut sheets for
//! [`BomberBadgerSession`].

use core::fmt::{self, Write};

use badger_abi::{DefaultLocalized, LanguageEntry, LanguageTag};
use badger_compositor::{
    Color, HudInfoEntry, HudInfoList, KeyHint, ShortcutSheet, UiFault, UiNode, UiTree, UiTreeSource,
};

use crate::arena::ArenaDesign;
use crate::engine::{
    BomberBadgerSession, GamePhase, ACTION_DESIGN_NEXT, ACTION_NEXT_ROUND, ACTION_RESET_MATCH,
    ACTION_SHOW_ITEMS, ACTION_START_PAUSE, ACTION_TOGGLE_MUTE, ACTION_WINS_DEC, ACTION_WINS_INC,
};
use crate::entity::ControllerKind;
use crate::scene::{
    BOMBER_BADGER_SURFACE_ID, BOMBER_ROSTER_SURFACE_ID, ROSTER_SURFACE_HEIGHT, ROSTER_SURFACE_WIDTH,
};

const ACCENT_BOMB_UP: Color = Color::rgb(0x52, 0xAE, 0xFF);
const ACCENT_FIRE_UP: Color = Color::rgb(0xFF, 0x7A, 0x38);
const ACCENT_FULL_FIRE: Color = Color::rgb(0xFF, 0x42, 0x42);
const ACCENT_SPEED_UP: Color = Color::rgb(0x48, 0xDF, 0x82);
const ACCENT_BOMB_KICK: Color = Color::rgb(0x4E, 0xD4, 0xEC);
const ACCENT_POWER_GLOVE: Color = Color::rgb(0xFF, 0xB8, 0x44);
const ACCENT_SKULL: Color = Color::rgb(0xC8, 0x6C, 0xFF);

/// English item reference entries displayed in the Bomber Badger Items modal.
pub const ITEM_GUIDE_ENTRIES_EN: &[HudInfoEntry] = &[
    HudInfoEntry::new(
        "BOMB UP",
        "Carry +1 simultaneous bomb (max 10)",
        ACCENT_BOMB_UP,
    ),
    HudInfoEntry::new(
        "FIRE UP",
        "Explosion range +1 tile (max 10)",
        ACCENT_FIRE_UP,
    ),
    HudInfoEntry::new(
        "FULL FIRE",
        "Instant max blast range (10 tiles)",
        ACCENT_FULL_FIRE,
    ),
    HudInfoEntry::new("SPEED UP", "Faster movement speed (max 5)", ACCENT_SPEED_UP),
    HudInfoEntry::new(
        "BOMB KICK",
        "Walk into bombs to kick; B2/E stops",
        ACCENT_BOMB_KICK,
    ),
    HudInfoEntry::new(
        "POWER GLOVE",
        "B2/B4 or E punches bombs over walls",
        ACCENT_POWER_GLOVE,
    ),
    HudInfoEntry::new("SKULL", "Random curse; spreads on contact", ACCENT_SKULL),
];

/// German item reference entries displayed in the Bomber Badger Items modal.
pub const ITEM_GUIDE_ENTRIES_DE: &[HudInfoEntry] = &[
    HudInfoEntry::new(
        "BOMB UP",
        "+1 gleichzeitige Bombe (max. 10)",
        ACCENT_BOMB_UP,
    ),
    HudInfoEntry::new(
        "FIRE UP",
        "Explosionsradius +1 Feld (max. 10)",
        ACCENT_FIRE_UP,
    ),
    HudInfoEntry::new(
        "FULL FIRE",
        "Sofort maximaler Radius (10 Felder)",
        ACCENT_FULL_FIRE,
    ),
    HudInfoEntry::new(
        "SPEED UP",
        "Schnelleres Lauftempo (max. 5)",
        ACCENT_SPEED_UP,
    ),
    HudInfoEntry::new(
        "BOMB KICK",
        "Bomben wegkicken; B2/E stoppt sie",
        ACCENT_BOMB_KICK,
    ),
    HudInfoEntry::new(
        "POWER GLOVE",
        "B2/B4 oder E wirft Bomben ueber Mauern",
        ACCENT_POWER_GLOVE,
    ),
    HudInfoEntry::new(
        "TOTENKOPF",
        "Zufaelliger Fluch; steckt Gegner an",
        ACCENT_SKULL,
    ),
];

const EN_HINTS: &[KeyHint] = &[
    KeyHint::new("D-Pad / Arrows", "Move / Select"),
    KeyHint::new("B1/B3 / Space", "Bomb / Start"),
    KeyHint::new("B2/B4 / E", "Stop Kick / Punch"),
    KeyHint::new("Enter / P", "Start / Pause"),
    KeyHint::new("B9 / R", "Match Setup"),
    KeyHint::new("L1/R1 / M", "Sound On/Off"),
];

const DE_HINTS: &[KeyHint] = &[
    KeyHint::new("Steuerkreuz / Pfeile", "Bewegen / Wahl"),
    KeyHint::new("B1/B3 / Leertaste", "Bombe / Start"),
    KeyHint::new("B2/B4 / E", "Stopp / Faust"),
    KeyHint::new("Enter / P", "Start / Pause"),
    KeyHint::new("B9 / R", "Spiel-Setup"),
    KeyHint::new("L1/R1 / M", "Ton Ein/Aus"),
];

/// Localized button labels (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ButtonCopy {
    pub(crate) start_match: &'static str,
    pub(crate) pause: &'static str,
    pub(crate) resume: &'static str,
    pub(crate) next_round: &'static str,
    pub(crate) reset_match: &'static str,
}

/// Localized phase status lines (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub(crate) struct StatusCopy {
    pub(crate) setup_title: &'static str,
    pub(crate) playing: &'static str,
    pub(crate) paused: &'static str,
    pub(crate) draw: &'static str,
    pub(crate) wins_suffix: &'static str,
}

/// Localized setup modal & champion labels (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ModalCopy {
    pub(crate) design_label: &'static str,
    pub(crate) max_wins_label: &'static str,
    pub(crate) setup_hint: &'static str,
    pub(crate) champion_suffix: &'static str,
    pub(crate) new_match_hint: &'static str,
}

/// Localized roster & arena labels (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub(crate) struct RosterCopy {
    pub(crate) players_title: &'static str,
    pub(crate) ko_tag: &'static str,
    pub(crate) key_tag: &'static str,
    pub(crate) cpu_tag: &'static str,
    pub(crate) design_names: [&'static str; 12],
}

/// Localized sound toggle button labels (2 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub(crate) struct SoundCopy {
    pub(crate) on: &'static str,
    pub(crate) off: &'static str,
}

/// Localized item-guide modal copy and entries (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ItemsCopy {
    pub(crate) button: &'static str,
    pub(crate) title: &'static str,
    pub(crate) close_label: &'static str,
    pub(crate) footer: &'static str,
    pub(crate) entries: &'static [HudInfoEntry],
}

impl ItemsCopy {
    const EN: Self = Self {
        button: "ITEMS",
        title: "ITEMS",
        close_label: "B2: BACK",
        footer: "B2 / ENTER: BACK",
        entries: ITEM_GUIDE_ENTRIES_EN,
    };

    const DE: Self = Self {
        button: "ITEMS",
        title: "ITEMS",
        close_label: "B2: ZURUECK",
        footer: "B2 / ENTER: ZURUECK",
        entries: ITEM_GUIDE_ENTRIES_DE,
    };
}

/// Immutable localized UI copy for Bomber Badger (`EN` default + `DE` translation, 5 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub struct BomberBadgerStrings {
    pub(crate) buttons: ButtonCopy,
    pub(crate) status: StatusCopy,
    pub(crate) modal: ModalCopy,
    pub(crate) roster: RosterCopy,
    pub(crate) sound: SoundCopy,
}

impl BomberBadgerStrings {
    /// English strings (default fallback).
    pub const EN: Self = Self {
        buttons: ButtonCopy {
            start_match: "Start Match",
            pause: "Pause",
            resume: "Resume",
            next_round: "Next Round",
            reset_match: "New Match",
        },
        status: StatusCopy {
            setup_title: "MATCH SETUP",
            playing: "BATTLE!",
            paused: "PAUSED",
            draw: "DRAW!",
            wins_suffix: "WINS!",
        },
        modal: ModalCopy {
            design_label: "STAGE",
            max_wins_label: "MAX WINS",
            setup_hint: "UP/DN  L/R  ENTER: OK",
            champion_suffix: "IS CHAMPION!",
            new_match_hint: "ENTER / B1: NEW MATCH",
        },
        roster: RosterCopy {
            players_title: "PLAYERS",
            ko_tag: "KO",
            key_tag: "KEY",
            cpu_tag: "CPU",
            design_names: [
                "1: NORMAL ZONE",
                "2: WESTERN ZONE",
                "3: BOMB ZONE",
                "4: JUMP ZONE",
                "5: BELT ZONE",
                "6: TUNNEL ZONE",
                "7: DUEL ZONE",
                "8: FLOWER ZONE",
                "9: LIGHT ZONE",
                "10: POWER ZONE",
                "11: WARP ZONE",
                "12: SPEED ZONE",
            ],
        },
        sound: SoundCopy {
            on: "Sound: On",
            off: "Sound: Off",
        },
    };

    /// German strings (`DE`).
    pub const DE: Self = Self {
        buttons: ButtonCopy {
            start_match: "Spiel starten",
            pause: "Pause",
            resume: "Weiter",
            next_round: "Naechste Runde",
            reset_match: "Neues Match",
        },
        status: StatusCopy {
            setup_title: "SPIEL-SETUP",
            playing: "KAMPF!",
            paused: "PAUSIERT",
            draw: "UNENTSCHIEDEN!",
            wins_suffix: "GEWINNT!",
        },
        modal: ModalCopy {
            design_label: "STAGE",
            max_wins_label: "MAX. SIEGE",
            setup_hint: "HOCH/RUNTER  L/R  ENTER: OK",
            champion_suffix: "IST SIEGER!",
            new_match_hint: "ENTER / B1: NEUES MATCH",
        },
        roster: RosterCopy {
            players_title: "SPIELER",
            ko_tag: "KO",
            key_tag: "TAST",
            cpu_tag: "CPU",
            design_names: [
                "1: NORMAL-ZONE",
                "2: WESTERN-ZONE",
                "3: BOMBEN-ZONE",
                "4: SPRUNG-ZONE",
                "5: BAND-ZONE",
                "6: TUNNEL-ZONE",
                "7: DUELL-ZONE",
                "8: BLUMEN-ZONE",
                "9: LICHT-ZONE",
                "10: POWER-ZONE",
                "11: WARP-ZONE",
                "12: TEMPO-ZONE",
            ],
        },
        sound: SoundCopy {
            on: "Ton: Ein",
            off: "Ton: Aus",
        },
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
        Self::shortcut_sheet(language).entries()
    }

    /// Returns the `Alt+?` shortcut sheet for `language`.
    #[must_use]
    pub fn shortcut_sheet(language: LanguageTag) -> ShortcutSheet {
        DefaultLocalized::new(
            LanguageEntry::new(
                LanguageTag::DE,
                ShortcutSheet::new("BOMBER BADGER", DE_HINTS),
            ),
            ShortcutSheet::new("BOMBER BADGER", EN_HINTS),
        )
        .resolve(language)
    }

    /// Localized name of `design`.
    #[must_use]
    pub const fn design_name(self, design: ArenaDesign) -> &'static str {
        self.roster.design_names[design.index()]
    }

    /// Returns localized copy and entries for the Items reference modal.
    #[must_use]
    pub(crate) fn items(language: LanguageTag) -> ItemsCopy {
        DefaultLocalized::new(
            LanguageEntry::new(LanguageTag::DE, ItemsCopy::DE),
            ItemsCopy::EN,
        )
        .resolve(language)
    }

    /// Returns the localized [`HudInfoList`] overlay listing all Bomber Badger items.
    #[must_use]
    pub fn items_overlay(language: LanguageTag) -> HudInfoList {
        let items = Self::items(language);
        HudInfoList::new(items.title, items.close_label, items.footer, items.entries)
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

/// Declarative ADR-001 UI adapter for [`BomberBadgerSession`].
pub struct BomberBadgerUi<'a> {
    session: &'a BomberBadgerSession,
}

impl<'a> BomberBadgerUi<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(session: &'a BomberBadgerSession) -> Self {
        Self { session }
    }
}

impl UiTreeSource for BomberBadgerUi<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let strings = BomberBadgerStrings::for_language(self.session.language());
        let items_copy = BomberBadgerStrings::items(self.session.language());

        let mut heading = StackBuf::<48>::new();
        let _ = write!(
            heading,
            "BOMBER BADGER  {}",
            strings.design_name(self.session.arena_design()),
        );

        let mut status_buf = StackBuf::<48>::new();
        match self.session.phase() {
            GamePhase::Setup { .. } => {
                let _ = write!(status_buf, "{}", strings.status.setup_title);
            }
            GamePhase::Items => {
                let _ = write!(status_buf, "{}", items_copy.title);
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
            GamePhase::MatchOver { winner, .. } => {
                let _ = write!(
                    status_buf,
                    "P{} {}",
                    winner + 1,
                    strings.modal.champion_suffix
                );
            }
        }

        let sound_label = if self.session.is_sound_muted() {
            strings.sound.off
        } else {
            strings.sound.on
        };

        let mut tree = UiTree::empty()
            .with(0, UiNode::heading(heading.as_str())?)?
            .with(
                0,
                UiNode::MediaSurface {
                    width: self.session.surface_width() as u16,
                    height: self.session.surface_height() as u16,
                    surface_id: BOMBER_BADGER_SURFACE_ID,
                },
            )?
            .with(0, UiNode::list(strings.roster.players_title)?)?
            .with(1, UiNode::text(status_buf.as_str())?)?
            .with(
                1,
                UiNode::MediaSurface {
                    width: ROSTER_SURFACE_WIDTH as u16,
                    height: ROSTER_SURFACE_HEIGHT as u16,
                    surface_id: BOMBER_ROSTER_SURFACE_ID,
                },
            )?;

        for (idx, player) in self.session.players().iter().enumerate() {
            let mut row = StackBuf::<48>::new();
            let _ = write!(row, "P{} [", idx + 1);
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
            let _ = write!(
                row,
                "] {}/{}",
                player.stats().wins(),
                self.session.target_wins()
            );
            if !player.is_alive() && self.session.phase() == GamePhase::Playing {
                let _ = write!(row, " ({})", strings.roster.ko_tag);
            }
            tree = tree.with(1, UiNode::text(row.as_str())?)?;
        }

        tree = match self.session.phase() {
            GamePhase::Setup { .. } => {
                let mut design_btn = StackBuf::<48>::new();
                let _ = write!(
                    design_btn,
                    "{}: {}",
                    strings.modal.design_label,
                    strings.design_name(self.session.arena_design())
                );
                let mut wins_dec_btn = StackBuf::<32>::new();
                let _ = write!(
                    wins_dec_btn,
                    "{} - ({})",
                    strings.modal.max_wins_label,
                    self.session.target_wins()
                );
                let mut wins_inc_btn = StackBuf::<32>::new();
                let _ = write!(
                    wins_inc_btn,
                    "{} + ({})",
                    strings.modal.max_wins_label,
                    self.session.target_wins()
                );
                tree.with(1, UiNode::action(design_btn.as_str(), ACTION_DESIGN_NEXT)?)?
                    .with(1, UiNode::action(wins_dec_btn.as_str(), ACTION_WINS_DEC)?)?
                    .with(1, UiNode::action(wins_inc_btn.as_str(), ACTION_WINS_INC)?)?
                    .with(1, UiNode::action(items_copy.button, ACTION_SHOW_ITEMS)?)?
                    .with(
                        1,
                        UiNode::action(strings.buttons.start_match, ACTION_START_PAUSE)?,
                    )?
            }
            GamePhase::Items => tree
                .with(1, UiNode::action(items_copy.button, ACTION_SHOW_ITEMS)?)?
                .with(
                    1,
                    UiNode::action(strings.buttons.start_match, ACTION_START_PAUSE)?,
                )?,
            GamePhase::Playing => tree
                .with(
                    1,
                    UiNode::action(strings.buttons.pause, ACTION_START_PAUSE)?,
                )?
                .with(
                    1,
                    UiNode::action(strings.buttons.reset_match, ACTION_RESET_MATCH)?,
                )?,
            GamePhase::Paused => tree
                .with(
                    1,
                    UiNode::action(strings.buttons.resume, ACTION_START_PAUSE)?,
                )?
                .with(
                    1,
                    UiNode::action(strings.buttons.reset_match, ACTION_RESET_MATCH)?,
                )?,
            GamePhase::RoundOver { .. } => tree
                .with(
                    1,
                    UiNode::action(strings.buttons.next_round, ACTION_NEXT_ROUND)?,
                )?
                .with(
                    1,
                    UiNode::action(strings.buttons.reset_match, ACTION_RESET_MATCH)?,
                )?,
            GamePhase::MatchOver { .. } => tree.with(
                1,
                UiNode::action(strings.buttons.reset_match, ACTION_RESET_MATCH)?,
            )?,
        };

        tree.with(1, UiNode::action(sound_label, ACTION_TOGGLE_MUTE)?)
    }
}
