//! Declarative [`UiTreeSource`], compositor [`GameHud`], and bilingual (`EN`/`DE`) strings &
//! shortcut sheets for [`BadgerKartSession`].

use badger_abi::LanguageTag;
use badger_compositor::{
    Color, GameHud, HudChampionBanner, HudInfoEntry, HudInfoList, HudMatchSetup, HudOverlay,
    HudSetupOption, HudText, KeyHint, ShortcutSheet, UiFault, UiNode, UiTree, UiTreeSource,
};

use crate::engine::{
    BadgerKartSession, GamePhase, ACTION_CLASS_NEXT, ACTION_NEXT_RACE, ACTION_RESET_CUP,
    ACTION_SHOW_CONTROLS, ACTION_SHOW_ITEMS, ACTION_START_PAUSE, ACTION_TOGGLE_MUTE,
    ACTION_TRACK_NEXT,
};
use crate::entity::racer_outfit;
use crate::mode7::BADGER_KART_SURFACE_ID;
use crate::track::{TrackId, SURFACE_HEIGHT, SURFACE_WIDTH};

const ACCENT_GOLD: Color = Color::rgb(255, 208, 42);
const ACCENT_BERRY: Color = Color::rgb(255, 86, 92);
const ACCENT_BANANA: Color = Color::rgb(255, 224, 38);
const ACCENT_SHELL: Color = Color::rgb(52, 214, 84);
const ACCENT_RED_SHELL: Color = Color::rgb(238, 52, 58);
const ACCENT_STAR: Color = Color::rgb(255, 216, 48);
const ACCENT_LIGHTNING: Color = Color::rgb(122, 220, 255);
const ACCENT_FEATHER: Color = Color::rgb(255, 198, 84);
const ACCENT_GHOST: Color = Color::rgb(198, 222, 255);

/// English item reference entries displayed in the Badger Kart Items modal.
pub const ITEM_GUIDE_ENTRIES: &[HudInfoEntry] = &[
    HudInfoEntry::new(
        "TURBO BERRY",
        "Instant speed boost, ignores off-road",
        ACCENT_BERRY,
    ),
    HudInfoEntry::new("BANANA", "Drop behind to spin out rivals", ACCENT_BANANA),
    HudInfoEntry::new(
        "BADGER SHELL",
        "Fires ahead, bounces & spins rivals",
        ACCENT_SHELL,
    ),
    HudInfoEntry::new(
        "RED SHELL",
        "Homing shell locks onto rivals ahead",
        ACCENT_RED_SHELL,
    ),
    HudInfoEntry::new(
        "SUPER STAR",
        "Invincible rainbow speed, knocks rivals",
        ACCENT_STAR,
    ),
    HudInfoEntry::new(
        "LIGHTNING",
        "Zaps, spins & shrinks all rival karts",
        ACCENT_LIGHTNING,
    ),
    HudInfoEntry::new(
        "FEATHER",
        "High leap over hazards & off-road",
        ACCENT_FEATHER,
    ),
    HudInfoEntry::new(
        "GHOST",
        "Phase through hazards & steal an item",
        ACCENT_GHOST,
    ),
];

/// English controls reference entries displayed in the Badger Kart Controls modal.
pub const CONTROLS_GUIDE_ENTRIES: &[HudInfoEntry] = &[
    HudInfoEntry::new(
        "STEER",
        "D-Pad / Stick Left-Right, A/D, Arrows",
        ACCENT_LIGHTNING,
    ),
    HudInfoEntry::new("ACCELERATE", "R2 trigger, Up or W", ACCENT_SHELL),
    HudInfoEntry::new("BRAKE / REVERSE", "L2 trigger, Down or S", ACCENT_RED_SHELL),
    HudInfoEntry::new(
        "HOP & DRIFT",
        "L1 or Space (hold for Mini-Turbo)",
        ACCENT_GOLD,
    ),
    HudInfoEntry::new("USE ITEM", "R1, E or X", ACCENT_FEATHER),
    HudInfoEntry::new("PAUSE", "B10 (Start), P or Enter", ACCENT_GHOST),
    HudInfoEntry::new(
        "RACE SETUP / MUTE",
        "B9 (Select) or R, M toggles sound",
        ACCENT_BANANA,
    ),
];

const EN_HINTS: &[KeyHint] = &[
    KeyHint::new("Left/Right / A/D", "Steer"),
    KeyHint::new("Up/W / R2", "Accelerate"),
    KeyHint::new("Down/S / L2", "Brake / Reverse"),
    KeyHint::new("Space / L1", "Hop & Drift"),
    KeyHint::new("E/X / R1", "Use Item"),
    KeyHint::new("P / Enter / B10", "Pause / Confirm"),
    KeyHint::new("R / B9", "Race Setup"),
    KeyHint::new("M", "Sound On/Off"),
];

const DE_HINTS: &[KeyHint] = &[
    KeyHint::new("Links/Rechts / A/D", "Lenken"),
    KeyHint::new("Hoch/W / R2", "Gas geben"),
    KeyHint::new("Runter/S / L2", "Bremsen / Rueckwaerts"),
    KeyHint::new("Leertaste / L1", "Huepfen & Drift"),
    KeyHint::new("E/X / R1", "Item nutzen"),
    KeyHint::new("P / Enter / B10", "Pause / Bestaetigen"),
    KeyHint::new("R / B9", "Renn-Setup"),
    KeyHint::new("M", "Ton Ein/Aus"),
];

/// Bilingual (`EN`/`DE`) UI copy and shortcut helper for Badger Kart.
#[derive(Clone, Copy, Debug)]
pub struct BadgerKartStrings {
    pub title: &'static str,
    pub setup_title: &'static str,
    pub track_label: &'static str,
    pub class_label: &'static str,
    pub items_button: &'static str,
    pub controls_button: &'static str,
    pub start_button: &'static str,
    pub setup_hint: &'static str,
    pub paused: &'static str,
    pub next_race: &'static str,
    pub reset_cup: &'static str,
    pub start: &'static str,
    pub pause: &'static str,
    pub resume: &'static str,
    pub sound_on: &'static str,
    pub sound_off: &'static str,
    pub winner_suffix: &'static str,
    pub champion_suffix: &'static str,
    pub new_cup_hint: &'static str,
}

impl BadgerKartStrings {
    #[must_use]
    pub const fn for_language(language: LanguageTag) -> Self {
        match language {
            LanguageTag::DE => Self {
                title: "Badger Kart",
                setup_title: "BADGER KART",
                track_label: "STRECKE",
                class_label: "KLASSE",
                items_button: "ITEMS",
                controls_button: "CONTROLS",
                start_button: "START",
                setup_hint: "PFEILE WAHL  ENTER/B3 OK",
                paused: "PAUSE",
                next_race: "Naechstes Rennen",
                reset_cup: "Neuer Cup",
                start: "Rennen starten",
                pause: "Pause",
                resume: "Weiter",
                sound_on: "Ton: Ein",
                sound_off: "Ton: Aus",
                winner_suffix: "GEWINNT!",
                champion_suffix: "GRAND-PRIX-SIEGER!",
                new_cup_hint: "ENTER / B3 FUER NEUEN CUP",
            },
            _ => Self {
                title: "Badger Kart",
                setup_title: "BADGER KART",
                track_label: "TRACK",
                class_label: "CLASS",
                items_button: "ITEMS",
                controls_button: "CONTROLS",
                start_button: "START",
                setup_hint: "ARROWS SELECT  ENTER/B3 OK",
                paused: "PAUSED",
                next_race: "Next Race",
                reset_cup: "New Cup",
                start: "Start Race",
                pause: "Pause",
                resume: "Resume",
                sound_on: "Sound: On",
                sound_off: "Sound: Off",
                winner_suffix: "WINS!",
                champion_suffix: "GRAND PRIX CHAMPION!",
                new_cup_hint: "PRESS ENTER / B3 FOR NEW CUP",
            },
        }
    }

    #[must_use]
    pub const fn track_name(language: LanguageTag, track: TrackId) -> &'static str {
        match language {
            LanguageTag::DE => track.name_de(),
            _ => track.name_en(),
        }
    }

    #[must_use]
    pub const fn command_hints(language: LanguageTag) -> &'static [KeyHint] {
        match language {
            LanguageTag::DE => DE_HINTS,
            _ => EN_HINTS,
        }
    }

    #[must_use]
    pub const fn shortcut_sheet(language: LanguageTag) -> ShortcutSheet {
        match language {
            LanguageTag::DE => ShortcutSheet::new("Badger Kart – Steuerung", DE_HINTS),
            _ => ShortcutSheet::new("Badger Kart – Controls", EN_HINTS),
        }
    }
}

const fn info_overlay(title: &'static str, entries: &'static [HudInfoEntry]) -> HudOverlay {
    HudOverlay::InfoList(HudInfoList::new(
        title,
        "B2: BACK",
        "B2 / ENTER: BACK",
        entries,
    ))
}

/// Declarative Desktop [`UiTreeSource`] and compositor [`GameHud`] view for [`BadgerKartSession`].
pub struct BadgerKartUi<'a> {
    session: &'a BadgerKartSession,
}

impl<'a> BadgerKartUi<'a> {
    #[must_use]
    pub const fn new(session: &'a BadgerKartSession) -> Self {
        Self { session }
    }

    /// Compositor [`GameHud`] overlays without a right-side standings sidebar so the 16:9 Mode-7
    /// playfield fills the entire screen width.
    #[must_use]
    pub(crate) fn game_hud(&self) -> GameHud {
        match self.phase_overlay() {
            Some(overlay) => GameHud::empty().with_overlay(overlay),
            None => GameHud::empty(),
        }
    }

    fn phase_overlay(&self) -> Option<HudOverlay> {
        let lang = self.session.language();
        let s = BadgerKartStrings::for_language(lang);
        match self.session.phase() {
            GamePhase::Setup => Some(HudOverlay::MatchSetup(
                HudMatchSetup::new(
                    HudText::from_str_lossy(s.setup_title),
                    [
                        HudSetupOption::new(
                            HudText::from_str_lossy(s.track_label),
                            HudText::from_str_lossy(BadgerKartStrings::track_name(
                                lang,
                                self.session.track().id(),
                            )),
                        ),
                        HudSetupOption::new(
                            HudText::from_str_lossy(s.class_label),
                            HudText::from_str_lossy(self.session.race_class().label()),
                        ),
                    ],
                    HudText::from_str_lossy(s.setup_hint),
                    self.session.setup_focus(),
                )
                .with_action_button(HudText::from_str_lossy(s.items_button))
                .with_action_button(HudText::from_str_lossy(s.controls_button))
                .with_action_button(HudText::from_str_lossy(s.start_button)),
            )),
            GamePhase::Items => Some(info_overlay("ITEMS", ITEM_GUIDE_ENTRIES)),
            GamePhase::Controls => Some(info_overlay("CONTROLS", CONTROLS_GUIDE_ENTRIES)),
            GamePhase::Paused => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(s.paused),
                accent: ACCENT_GOLD,
            }),
            GamePhase::RaceOver { winner } => Some(HudOverlay::Banner {
                title: HudText::from_args(format_args!("P{} {}", winner + 1, s.winner_suffix)),
                accent: racer_outfit(usize::from(winner)).accent(),
            }),
            GamePhase::CupOver { champion } => {
                let pts = self.session.karts()[usize::from(champion)].cup_points();
                Some(HudOverlay::Champion(HudChampionBanner::new(
                    HudText::from_args(format_args!("P{} {}", champion + 1, s.champion_suffix)),
                    HudText::from_args(format_args!("{pts} PTS")),
                    HudText::from_str_lossy(s.new_cup_hint),
                    ACCENT_GOLD,
                )))
            }
            GamePhase::CharacterSelect | GamePhase::Countdown { .. } | GamePhase::Racing => None,
        }
    }
}

impl UiTreeSource for BadgerKartUi<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let lang = self.session.language();
        let s = BadgerKartStrings::for_language(lang);
        let primary_label = match self.session.phase() {
            GamePhase::Setup
            | GamePhase::CharacterSelect
            | GamePhase::Items
            | GamePhase::Controls => s.start,
            GamePhase::Paused => s.resume,
            GamePhase::RaceOver { .. } => s.next_race,
            GamePhase::CupOver { .. } => s.reset_cup,
            GamePhase::Countdown { .. } | GamePhase::Racing => s.pause,
        };
        let primary_action = match self.session.phase() {
            GamePhase::RaceOver { .. } => ACTION_NEXT_RACE,
            GamePhase::CupOver { .. } => ACTION_RESET_CUP,
            _ => ACTION_START_PAUSE,
        };
        let sound_label = if self.session.sound_on() {
            s.sound_on
        } else {
            s.sound_off
        };

        UiTree::empty()
            .with(0, UiNode::heading(s.title)?)?
            .with(
                0,
                UiNode::MediaSurface {
                    surface_id: BADGER_KART_SURFACE_ID,
                    width: SURFACE_WIDTH as u16,
                    height: SURFACE_HEIGHT as u16,
                },
            )?
            .with(0, UiNode::list(s.track_label)?)?
            .with(1, UiNode::action(primary_label, primary_action)?)?
            .with(
                1,
                UiNode::action(
                    BadgerKartStrings::track_name(lang, self.session.track().id()),
                    ACTION_TRACK_NEXT,
                )?,
            )?
            .with(
                1,
                UiNode::action(self.session.race_class().label(), ACTION_CLASS_NEXT)?,
            )?
            .with(1, UiNode::action(s.items_button, ACTION_SHOW_ITEMS)?)?
            .with(1, UiNode::action(s.controls_button, ACTION_SHOW_CONTROLS)?)?
            .with(1, UiNode::action(sound_label, ACTION_TOGGLE_MUTE)?)
    }
}
