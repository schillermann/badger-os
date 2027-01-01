//! Declarative, resolution-independent [`GameHud`] composition for [`BadgerMazeSession`]
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_compositor::{
    Color, GameHud, HudLeaderboard, HudLeaderboardRow, HudLives, HudMetric, HudNameEntry,
    HudOverlay, HudSidebarBoard, HudText, LifeIcon, HUD_LABEL, HUD_VALUE, MAX_HUD_LEADERBOARD_ROWS,
    MAX_HUD_SIDEBAR_ROWS,
};

use crate::engine::{BadgerMazeSession, GamePhase, MAX_LIVES};
use crate::highscore::HIGH_SCORE_SLOTS;
use crate::ui::BadgerMazeStrings;

const ACCENT_GOLD: Color = Color::rgb(255, 218, 10);
const BADGER_WHITE: Color = Color::rgb(246, 248, 252);
const GAME_OVER_COLOR: Color = Color::rgb(255, 68, 68);

/// Immutable declarative [`GameHud`] view over a [`BadgerMazeSession`].
#[derive(Clone, Copy)]
pub(crate) struct MazeHud<'a> {
    session: &'a BadgerMazeSession,
}

impl<'a> MazeHud<'a> {
    pub(crate) const fn new(session: &'a BadgerMazeSession) -> Self {
        Self { session }
    }

    pub(crate) fn game_hud(&self) -> GameHud {
        let strings = BadgerMazeStrings::for_language(self.session.language());
        let hud = GameHud::empty().with_sidebar(SidebarBoard::new(self.session, strings).board());

        match PhaseOverlay::new(self.session, strings).overlay() {
            Some(overlay) => hud.with_overlay(overlay),
            None => hud,
        }
    }
}

/// Right-hand arcade HUD sidebar (score, level, lives, and live ranking).
#[derive(Clone, Copy)]
struct SidebarBoard<'a> {
    session: &'a BadgerMazeSession,
    strings: BadgerMazeStrings,
}

impl<'a> SidebarBoard<'a> {
    const fn new(session: &'a BadgerMazeSession, strings: BadgerMazeStrings) -> Self {
        Self { session, strings }
    }

    fn board(&self) -> HudSidebarBoard {
        let score_metric = HudMetric::new(
            HudText::from_str_lossy(self.strings.hud_score()),
            HudText::from_u32_6(self.session.score()),
            HUD_LABEL,
            HUD_VALUE,
        )
        .with_dim_leading_zeros();

        let level_metric = HudMetric::new(
            HudText::from_str_lossy(self.strings.hud_level()),
            HudText::from_u16_2(self.session.level()),
            HUD_LABEL,
            HUD_VALUE,
        )
        .with_dim_leading_zeros();

        let lives = HudLives::new(
            HudText::from_str_lossy(self.strings.hud_lives()),
            self.session.lives().min(MAX_LIVES),
            HUD_LABEL,
            BADGER_WHITE,
        )
        .with_icon(LifeIcon::Badger);

        let ranking = self.session.live_leaderboard();
        let mut rows = [None; MAX_HUD_SIDEBAR_ROWS];
        for (idx, row) in ranking
            .rows()
            .iter()
            .flatten()
            .take(MAX_HUD_SIDEBAR_ROWS)
            .enumerate()
        {
            rows[idx] = Some(HudLeaderboardRow::new(
                row.rank(),
                HudText::from_str_lossy(row.name().as_str()),
                row.score(),
                row.level(),
                row.is_current_player(),
            ));
        }

        HudSidebarBoard::new(
            HudText::from_str_lossy(self.strings.hall_title()),
            rows,
            ACCENT_GOLD,
        )
        .with_metric(score_metric)
        .with_metric(level_metric)
        .with_lives(lives)
    }
}

/// Modal phase overlay for high-score name entry and Game Over hall-of-fame display.
#[derive(Clone, Copy)]
struct PhaseOverlay<'a> {
    session: &'a BadgerMazeSession,
    strings: BadgerMazeStrings,
}

impl<'a> PhaseOverlay<'a> {
    const fn new(session: &'a BadgerMazeSession, strings: BadgerMazeStrings) -> Self {
        Self { session, strings }
    }

    fn overlay(&self) -> Option<HudOverlay> {
        match self.session.phase() {
            GamePhase::NameEntry => {
                let digits = HudText::from_u32_6(self.session.score());
                let score_line = HudText::from_args(format_args!(
                    "{} {}",
                    self.strings.hud_score(),
                    digits.as_str()
                ));
                let entry = self.session.name_entry();
                Some(HudOverlay::NameEntry(HudNameEntry::new(
                    HudText::from_str_lossy(self.strings.entry_title()),
                    score_line,
                    HudText::from_str_lossy(self.strings.entry_prompt()),
                    HudText::from_str_lossy(self.strings.entry_hint()),
                    *entry.chars(),
                    entry.cursor() as u8,
                    ACCENT_GOLD,
                )))
            }
            GamePhase::GameOver => {
                if self.session.high_scores().count() == 0 {
                    return Some(HudOverlay::Banner {
                        title: HudText::from_str_lossy(self.strings.game_over_title()),
                        accent: GAME_OVER_COLOR,
                    });
                }
                let mut rows = [None; MAX_HUD_LEADERBOARD_ROWS];
                let highlight = self.session.last_high_score_rank();
                for (idx, slot) in self
                    .session
                    .high_scores()
                    .entries()
                    .iter()
                    .enumerate()
                    .take(HIGH_SCORE_SLOTS.min(MAX_HUD_LEADERBOARD_ROWS))
                {
                    let Some(entry) = slot else {
                        break;
                    };
                    rows[idx] = Some(HudLeaderboardRow::new(
                        (idx + 1) as u8,
                        HudText::from_str_lossy(entry.name().as_str()),
                        entry.score(),
                        entry.level(),
                        highlight == Some(idx),
                    ));
                }
                Some(HudOverlay::Leaderboard(HudLeaderboard::new(
                    HudText::from_str_lossy(self.strings.game_over_title()),
                    HudText::from_str_lossy(self.strings.hall_title()),
                    HudText::from_str_lossy(self.strings.restart_hint()),
                    rows,
                    GAME_OVER_COLOR,
                    ACCENT_GOLD,
                )))
            }
            _ => None,
        }
    }
}
