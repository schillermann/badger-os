//! Shared [`MatchStandings`] projection and compositor [`GameHud`] view for [`BomberBadgerSession`].

use badger_compositor::{
    GameHud, HudChampionBanner, HudMatchSetup, HudMetric, HudOverlay, HudPlayerRow,
    HudPlayerStandings, HudSetupOption, HudText, HUD_LABEL, HUD_VALUE, MAX_HUD_PLAYERS,
};

use crate::engine::{BomberBadgerSession, GamePhase};
use crate::entity::ControllerKind;
use crate::ui::BomberBadgerStrings;

use super::palette::{player_outfit, ACCENT_GOLD};

/// Single source of truth for player standings, leader highlights, and active status
/// shared by both [`BomberHud`] and [`super::roster::RosterCard`].
#[derive(Clone, Copy)]
pub(crate) struct MatchStandings<'a> {
    session: &'a BomberBadgerSession,
}

impl<'a> MatchStandings<'a> {
    #[must_use]
    pub(crate) const fn new(session: &'a BomberBadgerSession) -> Self {
        Self { session }
    }

    #[must_use]
    pub(crate) fn wins(self, idx: usize) -> u8 {
        let players = self.session.players();
        players[idx % players.len()].stats().wins()
    }

    #[must_use]
    pub(crate) const fn target_wins(self) -> u8 {
        self.session.target_wins()
    }

    #[must_use]
    pub(crate) fn is_active(self, idx: usize) -> bool {
        self.session.players()[idx].is_alive()
            || matches!(
                self.session.phase(),
                GamePhase::Setup { .. } | GamePhase::Items
            )
    }

    #[must_use]
    pub(crate) fn is_highlighted(self, idx: usize) -> bool {
        match self.session.phase() {
            GamePhase::MatchOver { winner, .. } => usize::from(winner) == idx,
            _ => {
                let max_wins = self
                    .session
                    .players()
                    .iter()
                    .map(|p| p.stats().wins())
                    .max()
                    .unwrap_or(0);
                max_wins > 0 && self.wins(idx) == max_wins
            }
        }
    }
}

/// Declarative compositor HUD view of a [`BomberBadgerSession`].
#[derive(Clone, Copy)]
pub(crate) struct BomberHud<'a> {
    session: &'a BomberBadgerSession,
}

impl<'a> BomberHud<'a> {
    #[must_use]
    pub(crate) const fn new(session: &'a BomberBadgerSession) -> Self {
        Self { session }
    }

    #[must_use]
    pub(crate) fn snapshot(self) -> GameHud {
        let strings = BomberBadgerStrings::for_language(self.session.language());

        let hud = GameHud::empty().with_player_standings(self.player_standings(strings));

        match self.phase_overlay(strings) {
            Some(overlay) => hud.with_overlay(overlay),
            None => hud,
        }
    }

    fn player_standings(self, strings: BomberBadgerStrings) -> HudPlayerStandings {
        let standings = MatchStandings::new(self.session);
        let mut rows = [None; MAX_HUD_PLAYERS];
        for (idx, player) in self.session.players().iter().enumerate() {
            let label = match player.controller() {
                ControllerKind::Gamepad(pad) => {
                    HudText::from_args(format_args!("P{} PAD{}", idx + 1, pad + 1))
                }
                ControllerKind::Keyboard => {
                    HudText::from_args(format_args!("P{} {}", idx + 1, strings.roster.key_tag))
                }
                ControllerKind::Cpu => {
                    HudText::from_args(format_args!("P{} {}", idx + 1, strings.roster.cpu_tag))
                }
            };
            rows[idx] = Some(HudPlayerRow::new(
                label,
                standings.wins(idx),
                player_outfit(idx),
                standings.is_active(idx),
                standings.is_highlighted(idx),
            ));
        }

        let design_metric = HudMetric::new(
            HudText::from_str_lossy(strings.modal.design_label),
            HudText::from_str_lossy(strings.design_name(self.session.arena_design())),
            HUD_LABEL,
            HUD_VALUE,
        );
        let goal_metric = HudMetric::new(
            HudText::from_str_lossy(strings.modal.max_wins_label),
            HudText::from_args(format_args!("{}", self.session.target_wins())),
            ACCENT_GOLD,
            ACCENT_GOLD,
        );

        HudPlayerStandings::new(standings.target_wins(), rows, ACCENT_GOLD)
            .with_metric(design_metric)
            .with_metric(goal_metric)
    }

    fn phase_overlay(self, strings: BomberBadgerStrings) -> Option<HudOverlay> {
        let lang = self.session.language();
        match self.session.phase() {
            GamePhase::Setup { .. } => {
                let items = BomberBadgerStrings::items(lang);
                Some(HudOverlay::MatchSetup(
                    HudMatchSetup::new(
                        HudText::from_str_lossy(strings.status.setup_title),
                        [
                            HudSetupOption::new(
                                HudText::from_str_lossy(strings.modal.design_label),
                                HudText::from_str_lossy(
                                    strings.design_name(self.session.arena_design()),
                                ),
                            ),
                            HudSetupOption::new(
                                HudText::from_str_lossy(strings.modal.max_wins_label),
                                HudText::from_args(format_args!("{}", self.session.target_wins())),
                            ),
                        ],
                        HudText::from_str_lossy(strings.modal.setup_hint),
                        self.session.setup_focus(),
                    )
                    .with_action_button(HudText::from_str_lossy(items.button)),
                ))
            }
            GamePhase::Items => Some(HudOverlay::InfoList(BomberBadgerStrings::items_overlay(
                lang,
            ))),
            GamePhase::Paused => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(strings.status.paused),
                accent: ACCENT_GOLD,
            }),
            GamePhase::RoundOver { winner: None } => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(strings.status.draw),
                accent: ACCENT_GOLD,
            }),
            GamePhase::RoundOver { winner: Some(id) } => Some(HudOverlay::Banner {
                title: HudText::from_args(format_args!(
                    "P{} {}",
                    id + 1,
                    strings.status.wins_suffix
                )),
                accent: player_outfit(usize::from(id)).accent(),
            }),
            GamePhase::MatchOver { winner, .. } => {
                let wins = MatchStandings::new(self.session).wins(usize::from(winner));
                Some(HudOverlay::Champion(HudChampionBanner::new(
                    HudText::from_args(format_args!(
                        "P{} {}",
                        winner + 1,
                        strings.modal.champion_suffix
                    )),
                    HudText::from_args(format_args!("{}/{}", wins, self.session.target_wins())),
                    HudText::from_str_lossy(strings.modal.new_match_hint),
                    ACCENT_GOLD,
                )))
            }
            GamePhase::Playing => None,
        }
    }
}
