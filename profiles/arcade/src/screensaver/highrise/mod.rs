//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! Big-City High-Rise Balcony Party screensaver:
//! - Iconic multi-story urban high-rise (*Hochhaus*) rising amidst a twinkling big-city night
//!   skyline with street traffic and warm avenue glow below
//! - 8 projecting apartment balconies across 4 floors where residents repeatedly slide open the
//!   glass door, step out onto the balcony, dance to the beat (including occasional pairs and a
//!   Badger mascot resident), and walk back inside
//! - 8 panoramic apartment windows where multiple apartments visibly host lively indoor house
//!   parties (spinning mini disco balls, pulsing neon beams, bouncing partygoers, confetti) while
//!   neighbors show cozy warm lamps or flickering late-night TVs
//! - Rooftop vent steam plumes using shared [`RisingPuff`] and upbeat stereo city-pop / nu-disco
//!   audio via [`HighriseAudioSynth`].

mod audio;
mod stage;

use badger_abi::AudioSource;
use badger_compositor::Framebuffer;

use audio::{HighriseAudioSynth, HighriseFxKind, HIGHRISE_TRACK_COUNT};
use stage::HighriseStage;

use super::canvas::{PixelCanvas, FP_SHIFT, VIRTUAL_WIDTH};
use super::dsp::StereoPan;
use super::particles::{PuffProfile, RisingPuff, Rng32};
use super::ScreensaverScene;

const HIGHRISE_INITIAL_SEED: u32 = 0x480C_BA1C;

/// Number of balcony apartments arranged across the 4 residential floors (`2` per floor).
pub(super) const MAX_BALCONIES: usize = 8;

/// Number of non-balcony apartment windows arranged across the 4 residential floors (`2` per floor).
pub(super) const MAX_WINDOWS: usize = 8;

/// Number of rooftop HVAC / chimney steam puffs (zero-heap, shared [`RisingPuff`]).
pub(super) const MAX_ROOF_PUFFS: usize = 5;

/// Number of passing city cars / yellow taxis gliding along the avenue below (zero-heap).
pub(super) const MAX_STREET_CARS: usize = 4;

/// Frames spent walking from the doorway out onto the balcony (or back inside): `0.7 s` at 20 FPS.
pub(super) const BALCONY_WALK_FRAMES: u8 = 14;

/// Spawn geometry & lifetime profile for rooftop HVAC steam puffs.
const ROOF_STEAM_PROFILE: PuffProfile = PuffProfile::new(7, 26, 18);

/// Rooftop steam emitter anchor `(x, y)` on the high-rise roof vent stack.
const ROOF_STEAM_ORIGIN: (i32, i32) = (210, 14);

/// Tower horizontal bay left coordinates (`4` bays of `32 px` across the `x = 78..242` high-rise).
const BAY_X: [i32; 4] = [86, 124, 162, 200];

/// Tower vertical floor top coordinates (`4` residential floors of `30 px` height).
const FLOOR_Y: [i32; 4] = [26, 56, 86, 116];

/// Static architectural geometry & visual flavor of one balcony bay on the high-rise facade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BalconySlotSpec {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) door_on_left: bool,
    pub(super) has_fairy_lights: bool,
    pub(super) interior_party: bool,
    pub(super) plant_on_right: bool,
}

impl BalconySlotSpec {
    const fn new(
        bay: usize,
        floor: usize,
        door_on_left: bool,
        has_fairy_lights: bool,
        interior_party: bool,
        plant_on_right: bool,
    ) -> Self {
        Self {
            x: BAY_X[bay],
            y: FLOOR_Y[floor],
            door_on_left,
            has_fairy_lights,
            interior_party,
            plant_on_right,
        }
    }

    /// Horizontal center of this balcony bay for stereo FX panning.
    pub(super) const fn center_x(self) -> i32 {
        self.x + 16
    }
}

/// Staggered architectural layout of all 8 balconies across the 4 high-rise floors.
pub(super) const BALCONY_SPECS: [BalconySlotSpec; MAX_BALCONIES] = [
    // Floor 3 (top)
    BalconySlotSpec::new(0, 0, true, true, true, true),
    BalconySlotSpec::new(2, 0, false, false, false, false),
    // Floor 2
    BalconySlotSpec::new(1, 1, true, true, false, true),
    BalconySlotSpec::new(3, 1, false, true, true, false),
    // Floor 1
    BalconySlotSpec::new(0, 2, true, false, true, true),
    BalconySlotSpec::new(2, 2, false, true, false, false),
    // Floor 0 (lowest residential)
    BalconySlotSpec::new(1, 3, true, true, true, true),
    BalconySlotSpec::new(3, 3, false, false, false, false),
];

/// Static architectural position of one non-balcony apartment window on the high-rise facade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WindowSlotSpec {
    pub(super) x: i32,
    pub(super) y: i32,
}

impl WindowSlotSpec {
    const fn new(bay: usize, floor: usize) -> Self {
        Self {
            x: BAY_X[bay],
            y: FLOOR_Y[floor],
        }
    }

    /// Horizontal center of this apartment window for stereo FX panning.
    pub(super) const fn center_x(self) -> i32 {
        self.x + 16
    }
}

/// Complementary 8 panoramic windows interleaved with the 8 balconies across the 4 floors.
pub(super) const WINDOW_SPECS: [WindowSlotSpec; MAX_WINDOWS] = [
    // Floor 3 (top)
    WindowSlotSpec::new(1, 0),
    WindowSlotSpec::new(3, 0),
    // Floor 2
    WindowSlotSpec::new(0, 1),
    WindowSlotSpec::new(2, 1),
    // Floor 1
    WindowSlotSpec::new(1, 2),
    WindowSlotSpec::new(3, 2),
    // Floor 0
    WindowSlotSpec::new(0, 3),
    WindowSlotSpec::new(2, 3),
];

/// Distinct choreography style performed by a dancer out on a balcony.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DanceStyle {
    /// Classic diagonal Saturday-Night disco pointer alternating left and right.
    DiscoPoint,
    /// Energetic hands-in-the-air rooftop celebration bounce.
    HandsUp,
    /// Smooth groovy side-step sway & rhythmic shoulder wave.
    SideGroove,
    /// Playful double-clap spin hop with alternating kicks.
    PartyHop,
}

impl DanceStyle {
    const fn from_u32(v: u32) -> Self {
        match v % 4 {
            0 => Self::DiscoPoint,
            1 => Self::HandsUp,
            2 => Self::SideGroove,
            _ => Self::PartyHop,
        }
    }
}

/// Appearance and choreography profile of a resident stepping out onto a balcony.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BalconyDancer {
    pub(super) outfit_idx: u8,
    pub(super) hair_idx: u8,
    pub(super) skin_idx: u8,
    pub(super) style: DanceStyle,
    pub(super) is_badger: bool,
    pub(super) has_partner: bool,
    pub(super) partner_outfit_idx: u8,
    pub(super) phase: u8,
}

impl BalconyDancer {
    fn spawn(rng: &mut Rng32) -> Self {
        let outfit_idx = (rng.next_u32() % 6) as u8;
        let is_badger = (rng.next_u32() % 9) == 0;
        let has_partner = !is_badger && (rng.next_u32() % 4) == 0;
        Self {
            outfit_idx,
            hair_idx: (rng.next_u32() % 5) as u8,
            skin_idx: (rng.next_u32() % 4) as u8,
            style: DanceStyle::from_u32(rng.next_u32()),
            is_badger,
            has_partner,
            partner_outfit_idx: (outfit_idx + 1 + (rng.next_u32() % 5) as u8) % 6,
            phase: (rng.next_u32() & 0x0F) as u8,
        }
    }
}

/// Four-stage lifecycle of one balcony: door closed -> stepping out -> dancing -> going back in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BalconyPhase {
    /// Balcony is empty and the glass door is closed; waiting `u16` frames for the next resident.
    Empty { wait: u16 },
    /// Sliding glass door opens and `dancer` walks out onto the balcony (`0..=BALCONY_WALK_FRAMES`).
    SteppingOut { dancer: BalconyDancer, progress: u8 },
    /// Resident is out on the balcony dancing energetically for `duration` frames.
    Dancing {
        dancer: BalconyDancer,
        ticks: u16,
        duration: u16,
    },
    /// Resident walks back through the doorway and the glass door glides closed.
    GoingInside { dancer: BalconyDancer, progress: u8 },
}

impl BalconyPhase {
    /// Advances this balcony by one 20 FPS frame. Returns `Some(is_badger)` on the exact frame a
    /// resident opens the door to step out so the scene can cue stereo balcony FX.
    fn step(&mut self, rng: &mut Rng32) -> Option<bool> {
        match *self {
            Self::Empty { wait: 0 } => {
                let dancer = BalconyDancer::spawn(rng);
                let is_badger = dancer.is_badger;
                *self = Self::SteppingOut {
                    dancer,
                    progress: 0,
                };
                Some(is_badger)
            }
            Self::Empty { wait } => {
                *self = Self::Empty { wait: wait - 1 };
                None
            }
            Self::SteppingOut { dancer, progress } => {
                if progress >= BALCONY_WALK_FRAMES {
                    let duration = rng.range_u32(62, 118) as u16;
                    *self = Self::Dancing {
                        dancer,
                        ticks: 0,
                        duration,
                    };
                } else {
                    *self = Self::SteppingOut {
                        dancer,
                        progress: progress + 1,
                    };
                }
                None
            }
            Self::Dancing {
                dancer,
                ticks,
                duration,
            } => {
                let next = ticks + 1;
                if next >= duration {
                    *self = Self::GoingInside {
                        dancer,
                        progress: 0,
                    };
                } else {
                    *self = Self::Dancing {
                        dancer,
                        ticks: next,
                        duration,
                    };
                }
                None
            }
            Self::GoingInside { dancer, progress } => {
                if progress >= BALCONY_WALK_FRAMES {
                    let wait = rng.range_u32(28, 92) as u16;
                    *self = Self::Empty { wait };
                } else {
                    *self = Self::GoingInside {
                        dancer,
                        progress: progress + 1,
                    };
                }
                None
            }
        }
    }
}

/// Visual theme of an active indoor apartment house party seen through a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PartyWindowStyle {
    /// Spinning mini mirror ball with sweeping neon beams and bouncing dancers.
    DiscoBall,
    /// Strobe club lights (magenta/cyan/gold) with DJ booth silhouette & confetti specks.
    NeonClub,
    /// Warm festive string lights with guests raising drinks and dancing together.
    CocktailBash,
}

impl PartyWindowStyle {
    const fn from_u32(v: u32) -> Self {
        match v % 3 {
            0 => Self::DiscoBall,
            1 => Self::NeonClub,
            _ => Self::CocktailBash,
        }
    }
}

/// Current indoor state visible through one panoramic high-rise apartment window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WindowMood {
    /// Lively indoor house party with pulsing colorful lighting, bouncing silhouettes, and confetti.
    HouseParty {
        palette_idx: u8,
        style: PartyWindowStyle,
        phase: u8,
    },
    /// Warm amber living-room lamp with a calm silhouette.
    CozyLamp,
    /// Cool flickering late-night television glow.
    LateNightTv,
    /// Quiet dark sleeping apartment with subtle night reflection.
    Dark,
}

impl WindowMood {
    #[must_use]
    pub(super) const fn is_party(self) -> bool {
        matches!(self, Self::HouseParty { .. })
    }
}

/// Passing big-city vehicle (yellow cab or sleek night car) gliding along the boulevard below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StreetCar {
    x_fp: i32,
    speed_fp: i32,
    lane: u8,
    color_idx: u8,
}

impl StreetCar {
    fn spawn(slot: usize, rng: &mut Rng32) -> Self {
        let going_right = (slot & 1) == 0;
        let lane = if going_right { 0 } else { 1 };
        let start_x = 18 + (slot as i32) * 76 + (rng.next_u32() % 20) as i32;
        let speed = 220 + (rng.next_u32() % 130) as i32;
        Self {
            x_fp: start_x << FP_SHIFT,
            speed_fp: if going_right { speed } else { -speed },
            lane,
            color_idx: (slot as u8) % 4,
        }
    }

    fn step(&mut self) {
        self.x_fp += self.speed_fp;
        let x = self.x_fp >> FP_SHIFT;
        if self.speed_fp > 0 && x > (VIRTUAL_WIDTH as i32) + 22 {
            self.x_fp = -22 << FP_SHIFT;
        } else if self.speed_fp < 0 && x < -22 {
            self.x_fp = ((VIRTUAL_WIDTH as i32) + 22) << FP_SHIFT;
        }
    }

    #[must_use]
    pub(super) const fn x(self) -> i32 {
        self.x_fp >> FP_SHIFT
    }

    #[must_use]
    pub(super) const fn lane(self) -> u8 {
        self.lane
    }

    #[must_use]
    pub(super) const fn going_right(self) -> bool {
        self.speed_fp >= 0
    }

    #[must_use]
    pub(super) const fn color_idx(self) -> u8 {
        self.color_idx
    }
}

/// Hardware-blind, zero-heap Big-City High-Rise Balcony Party screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(super) struct HighriseScene {
    frame: u32,
    rng: Rng32,
    balconies: [BalconyPhase; MAX_BALCONIES],
    windows: [WindowMood; MAX_WINDOWS],
    window_shift_cooldown: u16,
    roof_puffs: [RisingPuff; MAX_ROOF_PUFFS],
    cars: [StreetCar; MAX_STREET_CARS],
    audio: HighriseAudioSynth,
}

impl HighriseScene {
    /// Code-free-style deterministic constructor seeded from monotonic `seed_ms`.
    #[must_use]
    pub(super) fn seeded(seed_ms: u64) -> Self {
        let seed = HIGHRISE_INITIAL_SEED ^ (seed_ms as u32) ^ ((seed_ms >> 32) as u32);
        let mut rng = Rng32::new(seed);

        // Stagger initial balcony phases so lively dancing, stepping out, and upcoming exits
        // are all immediately visible from the first seconds of activation.
        let balconies = core::array::from_fn(|idx| match idx {
            0 | 5 => BalconyPhase::Dancing {
                dancer: BalconyDancer::spawn(&mut rng),
                ticks: 16 + (idx as u16) * 5,
                duration: 72 + (idx as u16) * 6,
            },
            3 => BalconyPhase::SteppingOut {
                dancer: BalconyDancer::spawn(&mut rng),
                progress: 4,
            },
            6 => BalconyPhase::Dancing {
                dancer: BalconyDancer::spawn(&mut rng),
                ticks: 52,
                duration: 64,
            },
            _ => BalconyPhase::Empty {
                wait: 10 + (idx as u16) * 11,
            },
        });

        // 5 vibrant indoor house-party windows mixed with cozy lamp, late-night TV, and dark flats.
        let windows = [
            WindowMood::HouseParty {
                palette_idx: 0,
                style: PartyWindowStyle::DiscoBall,
                phase: 0,
            },
            WindowMood::CozyLamp,
            WindowMood::HouseParty {
                palette_idx: 2,
                style: PartyWindowStyle::NeonClub,
                phase: 3,
            },
            WindowMood::HouseParty {
                palette_idx: 4,
                style: PartyWindowStyle::CocktailBash,
                phase: 6,
            },
            WindowMood::LateNightTv,
            WindowMood::HouseParty {
                palette_idx: 1,
                style: PartyWindowStyle::DiscoBall,
                phase: 9,
            },
            WindowMood::HouseParty {
                palette_idx: 3,
                style: PartyWindowStyle::NeonClub,
                phase: 12,
            },
            WindowMood::Dark,
        ];

        let roof_puffs = core::array::from_fn(|idx| {
            RisingPuff::spawn_staggered(
                ROOF_STEAM_ORIGIN.0,
                ROOF_STEAM_ORIGIN.1,
                ROOF_STEAM_PROFILE,
                (idx as u16) * 5,
                &mut rng,
            )
        });

        let cars = core::array::from_fn(|slot| StreetCar::spawn(slot, &mut rng));
        let track = ((seed_ms / 1_000) as usize) % HIGHRISE_TRACK_COUNT;
        let audio = HighriseAudioSynth::with_track(track);

        Self {
            frame: 0,
            rng,
            balconies,
            windows,
            window_shift_cooldown: 90,
            roof_puffs,
            cars,
            audio,
        }
    }

    /// Periodically toggles a non-party apartment window or starts a fresh indoor party while
    /// always keeping at least 4 lively party windows glowing across the facade.
    fn step_windows(&mut self) {
        if self.window_shift_cooldown > 0 {
            self.window_shift_cooldown -= 1;
            return;
        }
        self.window_shift_cooldown = self.rng.range_u32(70, 130) as u16;

        let idx = (self.rng.next_u32() as usize) % MAX_WINDOWS;
        let party_count = self.windows.iter().filter(|w| w.is_party()).count();

        if self.windows[idx].is_party() {
            if party_count > 4 {
                self.windows[idx] = match self.rng.next_u32() % 3 {
                    0 => WindowMood::CozyLamp,
                    1 => WindowMood::LateNightTv,
                    _ => WindowMood::Dark,
                };
            } else {
                // Keep the party going with a refreshed lighting palette!
                let palette_idx = (self.rng.next_u32() % 6) as u8;
                let style = PartyWindowStyle::from_u32(self.rng.next_u32());
                let phase = (self.rng.next_u32() & 0x0F) as u8;
                self.windows[idx] = WindowMood::HouseParty {
                    palette_idx,
                    style,
                    phase,
                };
            }
        } else if party_count < 6 && (self.rng.next_u32() % 3) != 0 {
            let palette_idx = (self.rng.next_u32() % 6) as u8;
            let style = PartyWindowStyle::from_u32(self.rng.next_u32());
            let phase = (self.rng.next_u32() & 0x0F) as u8;
            self.windows[idx] = WindowMood::HouseParty {
                palette_idx,
                style,
                phase,
            };
            self.audio.trigger_fx(
                HighriseFxKind::PartyFlare,
                StereoPan::from_virtual_x(WINDOW_SPECS[idx].center_x()),
            );
        } else {
            self.windows[idx] = match self.windows[idx] {
                WindowMood::Dark => WindowMood::CozyLamp,
                WindowMood::CozyLamp => WindowMood::LateNightTv,
                WindowMood::LateNightTv => WindowMood::Dark,
                party => party,
            };
        }
    }
}

impl ScreensaverScene for HighriseScene {
    fn frame(&self) -> u32 {
        self.frame
    }

    fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);

        for (idx, balcony) in self.balconies.iter_mut().enumerate() {
            if let Some(is_badger) = balcony.step(&mut self.rng) {
                let fx = if is_badger {
                    HighriseFxKind::BadgerBalcony
                } else {
                    HighriseFxKind::BalconyDoorOpen
                };
                self.audio
                    .trigger_fx(fx, StereoPan::from_virtual_x(BALCONY_SPECS[idx].center_x()));
            }
        }

        self.step_windows();

        for puff in &mut self.roof_puffs {
            puff.step(
                ROOF_STEAM_ORIGIN.0,
                ROOF_STEAM_ORIGIN.1,
                ROOF_STEAM_PROFILE,
                &mut self.rng,
            );
        }

        for car in &mut self.cars {
            car.step();
        }
    }

    fn mix_audio(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        HighriseStage::new(self).draw(canvas);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balconies_repeatedly_step_out_dance_and_go_back_inside_while_party_windows_stay_active() {
        let mut scene = HighriseScene::seeded(9_876);

        let mut saw_empty = [false; MAX_BALCONIES];
        let mut saw_stepping_out = [false; MAX_BALCONIES];
        let mut saw_dancing = [false; MAX_BALCONIES];
        let mut saw_going_inside = [false; MAX_BALCONIES];
        let mut min_party_windows = MAX_WINDOWS;

        for _ in 0..420 {
            let parties = scene.windows.iter().filter(|w| w.is_party()).count();
            min_party_windows = min_party_windows.min(parties);

            for (idx, phase) in scene.balconies.iter().enumerate() {
                match phase {
                    BalconyPhase::Empty { .. } => saw_empty[idx] = true,
                    BalconyPhase::SteppingOut { .. } => saw_stepping_out[idx] = true,
                    BalconyPhase::Dancing { .. } => saw_dancing[idx] = true,
                    BalconyPhase::GoingInside { .. } => saw_going_inside[idx] = true,
                }
            }

            scene.step();
        }

        let completed_cycles = (0..MAX_BALCONIES)
            .filter(|&i| {
                saw_empty[i] && saw_stepping_out[i] && saw_dancing[i] && saw_going_inside[i]
            })
            .count();

        assert!(
            completed_cycles >= 6,
            "most balconies must complete full Empty -> SteppingOut -> Dancing -> GoingInside cycles (got {completed_cycles})"
        );
        assert!(
            min_party_windows >= 4,
            "multiple indoor apartment party windows must stay visibly active (min={min_party_windows})"
        );

        let mut pcm = [[0i16; 2]; 256];
        scene.mix_audio(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(
            peak > 1_000,
            "High-Rise urban funk audio must be clearly audible (peak={peak})"
        );
    }
}
