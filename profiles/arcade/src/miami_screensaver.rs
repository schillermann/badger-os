//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! Miami Sunset Convertible screensaver: coastal highway parallax, convertible motion,
//! wind-blown hair dynamics, and rotating ocean & sky background action events.

use badger_abi::AudioSource;

use crate::miami_audio::{MiamiAudioSynth, MIAMI_PROGRESSION_COUNT};
use crate::screensaver::{Rng32, VIRTUAL_WIDTH};
use crate::screensaver_audio::StereoPan;

const MIAMI_INITIAL_SEED: u32 = 0x305F_CAFE;

/// Active background ocean event along the Miami Atlantic coastline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OceanAction {
    /// Short calm pause (`u16` frames) before spawning the next ocean action.
    Calm(u16),
    /// Pod of 2–3 dolphins leaping in staggered parabolic arcs with white splashes.
    DolphinPod { x: i32, y: i32, age: u16, count: u8 },
    /// Sleek Miami offshore racing speedboat skimming left with white V-wake & spray.
    Speedboat {
        x: i32,
        y: i32,
        speed: i32,
        variant: u8,
    },
    /// Agile neon jet-ski hopping over wave crests across the bay.
    JetSki { x: i32, y: i32, age: u16 },
    /// Sunset catamaran/sailboat gliding peacefully along the distant water.
    Sailboat { x: i32, y: i32, variant: u8 },
}

impl OceanAction {
    /// Advances the ocean event by one frame; returns `Some(pan)` when a dolphin splash occurs so
    /// the relaxing audio synth can blend a soft water splash.
    fn step(&mut self, rng: &mut Rng32) -> Option<StereoPan> {
        match *self {
            Self::Calm(0) => {
                *self = Self::spawn(rng);
                if let Self::DolphinPod { x, .. } = *self {
                    Some(StereoPan::from_virtual_x(x))
                } else {
                    None
                }
            }
            Self::Calm(wait) => {
                *self = Self::Calm(wait - 1);
                None
            }
            Self::DolphinPod { x, y, age, count } => {
                let max_age = 34 + u16::from(count) * 8;
                if age + 1 >= max_age {
                    *self = Self::Calm(rng.range_u32(8, 20) as u16);
                    None
                } else {
                    let next_age = age + 1;
                    *self = Self::DolphinPod {
                        x: x - 1,
                        y,
                        age: next_age,
                        count,
                    };
                    if next_age == 16 || next_age == 28 {
                        Some(StereoPan::from_virtual_x(x))
                    } else {
                        None
                    }
                }
            }
            Self::Speedboat {
                x,
                y,
                speed,
                variant,
            } => {
                let next_x = x - speed;
                if next_x < -48 {
                    *self = Self::Calm(rng.range_u32(6, 16) as u16);
                } else {
                    *self = Self::Speedboat {
                        x: next_x,
                        y,
                        speed,
                        variant,
                    };
                }
                None
            }
            Self::JetSki { x, y, age } => {
                let next_x = x - 3;
                if next_x < -30 {
                    *self = Self::Calm(rng.range_u32(8, 18) as u16);
                } else {
                    *self = Self::JetSki {
                        x: next_x,
                        y,
                        age: age + 1,
                    };
                }
                None
            }
            Self::Sailboat { x, y, variant } => {
                let next_x = x - 1;
                if next_x < -28 {
                    *self = Self::Calm(rng.range_u32(6, 14) as u16);
                } else {
                    *self = Self::Sailboat {
                        x: next_x,
                        y,
                        variant,
                    };
                }
                None
            }
        }
    }

    fn spawn(rng: &mut Rng32) -> Self {
        match rng.next_u32() % 4 {
            0 => Self::DolphinPod {
                x: rng.range_u32(150, 276) as i32,
                y: rng.range_u32(98, 110) as i32,
                age: 0,
                count: rng.range_u32(2, 3) as u8,
            },
            1 => Self::Speedboat {
                x: (VIRTUAL_WIDTH as i32) + 28,
                y: rng.range_u32(95, 111) as i32,
                speed: rng.range_u32(3, 4) as i32,
                variant: (rng.next_u32() % 3) as u8,
            },
            2 => Self::JetSki {
                x: (VIRTUAL_WIDTH as i32) + 18,
                y: rng.range_u32(102, 113) as i32,
                age: 0,
            },
            _ => Self::Sailboat {
                x: (VIRTUAL_WIDTH as i32) + 20,
                y: rng.range_u32(90, 99) as i32,
                variant: (rng.next_u32() % 3) as u8,
            },
        }
    }
}

/// Active background sky event above the Miami sunset horizon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SkyAction {
    /// Short quiet pause (`u16` frames) before launching the next sky event.
    Calm(u16),
    /// Coastal propeller plane cruising across the sky towing a fluttering `"MIAMI"` banner.
    Seaplane { x: i32, y: i32, banner_variant: u8 },
    /// V-formation of coastal pelicans/seagulls flapping gracefully past the sunset sun.
    BirdFlock { x: i32, y: i32, age: u16 },
    /// Bright shooting star streaking diagonally across the purple upper twilight sky.
    ShootingStar {
        x: i32,
        y: i32,
        age: u16,
        max_age: u16,
    },
    /// Distant pastel beachfront sunset firework blooming over the Miami skyline.
    PierFirework {
        cx: i32,
        cy: i32,
        age: u16,
        max_age: u16,
        palette: u8,
    },
}

impl SkyAction {
    fn step(&mut self, rng: &mut Rng32) {
        match *self {
            Self::Calm(0) => {
                *self = Self::spawn(rng);
            }
            Self::Calm(wait) => {
                *self = Self::Calm(wait - 1);
            }
            Self::Seaplane {
                x,
                y,
                banner_variant,
            } => {
                let next_x = x - 2;
                if next_x < -90 {
                    *self = Self::Calm(rng.range_u32(10, 24) as u16);
                } else {
                    *self = Self::Seaplane {
                        x: next_x,
                        y,
                        banner_variant,
                    };
                }
            }
            Self::BirdFlock { x, y, age } => {
                let next_x = x - 2;
                if next_x < -46 {
                    *self = Self::Calm(rng.range_u32(8, 20) as u16);
                } else {
                    *self = Self::BirdFlock {
                        x: next_x,
                        y,
                        age: age + 1,
                    };
                }
            }
            Self::ShootingStar { x, y, age, max_age } => {
                if age + 1 >= max_age {
                    *self = Self::Calm(rng.range_u32(12, 26) as u16);
                } else {
                    *self = Self::ShootingStar {
                        x: x - 5,
                        y: y + 2,
                        age: age + 1,
                        max_age,
                    };
                }
            }
            Self::PierFirework {
                cx,
                cy,
                age,
                max_age,
                palette,
            } => {
                if age + 1 >= max_age {
                    *self = Self::Calm(rng.range_u32(10, 22) as u16);
                } else {
                    *self = Self::PierFirework {
                        cx,
                        cy,
                        age: age + 1,
                        max_age,
                        palette,
                    };
                }
            }
        }
    }

    fn spawn(rng: &mut Rng32) -> Self {
        match rng.next_u32() % 4 {
            0 => Self::Seaplane {
                x: (VIRTUAL_WIDTH as i32) + 22,
                y: rng.range_u32(18, 34) as i32,
                banner_variant: (rng.next_u32() % 2) as u8,
            },
            1 => Self::BirdFlock {
                x: (VIRTUAL_WIDTH as i32) + 16,
                y: rng.range_u32(34, 58) as i32,
                age: 0,
            },
            2 => Self::ShootingStar {
                x: rng.range_u32(170, 305) as i32,
                y: rng.range_u32(6, 20) as i32,
                age: 0,
                max_age: rng.range_u32(16, 24) as u16,
            },
            _ => Self::PierFirework {
                cx: rng.range_u32(42, 148) as i32,
                cy: rng.range_u32(22, 46) as i32,
                age: 0,
                max_age: rng.range_u32(22, 30) as u16,
                palette: (rng.next_u32() % 4) as u8,
            },
        }
    }
}

/// Hardware-blind, zero-heap Miami Sunset Convertible screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MiamiScene {
    frame: u32,
    rng: Rng32,
    ocean_action: OceanAction,
    sky_action: SkyAction,
    audio: MiamiAudioSynth,
}

impl MiamiScene {
    /// Code-free primary constructor seeded deterministically from `seed_ms` with immediate
    /// ocean & sky action so the first rendered frames feel alive.
    #[must_use]
    pub(crate) const fn seeded(seed_ms: u64) -> Self {
        Self {
            frame: 0,
            rng: Rng32::new(MIAMI_INITIAL_SEED ^ (seed_ms as u32)),
            ocean_action: OceanAction::DolphinPod {
                x: 236,
                y: 104,
                age: 2,
                count: 3,
            },
            sky_action: SkyAction::Seaplane {
                x: 298,
                y: 24,
                banner_variant: ((seed_ms / 1_000) % 2) as u8,
            },
            audio: MiamiAudioSynth::with_progression(
                ((seed_ms / 1_000) as usize) % MIAMI_PROGRESSION_COUNT,
            ),
        }
    }

    /// Current animation frame counter (increments at 20 FPS).
    #[must_use]
    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }

    /// Current background ocean action event for rendering.
    #[must_use]
    pub(crate) const fn ocean_action(&self) -> OceanAction {
        self.ocean_action
    }

    /// Current background sky action event for rendering.
    #[must_use]
    pub(crate) const fn sky_action(&self) -> SkyAction {
        self.sky_action
    }

    /// Advances the Miami convertible cruise & background action director by one frame.
    pub(crate) fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        if let Some(pan) = self.ocean_action.step(&mut self.rng) {
            self.audio.trigger_ocean_splash(pan);
        }
        self.sky_action.step(&mut self.rng);
    }
}

impl AudioSource for MiamiScene {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_through_diverse_ocean_and_sky_background_action_events() {
        let mut scene = MiamiScene::seeded(12_345);

        let mut saw_dolphins = false;
        let mut saw_other_ocean = false;
        let mut saw_seaplane = false;
        let mut saw_other_sky = false;

        for _ in 0..600 {
            scene.step();
            match scene.ocean_action() {
                OceanAction::DolphinPod { .. } => saw_dolphins = true,
                OceanAction::Speedboat { .. }
                | OceanAction::JetSki { .. }
                | OceanAction::Sailboat { .. } => saw_other_ocean = true,
                OceanAction::Calm(_) => {}
            }
            match scene.sky_action() {
                SkyAction::Seaplane { .. } => saw_seaplane = true,
                SkyAction::BirdFlock { .. }
                | SkyAction::ShootingStar { .. }
                | SkyAction::PierFirework { .. } => saw_other_sky = true,
                SkyAction::Calm(_) => {}
            }
        }

        assert!(saw_dolphins, "must feature leaping dolphins in the ocean");
        assert!(
            saw_other_ocean,
            "must rotate to additional ocean action events (speedboat/jetski/sailboat)"
        );
        assert!(saw_seaplane, "must feature coastal banner seaplane");
        assert!(
            saw_other_sky,
            "must rotate to additional sky action events (birds/shooting star/firework)"
        );
    }
}
