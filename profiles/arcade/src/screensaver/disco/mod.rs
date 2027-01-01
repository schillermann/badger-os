//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro 70s/80s disco dancers &
//! New Year's Eve fireworks screensaver scene.

mod audio;
mod stage;

use badger_abi::AudioSource;
use badger_compositor::Framebuffer;

use audio::{DiscoAudioSynth, DISCO_TRACK_COUNT};
use stage::DiscoStage;

use super::canvas::{PixelCanvas, FP_SHIFT, VIRTUAL_WIDTH};
use super::dsp::StereoPan;
use super::particles::Rng32;
use super::ScreensaverScene;

/// Fixed number of concurrent New Year's Eve firework rocket slots (zero-heap).
const MAX_ROCKETS: usize = 6;

/// Number of distinct festive firework color palettes.
const FIREWORK_PALETTE_COUNT: u8 = 8;

/// Visual explosion pattern for a firework burst.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BurstStyle {
    /// Classic radial chrysanthemum ring.
    Chrysanthemum,
    /// Concentric dual-color peony burst.
    DoubleRing,
    /// Glittering multi-color New Year's Eve rainbow burst.
    Rainbow,
}

/// Rising New Year's Eve firework rocket with 8.8 fixed-point kinematics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AscendingRocket {
    x_fp: i32,
    y_fp: i32,
    vx_fp: i32,
    vy_fp: i32,
    target_y_fp: i32,
    palette: u8,
    style: BurstStyle,
}

/// Active multi-color firework explosion state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Explosion {
    cx: i32,
    cy: i32,
    age: u16,
    max_age: u16,
    radius_scale: u16,
    palette: u8,
    style: BurstStyle,
}

/// Lifecycle phase of one firework rocket slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RocketPhase {
    /// Waiting `u16` frames before launching the next rocket.
    Dormant(u16),
    /// Flying upward into the black night sky with a glowing spark tail.
    Ascending(AscendingRocket),
    /// Exploding outward into colorful sparks with gentle gravity droop.
    Exploding(Explosion),
}

impl RocketPhase {
    /// Advances this rocket by one frame; returns `Some((stereo_pan, palette))` on the exact frame
    /// the rocket explodes so the audio synth can fire its bang voice.
    fn step(&mut self, slot: usize, rng: &mut Rng32) -> Option<(StereoPan, u8)> {
        match *self {
            Self::Dormant(0) => {
                *self = Self::spawn(slot, rng);
                None
            }
            Self::Dormant(wait) => {
                *self = Self::Dormant(wait - 1);
                None
            }
            Self::Ascending(mut r) => {
                let max_x = ((VIRTUAL_WIDTH - 18) as i32) << FP_SHIFT;
                r.x_fp = (r.x_fp + r.vx_fp).clamp(18 << FP_SHIFT, max_x);
                r.y_fp += r.vy_fp;
                r.vy_fp += 12; // Gentle upward deceleration
                if r.y_fp <= r.target_y_fp || r.vy_fp >= -96 {
                    let cx = (r.x_fp >> FP_SHIFT).clamp(0, VIRTUAL_WIDTH as i32);
                    let cy = (r.y_fp >> FP_SHIFT).max(18);
                    *self = Self::Exploding(Explosion {
                        cx,
                        cy,
                        age: 0,
                        max_age: rng.range_u32(26, 36) as u16,
                        radius_scale: rng.range_u32(190, 275) as u16,
                        palette: r.palette,
                        style: r.style,
                    });
                    Some((StereoPan::from_virtual_x(cx), r.palette))
                } else {
                    *self = Self::Ascending(r);
                    None
                }
            }
            Self::Exploding(mut e) => {
                if e.age + 1 >= e.max_age {
                    *self = Self::Dormant(rng.range_u32(6, 22) as u16);
                } else {
                    e.age += 1;
                    *self = Self::Exploding(e);
                }
                None
            }
        }
    }

    fn spawn(slot: usize, rng: &mut Rng32) -> Self {
        let zone_w = (VIRTUAL_WIDTH - 48) / (MAX_ROCKETS as u32);
        let zone_start = 24 + (slot as u32) * zone_w;
        let x_px = rng.range_u32(zone_start, zone_start + zone_w.saturating_sub(4));
        let style = match rng.next_u32() % 5 {
            0 | 1 => BurstStyle::Chrysanthemum,
            2 | 3 => BurstStyle::DoubleRing,
            _ => BurstStyle::Rainbow,
        };
        Self::Ascending(AscendingRocket {
            x_fp: (x_px as i32) << FP_SHIFT,
            y_fp: 144 << FP_SHIFT,
            vx_fp: rng.range_i32(-120, 120),
            vy_fp: rng.range_i32(-980, -780),
            target_y_fp: (rng.range_u32(22, 68) as i32) << FP_SHIFT,
            palette: (rng.next_u32() as u8) % FIREWORK_PALETTE_COUNT,
            style,
        })
    }
}

/// Hardware-blind, zero-heap retro disco & New Year's Eve fireworks scene state.
#[derive(Clone, Copy, Debug)]
pub(super) struct DiscoScene {
    frame: u32,
    rng: Rng32,
    rockets: [RocketPhase; MAX_ROCKETS],
    audio: DiscoAudioSynth,
}

impl DiscoScene {
    #[must_use]
    pub(super) const fn new() -> Self {
        Self {
            frame: 0,
            rng: Rng32::new(Rng32::INITIAL_SEED),
            rockets: Self::initial_rockets(),
            audio: DiscoAudioSynth::new(),
        }
    }

    #[must_use]
    pub(super) fn seeded(seed_ms: u64) -> Self {
        let mut scene = Self {
            frame: 0,
            rng: Rng32::new(Rng32::INITIAL_SEED ^ (seed_ms as u32)),
            rockets: Self::initial_rockets(),
            audio: DiscoAudioSynth::with_track(((seed_ms / 1_000) as usize) % DISCO_TRACK_COUNT),
        };
        // Immediately launch slot 0 so the first rendered frame already has a rising rocket.
        scene.step_rockets();
        scene
    }

    const fn initial_rockets() -> [RocketPhase; MAX_ROCKETS] {
        [
            RocketPhase::Dormant(0),
            RocketPhase::Dormant(7),
            RocketPhase::Dormant(15),
            RocketPhase::Dormant(24),
            RocketPhase::Dormant(33),
            RocketPhase::Dormant(43),
        ]
    }

    fn step_rockets(&mut self) {
        for (slot, rocket) in self.rockets.iter_mut().enumerate() {
            if let Some((pan, palette)) = rocket.step(slot, &mut self.rng) {
                self.audio.trigger_firework_bang(pan, palette);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn has_ascending_rocket(&self) -> bool {
        self.rockets
            .iter()
            .any(|r| matches!(r, RocketPhase::Ascending(_)))
    }

    #[cfg(test)]
    pub(super) fn has_exploding_rocket(&self) -> bool {
        self.rockets
            .iter()
            .any(|r| matches!(r, RocketPhase::Exploding(_)))
    }

    #[cfg(test)]
    pub(super) fn has_active_bang(&self) -> bool {
        self.audio.has_active_bang()
    }
}

impl ScreensaverScene for DiscoScene {
    fn frame(&self) -> u32 {
        self.frame
    }

    fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        self.step_rockets();
    }

    fn mix_audio(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        DiscoStage::new(self).draw(canvas);
    }
}
