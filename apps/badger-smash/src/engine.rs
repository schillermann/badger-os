//! Core Windjammers / Cyber-Pong simulation engine (`BadgerSmashSession`) implementing
//! [`ArcadeGame`] and [`AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap,
//! zero-float 8.8 fixed-point physics).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GamepadState, HudMetric, HudSidebarBoard, HudText, TickEffect,
    HUD_LABEL, HUD_VALUE, MAX_HUD_SIDEBAR_ROWS,
};

use crate::court::{
    clamp_player_fp, fp_to_px, goal_zone_for_y, px_to_fp, COURT_BOTTOM, COURT_CENTER_Y, COURT_LEFT,
    COURT_RIGHT, COURT_TOP, DISC_RADIUS_PX, P1_SPAWN_X, P2_SPAWN_X, PLAYER_RADIUS_PX,
};
use crate::sound::{BadgerSmashSynth, SoundEffect, SoundToggle};

/// Fixed simulation tick duration in milliseconds (`50 Hz` snappy arcade feel).
pub const STEP_INTERVAL_MS: u16 = 20;
/// Points required to win a Badger Smash match.
pub const WINNING_SCORE: u8 = 15;
/// Number of recent disc positions preserved for the glowing comet trail.
pub const TRAIL_LEN: usize = 6;

const MAX_TICK_DT_MS: u16 = 100;
const SERVE_DURATION_MS: u16 = 700;
const GOAL_DURATION_MS: u16 = 1_100;
const SPARK_DURATION_MS: u16 = 180;
const HIT_FLASH_MS: u16 = 120;
const KB_HOLD_DURATION_MS: u16 = 100;

const PLAYER_SPEED_FP: i32 = 640;
const CPU_SPEED_FP: i32 = 538;
const DASH_SPEED_FP: i32 = 1_408;
const DASH_DURATION_MS: u16 = 140;
const DASH_COOLDOWN_MS: u16 = 520;
const SMASH_WINDOW_MS: u16 = 220;
const SMASH_COOLDOWN_MS: u16 = 340;

const SERVE_SPEED_FP: i32 = 768;
const BASE_DISC_SPEED_FP: i32 = 896;
const RALLY_SPEED_STEP_FP: i32 = 28;
const MAX_NORMAL_SPEED_FP: i32 = 1_408;
const SMASH_DISC_SPEED_FP: i32 = 1_792;
const MAX_DISC_VY_FP: i32 = 1_152;
const SMASH_CURVE_FP: i32 = 26;

const ACCENT_CYAN: Color = Color::rgb(0x28, 0xE6, 0xFF);
const ACCENT_CRIMSON: Color = Color::rgb(0xFF, 0x48, 0x62);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD2, 0x24);

/// High-level lifecycle phase of [`BadgerSmashSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Serve wind-up before `server` (`0` = P1, `1` = P2/CPU) launches the disc.
    Serve { server: u8, remaining_ms: u16 },
    /// Live high-speed disc rally.
    Playing,
    /// Goal celebration pause before the next serve.
    Goal {
        scorer: u8,
        points: u8,
        remaining_ms: u16,
    },
    /// Match paused by player (`P` or `Start`).
    Paused,
    /// Match complete; `winner` (`0` = P1, `1` = P2/CPU) reached [`WINNING_SCORE`].
    MatchOver { winner: u8 },
}

/// One Badger athlete on either half of the court.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Athlete {
    pub(crate) x_fp: i32,
    pub(crate) y_fp: i32,
    pub(crate) prev_x_fp: i32,
    pub(crate) prev_y_fp: i32,
    dash_dir_x: i8,
    dash_dir_y: i8,
    pub(crate) dash_active_ms: u16,
    pub(crate) dash_cooldown_ms: u16,
    pub(crate) smash_window_ms: u16,
    smash_cooldown_ms: u16,
    pub(crate) hit_flash_ms: u16,
}

impl Athlete {
    const fn spawn(player: u8) -> Self {
        let x_fp = px_to_fp(if player == 0 { P1_SPAWN_X } else { P2_SPAWN_X });
        let y_fp = px_to_fp(COURT_CENTER_Y);
        Self {
            x_fp,
            y_fp,
            prev_x_fp: x_fp,
            prev_y_fp: y_fp,
            dash_dir_x: 0,
            dash_dir_y: 0,
            dash_active_ms: 0,
            dash_cooldown_ms: 0,
            smash_window_ms: 0,
            smash_cooldown_ms: 0,
            hit_flash_ms: 0,
        }
    }

    fn tick_timers(&mut self) {
        self.dash_active_ms = self.dash_active_ms.saturating_sub(STEP_INTERVAL_MS);
        self.dash_cooldown_ms = self.dash_cooldown_ms.saturating_sub(STEP_INTERVAL_MS);
        self.smash_window_ms = self.smash_window_ms.saturating_sub(STEP_INTERVAL_MS);
        self.smash_cooldown_ms = self.smash_cooldown_ms.saturating_sub(STEP_INTERVAL_MS);
        self.hit_flash_ms = self.hit_flash_ms.saturating_sub(STEP_INTERVAL_MS);
    }

    fn try_dash(&mut self, dir_x: i8, dir_y: i8, fallback_x: i8) -> bool {
        if self.dash_cooldown_ms > 0 {
            return false;
        }
        let (dx, dy) = if dir_x == 0 && dir_y == 0 {
            (fallback_x, 0)
        } else {
            (dir_x, dir_y)
        };
        self.dash_dir_x = dx;
        self.dash_dir_y = dy;
        self.dash_active_ms = DASH_DURATION_MS;
        self.dash_cooldown_ms = DASH_COOLDOWN_MS;
        true
    }

    fn try_smash(&mut self) -> bool {
        if self.smash_cooldown_ms > 0 {
            return false;
        }
        self.smash_window_ms = SMASH_WINDOW_MS;
        self.smash_cooldown_ms = SMASH_COOLDOWN_MS;
        true
    }

    fn move_step(&mut self, player: u8, input_x: i8, input_y: i8, base_speed_fp: i32) {
        self.prev_x_fp = self.x_fp;
        self.prev_y_fp = self.y_fp;

        let (dx, dy, speed) = if self.dash_active_ms > 0 {
            (self.dash_dir_x, self.dash_dir_y, DASH_SPEED_FP)
        } else {
            (input_x, input_y, base_speed_fp)
        };

        if dx == 0 && dy == 0 {
            return;
        }

        // Scale diagonal motion by ~0.71 (181 / 256) so diagonals match cardinal speed.
        let step = if dx != 0 && dy != 0 {
            (speed * 181) >> 8
        } else {
            speed
        };

        let nx = self.x_fp + i32::from(dx) * step;
        let ny = self.y_fp + i32::from(dy) * step;
        let (cx, cy) = clamp_player_fp(player, nx, ny);
        self.x_fp = cx;
        self.y_fp = cy;
    }
}

/// High-speed energy disc state with 8.8 fixed-point kinematics and comet trail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DiscState {
    pub(crate) x_fp: i32,
    pub(crate) y_fp: i32,
    pub(crate) vx_fp: i32,
    pub(crate) vy_fp: i32,
    pub(crate) curve_fp: i32,
    pub(crate) is_super: bool,
    pub(crate) last_hitter: Option<u8>,
    pub(crate) trail: [(i16, i16); TRAIL_LEN],
    pub(crate) trail_count: u8,
}

impl DiscState {
    const fn held_by(server: u8) -> Self {
        let x_px = if server == 0 {
            P1_SPAWN_X + 14
        } else {
            P2_SPAWN_X - 14
        };
        Self {
            x_fp: px_to_fp(x_px),
            y_fp: px_to_fp(COURT_CENTER_Y),
            vx_fp: 0,
            vy_fp: 0,
            curve_fp: 0,
            is_super: false,
            last_hitter: Some(server),
            trail: [(x_px as i16, COURT_CENTER_Y as i16); TRAIL_LEN],
            trail_count: 0,
        }
    }

    fn record_trail(&mut self) {
        let mut i = TRAIL_LEN - 1;
        while i > 0 {
            self.trail[i] = self.trail[i - 1];
            i -= 1;
        }
        self.trail[0] = (fp_to_px(self.x_fp) as i16, fp_to_px(self.y_fp) as i16);
        if (self.trail_count as usize) < TRAIL_LEN {
            self.trail_count += 1;
        }
    }
}

/// Transient neon wall-bounce spark burst.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WallSpark {
    pub(crate) x: i16,
    pub(crate) y: i16,
    pub(crate) remaining_ms: u16,
}

/// Hardware-blind, zero-heap **Badger Smash** session implementing [`ArcadeGame`].
#[derive(Clone, Copy, Debug)]
pub struct BadgerSmashSession {
    language: LanguageTag,
    connected_gamepads: u8,
    phase: GamePhase,
    resume_phase: GamePhase,
    scores: [u8; 2],
    rally: u16,
    players: [Athlete; 2],
    disc: DiscState,
    spark: Option<WallSpark>,
    prev_pads: [GamepadState; 2],
    kb_dir_x: i8,
    kb_dir_y: i8,
    kb_hold_ms: u16,
    last_now_ms: Option<u64>,
    tick_accum_ms: u16,
    rng_state: u32,
    frame_counter: u32,
    synth: BadgerSmashSynth,
}

impl BadgerSmashSession {
    /// Creates a fresh English 1P (vs. CPU) Badger Smash session.
    #[must_use]
    pub fn new() -> Self {
        Self::with_language_and_gamepads(LanguageTag::EN, 0)
    }

    /// Creates a fresh Badger Smash session in `language` (1P vs. CPU).
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        Self::with_language_and_gamepads(language, 0)
    }

    /// Creates a fresh Badger Smash session in `language` with the given `connected_gamepads` mask.
    ///
    /// When `connected_gamepads & 0b0010 != 0`, Player 2 is controlled by Gamepad 1;
    /// otherwise Player 2 is controlled by the built-in CPU opponent.
    #[must_use]
    pub fn with_language_and_gamepads(language: LanguageTag, connected_gamepads: u8) -> Self {
        let initial_phase = GamePhase::Serve {
            server: 0,
            remaining_ms: SERVE_DURATION_MS,
        };
        Self {
            language,
            connected_gamepads,
            phase: initial_phase,
            resume_phase: initial_phase,
            scores: [0, 0],
            rally: 0,
            players: [Athlete::spawn(0), Athlete::spawn(1)],
            disc: DiscState::held_by(0),
            spark: None,
            prev_pads: [GamepadState::new(0, 0, 0), GamepadState::new(1, 0, 0)],
            kb_dir_x: 0,
            kb_dir_y: 0,
            kb_hold_ms: 0,
            last_now_ms: None,
            tick_accum_ms: 0,
            rng_state: 0x5EED_BA5E,
            frame_counter: 0,
            synth: BadgerSmashSynth::new(),
        }
    }

    /// Current game lifecycle phase.
    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.phase
    }

    /// Current scores `[p1_score, p2_score]`.
    #[must_use]
    pub const fn scores(&self) -> [u8; 2] {
        self.scores
    }

    /// Current consecutive rally hit counter.
    #[must_use]
    pub const fn rally(&self) -> u16 {
        self.rally
    }

    /// Active UI language.
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }

    /// Current local audio mute state.
    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.synth.toggle()
    }

    /// Returns `true` when Gamepad 1 is connected and controlling Player 2.
    #[must_use]
    pub const fn is_two_player(&self) -> bool {
        (self.connected_gamepads & 0b0010) != 0
    }

    /// Resets the match to `0-0` while preserving language, connected gamepads, and mute state.
    pub fn restart(&mut self) {
        let muted = self.synth.toggle().is_muted();
        let next_rng = self.rng_state.wrapping_add(0x0001_0007);
        *self = Self::with_language_and_gamepads(self.language, self.connected_gamepads);
        self.rng_state = next_rng;
        if muted {
            self.synth.toggle_mute();
        }
    }

    /// Advances the simulation deterministically by one [`STEP_INTERVAL_MS`] (`20 ms`) tick.
    ///
    /// Returns `true` when visible game state changed.
    pub fn step_tick(&mut self) -> bool {
        match self.phase {
            GamePhase::Paused | GamePhase::MatchOver { .. } => false,
            GamePhase::Serve {
                server,
                remaining_ms,
            } => {
                self.frame_counter = self.frame_counter.wrapping_add(1);
                self.tick_players_and_effects();
                self.position_disc_for_serve(server);
                if remaining_ms <= STEP_INTERVAL_MS {
                    self.launch_serve(server);
                } else {
                    self.phase = GamePhase::Serve {
                        server,
                        remaining_ms: remaining_ms - STEP_INTERVAL_MS,
                    };
                }
                true
            }
            GamePhase::Goal {
                scorer,
                points,
                remaining_ms,
            } => {
                self.frame_counter = self.frame_counter.wrapping_add(1);
                self.tick_spark();
                if remaining_ms <= STEP_INTERVAL_MS {
                    let next_server = 1 - scorer;
                    self.prepare_serve(next_server);
                } else {
                    self.phase = GamePhase::Goal {
                        scorer,
                        points,
                        remaining_ms: remaining_ms - STEP_INTERVAL_MS,
                    };
                }
                true
            }
            GamePhase::Playing => {
                self.frame_counter = self.frame_counter.wrapping_add(1);
                self.tick_players_and_effects();
                self.step_disc();
                true
            }
        }
    }

    /// Advances the simulation by `dt_ms` milliseconds in fixed [`STEP_INTERVAL_MS`] slices.
    pub fn step_ms(&mut self, dt_ms: u16) -> bool {
        if dt_ms == 0 || matches!(self.phase, GamePhase::Paused | GamePhase::MatchOver { .. }) {
            return false;
        }
        self.tick_accum_ms = self.tick_accum_ms.saturating_add(dt_ms);
        let mut changed = false;
        while self.tick_accum_ms >= STEP_INTERVAL_MS {
            self.tick_accum_ms -= STEP_INTERVAL_MS;
            if self.step_tick() {
                changed = true;
            } else {
                break;
            }
        }
        changed
    }

    pub(crate) const fn players(&self) -> &[Athlete; 2] {
        &self.players
    }

    pub(crate) const fn disc(&self) -> &DiscState {
        &self.disc
    }

    pub(crate) const fn spark(&self) -> Option<WallSpark> {
        self.spark
    }

    pub(crate) const fn frame_counter(&self) -> u32 {
        self.frame_counter
    }

    pub(crate) fn hud_sidebar(&self) -> HudSidebarBoard {
        let is_de = self.language == LanguageTag::DE;
        let p2_label = if self.is_two_player() { "P2" } else { "CPU" };

        let p1_metric = HudMetric::new(
            HudText::from_str_lossy("P1"),
            HudText::from_u16_2(u16::from(self.scores[0])),
            ACCENT_CYAN,
            HUD_VALUE,
        )
        .with_dim_leading_zeros();

        let p2_metric = HudMetric::new(
            HudText::from_str_lossy(p2_label),
            HudText::from_u16_2(u16::from(self.scores[1])),
            ACCENT_CRIMSON,
            HUD_VALUE,
        )
        .with_dim_leading_zeros();

        let rally_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "SERIE" } else { "RALLY" }),
            HudText::from_u16_2(self.rally.min(99)),
            HUD_LABEL,
            ACCENT_CYAN,
        )
        .with_dim_leading_zeros();

        let target_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "ZIEL" } else { "TARGET" }),
            HudText::from_u16_2(u16::from(WINNING_SCORE)),
            ACCENT_GOLD,
            ACCENT_GOLD,
        )
        .with_dim_leading_zeros();

        HudSidebarBoard::new(
            HudText::from_str_lossy("BADGER SMASH"),
            [None; MAX_HUD_SIDEBAR_ROWS],
            ACCENT_CYAN,
        )
        .with_metric(p1_metric)
        .with_metric(p2_metric)
        .with_metric(rally_metric)
        .with_metric(target_metric)
    }

    fn next_rand(&mut self) -> u32 {
        self.rng_state = self
            .rng_state
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        self.rng_state
    }

    fn tick_spark(&mut self) {
        if let Some(mut spark) = self.spark {
            if spark.remaining_ms <= STEP_INTERVAL_MS {
                self.spark = None;
            } else {
                spark.remaining_ms -= STEP_INTERVAL_MS;
                self.spark = Some(spark);
            }
        }
    }

    fn tick_players_and_effects(&mut self) {
        self.tick_spark();
        self.players[0].tick_timers();
        self.players[1].tick_timers();

        let (p1_dx, p1_dy) = self.p1_move_dir();
        self.players[0].move_step(0, p1_dx, p1_dy, PLAYER_SPEED_FP);

        if self.kb_hold_ms > 0 {
            self.kb_hold_ms = self.kb_hold_ms.saturating_sub(STEP_INTERVAL_MS);
            if self.kb_hold_ms == 0 {
                self.kb_dir_x = 0;
                self.kb_dir_y = 0;
            }
        }

        if self.is_two_player() {
            let (p2_dx, p2_dy) = pad_dir(self.prev_pads[1]);
            self.players[1].move_step(1, p2_dx, p2_dy, PLAYER_SPEED_FP);
        } else {
            self.step_cpu_ai();
        }
    }

    fn p1_move_dir(&self) -> (i8, i8) {
        let (gx, gy) = pad_dir(self.prev_pads[0]);
        if gx != 0 || gy != 0 {
            (gx, gy)
        } else {
            (self.kb_dir_x, self.kb_dir_y)
        }
    }

    fn step_cpu_ai(&mut self) {
        let disc_x = fp_to_px(self.disc.x_fp);
        let disc_y = fp_to_px(self.disc.y_fp);
        let cpu_x = fp_to_px(self.players[1].x_fp);
        let cpu_y = fp_to_px(self.players[1].y_fp);

        let (target_x, target_y) = if self.phase == GamePhase::Playing && self.disc.vx_fp > 0 {
            // Predict vertical arrival slightly ahead and position cleanly in mid-right court.
            let desired_x = (disc_x + 12).clamp(210, 272);
            (desired_x, disc_y)
        } else {
            (252, COURT_CENTER_Y)
        };

        let dx = if target_x < cpu_x - 4 {
            -1
        } else if target_x > cpu_x + 4 {
            1
        } else {
            0
        };
        let dy = if target_y < cpu_y - 3 {
            -1
        } else if target_y > cpu_y + 3 {
            1
        } else {
            0
        };

        if self.phase == GamePhase::Playing && self.disc.vx_fp > 0 {
            let y_gap = (disc_y - cpu_y).abs();
            let x_gap = (cpu_x - disc_x).abs();
            let roll = self.next_rand();

            // Dash to rescue fast wide shots occasionally.
            if y_gap > 34 && x_gap < 95 && (roll & 0x0F) == 0 && self.players[1].try_dash(0, dy, -1)
            {
                self.synth.play(SoundEffect::Dash);
            }

            // Trigger Power Smash occasionally when disc enters strike zone.
            if x_gap < 28 && y_gap < 18 && (roll & 0x07) == 0 {
                let _ = self.players[1].try_smash();
            }
        }

        self.players[1].move_step(1, dx, dy, CPU_SPEED_FP);
    }

    fn position_disc_for_serve(&mut self, server: u8) {
        let p = self.players[usize::from(server)];
        let offset = if server == 0 { 14 } else { -14 };
        self.disc.x_fp = p.x_fp + px_to_fp(offset);
        self.disc.y_fp = p.y_fp;
        self.disc.vx_fp = 0;
        self.disc.vy_fp = 0;
        self.disc.curve_fp = 0;
        self.disc.is_super = false;
        self.disc.last_hitter = Some(server);
        self.disc.trail_count = 0;
    }

    fn launch_serve(&mut self, server: u8) {
        let roll = self.next_rand();
        let vy_choices: [i32; 4] = [-260, -140, 140, 260];
        let vy = vy_choices[(roll as usize) & 3];
        let vx = if server == 0 {
            SERVE_SPEED_FP
        } else {
            -SERVE_SPEED_FP
        };
        self.disc.vx_fp = vx;
        self.disc.vy_fp = vy;
        self.disc.curve_fp = 0;
        self.disc.is_super = false;
        self.disc.last_hitter = Some(server);
        self.disc.record_trail();
        self.phase = GamePhase::Playing;
        self.synth.play(SoundEffect::PaddleHit);
    }

    fn prepare_serve(&mut self, server: u8) {
        self.players = [Athlete::spawn(0), Athlete::spawn(1)];
        self.disc = DiscState::held_by(server);
        self.rally = 0;
        self.synth.set_rally_boost(0);
        self.phase = GamePhase::Serve {
            server,
            remaining_ms: SERVE_DURATION_MS,
        };
    }

    fn step_disc(&mut self) {
        self.disc.record_trail();

        if self.disc.curve_fp != 0 {
            self.disc.vy_fp =
                (self.disc.vy_fp + self.disc.curve_fp).clamp(-MAX_DISC_VY_FP, MAX_DISC_VY_FP);
        }

        self.disc.x_fp += self.disc.vx_fp;
        self.disc.y_fp += self.disc.vy_fp;

        // Top and bottom neon rail bounces.
        let min_y_fp = px_to_fp(COURT_TOP + DISC_RADIUS_PX);
        let max_y_fp = px_to_fp(COURT_BOTTOM - DISC_RADIUS_PX);
        if self.disc.y_fp <= min_y_fp && self.disc.vy_fp < 0 {
            self.disc.y_fp = min_y_fp;
            self.disc.vy_fp = -self.disc.vy_fp;
            self.disc.curve_fp = -(self.disc.curve_fp / 2);
            self.spark = Some(WallSpark {
                x: fp_to_px(self.disc.x_fp) as i16,
                y: COURT_TOP as i16,
                remaining_ms: SPARK_DURATION_MS,
            });
            self.synth.play(SoundEffect::WallBounce);
        } else if self.disc.y_fp >= max_y_fp && self.disc.vy_fp > 0 {
            self.disc.y_fp = max_y_fp;
            self.disc.vy_fp = -self.disc.vy_fp;
            self.disc.curve_fp = -(self.disc.curve_fp / 2);
            self.spark = Some(WallSpark {
                x: fp_to_px(self.disc.x_fp) as i16,
                y: COURT_BOTTOM as i16,
                remaining_ms: SPARK_DURATION_MS,
            });
            self.synth.play(SoundEffect::WallBounce);
        }

        // Check paddle / athlete collisions.
        if self.check_athlete_hit(0) || self.check_athlete_hit(1) {
            return;
        }

        // Check goal walls.
        let left_goal_fp = px_to_fp(COURT_LEFT + DISC_RADIUS_PX / 2);
        let right_goal_fp = px_to_fp(COURT_RIGHT - DISC_RADIUS_PX / 2);
        if self.disc.x_fp <= left_goal_fp {
            self.score_goal(1);
        } else if self.disc.x_fp >= right_goal_fp {
            self.score_goal(0);
        }
    }

    fn check_athlete_hit(&mut self, player: u8) -> bool {
        if self.disc.last_hitter == Some(player) {
            return false;
        }
        let p = self.players[usize::from(player)];
        let dx_px = fp_to_px(self.disc.x_fp - p.x_fp);
        let dy_px = fp_to_px(self.disc.y_fp - p.y_fp);
        let hit_radius = PLAYER_RADIUS_PX + DISC_RADIUS_PX;
        if dx_px * dx_px + dy_px * dy_px > hit_radius * hit_radius {
            return false;
        }

        self.rally = self.rally.saturating_add(1);
        self.synth.set_rally_boost(self.rally);

        let (_, input_y) = if player == 0 {
            self.p1_move_dir()
        } else if self.is_two_player() {
            pad_dir(self.prev_pads[1])
        } else {
            (0, dy_px.signum() as i8)
        };

        let is_smash = p.smash_window_ms > 0;
        let speed_fp = if is_smash {
            SMASH_DISC_SPEED_FP
        } else {
            (BASE_DISC_SPEED_FP + i32::from(self.rally).saturating_mul(RALLY_SPEED_STEP_FP))
                .min(MAX_NORMAL_SPEED_FP)
        };

        let vx_sign = if player == 0 { 1 } else { -1 };
        let raw_vy = dy_px * 64 + i32::from(input_y) * 240;
        let vy_fp = raw_vy.clamp(-MAX_DISC_VY_FP, MAX_DISC_VY_FP);

        self.disc.vx_fp = vx_sign * speed_fp;
        self.disc.vy_fp = vy_fp;
        self.disc.is_super = is_smash;
        self.disc.curve_fp = if is_smash {
            let curve_dir = if input_y != 0 {
                i32::from(input_y)
            } else if dy_px >= 0 {
                1
            } else {
                -1
            };
            curve_dir * SMASH_CURVE_FP
        } else {
            0
        };
        self.disc.last_hitter = Some(player);
        // Push disc cleanly outside athlete body so it flies crisp immediately.
        self.disc.x_fp = p.x_fp + vx_sign * px_to_fp(hit_radius + 1);

        let athlete = &mut self.players[usize::from(player)];
        athlete.hit_flash_ms = HIT_FLASH_MS;
        athlete.smash_window_ms = 0;

        self.synth.play(if is_smash {
            SoundEffect::PowerSmash
        } else {
            SoundEffect::PaddleHit
        });
        true
    }

    fn score_goal(&mut self, scorer: u8) {
        let zone = goal_zone_for_y(fp_to_px(self.disc.y_fp));
        let pts = zone.points();
        let idx = usize::from(scorer);
        self.scores[idx] = self.scores[idx].saturating_add(pts);
        self.rally = 0;
        self.synth.set_rally_boost(0);

        if self.scores[idx] >= WINNING_SCORE {
            self.phase = GamePhase::MatchOver { winner: scorer };
            self.synth.pause_bgm();
            self.synth.play(SoundEffect::MatchWin);
        } else {
            self.phase = GamePhase::Goal {
                scorer,
                points: pts,
                remaining_ms: GOAL_DURATION_MS,
            };
            self.synth.play(if pts >= 5 {
                SoundEffect::Goal5Pt
            } else {
                SoundEffect::Goal3Pt
            });
        }
    }

    fn toggle_pause(&mut self) -> bool {
        match self.phase {
            GamePhase::Paused => {
                self.phase = self.resume_phase;
                self.synth.resume_bgm();
                true
            }
            GamePhase::MatchOver { .. } => false,
            other => {
                self.resume_phase = other;
                self.phase = GamePhase::Paused;
                self.synth.pause_bgm();
                true
            }
        }
    }

    fn trigger_player_smash(&mut self, player: u8) -> bool {
        if let GamePhase::Serve { server, .. } = self.phase {
            if server == player {
                self.launch_serve(server);
                return true;
            }
        }
        if self.phase != GamePhase::Playing {
            return false;
        }
        self.players[usize::from(player)].try_smash()
    }

    fn trigger_player_dash(&mut self, player: u8, dir_x: i8, dir_y: i8) -> bool {
        if !matches!(self.phase, GamePhase::Playing | GamePhase::Serve { .. }) {
            return false;
        }
        let fallback_x = if player == 0 { 1 } else { -1 };
        if self.players[usize::from(player)].try_dash(dir_x, dir_y, fallback_x) {
            self.synth.play(SoundEffect::Dash);
            true
        } else {
            false
        }
    }

    fn nudge_p1_keyboard(&mut self, dx: i8, dy: i8) -> bool {
        if !matches!(self.phase, GamePhase::Playing | GamePhase::Serve { .. }) {
            return false;
        }
        self.kb_dir_x = dx;
        self.kb_dir_y = dy;
        self.kb_hold_ms = KB_HOLD_DURATION_MS;
        self.players[0].move_step(0, dx, dy, PLAYER_SPEED_FP);
        if let GamePhase::Serve { server: 0, .. } = self.phase {
            self.position_disc_for_serve(0);
        }
        true
    }

    fn handle_gamepad(&mut self, pad: GamepadState) -> bool {
        let pad_id = pad.pad_id();
        if pad_id > 1 {
            return false;
        }
        if pad_id == 1 && !self.is_two_player() {
            return false;
        }

        let idx = usize::from(pad_id);
        let prev = self.prev_pads[idx];
        self.prev_pads[idx] = pad;

        let b1_edge = pad.button(1) && !prev.button(1);
        let b2_edge = pad.button(2) && !prev.button(2);
        let b3_edge = pad.button(3) && !prev.button(3);
        let b4_edge = pad.button(4) && !prev.button(4);
        let r1_edge = pad.button(6) && !prev.button(6);
        let start_edge = pad.button(10) && !prev.button(10);

        if pad_id == 0 && r1_edge {
            self.synth.toggle_mute();
            return true;
        }

        if matches!(self.phase, GamePhase::MatchOver { .. }) {
            if start_edge || b1_edge || b3_edge {
                self.restart();
                return true;
            }
            return false;
        }

        if start_edge {
            return self.toggle_pause();
        }

        let mut changed = pad_dir(pad) != pad_dir(prev);

        if b1_edge || b3_edge {
            changed |= self.trigger_player_smash(pad_id);
        }
        if b2_edge || b4_edge {
            let (dx, dy) = pad_dir(pad);
            changed |= self.trigger_player_dash(pad_id, dx, dy);
        }

        changed
    }

    #[cfg(test)]
    pub(crate) fn set_test_disc(
        &mut self,
        x_px: i32,
        y_px: i32,
        vx_fp: i32,
        vy_fp: i32,
        last_hitter: Option<u8>,
    ) {
        self.phase = GamePhase::Playing;
        self.disc.x_fp = px_to_fp(x_px);
        self.disc.y_fp = px_to_fp(y_px);
        self.disc.vx_fp = vx_fp;
        self.disc.vy_fp = vy_fp;
        self.disc.curve_fp = 0;
        self.disc.is_super = false;
        self.disc.last_hitter = last_hitter;
    }

    #[cfg(test)]
    pub(crate) fn set_test_scores(&mut self, p1: u8, p2: u8) {
        self.scores = [p1, p2];
    }

    #[cfg(test)]
    pub(crate) fn player_pos_px(&self, player: u8) -> (i32, i32) {
        let p = self.players[usize::from(player)];
        (fp_to_px(p.x_fp), fp_to_px(p.y_fp))
    }

    #[cfg(test)]
    pub(crate) fn disc_state_snapshot(&self) -> (i32, i32, i32, i32, bool) {
        (
            fp_to_px(self.disc.x_fp),
            fp_to_px(self.disc.y_fp),
            self.disc.vx_fp,
            self.disc.vy_fp,
            self.disc.is_super,
        )
    }

    #[cfg(test)]
    pub(crate) fn player_dash_cooldown(&self, player: u8) -> u16 {
        self.players[usize::from(player)].dash_cooldown_ms
    }
}

impl Default for BadgerSmashSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerSmashSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BadgerSmashSession {
    fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        let Some(prev) = self.last_now_ms else {
            self.last_now_ms = Some(now_ms);
            return TickEffect::Idle;
        };
        if now_ms <= prev {
            return TickEffect::Idle;
        }
        self.last_now_ms = Some(now_ms);
        let dt = now_ms.saturating_sub(prev).min(u64::from(MAX_TICK_DT_MS)) as u16;
        if self.step_ms(dt) {
            TickEffect::MediaOnly
        } else {
            TickEffect::Idle
        }
    }

    fn handle_input(&mut self, input: AppInput) -> bool {
        match input {
            AppInput::Gamepad(pad) => self.handle_gamepad(pad),
            AppInput::Char('m' | 'M') => {
                self.synth.toggle_mute();
                true
            }
            AppInput::Char('p' | 'P') => self.toggle_pause(),
            AppInput::Char(' ') | AppInput::Enter => {
                if matches!(self.phase, GamePhase::MatchOver { .. }) {
                    self.restart();
                    true
                } else if self.phase == GamePhase::Paused {
                    self.toggle_pause()
                } else {
                    self.trigger_player_smash(0)
                }
            }
            AppInput::Char('x' | 'X' | 'e' | 'E') | AppInput::Tab => {
                let (dx, dy) = self.p1_move_dir();
                self.trigger_player_dash(0, dx, dy)
            }
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => self.nudge_p1_keyboard(-1, 0),
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => self.nudge_p1_keyboard(1, 0),
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => self.nudge_p1_keyboard(0, -1),
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => self.nudge_p1_keyboard(0, 1),
            _ => false,
        }
    }

    fn suspend_clock(&mut self) {
        self.last_now_ms = None;
        self.kb_dir_x = 0;
        self.kb_dir_y = 0;
        self.kb_hold_ms = 0;
        self.prev_pads = [GamepadState::new(0, 0, 0), GamepadState::new(1, 0, 0)];
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        self.connected_gamepads = mask;
    }

    fn handle_confirm(&mut self) -> bool {
        if matches!(self.phase, GamePhase::MatchOver { .. }) {
            self.restart();
            true
        } else if self.phase == GamePhase::Paused {
            self.toggle_pause()
        } else {
            self.trigger_player_smash(0)
        }
    }
}

/// Extracts normalized `(dx, dy)` in `{-1, 0, 1}` from a [`GamepadState`].
const fn pad_dir(pad: GamepadState) -> (i8, i8) {
    let dx = match (pad.left(), pad.right()) {
        (true, false) => -1,
        (false, true) => 1,
        _ => 0,
    };
    let dy = match (pad.up(), pad.down()) {
        (true, false) => -1,
        (false, true) => 1,
        _ => 0,
    };
    (dx, dy)
}
