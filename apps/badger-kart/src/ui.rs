//! Declarative [`UiTreeSource`], compositor [`GameHud`], and bilingual (`EN`/`DE`) strings &
//! shortcut sheets for [`BadgerKartSession`].

use badger_abi::LanguageTag;
use badger_compositor::{
    Color, GameHud, HudChampionBanner, HudMatchSetup, HudMetric, HudOverlay, HudPlayerRow,
    HudPlayerStandings, HudSetupOption, HudText, KeyHint, ShortcutSheet, UiFault, UiNode, UiTree,
    UiTreeSource, HUD_LABEL, HUD_VALUE, MAX_HUD_PLAYERS,
};

use crate::engine::{
    BadgerKartSession, GamePhase, ACTION_CLASS_NEXT, ACTION_NEXT_RACE, ACTION_RESET_CUP,
    ACTION_START_PAUSE, ACTION_TOGGLE_MUTE, ACTION_TRACK_NEXT,
};
use crate::entity::{racer_outfit, ControllerKind, TOTAL_LAPS};
use crate::mode7::BADGER_KART_SURFACE_ID;
use crate::track::{TrackId, SURFACE_HEIGHT, SURFACE_WIDTH};

const ACCENT_GOLD: Color = Color::rgb(255, 208, 42);

const EN_HINTS: &[KeyHint] = &[
    KeyHint::new("Left/Right / A/D", "Steer"),
    KeyHint::new("Up/W / B1", "Accelerate"),
    KeyHint::new("Space / B2/R1", "Hop & Drift"),
    KeyHint::new("E / B3/L1", "Use Item"),
    KeyHint::new("Enter / P", "Start / Pause"),
    KeyHint::new("R / B9", "Race Setup"),
    KeyHint::new("M", "Sound On/Off"),
];

const DE_HINTS: &[KeyHint] = &[
    KeyHint::new("Links/Rechts / A/D", "Lenken"),
    KeyHint::new("Hoch/W / B1", "Gas geben"),
    KeyHint::new("Leertaste / B2/R1", "Huepfen & Drift"),
    KeyHint::new("E / B3/L1", "Item nutzen"),
    KeyHint::new("Enter / P", "Start / Pause"),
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
    pub setup_hint: &'static str,
    pub paused: &'static str,
    pub next_race: &'static str,
    pub reset_cup: &'static str,
    pub start: &'static str,
    pub pause: &'static str,
    pub resume: &'static str,
    pub sound_on: &'static str,
    pub sound_off: &'static str,
    pub key_tag: &'static str,
    pub cpu_tag: &'static str,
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
                setup_hint: "ENTER/B1 START  ·  PFEILE WAHL",
                paused: "PAUSE",
                next_race: "Naechstes Rennen",
                reset_cup: "Neuer Cup",
                start: "Rennen starten",
                pause: "Pause",
                resume: "Weiter",
                sound_on: "Ton: Ein",
                sound_off: "Ton: Aus",
                key_tag: "TAST",
                cpu_tag: "CPU",
                winner_suffix: "GEWINNT!",
                champion_suffix: "GRAND-PRIX-SIEGER!",
                new_cup_hint: "ENTER / B1 FUER NEUEN CUP",
            },
            _ => Self {
                title: "Badger Kart",
                setup_title: "BADGER KART",
                track_label: "TRACK",
                class_label: "CLASS",
                setup_hint: "ENTER/B1 RACE  ·  ARROWS SELECT",
                paused: "PAUSED",
                next_race: "Next Race",
                reset_cup: "New Cup",
                start: "Start Race",
                pause: "Pause",
                resume: "Resume",
                sound_on: "Sound: On",
                sound_off: "Sound: Off",
                key_tag: "KEY",
                cpu_tag: "CPU",
                winner_suffix: "WINS!",
                champion_suffix: "GRAND PRIX CHAMPION!",
                new_cup_hint: "PRESS ENTER / B1 FOR NEW CUP",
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

/// Builds the compositor [`GameHud`] sidebar + overlays for [`BadgerKartSession`].
#[must_use]
pub(crate) fn build_game_hud(session: &BadgerKartSession) -> GameHud {
    let lang = session.language();
    let s = BadgerKartStrings::for_language(lang);
    let ranks = session.live_ranks();

    let mut rows = [None; MAX_HUD_PLAYERS];
    for (idx, kart) in session.karts().iter().enumerate() {
        let label = match kart.controller() {
            ControllerKind::Gamepad(pad) => {
                HudText::from_args(format_args!("P{} PAD{}", idx + 1, pad + 1))
            }
            ControllerKind::Keyboard => {
                HudText::from_args(format_args!("P{} {}", idx + 1, s.key_tag))
            }
            ControllerKind::Cpu => HudText::from_args(format_args!("P{} {}", idx + 1, s.cpu_tag)),
        };
        let is_leader = ranks[idx] == 1;
        rows[idx] = Some(HudPlayerRow::new(
            label,
            kart.cup_points(),
            racer_outfit(idx),
            true,
            is_leader,
        ));
    }

    let track_metric = HudMetric::new(
        HudText::from_str_lossy(s.track_label),
        HudText::from_str_lossy(BadgerKartStrings::track_name(lang, session.track().id())),
        HUD_LABEL,
        HUD_VALUE,
    );
    let lap_metric = HudMetric::new(
        HudText::from_str_lossy(s.class_label),
        HudText::from_args(format_args!(
            "{} L{}/{}",
            session.race_class().label(),
            session.karts()[0].lap(),
            TOTAL_LAPS
        )),
        ACCENT_GOLD,
        ACCENT_GOLD,
    );

    let standings = HudPlayerStandings::new(36, rows, ACCENT_GOLD)
        .with_metric(track_metric)
        .with_metric(lap_metric);

    let hud = GameHud::empty().with_player_standings(standings);
    match phase_overlay(session, lang, s) {
        Some(overlay) => hud.with_overlay(overlay),
        None => hud,
    }
}

fn phase_overlay(
    session: &BadgerKartSession,
    lang: LanguageTag,
    s: BadgerKartStrings,
) -> Option<HudOverlay> {
    match session.phase() {
        GamePhase::Setup => Some(HudOverlay::MatchSetup(HudMatchSetup::new(
            HudText::from_str_lossy(s.setup_title),
            [
                HudSetupOption::new(
                    HudText::from_str_lossy(s.track_label),
                    HudText::from_str_lossy(BadgerKartStrings::track_name(
                        lang,
                        session.track().id(),
                    )),
                ),
                HudSetupOption::new(
                    HudText::from_str_lossy(s.class_label),
                    HudText::from_str_lossy(session.race_class().label()),
                ),
            ],
            HudText::from_str_lossy(s.setup_hint),
            session.setup_focus(),
            ACCENT_GOLD,
        ))),
        GamePhase::Paused => Some(HudOverlay::Banner {
            title: HudText::from_str_lossy(s.paused),
            accent: ACCENT_GOLD,
        }),
        GamePhase::RaceOver { winner } => Some(HudOverlay::Banner {
            title: HudText::from_args(format_args!("P{} {}", winner + 1, s.winner_suffix)),
            accent: racer_outfit(usize::from(winner)).accent(),
        }),
        GamePhase::CupOver { champion } => {
            let pts = session.karts()[usize::from(champion)].cup_points();
            Some(HudOverlay::Champion(HudChampionBanner::new(
                HudText::from_args(format_args!("P{} {}", champion + 1, s.champion_suffix)),
                HudText::from_args(format_args!("{pts} PTS")),
                HudText::from_str_lossy(s.new_cup_hint),
                ACCENT_GOLD,
            )))
        }
        GamePhase::Countdown { .. } | GamePhase::Racing => None,
    }
}

/// Declarative Desktop [`UiTreeSource`] for [`BadgerKartSession`].
pub struct BadgerKartUi<'a> {
    session: &'a BadgerKartSession,
}

impl<'a> BadgerKartUi<'a> {
    #[must_use]
    pub const fn new(session: &'a BadgerKartSession) -> Self {
        Self { session }
    }
}

impl UiTreeSource for BadgerKartUi<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let lang = self.session.language();
        let s = BadgerKartStrings::for_language(lang);
        let primary_label = match self.session.phase() {
            GamePhase::Setup => s.start,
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
            .with(1, UiNode::action(sound_label, ACTION_TOGGLE_MUTE)?)
    }
}
