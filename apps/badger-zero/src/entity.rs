//! Anti-gravity hover-craft entities, 4 machine archetypes, league classes, and F-Zero physics
//! (`#![no_std]`, zero-heap, zero-float).

use badger_compositor::Color;

use crate::math::{cos_q10_fine, isqrt_u32, sin_q10_fine, POS_SHIFT, TRIG_SHIFT};
use crate::track::{TileKind, TrackMap, WAYPOINT_COUNT, WORLD_TEXELS};

/// Maximum human players supported simultaneously (up to 4 USB controllers).
pub const MAX_PLAYERS: usize = 4;
/// Total hover-craft on the grid (`1..=4` humans + remaining slots filled by CPU pilots).
pub const MAX_RACERS: usize = 8;
/// Laps required to finish a Grand Prix race.
pub const TOTAL_LAPS: u8 = 3;
/// Cup points awarded for finishing `1st..=8th`.
pub const CUP_POINTS: [u16; MAX_RACERS] = [10, 7, 5, 4, 3, 2, 1, 0];

/// Maximum shield energy (percentage-scaled `0..=100`).
pub const MAX_SHIELD: u16 = 100;
/// Minimum shield required to trigger manual Lap-2+ boost.
pub const BOOST_MIN_SHIELD: u16 = 12;

/// Input source bound to one hover-craft slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerKind {
    Keyboard,
    Gamepad(u8),
    Cpu,
}

impl ControllerKind {
    #[must_use]
    pub const fn is_human(self) -> bool {
        !matches!(self, Self::Cpu)
    }

    #[must_use]
    pub const fn gamepad_id(self) -> Option<u8> {
        match self {
            Self::Gamepad(id) => Some(id),
            Self::Keyboard | Self::Cpu => None,
        }
    }
}

/// Four iconic anti-gravity hover-craft archetypes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MachineKind {
    /// Balanced blue all-rounder (Blue Falcon homage).
    BlueBadger,
    /// Rapid acceleration & boost specialist with lighter shield (Golden Fox homage).
    GoldenVixen,
    /// Heavy top-speed juggernaut with massive shield (Wild Goose homage).
    WildBoar,
    /// Razor-sharp cornering & high grip speedster (Fire Stingray homage).
    NeonStingray,
}

impl MachineKind {
    pub const ALL: [Self; 4] = [
        Self::BlueBadger,
        Self::GoldenVixen,
        Self::WildBoar,
        Self::NeonStingray,
    ];

    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::BlueBadger => 0,
            Self::GoldenVixen => 1,
            Self::WildBoar => 2,
            Self::NeonStingray => 3,
        }
    }

    #[must_use]
    pub const fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    #[must_use]
    pub const fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::BlueBadger => "BLUE BADGER",
            Self::GoldenVixen => "GOLDEN VIXEN",
            Self::WildBoar => "WILD BOAR",
            Self::NeonStingray => "NEON STINGRAY",
        }
    }

    #[must_use]
    pub const fn short_code(self) -> &'static str {
        match self {
            Self::BlueBadger => "B-07",
            Self::GoldenVixen => "G-03",
            Self::WildBoar => "W-02",
            Self::NeonStingray => "N-05",
        }
    }

    #[must_use]
    pub const fn colors(self) -> MachineColors {
        match self {
            Self::BlueBadger => MachineColors {
                hull: Color::rgb(42, 132, 255),
                trim: Color::rgb(245, 214, 58),
                canopy: Color::rgb(138, 242, 255),
                thruster: Color::rgb(78, 224, 255),
            },
            Self::GoldenVixen => MachineColors {
                hull: Color::rgb(252, 198, 42),
                trim: Color::rgb(232, 62, 54),
                canopy: Color::rgb(82, 238, 198),
                thruster: Color::rgb(255, 138, 42),
            },
            Self::WildBoar => MachineColors {
                hull: Color::rgb(52, 206, 114),
                trim: Color::rgb(238, 244, 252),
                canopy: Color::rgb(255, 212, 74),
                thruster: Color::rgb(122, 255, 148),
            },
            Self::NeonStingray => MachineColors {
                hull: Color::rgb(238, 56, 148),
                trim: Color::rgb(64, 236, 255),
                canopy: Color::rgb(255, 232, 128),
                thruster: Color::rgb(255, 88, 218),
            },
        }
    }

    #[must_use]
    pub const fn stats(self) -> MachineStats {
        match self {
            Self::BlueBadger => MachineStats {
                top_speed_fp: 940,
                accel_fp: 32,
                grip_shift: 3, // blend 1/8 per tick
                turn_rate: 440,
                boost_bonus_fp: 380,
                shield_armor: 100, // 100% normal damage
                weight: 10,
                bar_speed: 4,
                bar_accel: 3,
                bar_grip: 4,
                bar_shield: 4,
            },
            Self::GoldenVixen => MachineStats {
                top_speed_fp: 890,
                accel_fp: 42,
                grip_shift: 3,
                turn_rate: 460,
                boost_bonus_fp: 440,
                shield_armor: 120, // takes 20% more damage
                weight: 8,
                bar_speed: 3,
                bar_accel: 5,
                bar_grip: 3,
                bar_shield: 2,
            },
            Self::WildBoar => MachineStats {
                top_speed_fp: 980,
                accel_fp: 26,
                grip_shift: 4, // heavier drift
                turn_rate: 390,
                boost_bonus_fp: 360,
                shield_armor: 75, // takes 25% less damage
                weight: 14,
                bar_speed: 5,
                bar_accel: 2,
                bar_grip: 3,
                bar_shield: 5,
            },
            Self::NeonStingray => MachineStats {
                top_speed_fp: 965,
                accel_fp: 29,
                grip_shift: 2, // razor grip (1/4 blend)
                turn_rate: 485,
                boost_bonus_fp: 390,
                shield_armor: 95,
                weight: 11,
                bar_speed: 5,
                bar_accel: 3,
                bar_grip: 5,
                bar_shield: 3,
            },
        }
    }
}

/// Visual livery colors for one hover-craft.
#[derive(Clone, Copy, Debug)]
pub struct MachineColors {
    pub hull: Color,
    pub trim: Color,
    pub canopy: Color,
    pub thruster: Color,
}

/// Integer handling & performance profile for one hover-craft.
#[derive(Clone, Copy, Debug)]
pub struct MachineStats {
    pub top_speed_fp: i32,
    pub accel_fp: i32,
    pub grip_shift: i32,
    pub turn_rate: i32,
    pub boost_bonus_fp: i32,
    pub shield_armor: u16,
    pub weight: i32,
    pub bar_speed: u8,
    pub bar_accel: u8,
    pub bar_grip: u8,
    pub bar_shield: u8,
}

/// Grand Prix speed league.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeagueClass {
    Standard,
    Expert,
    Master,
}

impl LeagueClass {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Expert, Self::Master];

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Standard => Self::Expert,
            Self::Expert => Self::Master,
            Self::Master => Self::Standard,
        }
    }

    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::Standard => Self::Master,
            Self::Expert => Self::Standard,
            Self::Master => Self::Expert,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Standard => "STANDARD",
            Self::Expert => "EXPERT",
            Self::Master => "MASTER",
        }
    }

    /// Speed multiplier in percent (`100`, `112`, `124`).
    #[must_use]
    pub const fn speed_pct(self) -> i32 {
        match self {
            Self::Standard => 100,
            Self::Expert => 112,
            Self::Master => 124,
        }
    }

    /// CPU pace multiplier in percent (`88`, `97`, `104`).
    #[must_use]
    pub const fn cpu_pct(self) -> i32 {
        match self {
            Self::Standard => 88,
            Self::Expert => 97,
            Self::Master => 104,
        }
    }
}

/// Per-tick semantic driving input for one hover-craft.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RacerInput {
    pub steer: i8, // -1 left, 0 neutral, +1 right
    pub accelerate: bool,
    pub brake: bool,
    pub lean_left: bool,   // L shoulder: air-brake / lean left
    pub lean_right: bool,  // R shoulder: air-brake / lean right
    pub boost: bool,       // Manual boost (Lap 2+, drains shield)
    pub side_attack: bool, // Side-ram / spin attack trigger
}

/// Sound/UI events emitted when advancing one hover-craft by one simulation tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CraftStepEvents {
    pub dashed: bool,
    pub boosted: bool,
    pub jumped: bool,
    pub pit_charging: bool,
    pub wall_spark: bool,
    pub exploded: bool,
    pub completed_lap: bool,
    pub finished_race: bool,
}

/// Live simulation state of one anti-gravity hover-craft.
#[derive(Clone, Copy, Debug)]
pub struct HoverCraft {
    slot: u8,
    controller: ControllerKind,
    machine: MachineKind,
    x_fp: i32,
    y_fp: i32,
    vx_fp: i32,
    vy_fp: i32,
    angle_q8: u16,
    speed_fp: i32,
    lean_visual: i8, // -2..=+2 banking tilt for renderer
    z_height: i32,   // Airborne height in Q4 texels (0 = hovering at track level)
    vz: i32,         // Vertical velocity in Q4 texels/tick
    shield: u16,     // 0..=MAX_SHIELD
    boost_ticks: u8,
    dash_ticks: u8,
    attack_ticks: u8,
    attack_cooldown: u8,
    spark_ticks: u8,
    pit_glow_ticks: u8,
    explode_ticks: u8,
    lap: u8, // 1..=TOTAL_LAPS
    next_waypoint: u8,
    waypoints_cleared: u8,
    finished: bool,
    finish_order: u8,
    race_ticks: u32,
    cup_points: u16,
}

impl HoverCraft {
    /// Creates a hover-craft positioned on the starting grid of `track`.
    #[must_use]
    pub fn on_grid(
        slot: u8,
        controller: ControllerKind,
        machine: MachineKind,
        track: &TrackMap,
    ) -> Self {
        let (x_fp, y_fp, angle_q8) = track.start_grid_pose(slot as usize);
        Self {
            slot,
            controller,
            machine,
            x_fp,
            y_fp,
            vx_fp: 0,
            vy_fp: 0,
            angle_q8,
            speed_fp: 0,
            lean_visual: 0,
            z_height: 0,
            vz: 0,
            shield: MAX_SHIELD,
            boost_ticks: 0,
            dash_ticks: 0,
            attack_ticks: 0,
            attack_cooldown: 0,
            spark_ticks: 0,
            pit_glow_ticks: 0,
            explode_ticks: 0,
            lap: 1,
            next_waypoint: 1,
            waypoints_cleared: 0,
            finished: false,
            finish_order: 0,
            race_ticks: 0,
            cup_points: 0,
        }
    }

    #[must_use]
    pub const fn slot(&self) -> u8 {
        self.slot
    }

    #[must_use]
    pub const fn controller(&self) -> ControllerKind {
        self.controller
    }

    pub fn set_controller(&mut self, controller: ControllerKind) {
        self.controller = controller;
    }

    #[must_use]
    pub const fn machine(&self) -> MachineKind {
        self.machine
    }

    pub fn set_machine(&mut self, machine: MachineKind) {
        self.machine = machine;
    }

    #[must_use]
    pub const fn x_fp(&self) -> i32 {
        self.x_fp
    }

    #[must_use]
    pub const fn y_fp(&self) -> i32 {
        self.y_fp
    }

    #[must_use]
    pub const fn x_texels(&self) -> i32 {
        self.x_fp >> POS_SHIFT
    }

    #[must_use]
    pub const fn y_texels(&self) -> i32 {
        self.y_fp >> POS_SHIFT
    }

    #[must_use]
    pub const fn angle_q8(&self) -> u16 {
        self.angle_q8
    }

    #[must_use]
    pub const fn angle_u8(&self) -> u8 {
        (self.angle_q8 >> 8) as u8
    }

    #[must_use]
    pub const fn speed_fp(&self) -> i32 {
        self.speed_fp
    }

    /// Displays speed in futuristic F-Zero `KM/H` (`0..~1450 KM/H`).
    #[must_use]
    pub const fn speed_kmh(&self) -> u16 {
        if self.speed_fp <= 0 {
            0
        } else {
            ((self.speed_fp as u32 * 96) / 100) as u16
        }
    }

    #[must_use]
    pub const fn lean_visual(&self) -> i8 {
        self.lean_visual
    }

    /// Airborne height in world texels (`0` when hovering normally on track).
    #[must_use]
    pub const fn airborne_texels(&self) -> i32 {
        self.z_height >> 4
    }

    #[must_use]
    pub const fn is_airborne(&self) -> bool {
        self.z_height > 0
    }

    #[must_use]
    pub const fn shield(&self) -> u16 {
        self.shield
    }

    #[must_use]
    pub const fn is_boosting(&self) -> bool {
        self.boost_ticks > 0 || self.dash_ticks > 0
    }

    #[must_use]
    pub const fn is_attacking(&self) -> bool {
        self.attack_ticks > 0
    }

    #[must_use]
    pub const fn is_sparking(&self) -> bool {
        self.spark_ticks > 0
    }

    #[must_use]
    pub const fn is_pit_charging(&self) -> bool {
        self.pit_glow_ticks > 0
    }

    #[must_use]
    pub const fn is_exploding(&self) -> bool {
        self.explode_ticks > 0
    }

    #[must_use]
    pub const fn lap(&self) -> u8 {
        self.lap
    }

    #[must_use]
    pub const fn next_waypoint(&self) -> u8 {
        self.next_waypoint
    }

    #[must_use]
    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    #[must_use]
    pub const fn finish_order(&self) -> u8 {
        self.finish_order
    }

    #[must_use]
    pub const fn cup_points(&self) -> u16 {
        self.cup_points
    }

    pub fn add_cup_points(&mut self, pts: u16) {
        self.cup_points = self.cup_points.saturating_add(pts);
    }

    /// Whether manual Boost is unlocked (Lap 2+ with enough shield).
    #[must_use]
    pub const fn boost_ready(&self) -> bool {
        self.lap >= 2 && self.shield > BOOST_MIN_SHIELD && !self.finished && self.explode_ticks == 0
    }

    /// Monotonic progress score used to rank racers `1st..8th`.
    #[must_use]
    pub fn progress_score(&self, track: &TrackMap) -> i64 {
        if self.finished {
            return 10_000_000_000i64 - (i64::from(self.finish_order) * 100_000);
        }
        let wp = track.waypoints()[self.next_waypoint as usize];
        let dx = wp.x - self.x_texels();
        let dy = wp.y - self.y_texels();
        let dist = i64::from(isqrt_u32((dx * dx + dy * dy) as u32));
        let lap_score = i64::from(self.lap) * 1_000_000;
        let wp_score = i64::from(self.waypoints_cleared) * 50_000;
        lap_score + wp_score - dist
    }

    /// Applies shield damage scaled by machine armor; returns `true` if the craft exploded.
    pub fn apply_damage(&mut self, raw_damage: u16) -> bool {
        if self.explode_ticks > 0 || self.finished {
            return false;
        }
        let armor = self.machine.stats().shield_armor;
        let scaled = ((u32::from(raw_damage) * u32::from(armor)) / 100).max(1) as u16;
        self.shield = self.shield.saturating_sub(scaled);
        self.spark_ticks = 8;
        if self.shield == 0 {
            self.explode_ticks = 36;
            self.speed_fp = 0;
            self.vx_fp = 0;
            self.vy_fp = 0;
            self.boost_ticks = 0;
            self.dash_ticks = 0;
            true
        } else {
            false
        }
    }

    /// Applies an external knockback impulse (e.g. craft-to-craft collision).
    pub fn apply_impulse(&mut self, ix: i32, iy: i32) {
        self.vx_fp += ix;
        self.vy_fp += iy;
    }

    /// Advances one simulation tick (~30 Hz) with full F-Zero hover physics.
    pub fn step(
        &mut self,
        input: RacerInput,
        track: &TrackMap,
        league: LeagueClass,
        finished_count: &mut u8,
    ) -> CraftStepEvents {
        let mut events = CraftStepEvents::default();

        if !self.finished {
            self.race_ticks = self.race_ticks.saturating_add(1);
        }
        self.spark_ticks = self.spark_ticks.saturating_sub(1);
        self.pit_glow_ticks = self.pit_glow_ticks.saturating_sub(1);
        self.attack_ticks = self.attack_ticks.saturating_sub(1);
        self.attack_cooldown = self.attack_cooldown.saturating_sub(1);

        // Handle explosion & quick respawn on track centerline.
        if self.explode_ticks > 0 {
            self.explode_ticks -= 1;
            if self.explode_ticks == 0 {
                let prev_wp = (self.next_waypoint as usize + WAYPOINT_COUNT - 1) % WAYPOINT_COUNT;
                let wp = track.waypoints()[prev_wp];
                let next_wp = track.waypoints()[self.next_waypoint as usize];
                self.x_fp = wp.x << POS_SHIFT;
                self.y_fp = wp.y << POS_SHIFT;
                self.angle_q8 =
                    (crate::math::atan2_u8(next_wp.y - wp.y, next_wp.x - wp.x) as u16) << 8;
                self.shield = 60;
                self.z_height = 0;
                self.vz = 0;
            }
            return events;
        }

        let stats = self.machine.stats();
        let speed_scale = if self.controller.is_human() {
            league.speed_pct()
        } else {
            (league.speed_pct() * league.cpu_pct()) / 100
        };

        // Side-attack activation (Y button / X key).
        if input.side_attack && self.attack_cooldown == 0 && !self.finished {
            self.attack_ticks = 14;
            self.attack_cooldown = 28;
        }

        // Manual Boost (unlocked from Lap 2+, F-Zero X style: drains shield energy!).
        if input.boost && self.boost_ticks == 0 && self.boost_ready() {
            self.boost_ticks = 26;
            self.shield = self.shield.saturating_sub(10).max(1);
            events.boosted = true;
        }
        if self.boost_ticks > 0 {
            self.boost_ticks -= 1;
            if self.boost_ticks % 6 == 0 && self.shield > 1 {
                self.shield = self.shield.saturating_sub(1);
            }
        }
        if self.dash_ticks > 0 {
            self.dash_ticks -= 1;
        }

        // Steering + L/R Air-Braking / Lean-Turn!
        let mut lean_dir: i32 = 0;
        if input.lean_left && !input.lean_right {
            lean_dir = -1;
        } else if input.lean_right && !input.lean_left {
            lean_dir = 1;
        }

        let steer_dir = i32::from(input.steer);
        let turn_mult = if steer_dir != 0 && steer_dir == lean_dir {
            145 // Sharp F-Zero L/R lean turn!
        } else if lean_dir != 0 {
            115
        } else {
            100
        };
        let delta_angle =
            (steer_dir * stats.turn_rate * turn_mult) / 100 + (lean_dir * stats.turn_rate) / 3;
        self.angle_q8 = self.angle_q8.wrapping_add(delta_angle as u16);

        // Visual banking angle (-2..=+2).
        self.lean_visual = (steer_dir + lean_dir).clamp(-2, 2) as i8;

        // Current tile under the hover-craft.
        let tile = track.tile_at_texel(self.x_texels(), self.y_texels());

        // Compute target max speed.
        let mut max_speed = (stats.top_speed_fp * speed_scale) / 100;
        if self.boost_ticks > 0 {
            max_speed += stats.boost_bonus_fp;
        }
        if self.dash_ticks > 0 {
            max_speed += 420;
        }
        if tile == TileKind::Rough && !self.is_airborne() {
            max_speed = (max_speed * 68) / 100;
        }

        // Longitudinal acceleration / braking / drag.
        if input.accelerate {
            let accel = if self.is_boosting() {
                stats.accel_fp * 2
            } else {
                stats.accel_fp
            };
            self.speed_fp = (self.speed_fp + accel).min(max_speed);
        } else if input.brake {
            self.speed_fp = (self.speed_fp - 44).max(-160);
        } else {
            // Smooth hover coasting drag.
            self.speed_fp = (self.speed_fp * 97) / 100;
            if self.speed_fp.abs() < 8 {
                self.speed_fp = 0;
            }
        }
        if self.speed_fp > max_speed {
            self.speed_fp -= ((self.speed_fp - max_speed) / 8).max(4);
        }

        // Compute desired forward velocity + lateral lean strafe.
        let cos_a = cos_q10_fine(self.angle_q8);
        let sin_a = sin_q10_fine(self.angle_q8);
        let strafe_fp = lean_dir * (self.speed_fp / 5);
        let target_vx =
            ((self.speed_fp * cos_a) >> TRIG_SHIFT) - ((strafe_fp * sin_a) >> TRIG_SHIFT);
        let target_vy =
            ((self.speed_fp * sin_a) >> TRIG_SHIFT) + ((strafe_fp * cos_a) >> TRIG_SHIFT);

        // Hover momentum blend (slippery on Ice, crisp on Road, reduced control when airborne).
        let grip_shift = if self.is_airborne() || tile == TileKind::Ice {
            5
        } else {
            stats.grip_shift
        };
        self.vx_fp += (target_vx - self.vx_fp) >> grip_shift;
        self.vy_fp += (target_vy - self.vy_fp) >> grip_shift;

        // Airborne jump physics.
        if self.z_height > 0 || self.vz > 0 {
            self.z_height += self.vz;
            self.vz -= 12; // Gravity
            if self.z_height <= 0 {
                self.z_height = 0;
                self.vz = 0;
            }
        }

        // Integrate world position and check Energy Guardrails.
        let next_x =
            (self.x_fp + self.vx_fp).clamp(16 << POS_SHIFT, (WORLD_TEXELS - 16) << POS_SHIFT);
        let next_y =
            (self.y_fp + self.vy_fp).clamp(16 << POS_SHIFT, (WORLD_TEXELS - 16) << POS_SHIFT);
        let next_tile = track.tile_at_texel(next_x >> POS_SHIFT, next_y >> POS_SHIFT);

        if !next_tile.is_track() && !self.is_airborne() {
            // Energy Guardrail bounce! Try axis-separated sliding first.
            let x_ok = track
                .tile_at_texel(next_x >> POS_SHIFT, self.y_texels())
                .is_track();
            let y_ok = track
                .tile_at_texel(self.x_texels(), next_y >> POS_SHIFT)
                .is_track();

            if x_ok {
                self.x_fp = next_x;
                self.vy_fp = -self.vy_fp / 2;
            } else if y_ok {
                self.y_fp = next_y;
                self.vx_fp = -self.vx_fp / 2;
            } else {
                // Push back slightly toward the next waypoint centerline.
                let wp = track.waypoints()[self.next_waypoint as usize];
                let dx = (wp.x << POS_SHIFT) - self.x_fp;
                let dy = (wp.y << POS_SHIFT) - self.y_fp;
                self.x_fp += dx.clamp(-256, 256);
                self.y_fp += dy.clamp(-256, 256);
                self.vx_fp = -self.vx_fp / 3;
                self.vy_fp = -self.vy_fp / 3;
            }
            self.speed_fp = (self.speed_fp * 84) / 100;
            events.wall_spark = true;
            if self.spark_ticks == 0 && self.apply_damage(5) {
                events.exploded = true;
                return events;
            }
        } else {
            self.x_fp = next_x;
            self.y_fp = next_y;
        }

        // Ground tile effects (Dash-Plate, Pit-Zone, Jump-Plate, Rough).
        if !self.is_airborne() {
            let landed_tile = track.tile_at_texel(self.x_texels(), self.y_texels());
            match landed_tile {
                TileKind::DashPlate => {
                    if self.dash_ticks < 24 {
                        events.dashed = true;
                    }
                    self.dash_ticks = 30;
                    self.speed_fp = (self.speed_fp + 260).min(max_speed + 420);
                }
                TileKind::PitZone => {
                    if self.shield < MAX_SHIELD {
                        self.shield = (self.shield + 2).min(MAX_SHIELD);
                        self.pit_glow_ticks = 6;
                        events.pit_charging = true;
                    }
                }
                TileKind::JumpPlate => {
                    if self.speed_fp > 350 {
                        self.vz = 110;
                        self.z_height = 16;
                        events.jumped = true;
                    }
                }
                TileKind::Rough if self.race_ticks % 12 == 0 && self.shield > 1 => {
                    self.shield = self.shield.saturating_sub(1);
                }
                _ => {}
            }
        }

        // Waypoint & lap progression.
        let target_wp = track.waypoints()[self.next_waypoint as usize];
        let dx = target_wp.x - self.x_texels();
        let dy = target_wp.y - self.y_texels();
        if dx * dx + dy * dy <= 95 * 95 {
            let prev = self.next_waypoint;
            self.next_waypoint = ((self.next_waypoint as usize + 1) % WAYPOINT_COUNT) as u8;
            self.waypoints_cleared = self.waypoints_cleared.saturating_add(1);

            // Crossing waypoint 0 after clearing the loop completes a lap!
            if prev == 0 && self.waypoints_cleared >= WAYPOINT_COUNT as u8 {
                self.waypoints_cleared = 0;
                if self.lap >= TOTAL_LAPS {
                    if !self.finished {
                        self.finished = true;
                        *finished_count = finished_count.saturating_add(1);
                        self.finish_order = *finished_count;
                        events.finished_race = true;
                    }
                } else {
                    self.lap += 1;
                    events.completed_lap = true;
                }
            }
        }

        events
    }
}
