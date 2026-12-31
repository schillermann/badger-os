//! Cohesive kart value objects, SNES-style drift/hop/mini-turbo physics, items, hazards, and
//! race standings (`#![no_std]`, zero-heap).

use badger_abi::LanguageTag;
use badger_compositor::{Color, HudFigureColors};

use crate::math::{
    angle_diff_i8, atan2_u8, cos_q10, cos_q10_fine, isqrt_u32, sin_q10, sin_q10_fine, POS_SHIFT,
    TRIG_SHIFT,
};
use crate::track::{TileKind, TrackMap, TrackSector, WAYPOINT_COUNT, WORLD_TEXELS};

/// Maximum simultaneous human players (USB gamepads / splitscreen viewports).
pub const MAX_PLAYERS: usize = 4;
/// Total simultaneous racers in every race (1..=4 human players, remaining slots filled by CPU).
pub const MAX_RACERS: usize = 8;
/// Number of laps per race.
pub const TOTAL_LAPS: u8 = 3;
/// Maximum simultaneous track hazards (dropped bananas + flying badger shells).
pub const MAX_HAZARDS: usize = 16;
/// Minimum hop altitude (above normal hop peak of 15) that clears ground hazards and off-road.
pub const SUPER_JUMP_CLEAR_Z: u8 = 18;
/// Consecutive wrong-way ticks required before the track marshal flags the racer (~0.33 s at 30 Hz).
const WRONG_WAY_TRIGGER_TICKS: u8 = 10;
const WRONG_WAY_MAX_TICKS: u8 = 30;

/// Classic SNES Mario Kart 8-racer Grand Prix points awarded for 1st..8th place.
pub const CUP_POINTS: [u8; MAX_RACERS] = [9, 6, 3, 1, 0, 0, 0, 0];

/// Engine speed class selectable in Match Setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RaceClass {
    Cc50,
    Cc100,
    Cc150,
}

impl RaceClass {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Cc50 => Self::Cc100,
            Self::Cc100 => Self::Cc150,
            Self::Cc150 => Self::Cc50,
        }
    }

    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::Cc50 => Self::Cc150,
            Self::Cc100 => Self::Cc50,
            Self::Cc150 => Self::Cc100,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Cc50 => "50CC",
            Self::Cc100 => "100CC",
            Self::Cc150 => "150CC",
        }
    }

    #[must_use]
    pub const fn max_speed_q8(self) -> i32 {
        match self {
            Self::Cc50 => 620,
            Self::Cc100 => 760,
            Self::Cc150 => 900,
        }
    }
}

/// Immutable bounded top-speed percentage (`85..=115`) applied to a racer's class speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RacePace {
    pct: i32,
}

impl RacePace {
    /// Standard unmodified 100% class speed used for human racers.
    pub const STANDARD: Self = Self { pct: 100 };

    /// Validates and clamps a pace percentage at the boundary.
    #[must_use]
    pub const fn clamped(pct: i32) -> Self {
        let clamped = if pct < 85 {
            85
        } else if pct > 115 {
            115
        } else {
            pct
        };
        Self { pct: clamped }
    }

    #[must_use]
    pub const fn pct(self) -> i32 {
        self.pct
    }

    #[must_use]
    pub const fn scale(self, speed_q8: i32) -> i32 {
        (speed_q8 * self.pct) / 100
    }
}

/// Control assignment for a single racer slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerKind {
    Gamepad(u8),
    Keyboard,
    Cpu,
}

impl ControllerKind {
    #[must_use]
    pub const fn is_human(self) -> bool {
        !matches!(self, Self::Cpu)
    }
}

/// Immutable per-tick driving command for one kart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KartInput {
    steer: i8,
    throttle: bool,
    brake: bool,
    drift: bool,
    use_item: bool,
}

impl KartInput {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(steer: i8, throttle: bool, brake: bool, drift: bool, use_item: bool) -> Self {
        Self {
            steer,
            throttle,
            brake,
            drift,
            use_item,
        }
    }

    #[must_use]
    pub const fn steer(self) -> i8 {
        self.steer
    }

    #[must_use]
    pub const fn throttle(self) -> bool {
        self.throttle
    }

    #[must_use]
    pub const fn brake(self) -> bool {
        self.brake
    }

    #[must_use]
    pub const fn drift(self) -> bool {
        self.drift
    }

    #[must_use]
    pub const fn use_item(self) -> bool {
        self.use_item
    }
}

/// Collectible power-up item held by a kart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    None,
    TurboBerry,
    Banana,
    BadgerShell,
    RedShell,
    SuperStar,
    Lightning,
    Feather,
    Ghost,
}

/// Active hazard type on the track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HazardKind {
    Banana,
    BadgerShell,
    RedShell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HazardPhase {
    /// Briefly airborne right after being dropped; visible on-screen, not yet armed.
    Arming(u8),
    /// Grounded or flying and actively able to hit karts.
    Active,
    /// Recently struck by a kart; harmlessly tumbles away so the player sees what hit them.
    Flung(u8),
}

/// Live hazard entity on the 2D track (`Q8` world coordinates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hazard {
    kind: HazardKind,
    phase: HazardPhase,
    x_q8: i32,
    y_q8: i32,
    vx_q8: i32,
    vy_q8: i32,
    owner: u8,
    grace_ticks: u8,
    ttl_ticks: u16,
}

impl Hazard {
    const RED_SHELL_SPEED_Q8: i32 = 1_220;
    const BANANA_ARM_TICKS: u8 = 5;
    const FLUNG_TICKS: u8 = 14;
    const BANANA_HIT_RADIUS_TEXELS: i32 = 7;
    const SHELL_HIT_RADIUS_TEXELS: i32 = 8;

    /// Drops a stationary banana behind `kart` with a brief visible drop-arc before arming.
    #[must_use]
    pub const fn dropped_banana(kart: &Kart) -> Self {
        let ang = kart.angle_q8();
        let back_x = (cos_q10_fine(ang) * 16) >> (TRIG_SHIFT - POS_SHIFT);
        let back_y = (sin_q10_fine(ang) * 16) >> (TRIG_SHIFT - POS_SHIFT);
        Self {
            kind: HazardKind::Banana,
            phase: HazardPhase::Arming(Self::BANANA_ARM_TICKS),
            x_q8: kart.x_q8() - back_x,
            y_q8: kart.y_q8() - back_y,
            vx_q8: 0,
            vy_q8: 0,
            owner: kart.slot(),
            grace_ticks: 18,
            ttl_ticks: 600,
        }
    }

    /// Launches a bouncing green badger shell straight ahead of `kart`.
    #[must_use]
    pub const fn fired_shell(kart: &Kart) -> Self {
        Self::launched_shell(kart, HazardKind::BadgerShell, 1_150, 180)
    }

    /// Launches a homing red shell ahead of `kart` that curves toward rivals.
    #[must_use]
    pub const fn fired_red_shell(kart: &Kart) -> Self {
        Self::launched_shell(kart, HazardKind::RedShell, Self::RED_SHELL_SPEED_Q8, 210)
    }

    const fn launched_shell(kart: &Kart, kind: HazardKind, speed_q8: i32, ttl_ticks: u16) -> Self {
        let ang = kart.angle_q8();
        let vx = (cos_q10_fine(ang) * speed_q8) >> TRIG_SHIFT;
        let vy = (sin_q10_fine(ang) * speed_q8) >> TRIG_SHIFT;
        Self {
            kind,
            phase: HazardPhase::Active,
            x_q8: kart.x_q8() + vx * 2,
            y_q8: kart.y_q8() + vy * 2,
            vx_q8: vx,
            vy_q8: vy,
            owner: kart.slot(),
            grace_ticks: 10,
            ttl_ticks,
        }
    }

    #[must_use]
    pub const fn kind(&self) -> HazardKind {
        self.kind
    }

    #[must_use]
    pub const fn owner(&self) -> u8 {
        self.owner
    }

    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(self.phase, HazardPhase::Active)
    }

    /// Returns `true` when this hazard is an active homing projectile.
    #[must_use]
    pub const fn is_homing(&self) -> bool {
        matches!(self.kind, HazardKind::RedShell) && matches!(self.phase, HazardPhase::Active)
    }

    /// Returns `true` when this hazard is a stationary road obstacle that karts should avoid.
    #[must_use]
    pub const fn blocks_road(&self) -> bool {
        matches!(self.kind, HazardKind::Banana) && !matches!(self.phase, HazardPhase::Flung(_))
    }

    /// Visual altitude above the road surface for drop-arcs and post-impact tumble animations.
    #[must_use]
    pub const fn z_lift(&self) -> u8 {
        match self.phase {
            HazardPhase::Arming(rem) => rem.saturating_mul(2),
            HazardPhase::Active => 0,
            HazardPhase::Flung(rem) => {
                let elapsed = Self::FLUNG_TICKS.saturating_sub(rem) as u16;
                let left = rem as u16;
                ((elapsed * left * 2) / 3) as u8
            }
        }
    }

    #[must_use]
    pub const fn x_texel(&self) -> i32 {
        self.x_q8 >> POS_SHIFT
    }

    #[must_use]
    pub const fn y_texel(&self) -> i32 {
        self.y_q8 >> POS_SHIFT
    }

    /// Returns `true` when `(target_x, target_y)` lies ahead of this hazard's velocity vector.
    #[must_use]
    pub const fn is_ahead(&self, target_x: i32, target_y: i32) -> bool {
        let dx = target_x - self.x_texel();
        let dy = target_y - self.y_texel();
        dx * self.vx_q8 + dy * self.vy_q8 > 0
    }

    /// Smoothly steers a homing red shell toward `(target_x, target_y)` in world texels.
    pub fn steer_homing(&mut self, target_x: i32, target_y: i32) {
        debug_assert_eq!(self.kind, HazardKind::RedShell);
        let cur_ang = atan2_u8(self.vy_q8, self.vx_q8);
        let desired = atan2_u8(target_y - self.y_texel(), target_x - self.x_texel());
        let step = angle_diff_i8(desired, cur_ang).clamp(-9, 9);
        let next_ang = cur_ang.wrapping_add(step as u8);
        self.vx_q8 = (cos_q10(next_ang) * Self::RED_SHELL_SPEED_Q8) >> TRIG_SHIFT;
        self.vy_q8 = (sin_q10(next_ang) * Self::RED_SHELL_SPEED_Q8) >> TRIG_SHIFT;
    }

    /// Returns a harmless tumbling copy of this hazard after being struck by `kart`.
    #[must_use]
    pub const fn flung_by(self, kart: &Kart) -> Self {
        let ang = kart.angle_q8();
        let fwd_cos = cos_q10_fine(ang);
        let fwd_sin = sin_q10_fine(ang);
        let side: i32 = if (kart.slot() & 1) == 0 { 1 } else { -1 };
        Self {
            phase: HazardPhase::Flung(Self::FLUNG_TICKS),
            vx_q8: ((fwd_cos * 260) + (-fwd_sin * 420 * side)) >> TRIG_SHIFT,
            vy_q8: ((fwd_sin * 260) + (fwd_cos * 420 * side)) >> TRIG_SHIFT,
            ..self
        }
    }

    /// Advances this hazard by one tick; returns `false` when expired.
    pub fn advance(&mut self, track: &TrackMap) -> bool {
        if let HazardPhase::Flung(rem) = self.phase {
            if rem <= 1 {
                return false;
            }
            self.phase = HazardPhase::Flung(rem - 1);
            self.x_q8 += self.vx_q8;
            self.y_q8 += self.vy_q8;
            return true;
        }
        if self.ttl_ticks == 0 {
            return false;
        }
        self.ttl_ticks -= 1;
        if self.grace_ticks > 0 {
            self.grace_ticks -= 1;
        }
        if let HazardPhase::Arming(rem) = self.phase {
            self.phase = if rem <= 1 {
                HazardPhase::Active
            } else {
                HazardPhase::Arming(rem - 1)
            };
            return true;
        }
        match self.kind {
            HazardKind::Banana => {}
            HazardKind::BadgerShell => {
                let nx = self.x_q8 + self.vx_q8;
                let ny = self.y_q8 + self.vy_q8;
                if track.tile_at_texel(nx >> POS_SHIFT, self.y_q8 >> POS_SHIFT) == TileKind::Wall {
                    self.vx_q8 = -self.vx_q8;
                } else {
                    self.x_q8 = nx;
                }
                if track.tile_at_texel(self.x_q8 >> POS_SHIFT, ny >> POS_SHIFT) == TileKind::Wall {
                    self.vy_q8 = -self.vy_q8;
                } else {
                    self.y_q8 = ny;
                }
            }
            HazardKind::RedShell => {
                let nx = self.x_q8 + self.vx_q8;
                let ny = self.y_q8 + self.vy_q8;
                if track.tile_at_texel(nx >> POS_SHIFT, ny >> POS_SHIFT) == TileKind::Wall {
                    return false;
                }
                self.x_q8 = nx;
                self.y_q8 = ny;
            }
        }
        true
    }

    /// Returns `true` when this hazard hits `kart`.
    #[must_use]
    pub fn hits(&self, kart: &Kart) -> bool {
        if !self.is_active() {
            return false;
        }
        if kart.is_ghost() || kart.hop_z() >= SUPER_JUMP_CLEAR_Z {
            return false;
        }
        if self.grace_ticks > 0 && self.owner == kart.slot() {
            return false;
        }
        let radius = match self.kind {
            HazardKind::Banana => Self::BANANA_HIT_RADIUS_TEXELS,
            HazardKind::BadgerShell | HazardKind::RedShell => Self::SHELL_HIT_RADIUS_TEXELS,
        };
        let dx = kart.x_texel() - self.x_texel();
        let dy = kart.y_texel() - self.y_texel();
        dx * dx + dy * dy <= radius * radius
    }
}

/// Lap transition emitted by [`Kart::step`] when a racer crosses the start/finish line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LapEvent {
    #[default]
    None,
    LapCompleted,
    CrossedFinish,
}

/// High-level lap/finish state of a racer for HUD rendering and race orchestration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LapStatus {
    Racing { lap: u8 },
    Finished { place: u8 },
}

/// Physics events emitted during a kart step so the session can trigger SFX.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KartStepEvents {
    pub hopped: bool,
    pub mini_turbo: bool,
    pub boost_pad: bool,
    pub lap_event: LapEvent,
}

#[derive(Clone, Copy, Debug)]
struct KartPose {
    x_q8: i32,
    y_q8: i32,
    angle_q8: u16,
    speed_q8: i32,
    steer_visual: i8,
}

impl KartPose {
    const fn new(x_q8: i32, y_q8: i32, angle_q8: u16) -> Self {
        Self {
            x_q8,
            y_q8,
            angle_q8,
            speed_q8: 0,
            steer_visual: 0,
        }
    }

    const fn x_texel(&self) -> i32 {
        self.x_q8 >> POS_SHIFT
    }

    const fn y_texel(&self) -> i32 {
        self.y_q8 >> POS_SHIFT
    }

    fn clamped_offset(&self, dx_q8: i32, dy_q8: i32) -> (i32, i32) {
        let lo = 36 << POS_SHIFT;
        let hi = (WORLD_TEXELS - 36) << POS_SHIFT;
        (
            (self.x_q8 + dx_q8).clamp(lo, hi),
            (self.y_q8 + dy_q8).clamp(lo, hi),
        )
    }

    fn apply_bump(&mut self, dx_q8: i32, dy_q8: i32) {
        (self.x_q8, self.y_q8) = self.clamped_offset(dx_q8, dy_q8);
    }

    fn apply_bump_on_track(&mut self, dx_q8: i32, dy_q8: i32, track: &TrackMap) {
        let (nx, ny) = self.clamped_offset(dx_q8, dy_q8);
        if track.tile_at_texel(nx >> POS_SHIFT, ny >> POS_SHIFT) != TileKind::Wall {
            self.x_q8 = nx;
            self.y_q8 = ny;
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct DriftState {
    hop_z: u8,
    hop_vz: i8,
    drifting: i8,
    charge: u8,
    prev_btn: bool,
}

impl DriftState {
    fn reset(&mut self) {
        self.drifting = 0;
        self.charge = 0;
    }

    fn trigger_super_jump(&mut self) {
        self.reset();
        self.hop_vz = 10;
        self.hop_z = self.hop_z.max(1);
    }

    /// Updates hop/drift state; returns `(hopped, mini_turbo_boost_ticks)`.
    fn step(&mut self, drift_btn: bool, steer: i8, speed_q8: i32) -> (bool, u8) {
        let pressed = drift_btn && !self.prev_btn;
        self.prev_btn = drift_btn;
        let mut hopped = false;
        let mut mini_turbo = 0u8;

        if pressed && self.hop_z == 0 {
            self.hop_vz = 5;
            hopped = true;
            if steer != 0 && speed_q8 > 220 {
                self.drifting = steer;
                self.charge = 0;
            }
        }

        if self.hop_z > 0 || self.hop_vz > 0 {
            let next_z = i16::from(self.hop_z) + i16::from(self.hop_vz);
            if next_z <= 0 {
                self.hop_z = 0;
                self.hop_vz = 0;
            } else {
                self.hop_z = next_z as u8;
                self.hop_vz -= 1;
            }
        }

        if self.drifting != 0 {
            if !drift_btn || speed_q8 < 180 {
                if self.charge >= 18 {
                    mini_turbo = if self.charge >= 36 { 28 } else { 16 };
                }
                self.reset();
            } else {
                self.charge = self.charge.saturating_add(1);
            }
        } else if drift_btn && steer != 0 && speed_q8 > 260 && self.hop_z > 0 {
            self.drifting = steer;
        }

        (hopped, mini_turbo)
    }
}

#[derive(Clone, Copy, Debug)]
struct KartStatus {
    boost_ticks: u8,
    spin_ticks: u8,
    star_ticks: u8,
    shrink_ticks: u8,
    ghost_ticks: u8,
    draft_ticks: u8,
    bump_cooldown: u8,
    wrong_way_ticks: u8,
    held_item: ItemKind,
}

impl KartStatus {
    const fn clean() -> Self {
        Self {
            boost_ticks: 0,
            spin_ticks: 0,
            star_ticks: 0,
            shrink_ticks: 0,
            ghost_ticks: 0,
            draft_ticks: 0,
            bump_cooldown: 0,
            wrong_way_ticks: 0,
            held_item: ItemKind::None,
        }
    }

    fn tick(&mut self) {
        self.star_ticks = self.star_ticks.saturating_sub(1);
        self.shrink_ticks = self.shrink_ticks.saturating_sub(1);
        self.ghost_ticks = self.ghost_ticks.saturating_sub(1);
        self.bump_cooldown = self.bump_cooldown.saturating_sub(1);
    }
}

#[derive(Clone, Copy, Debug)]
struct LapProgress {
    lap: u8,
    sector: u8,
    along_q8: u8,
    checkpoint_mask: u8,
    finish_place: u8,
    cup_points: u8,
}

impl LapProgress {
    const ALL_CHECKPOINTS: u8 = 0b111;
    const MAX_FORWARD_SECTOR_STEP: usize = 4;

    const fn starting(initial: TrackSector, cup_points: u8) -> Self {
        Self {
            lap: 1,
            sector: initial.index(),
            along_q8: initial.along_q8(),
            checkpoint_mask: 0,
            finish_place: 0,
            cup_points,
        }
    }

    const fn checkpoint_bit(sector: u8) -> u8 {
        match sector {
            3..=5 => 0b001,
            7..=9 => 0b010,
            11..=13 => 0b100,
            _ => 0,
        }
    }

    const fn finished(&self) -> bool {
        self.finish_place > 0
    }

    const fn status(&self) -> LapStatus {
        if self.finish_place > 0 {
            LapStatus::Finished {
                place: self.finish_place,
            }
        } else {
            LapStatus::Racing { lap: self.lap }
        }
    }

    fn mark_finished(&mut self, place: u8) {
        if self.finish_place == 0 && place > 0 {
            self.finish_place = place;
        }
    }

    const fn next_waypoint(&self) -> u8 {
        TrackSector::new(self.sector, self.along_q8).lookahead_waypoint()
    }

    fn advance(&mut self, projected: TrackSector) -> LapEvent {
        let new_idx = projected.index();
        let old = usize::from(self.sector);
        let delta = (usize::from(new_idx) + WAYPOINT_COUNT - old) % WAYPOINT_COUNT;
        if delta == 0 {
            self.along_q8 = projected.along_q8();
            return LapEvent::None;
        }
        if delta > Self::MAX_FORWARD_SECTOR_STEP {
            return LapEvent::None;
        }

        let mut event = LapEvent::None;
        for step in 1..=delta {
            let prev = (old + step - 1) % WAYPOINT_COUNT;
            let cur = (old + step) % WAYPOINT_COUNT;
            if prev == WAYPOINT_COUNT - 1
                && cur == 0
                && self.checkpoint_mask == Self::ALL_CHECKPOINTS
            {
                self.checkpoint_mask = 0;
                if self.lap < TOTAL_LAPS {
                    self.lap += 1;
                    event = LapEvent::LapCompleted;
                } else if !self.finished() {
                    event = LapEvent::CrossedFinish;
                }
            }
            self.checkpoint_mask |= Self::checkpoint_bit(cur as u8);
        }
        self.sector = new_idx;
        self.along_q8 = projected.along_q8();
        event
    }

    const fn score(&self) -> i32 {
        if self.finished() {
            return 10_000_000 - (self.finish_place as i32) * 100_000;
        }
        let effective_sector = if self.checkpoint_mask == 0 && self.sector >= 12 {
            (self.sector as i32) - (WAYPOINT_COUNT as i32)
        } else {
            self.sector as i32
        };
        let completed_sectors =
            ((self.lap.saturating_sub(1) as i32) * (WAYPOINT_COUNT as i32)) + effective_sector;
        completed_sectors * 100_000 + ((self.along_q8 as i32) * 100_000) / 256
    }
}

/// Selectable chibi badger racer character variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RacerCharacter {
    /// Classic black-and-white badger in red/gold racing jacket with aviator goggles (Balanced).
    Blitz,
    /// Blue-and-white cyber badger in blue/cyan suit with glowing visor (Speed).
    Frost,
    /// Russet-brown forest badger in green vest, leather cap, and yellow scarf (Drift).
    Bramble,
    /// Charcoal heavyweight badger in purple/gold racing helmet and shades (Heavy).
    Tank,
}

impl RacerCharacter {
    /// All selectable characters in display order.
    pub const ALL: [Self; 4] = [Self::Blitz, Self::Frost, Self::Bramble, Self::Tank];

    /// Default character for player slot `0..4`.
    #[must_use]
    pub const fn default_for_slot(slot: usize) -> Self {
        Self::ALL[slot % Self::ALL.len()]
    }

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Blitz => Self::Frost,
            Self::Frost => Self::Bramble,
            Self::Bramble => Self::Tank,
            Self::Tank => Self::Blitz,
        }
    }

    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::Blitz => Self::Tank,
            Self::Frost => Self::Blitz,
            Self::Bramble => Self::Frost,
            Self::Tank => Self::Bramble,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Blitz => "BLITZ",
            Self::Frost => "FROST",
            Self::Bramble => "BRAMBLE",
            Self::Tank => "TANK",
        }
    }

    #[must_use]
    pub const fn role_label(self, language: LanguageTag) -> &'static str {
        match (self, language) {
            (Self::Blitz, LanguageTag::DE) => "ALLROUND",
            (Self::Blitz, _) => "BALANCED",
            (Self::Frost, LanguageTag::DE) => "TEMPO",
            (Self::Frost, _) => "SPEED",
            (Self::Bramble, _) => "DRIFT",
            (Self::Tank, LanguageTag::DE) => "SCHWER",
            (Self::Tank, _) => "HEAVY",
        }
    }

    /// Primary `(suit, accent, fur_dark, fur_light)` palette for rendering this character.
    #[must_use]
    pub const fn palette(self) -> (Color, Color, Color, Color) {
        match self {
            Self::Blitz => (
                Color::rgb(232, 46, 46),
                Color::rgb(255, 198, 48),
                Color::rgb(34, 38, 48),
                Color::rgb(244, 246, 250),
            ),
            Self::Frost => (
                Color::rgb(42, 126, 248),
                Color::rgb(112, 232, 255),
                Color::rgb(38, 66, 118),
                Color::rgb(232, 244, 255),
            ),
            Self::Bramble => (
                Color::rgb(46, 178, 76),
                Color::rgb(255, 218, 62),
                Color::rgb(122, 62, 40),
                Color::rgb(248, 236, 214),
            ),
            Self::Tank => (
                Color::rgb(168, 64, 236),
                Color::rgb(255, 206, 56),
                Color::rgb(46, 48, 58),
                Color::rgb(236, 238, 244),
            ),
        }
    }

    /// Stat contribution `(speed_delta, accel_delta, handling_delta)` in percentage points.
    #[must_use]
    const fn stat_deltas(self) -> (i32, i32, i32) {
        match self {
            Self::Blitz => (0, 0, 0),
            Self::Frost => (3, 1, -2),
            Self::Bramble => (-2, 4, 5),
            Self::Tank => (2, -3, -3),
        }
    }
}

/// Selectable kart chassis variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KartVariant {
    /// Retro SNES-style open tubular frame kart in red & gold (All-Round).
    ClassicPipe,
    /// Sleek Formula-inspired cobalt blue & cyan speed kart with rear wing (Top Speed).
    AeroBolt,
    /// Agile forest green & yellow off-road roll-cage buggy (Handling).
    TrailBuggy,
    /// Heavyweight royal purple & gold armored muscle kart (Heavy).
    IronBadger,
}

impl KartVariant {
    /// All selectable karts in display order.
    pub const ALL: [Self; 4] = [
        Self::ClassicPipe,
        Self::AeroBolt,
        Self::TrailBuggy,
        Self::IronBadger,
    ];

    /// Default kart for player slot `0..4`.
    #[must_use]
    pub const fn default_for_slot(slot: usize) -> Self {
        Self::ALL[slot % Self::ALL.len()]
    }

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::ClassicPipe => Self::AeroBolt,
            Self::AeroBolt => Self::TrailBuggy,
            Self::TrailBuggy => Self::IronBadger,
            Self::IronBadger => Self::ClassicPipe,
        }
    }

    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::ClassicPipe => Self::IronBadger,
            Self::AeroBolt => Self::ClassicPipe,
            Self::TrailBuggy => Self::AeroBolt,
            Self::IronBadger => Self::TrailBuggy,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ClassicPipe => "CLASSIC PIPE",
            Self::AeroBolt => "AERO BOLT",
            Self::TrailBuggy => "TRAIL BUGGY",
            Self::IronBadger => "IRON BADGER",
        }
    }

    /// Compact label that fits comfortably inside 4-player 2×2 selection quadrants.
    #[must_use]
    pub const fn short_name(self) -> &'static str {
        match self {
            Self::ClassicPipe => "CLASSIC",
            Self::AeroBolt => "AERO BOLT",
            Self::TrailBuggy => "BUGGY",
            Self::IronBadger => "IRON KART",
        }
    }

    #[must_use]
    pub const fn role_label(self, language: LanguageTag) -> &'static str {
        match (self, language) {
            (Self::ClassicPipe, LanguageTag::DE) => "ALLROUND",
            (Self::ClassicPipe, _) => "ALL-ROUND",
            (Self::AeroBolt, LanguageTag::DE) => "TOP-TEMPO",
            (Self::AeroBolt, _) => "TOP SPEED",
            (Self::TrailBuggy, LanguageTag::DE) => "WENDIG",
            (Self::TrailBuggy, _) => "HANDLING",
            (Self::IronBadger, LanguageTag::DE) => "SCHWER",
            (Self::IronBadger, _) => "HEAVY",
        }
    }

    /// Primary `(body, trim)` colors for this kart chassis.
    #[must_use]
    pub const fn colors(self) -> (Color, Color) {
        match self {
            Self::ClassicPipe => (Color::rgb(232, 46, 46), Color::rgb(255, 198, 48)),
            Self::AeroBolt => (Color::rgb(42, 126, 248), Color::rgb(134, 226, 255)),
            Self::TrailBuggy => (Color::rgb(38, 196, 82), Color::rgb(255, 224, 62)),
            Self::IronBadger => (Color::rgb(184, 72, 244), Color::rgb(255, 212, 64)),
        }
    }

    /// Stat contribution `(speed_delta, accel_delta, handling_delta)` in percentage points.
    #[must_use]
    const fn stat_deltas(self) -> (i32, i32, i32) {
        match self {
            Self::ClassicPipe => (0, 0, 0),
            Self::AeroBolt => (3, 0, -2),
            Self::TrailBuggy => (-2, 4, 5),
            Self::IronBadger => (2, -3, -2),
        }
    }
}

/// Immutable derived performance modifiers for a [`RacerLoadout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RacerStats {
    top_speed_pct: i32,
    accel_pct: i32,
    handling_pct: i32,
}

impl RacerStats {
    #[must_use]
    pub const fn for_loadout(character: RacerCharacter, kart: KartVariant) -> Self {
        let (cs, ca, ch) = character.stat_deltas();
        let (ks, ka, kh) = kart.stat_deltas();
        Self {
            top_speed_pct: 100 + cs + ks,
            accel_pct: 100 + ca + ka,
            handling_pct: 100 + ch + kh,
        }
    }

    #[must_use]
    pub const fn top_speed_pct(self) -> i32 {
        self.top_speed_pct
    }

    #[must_use]
    pub const fn accel_pct(self) -> i32 {
        self.accel_pct
    }

    #[must_use]
    pub const fn handling_pct(self) -> i32 {
        self.handling_pct
    }

    /// Quantized `1..=5` speed bar count for selection UI.
    #[must_use]
    pub const fn speed_bars(self) -> u8 {
        Self::to_bars(self.top_speed_pct, 96, 106)
    }

    /// Quantized `1..=5` acceleration bar count for selection UI.
    #[must_use]
    pub const fn accel_bars(self) -> u8 {
        Self::to_bars(self.accel_pct, 94, 108)
    }

    /// Quantized `1..=5` handling/drift bar count for selection UI.
    #[must_use]
    pub const fn handling_bars(self) -> u8 {
        Self::to_bars(self.handling_pct, 95, 110)
    }

    #[must_use]
    const fn to_bars(val: i32, lo: i32, hi: i32) -> u8 {
        if val <= lo {
            1
        } else if val >= hi {
            5
        } else {
            let span = hi - lo;
            let scaled = ((val - lo) * 4 + span / 2) / span;
            (1 + scaled) as u8
        }
    }
}

/// Immutable character + kart pairing chosen by a player before the race.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RacerLoadout {
    character: RacerCharacter,
    kart: KartVariant,
}

impl RacerLoadout {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(character: RacerCharacter, kart: KartVariant) -> Self {
        Self { character, kart }
    }

    /// Default pairing for racer slot `0..8` (slots `4..8` rotate kart variants for variety).
    #[must_use]
    pub const fn default_for_slot(slot: usize) -> Self {
        Self {
            character: RacerCharacter::default_for_slot(slot),
            kart: KartVariant::default_for_slot(slot + (slot / KartVariant::ALL.len())),
        }
    }

    #[must_use]
    pub const fn character(self) -> RacerCharacter {
        self.character
    }

    #[must_use]
    pub const fn kart(self) -> KartVariant {
        self.kart
    }

    #[must_use]
    pub const fn with_character(self, character: RacerCharacter) -> Self {
        Self {
            character,
            kart: self.kart,
        }
    }

    #[must_use]
    pub const fn with_kart(self, kart: KartVariant) -> Self {
        Self {
            character: self.character,
            kart,
        }
    }

    #[must_use]
    pub const fn stats(self) -> RacerStats {
        RacerStats::for_loadout(self.character, self.kart)
    }
}

/// One racer kart composed of small cohesive value objects (`#![no_std]`, zero-heap).
#[derive(Clone, Copy, Debug)]
pub struct Kart {
    slot: u8,
    controller: ControllerKind,
    loadout: RacerLoadout,
    pose: KartPose,
    drift: DriftState,
    status: KartStatus,
    progress: LapProgress,
}

impl Kart {
    /// Places a kart on the starting grid for `slot` with its default [`RacerLoadout`].
    #[must_use]
    pub fn on_grid(slot: u8, controller: ControllerKind, track: &TrackMap, cup_points: u8) -> Self {
        Self::on_grid_with_loadout(
            slot,
            controller,
            RacerLoadout::default_for_slot(usize::from(slot)),
            track,
            cup_points,
        )
    }

    /// Places a kart on the starting grid for `slot` with an explicit [`RacerLoadout`].
    #[must_use]
    pub fn on_grid_with_loadout(
        slot: u8,
        controller: ControllerKind,
        loadout: RacerLoadout,
        track: &TrackMap,
        cup_points: u8,
    ) -> Self {
        let (x_q8, y_q8, angle_q8) = track.start_grid_pose(usize::from(slot));
        let initial_sector = track.sector_at(x_q8 >> POS_SHIFT, y_q8 >> POS_SHIFT);
        Self {
            slot,
            controller,
            loadout,
            pose: KartPose::new(x_q8, y_q8, angle_q8),
            drift: DriftState::default(),
            status: KartStatus::clean(),
            progress: LapProgress::starting(initial_sector, cup_points),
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

    #[must_use]
    pub const fn loadout(&self) -> RacerLoadout {
        self.loadout
    }

    pub fn set_loadout(&mut self, loadout: RacerLoadout) {
        self.loadout = loadout;
    }

    pub fn reassign_controller(&mut self, controller: ControllerKind) {
        self.controller = controller;
    }

    #[must_use]
    pub const fn x_q8(&self) -> i32 {
        self.pose.x_q8
    }

    #[must_use]
    pub const fn y_q8(&self) -> i32 {
        self.pose.y_q8
    }

    #[must_use]
    pub const fn x_texel(&self) -> i32 {
        self.pose.x_texel()
    }

    #[must_use]
    pub const fn y_texel(&self) -> i32 {
        self.pose.y_texel()
    }

    #[must_use]
    pub const fn angle_q8(&self) -> u16 {
        self.pose.angle_q8
    }

    #[must_use]
    pub const fn angle_u8(&self) -> u8 {
        (self.pose.angle_q8 >> 8) as u8
    }

    #[must_use]
    pub const fn speed_q8(&self) -> i32 {
        self.pose.speed_q8
    }

    #[must_use]
    pub const fn steer_visual(&self) -> i8 {
        self.pose.steer_visual
    }

    #[must_use]
    pub const fn hop_z(&self) -> u8 {
        self.drift.hop_z
    }

    #[must_use]
    pub const fn drifting(&self) -> i8 {
        self.drift.drifting
    }

    #[must_use]
    pub const fn drift_charge(&self) -> u8 {
        self.drift.charge
    }

    #[must_use]
    pub const fn boost_ticks(&self) -> u8 {
        self.status.boost_ticks
    }

    #[must_use]
    pub const fn spin_ticks(&self) -> u8 {
        self.status.spin_ticks
    }

    #[must_use]
    pub const fn is_starred(&self) -> bool {
        self.status.star_ticks > 0
    }

    #[must_use]
    pub const fn is_shrunk(&self) -> bool {
        self.status.shrink_ticks > 0
    }

    #[must_use]
    pub const fn is_ghost(&self) -> bool {
        self.status.ghost_ticks > 0
    }

    #[must_use]
    pub const fn held_item(&self) -> ItemKind {
        self.status.held_item
    }

    pub fn collect_item(&mut self, item: ItemKind) {
        self.status.held_item = item;
    }

    pub fn consume_item(&mut self) -> ItemKind {
        let item = self.status.held_item;
        self.status.held_item = ItemKind::None;
        item
    }

    #[must_use]
    pub const fn lap(&self) -> u8 {
        self.progress.lap
    }

    #[must_use]
    pub const fn lap_status(&self) -> LapStatus {
        self.progress.status()
    }

    #[must_use]
    pub const fn next_waypoint(&self) -> u8 {
        self.progress.next_waypoint()
    }

    #[must_use]
    pub const fn finished(&self) -> bool {
        self.progress.finished()
    }

    /// Assigns the official 1-based finish placement once this racer crosses the final line.
    pub fn mark_finished(&mut self, place: u8) {
        self.progress.mark_finished(place);
    }

    #[must_use]
    pub const fn cup_points(&self) -> u8 {
        self.progress.cup_points
    }

    pub fn award_cup_points(&mut self, pts: u8) {
        self.progress.cup_points = self.progress.cup_points.saturating_add(pts);
    }

    pub fn trigger_boost(&mut self, ticks: u8) {
        self.status.boost_ticks = self.status.boost_ticks.max(ticks);
    }

    pub fn trigger_star(&mut self, ticks: u8) {
        self.status.star_ticks = self.status.star_ticks.max(ticks);
        self.status.spin_ticks = 0;
        self.status.shrink_ticks = 0;
    }

    /// Zaps this kart with Lightning unless currently invincible or ghostly.
    pub fn trigger_lightning_hit(&mut self, shrink_ticks: u8) {
        if self.is_starred() || self.is_ghost() {
            return;
        }
        self.status.shrink_ticks = self.status.shrink_ticks.max(shrink_ticks);
        self.trigger_spinout();
    }

    pub fn trigger_feather_jump(&mut self) {
        self.drift.trigger_super_jump();
    }

    pub fn trigger_ghost(&mut self, ticks: u8) {
        self.status.ghost_ticks = self.status.ghost_ticks.max(ticks);
    }

    pub fn trigger_spinout(&mut self) {
        if self.is_starred() || self.is_ghost() {
            return;
        }
        if self.status.spin_ticks == 0 {
            self.status.spin_ticks = 26;
            self.status.boost_ticks = 0;
            self.drift.reset();
            self.pose.speed_q8 = (self.pose.speed_q8 * 2) / 5;
        }
    }

    /// Monotonic progress score used to rank racers 1st..8th live.
    #[must_use]
    pub const fn race_progress(&self) -> i32 {
        self.progress.score()
    }

    /// Projects world texel `(tx, ty)` into this kart's local `(forward, lateral)` frame.
    #[must_use]
    pub fn local_offset_to(&self, tx: i32, ty: i32) -> (i32, i32) {
        let dx = tx - self.x_texel();
        let dy = ty - self.y_texel();
        let cos_a = cos_q10(self.angle_u8());
        let sin_a = sin_q10(self.angle_u8());
        let fwd = (dx * cos_a + dy * sin_a) >> TRIG_SHIFT;
        let lat = (-dx * sin_a + dy * cos_a) >> TRIG_SHIFT;
        (fwd, lat)
    }

    /// Returns `true` when this kart has built an active slipstream behind a rival.
    #[must_use]
    pub const fn is_drafting(&self) -> bool {
        self.status.draft_ticks >= 24
    }

    /// Returns `true` when this kart is sustainedly driving against the circuit direction.
    #[must_use]
    pub const fn is_wrong_way(&self) -> bool {
        self.status.wrong_way_ticks >= WRONG_WAY_TRIGGER_TICKS
    }

    /// Updates slipstream buildup based on rivals directly ahead on a matching heading.
    pub fn update_drafting(&mut self, all_karts: &[Self; MAX_RACERS]) {
        if self.pose.speed_q8 <= 380 || self.status.spin_ticks > 0 || self.is_ghost() {
            self.status.draft_ticks = self.status.draft_ticks.saturating_sub(2);
            return;
        }
        let behind_rival = all_karts.iter().any(|other| {
            if other.slot() == self.slot()
                || other.is_ghost()
                || other.hop_z() >= SUPER_JUMP_CLEAR_Z
                || angle_diff_i8(self.angle_u8(), other.angle_u8()).abs() >= 24
            {
                return false;
            }
            let (fwd, lat) = self.local_offset_to(other.x_texel(), other.y_texel());
            (16..=62).contains(&fwd) && lat.abs() < 14
        });
        if behind_rival {
            self.status.draft_ticks = (self.status.draft_ticks + 1).min(45);
        } else {
            self.status.draft_ticks = self.status.draft_ticks.saturating_sub(2);
        }
    }

    /// Nudges this kart away from another kart during bump collision.
    pub fn apply_bump(&mut self, dx_q8: i32, dy_q8: i32) {
        self.pose.apply_bump(dx_q8, dy_q8);
    }

    /// Resolves positional overlap, elastic lateral bounce, and rear-end speed impulse between
    /// two karts; returns `true` if a collision occurred.
    pub fn resolve_bump_with(&mut self, other: &mut Self, track: &TrackMap) -> bool {
        const MIN_SEP_TEXELS: i32 = 14;
        const MIN_SEP_Q8: i32 = MIN_SEP_TEXELS << POS_SHIFT;

        if self.is_ghost()
            || other.is_ghost()
            || self.hop_z() >= SUPER_JUMP_CLEAR_Z
            || other.hop_z() >= SUPER_JUMP_CLEAR_Z
        {
            return false;
        }

        let dx = other.pose.x_q8 - self.pose.x_q8;
        let dy = other.pose.y_q8 - self.pose.y_q8;
        let dx_tex = dx >> POS_SHIFT;
        let dy_tex = dy >> POS_SHIFT;
        if dx_tex * dx_tex + dy_tex * dy_tex >= MIN_SEP_TEXELS * MIN_SEP_TEXELS {
            return false;
        }

        if self.is_starred() && !other.is_starred() {
            other.trigger_spinout();
        } else if other.is_starred() && !self.is_starred() {
            self.trigger_spinout();
        }

        let (push_x, push_y) = if dx == 0 && dy == 0 {
            (MIN_SEP_Q8 / 2, 0)
        } else {
            let dist_q8 = isqrt_u32((dx * dx + dy * dy) as u32).max(1) as i32;
            let half_overlap = ((MIN_SEP_Q8 - dist_q8) / 2 + 160).clamp(96, 1_280);
            ((dx * half_overlap) / dist_q8, (dy * half_overlap) / dist_q8)
        };
        self.pose.apply_bump_on_track(-push_x, -push_y, track);
        other.pose.apply_bump_on_track(push_x, push_y, track);

        if self.status.bump_cooldown == 0 && other.status.bump_cooldown == 0 {
            let (fwd_self, lat_self) = self.local_offset_to(other.x_texel(), other.y_texel());
            let (fwd_other, _) = other.local_offset_to(self.x_texel(), self.y_texel());
            if fwd_self > 4 && self.pose.speed_q8 > other.pose.speed_q8 {
                self.pose.speed_q8 = (self.pose.speed_q8 - 36).clamp(-220, 1_400);
                other.pose.speed_q8 = (other.pose.speed_q8 + 32).clamp(-220, 1_400);
            } else if fwd_other > 4 && other.pose.speed_q8 > self.pose.speed_q8 {
                other.pose.speed_q8 = (other.pose.speed_q8 - 36).clamp(-220, 1_400);
                self.pose.speed_q8 = (self.pose.speed_q8 + 32).clamp(-220, 1_400);
            } else {
                let kick: i32 = if lat_self >= 0 { -180 } else { 180 };
                self.pose.angle_q8 = self.pose.angle_q8.wrapping_add(kick as u16);
                other.pose.angle_q8 = other.pose.angle_q8.wrapping_sub(kick as u16);
            }
            self.status.bump_cooldown = 8;
            other.status.bump_cooldown = 8;
        }
        true
    }

    /// Advances kart physics by one 30 Hz tick.
    pub fn step(
        &mut self,
        input: KartInput,
        track: &TrackMap,
        class: RaceClass,
        pace: RacePace,
    ) -> KartStepEvents {
        let mut ev = KartStepEvents::default();
        self.pose.steer_visual = input.steer();

        self.status.tick();

        if self.status.spin_ticks > 0 {
            self.status.spin_ticks -= 1;
            self.status.wrong_way_ticks = self.status.wrong_way_ticks.saturating_sub(3);
            self.pose.angle_q8 = self.pose.angle_q8.wrapping_add(14 << 8);
            self.pose.speed_q8 = (self.pose.speed_q8 * 14) / 16;
            self.drift.prev_btn = input.drift();
            return ev;
        }

        let (hopped, mini_turbo) =
            self.drift
                .step(input.drift(), input.steer(), self.pose.speed_q8);
        ev.hopped = hopped;
        if mini_turbo > 0 {
            self.trigger_boost(mini_turbo);
            ev.mini_turbo = true;
        }

        let stats = self.loadout.stats();
        let icy = track.id().is_icy();
        let base_turn: i32 = ((if icy { 440 } else { 540 }) * stats.handling_pct()) / 100;
        let turn_delta: i32 = if self.drift.drifting != 0 {
            let dir = i32::from(self.drift.drifting);
            let steer_mod = i32::from(input.steer());
            if steer_mod == dir {
                dir * (base_turn + 220)
            } else if steer_mod == -dir {
                dir * (base_turn / 3)
            } else {
                dir * (base_turn - 40)
            }
        } else if self.pose.speed_q8.abs() > 24 {
            let rev = if self.pose.speed_q8 < 0 { -1 } else { 1 };
            i32::from(input.steer()) * base_turn * rev
        } else {
            0
        };
        self.pose.angle_q8 = self.pose.angle_q8.wrapping_add(turn_delta as u16);

        let tile = track.tile_at_texel(self.pose.x_texel(), self.pose.y_texel());
        if tile == TileKind::BoostPad && self.status.boost_ticks < 20 {
            self.status.boost_ticks = 22;
            ev.boost_pad = true;
        }

        let ignores_offroad = self.status.boost_ticks > 0
            || self.is_starred()
            || self.is_ghost()
            || self.drift.hop_z >= SUPER_JUMP_CLEAR_Z;
        let class_top_speed = (class.max_speed_q8() * stats.top_speed_pct()) / 100;
        let mut max_speed = if self.is_starred() {
            (class_top_speed * 130) / 100
        } else {
            pace.scale(class_top_speed)
        };
        if self.is_drafting() && tile.is_road() && !self.is_shrunk() && !self.is_starred() {
            max_speed = (max_speed * 106) / 100;
        }
        if !tile.is_road() && !ignores_offroad {
            max_speed = (max_speed * 56) / 100;
        }
        if self.is_shrunk() {
            max_speed = (max_speed * 72) / 100;
        }
        if self.status.boost_ticks > 0 {
            self.status.boost_ticks -= 1;
            max_speed = (class_top_speed * 138) / 100;
            self.pose.speed_q8 = (self.pose.speed_q8 + 58).min(max_speed);
        } else if input.throttle() {
            let base_accel = if self.is_starred() {
                44
            } else if tile.is_road() || ignores_offroad {
                26
            } else {
                14
            };
            let accel = ((base_accel * stats.accel_pct()) / 100).max(10);
            if self.pose.speed_q8 < max_speed {
                self.pose.speed_q8 = (self.pose.speed_q8 + accel).min(max_speed);
            } else {
                self.pose.speed_q8 = (self.pose.speed_q8 - 22).max(max_speed);
            }
        } else if input.brake() {
            self.pose.speed_q8 = (self.pose.speed_q8 - 34).max(-220);
        } else {
            let drag = if icy { 6 } else { 12 };
            if self.pose.speed_q8 > drag {
                self.pose.speed_q8 -= drag;
            } else if self.pose.speed_q8 < -drag {
                self.pose.speed_q8 += drag;
            } else {
                self.pose.speed_q8 = 0;
            }
        }

        let vx = (cos_q10_fine(self.pose.angle_q8) * self.pose.speed_q8) >> TRIG_SHIFT;
        let vy = (sin_q10_fine(self.pose.angle_q8) * self.pose.speed_q8) >> TRIG_SHIFT;
        let nx = self.pose.x_q8 + vx;
        let ny = self.pose.y_q8 + vy;

        if track.tile_at_texel(nx >> POS_SHIFT, ny >> POS_SHIFT) == TileKind::Wall {
            self.pose.speed_q8 = -(self.pose.speed_q8 / 3);
        } else {
            self.pose.x_q8 = nx;
            self.pose.y_q8 = ny;
        }

        ev.lap_event = self
            .progress
            .advance(track.sector_at(self.pose.x_texel(), self.pose.y_texel()));
        self.update_wrong_way(track);
        ev
    }

    fn update_wrong_way(&mut self, track: &TrackMap) {
        if self.finished() || self.status.spin_ticks > 0 {
            self.status.wrong_way_ticks = 0;
            return;
        }
        let track_angle = track.forward_angle_at(self.pose.x_texel(), self.pose.y_texel());
        let facing_err = angle_diff_i8(self.angle_u8(), track_angle).abs();
        let moving_wrong_forward = facing_err >= 76 && self.pose.speed_q8 > 24;
        let reversing_wrong = self.pose.speed_q8 < -40 && facing_err <= 52;
        if moving_wrong_forward || reversing_wrong {
            self.status.wrong_way_ticks = self
                .status
                .wrong_way_ticks
                .saturating_add(1)
                .min(WRONG_WAY_MAX_TICKS);
        } else {
            self.status.wrong_way_ticks = self.status.wrong_way_ticks.saturating_sub(3);
        }
    }
}

/// Primary `(body, trim)` kart colors for rendering kart sprites.
#[must_use]
pub const fn racer_kart_colors(slot: usize) -> (Color, Color) {
    match slot % MAX_RACERS {
        0 => (Color::rgb(232, 46, 46), Color::rgb(255, 198, 48)),
        1 => (Color::rgb(42, 126, 248), Color::rgb(134, 226, 255)),
        2 => (Color::rgb(38, 196, 82), Color::rgb(255, 224, 62)),
        3 => (Color::rgb(184, 72, 244), Color::rgb(255, 212, 64)),
        4 => (Color::rgb(244, 134, 34), Color::rgb(255, 236, 152)),
        5 => (Color::rgb(24, 192, 198), Color::rgb(186, 252, 246)),
        6 => (Color::rgb(238, 84, 168), Color::rgb(255, 214, 238)),
        _ => (Color::rgb(236, 192, 34), Color::rgb(255, 248, 186)),
    }
}

/// Racer color theme for minimap dots and [`badger_compositor::HudPlayerStandings`].
#[must_use]
pub const fn racer_outfit(slot: usize) -> HudFigureColors {
    const HELMET: Color = Color::rgb(244, 246, 250);
    const ACCENTS: [Color; MAX_RACERS] = [
        Color::rgb(255, 92, 72),
        Color::rgb(78, 178, 255),
        Color::rgb(82, 232, 118),
        Color::rgb(220, 118, 255),
        Color::rgb(255, 168, 72),
        Color::rgb(74, 236, 232),
        Color::rgb(255, 126, 198),
        Color::rgb(255, 222, 82),
    ];
    let (body, trim) = racer_kart_colors(slot);
    HudFigureColors::new(body, trim, HELMET, ACCENTS[slot % MAX_RACERS])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::TrackId;

    #[test]
    fn lap_progress_counts_three_laps_even_with_wide_offroad_excursion() {
        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let (x_q8, y_q8, _) = track.start_grid_pose(0);
        let mut progress = LapProgress::starting(
            track.sector_at(x_q8 >> POS_SHIFT, y_q8 >> POS_SHIFT),
            0,
        );

        let mut lap_completions = 0u8;
        let mut crossed_finish = 0u8;
        let wps = track.waypoints();
        for _lap in 0..TOTAL_LAPS {
            for (idx, wp) in wps.iter().enumerate() {
                // Veer 125 texels off-road around waypoint 5 (well outside the old 96-texel circle).
                let offset = if idx == 5 { 125 } else { 0 };
                let sector = track.sector_at(wp.x + offset, wp.y - offset);
                match progress.advance(sector) {
                    LapEvent::LapCompleted => lap_completions += 1,
                    LapEvent::CrossedFinish => {
                        crossed_finish += 1;
                        progress.mark_finished(1);
                    }
                    LapEvent::None => {}
                }
            }
        }
        // Final crossing of waypoint 0 completes lap 3.
        let finish_sector = track.sector_at(wps[0].x, wps[0].y);
        match progress.advance(finish_sector) {
            LapEvent::LapCompleted => lap_completions += 1,
            LapEvent::CrossedFinish => {
                crossed_finish += 1;
                progress.mark_finished(1);
            }
            LapEvent::None => {}
        }

        assert_eq!(lap_completions, 2, "laps 1 and 2 must emit LapCompleted");
        assert_eq!(crossed_finish, 1, "lap 3 must emit CrossedFinish once");
        assert_eq!(progress.status(), LapStatus::Finished { place: 1 });
    }

    #[test]
    fn lap_progress_rejects_reverse_crossing_and_cross_map_shortcut() {
        let mut progress = LapProgress::starting(TrackSector::new(15, 220), 0);

        // Cross start line at race start: must stay on lap 1.
        assert_eq!(progress.advance(TrackSector::new(0, 20)), LapEvent::None);
        assert_eq!(progress.status(), LapStatus::Racing { lap: 1 });

        // Reverse behind start line and drive forward again: must not count a lap.
        assert_eq!(progress.advance(TrackSector::new(15, 240)), LapEvent::None);
        assert_eq!(progress.advance(TrackSector::new(0, 40)), LapEvent::None);
        assert_eq!(progress.status(), LapStatus::Racing { lap: 1 });

        // Jump across the map from sector 2 to sector 13 and cross start: must not count a lap.
        assert_eq!(progress.advance(TrackSector::new(2, 100)), LapEvent::None);
        assert_eq!(progress.advance(TrackSector::new(13, 100)), LapEvent::None);
        assert_eq!(progress.advance(TrackSector::new(15, 200)), LapEvent::None);
        assert_eq!(progress.advance(TrackSector::new(0, 50)), LapEvent::None);
        assert_eq!(progress.status(), LapStatus::Racing { lap: 1 });
    }
}
