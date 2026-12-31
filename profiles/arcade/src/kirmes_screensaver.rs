//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! Kirmes (German Funfair / Volksfest) screensaver:
//! - Rotating illuminated Ferris wheel (*Riesenrad*) with 12 upright glowing gondolas
//! - Spinning striped dome carousel (*Karussell*) with bobbing painted horses and a rising/dropping
//!   freefall thrill tower
//! - Rising savory steam puffs from the Bratwurst & Brezel grill stall
//! - Strolling fairground visitors holding glowing pink cotton candy and helium balloons
//! - Rotating Kirmes midground/sky events: illuminated rollercoaster train pass, drifting balloon
//!   cluster, Badger mascot strolling the midway with cotton candy, and Volksfest sparkler bursts
//! - Live fairground street-organ & stereo Kirmes FX via [`KirmesAudioSynth`].

use badger_abi::AudioSource;

use crate::kirmes_audio::{KirmesAudioSynth, KirmesFxKind, KIRMES_TRACK_COUNT};
use crate::screensaver::{Rng32, VIRTUAL_WIDTH};
use crate::screensaver_audio::StereoPan;

const KIRMES_INITIAL_SEED: u32 = 0x4B1A_FE57;

/// Fixed number of rising Bratwurst grill steam puffs (zero-heap).
pub(crate) const MAX_GRILL_PUFFS: usize = 6;

/// Fixed number of strolling Kirmes midway visitors (zero-heap).
pub(crate) const MAX_VISITORS: usize = 5;

/// Rising savory smoke/steam puff drifting up from the Bratwurst & Brezel grill stall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GrillPuff {
    x: i32,
    y: i32,
    age: u16,
    max_age: u16,
    drift_phase: u8,
}

impl GrillPuff {
    fn spawn(origin_x: i32, origin_y: i32, rng: &mut Rng32) -> Self {
        let jitter = (rng.next_u32() % 9) as i32 - 4;
        Self {
            x: origin_x + jitter,
            y: origin_y,
            age: 0,
            max_age: 24 + (rng.next_u32() % 16) as u16,
            drift_phase: (rng.next_u32() & 0x0F) as u8,
        }
    }

    fn step(&mut self, origin_x: i32, origin_y: i32, rng: &mut Rng32) {
        self.age += 1;
        if self.age >= self.max_age {
            *self = Self::spawn(origin_x, origin_y, rng);
            return;
        }
        if self.age % 2 == 0 {
            self.y -= 1;
        }
        if self.age % 5 == 0 {
            let sway = ((self.age as u8).wrapping_add(self.drift_phase) / 4) & 3;
            match sway {
                0 => self.x += 1,
                2 => self.x -= 1,
                _ => {}
            }
        }
    }

    #[must_use]
    pub(crate) const fn x(self) -> i32 {
        self.x
    }

    #[must_use]
    pub(crate) const fn y(self) -> i32 {
        self.y
    }

    /// Remaining brightness fraction (`0..=255`) as the grill puff dissipates.
    #[must_use]
    pub(crate) fn alpha(self) -> u16 {
        let rem = self.max_age.saturating_sub(self.age);
        ((rem * 255) / self.max_age.max(1)).min(255)
    }
}

/// Accessory carried by a strolling Kirmes visitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VisitorProp {
    CottonCandy,
    Balloon,
    None,
}

/// One strolling fairground visitor along the illuminated cobblestone midway.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MidwayVisitor {
    x_fp: i32,
    speed_fp: i32,
    y_row: i32,
    palette_idx: u8,
    prop: VisitorProp,
    phase: u8,
}

impl MidwayVisitor {
    fn spawn(slot: usize, rng: &mut Rng32) -> Self {
        let moving_right = (slot % 2) == 0;
        let start_x = 24 + (slot as i32) * 58 + (rng.next_u32() % 18) as i32;
        let speed = 52 + (rng.next_u32() % 28) as i32;
        let prop = match slot % 3 {
            0 => VisitorProp::CottonCandy,
            1 => VisitorProp::Balloon,
            _ => VisitorProp::None,
        };
        Self {
            x_fp: start_x << 8,
            speed_fp: if moving_right { speed } else { -speed },
            y_row: 152 + ((slot as i32) % 3) * 5,
            palette_idx: (slot as u8 + (rng.next_u32() as u8)) % 6,
            prop,
            phase: (rng.next_u32() & 0x1F) as u8,
        }
    }

    fn step(&mut self) {
        self.x_fp += self.speed_fp;
        let x = self.x_fp >> 8;
        if self.speed_fp > 0 && x > (VIRTUAL_WIDTH as i32) + 14 {
            self.x_fp = -14 << 8;
        } else if self.speed_fp < 0 && x < -14 {
            self.x_fp = ((VIRTUAL_WIDTH as i32) + 14) << 8;
        }
    }

    #[must_use]
    pub(crate) const fn x(self) -> i32 {
        self.x_fp >> 8
    }

    #[must_use]
    pub(crate) const fn y(self) -> i32 {
        self.y_row
    }

    #[must_use]
    pub(crate) const fn moving_right(self) -> bool {
        self.speed_fp >= 0
    }

    #[must_use]
    pub(crate) const fn palette_idx(self) -> u8 {
        self.palette_idx
    }

    #[must_use]
    pub(crate) const fn prop(self) -> VisitorProp {
        self.prop
    }

    #[must_use]
    pub(crate) const fn phase(self) -> u8 {
        self.phase
    }
}

/// Active Kirmes background/midground showcase event cycling continuously.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KirmesEvent {
    /// Illuminated rollercoaster train (*Achterbahn*) speeding along the background track ridge.
    RollercoasterPass { x: i32, from_left: bool },
    /// Trio of glowing helium balloons drifting upward into the fairground night sky.
    BalloonRelease { base_x: i32, y: i32, age: u16 },
    /// Cute pixel Badger mascot strolling the midway holding pink cotton candy & waving!
    BadgerStroll {
        x: i32,
        from_left: bool,
        wave_ticks: u16,
    },
    /// Celebratory Volksfest sparkler & firework fountain bursting in the night sky.
    SparklerBurst {
        cx: i32,
        cy: i32,
        age: u16,
        palette: u8,
    },
}

impl KirmesEvent {
    fn spawn(kind_idx: u8, rng: &mut Rng32) -> Self {
        match kind_idx % 4 {
            0 => {
                let from_left = (rng.next_u32() & 1) == 0;
                Self::RollercoasterPass {
                    x: if from_left {
                        -48
                    } else {
                        (VIRTUAL_WIDTH as i32) + 48
                    },
                    from_left,
                }
            }
            1 => Self::BalloonRelease {
                base_x: 112 + (rng.next_u32() % 96) as i32,
                y: 132,
                age: 0,
            },
            2 => {
                let from_left = (rng.next_u32() & 1) == 0;
                Self::BadgerStroll {
                    x: if from_left {
                        -16
                    } else {
                        (VIRTUAL_WIDTH as i32) + 16
                    },
                    from_left,
                    wave_ticks: 0,
                }
            }
            _ => Self::SparklerBurst {
                cx: 136 + (rng.next_u32() % 64) as i32,
                cy: 26 + (rng.next_u32() % 24) as i32,
                age: 0,
                palette: (rng.next_u32() % 4) as u8,
            },
        }
    }

    fn fx_for_start(self) -> (KirmesFxKind, StereoPan) {
        match self {
            Self::RollercoasterPass { from_left, .. } => (
                KirmesFxKind::CoasterWhoosh { from_left },
                StereoPan::clamped(128),
            ),
            Self::BalloonRelease { base_x, .. } => {
                (KirmesFxKind::BalloonPop, StereoPan::from_virtual_x(base_x))
            }
            Self::BadgerStroll { .. } => (KirmesFxKind::PrizeBell, StereoPan::clamped(128)),
            Self::SparklerBurst { cx, .. } => (
                KirmesFxKind::SparklerFountain,
                StereoPan::from_virtual_x(cx),
            ),
        }
    }

    /// Advances the active event by one 20 FPS frame; returns `false` when finished.
    fn step(&mut self) -> bool {
        match self {
            Self::RollercoasterPass { x, from_left } => {
                if *from_left {
                    *x += 5;
                    *x <= (VIRTUAL_WIDTH as i32) + 56
                } else {
                    *x -= 5;
                    *x >= -56
                }
            }
            Self::BalloonRelease { y, age, .. } => {
                *age += 1;
                *y -= 1;
                *y > -24
            }
            Self::BadgerStroll {
                x,
                from_left,
                wave_ticks,
            } => {
                // Pause briefly near center (`x == 160`) to wave happily at the viewer!
                if (*x - 160).abs() <= 1 && *wave_ticks < 28 {
                    *wave_ticks += 1;
                    return true;
                }
                if *from_left {
                    *x += 1;
                    *x <= (VIRTUAL_WIDTH as i32) + 20
                } else {
                    *x -= 1;
                    *x >= -20
                }
            }
            Self::SparklerBurst { age, .. } => {
                *age += 1;
                *age < 40
            }
        }
    }
}

/// Hardware-blind, zero-heap German Kirmes (Funfair / Volksfest) screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KirmesScene {
    frame: u32,
    rng: Rng32,
    grill_puffs: [GrillPuff; MAX_GRILL_PUFFS],
    visitors: [MidwayVisitor; MAX_VISITORS],
    active_event: Option<KirmesEvent>,
    event_cooldown: u16,
    next_event_idx: u8,
    audio: KirmesAudioSynth,
}

impl KirmesScene {
    /// Seeds a deterministic Kirmes Funfair scene from monotonic `seed_ms`.
    #[must_use]
    pub(crate) fn seeded(seed_ms: u64) -> Self {
        let mut rng = Rng32::new(KIRMES_INITIAL_SEED ^ (seed_ms as u32));
        let mut grill_puffs = [GrillPuff::spawn(258, 128, &mut rng); MAX_GRILL_PUFFS];
        for (idx, puff) in grill_puffs.iter_mut().enumerate() {
            let mut p = GrillPuff::spawn(258, 128, &mut rng);
            for _ in 0..(idx * 4) {
                p.step(258, 128, &mut rng);
            }
            *puff = p;
        }

        let mut visitors = [MidwayVisitor::spawn(0, &mut rng); MAX_VISITORS];
        for (slot, visitor) in visitors.iter_mut().enumerate() {
            *visitor = MidwayVisitor::spawn(slot, &mut rng);
        }

        let track = ((seed_ms / 1_000) as usize) % KIRMES_TRACK_COUNT;
        let audio = KirmesAudioSynth::with_track(track);

        Self {
            frame: 0,
            rng,
            grill_puffs,
            visitors,
            active_event: None,
            event_cooldown: 18,
            next_event_idx: 0,
            audio,
        }
    }

    #[must_use]
    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }

    #[must_use]
    pub(crate) const fn grill_puffs(&self) -> &[GrillPuff; MAX_GRILL_PUFFS] {
        &self.grill_puffs
    }

    #[must_use]
    pub(crate) const fn visitors(&self) -> &[MidwayVisitor; MAX_VISITORS] {
        &self.visitors
    }

    #[must_use]
    pub(crate) const fn active_event(&self) -> Option<KirmesEvent> {
        self.active_event
    }

    /// Computes the freefall thrill tower passenger carriage Y offset (`0` = bottom, `74` = top)
    /// over a smooth 120-frame climb / pause / thrilling drop cycle.
    #[must_use]
    pub(crate) const fn drop_tower_height(&self) -> i32 {
        let phase = (self.frame % 120) as i32;
        if phase < 66 {
            // Steady climb to the top
            (phase * 74) / 66
        } else if phase < 86 {
            // Suspenseful pause at the summit
            74
        } else if phase < 98 {
            // Thrilling rapid drop!
            let drop = phase - 86;
            74 - (drop * drop * 74) / (12 * 12)
        } else {
            // Rest at boarding platform
            0
        }
    }

    /// Advances the Kirmes Funfair simulation by one 20 FPS frame.
    pub(crate) fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);

        for puff in &mut self.grill_puffs {
            puff.step(258, 128, &mut self.rng);
        }
        for visitor in &mut self.visitors {
            visitor.step();
        }

        if let Some(mut ev) = self.active_event {
            if ev.step() {
                self.active_event = Some(ev);
            } else {
                self.active_event = None;
                self.event_cooldown = 28 + (self.rng.next_u32() % 24) as u16;
            }
        } else if self.event_cooldown > 0 {
            self.event_cooldown -= 1;
        } else {
            let ev = KirmesEvent::spawn(self.next_event_idx, &mut self.rng);
            self.next_event_idx = self.next_event_idx.wrapping_add(1);
            let (fx, pan) = ev.fx_for_start();
            self.audio.trigger_fx(fx, pan);
            self.active_event = Some(ev);
        }
    }
}

impl AudioSource for KirmesScene {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kirmes_scene_cycles_events_animates_tower_and_produces_audio() {
        let mut scene = KirmesScene::seeded(12_345);
        let mut saw_coaster = false;
        let mut saw_balloons = false;
        let mut saw_badger = false;
        let mut saw_sparkler = false;
        let mut max_tower_h = 0;

        for _ in 0..760 {
            scene.step();
            max_tower_h = max_tower_h.max(scene.drop_tower_height());
            match scene.active_event() {
                Some(KirmesEvent::RollercoasterPass { .. }) => saw_coaster = true,
                Some(KirmesEvent::BalloonRelease { .. }) => saw_balloons = true,
                Some(KirmesEvent::BadgerStroll { .. }) => saw_badger = true,
                Some(KirmesEvent::SparklerBurst { .. }) => saw_sparkler = true,
                None => {}
            }
        }

        assert!(saw_coaster, "rollercoaster pass event must trigger");
        assert!(saw_balloons, "balloon release event must trigger");
        assert!(saw_badger, "Badger mascot stroll event must trigger");
        assert!(saw_sparkler, "Volksfest sparkler burst event must trigger");
        assert_eq!(max_tower_h, 74, "drop tower must climb to summit");

        let mut pcm = [[0i16; 2]; 256];
        scene.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(peak > 500, "Kirmes fairground organ audio must be audible");
    }
}
