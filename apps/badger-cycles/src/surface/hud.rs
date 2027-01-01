//! Declarative leaderboard sidebar and localized phase banner overlays for Badger Cycles.

use badger_abi::LanguageTag;
use badger_compositor::{
    HudLeaderboardRow, HudMetric, HudOverlay, HudSidebarBoard, HudText, HUD_LABEL, HUD_VALUE,
    MAX_HUD_SIDEBAR_ROWS,
};

use crate::arena::{player_palette, MAX_PLAYERS, PLAYER_PALETTES};
use crate::engine::{BadgerCyclesSession, GamePhase, TARGET_WINS};

/// Declarative sidebar leaderboard summarizing round number, active cycles, and player wins.
pub(super) struct CyclesSidebar<'a> {
    session: &'a BadgerCyclesSession,
}

impl<'a> CyclesSidebar<'a> {
    pub(super) const fn new(session: &'a BadgerCyclesSession) -> Self {
        Self { session }
    }

    pub(super) fn board(&self) -> HudSidebarBoard {
        let is_de = self.session.language() == LanguageTag::DE;
        let single_human = self.session.human_count() == 1;
        let round_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "RUNDE" } else { "ROUND" }),
            HudText::from_u16_2(u16::from(self.session.round())),
            HUD_LABEL,
            PLAYER_PALETTES[0].neon,
        );
        let alive_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "AKTIV" } else { "ALIVE" }),
            HudText::from_u16_2(self.session.alive_count() as u16),
            HUD_LABEL,
            HUD_VALUE,
        );
        let goal_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "ZIEL" } else { "GOAL" }),
            HudText::from_u16_2(u16::from(TARGET_WINS)),
            PLAYER_PALETTES[2].neon,
            PLAYER_PALETTES[2].neon,
        );

        let mut rows: [Option<HudLeaderboardRow>; MAX_HUD_SIDEBAR_ROWS] =
            [None; MAX_HUD_SIDEBAR_ROWS];
        let wins = self.session.wins();
        for i in 0..MAX_PLAYERS {
            let human = self.session.is_human(i);
            let label = Self::row_label(i, human, single_human, is_de);
            rows[i] = Some(HudLeaderboardRow::new(
                (i + 1) as u8,
                HudText::from_str_lossy(label),
                u32::from(wins[i]),
                u16::from(self.session.round()),
                human,
            ));
        }

        HudSidebarBoard::new(
            HudText::from_str_lossy("BADGER CYCLES"),
            rows,
            PLAYER_PALETTES[0].neon,
        )
        .with_metric(round_metric)
        .with_metric(alive_metric)
        .with_metric(goal_metric)
    }

    const fn row_label(slot: usize, human: bool, single_human: bool, is_de: bool) -> &'static str {
        if human && single_human {
            return match (slot, is_de) {
                (0, true) => "DU (CYAN)",
                (0, false) => "YOU (CYAN)",
                (1, true) => "DU (PINK)",
                (1, false) => "YOU (PINK)",
                (2, true) => "DU (GOLD)",
                (2, false) => "YOU (GOLD)",
                (3, true) => "DU (GRUEN)",
                _ => "YOU (LIME)",
            };
        }
        match (slot, human, is_de) {
            (0, true, _) => "P1 CYAN",
            (0, false, _) => "P1 CPU",
            (1, true, _) => "P2 PINK",
            (1, false, _) => "P2 CPU",
            (2, true, _) => "P3 GOLD",
            (2, false, _) => "P3 CPU",
            (3, true, true) => "P4 GRUEN",
            (3, true, false) => "P4 LIME",
            _ => "P4 CPU",
        }
    }
}

/// Localized status banner overlay for paused, round-over, and match-over phases.
pub(super) struct CyclesBanner {
    phase: GamePhase,
    is_de: bool,
}

impl CyclesBanner {
    pub(super) const fn new(phase: GamePhase, is_de: bool) -> Self {
        Self { phase, is_de }
    }

    pub(super) fn overlay(&self) -> Option<HudOverlay> {
        match self.phase {
            GamePhase::Playing => None,
            GamePhase::Paused => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if self.is_de { "PAUSE" } else { "PAUSED" }),
                accent: PLAYER_PALETTES[0].neon,
            }),
            GamePhase::RoundOver { winner, .. } => {
                let (title, accent) = match winner {
                    Some(w) => (self.round_winner_title(w), player_palette(w).neon),
                    None => (
                        if self.is_de {
                            "UNENTSCHIEDEN"
                        } else {
                            "DRAW ROUND"
                        },
                        PLAYER_PALETTES[2].neon,
                    ),
                };
                Some(HudOverlay::Banner {
                    title: HudText::from_str_lossy(title),
                    accent,
                })
            }
            GamePhase::MatchOver { champion } => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(self.champion_title(champion)),
                accent: player_palette(champion).neon,
            }),
        }
    }

    const fn round_winner_title(&self, winner: u8) -> &'static str {
        match (winner, self.is_de) {
            (0, true) => "P1 GEWINNT",
            (1, true) => "P2 GEWINNT",
            (2, true) => "P3 GEWINNT",
            (3, true) => "P4 GEWINNT",
            (0, false) => "P1 WINS",
            (1, false) => "P2 WINS",
            (2, false) => "P3 WINS",
            _ => "P4 WINS",
        }
    }

    const fn champion_title(&self, champion: u8) -> &'static str {
        match (champion, self.is_de) {
            (0, true) => "P1 SIEGER!",
            (1, true) => "P2 SIEGER!",
            (2, true) => "P3 SIEGER!",
            (3, true) => "P4 SIEGER!",
            (0, false) => "P1 CHAMPION!",
            (1, false) => "P2 CHAMPION!",
            (2, false) => "P3 CHAMPION!",
            _ => "P4 CHAMPION!",
        }
    }
}
