//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! U-Bahn Station Party screensaver:
//! - Commuters dance on a tiled underground U-Bahn platform around a pulsing neon boombox
//! - A bright yellow three-car U-Bahn train glides in from the left tunnel and opens its sliding
//!   double doors with a classic station chime
//! - The partygoers walk up to the open doors and board the train (reappearing as silhouettes inside
//!   the illuminated car windows)
//! - Once everyone is aboard, the railway attendant (*Bahnbediensteter* / *Zugabfertiger*) at the
//!   front of the platform holds up the white-and-green departure paddle (*Abfahrtsstab*), blows a
//!   whistle, flips the trackside signal to green, and dispatches the train into the right tunnel
//! - The platform remains briefly quiet and empty until a fresh crew of commuters walks onto the
//!   platform, drops the boombox, and kicks off the next platform party in an endless loop
//! - Live underground electro-funk boombox & railway FX audio via [`SubwayAudioSynth`].

mod audio;
mod stage;

use badger_abi::AudioSource;
use badger_compositor::Framebuffer;

use audio::{SubwayAudioSynth, SubwayFxKind, SUBWAY_TRACK_COUNT};
use stage::SubwayStage;

use super::canvas::{PixelCanvas, FP_SHIFT, VIRTUAL_WIDTH};
use super::dsp::StereoPan;
use super::particles::Rng32;
use super::ScreensaverScene;

const SUBWAY_INITIAL_SEED: u32 = 0x0B4A_9A77;

/// Fixed number of platform partygoers per wave (zero-heap).
pub(super) const MAX_GUESTS: usize = 6;

/// X coordinate where the front of the 3-car U-Bahn stops cleanly aligned with the platform.
pub(super) const TRAIN_STOPPED_X: i32 = 16;

/// X coordinate completely hidden inside the left tunnel portal.
const TRAIN_START_X: i32 = -304;

/// X coordinate completely cleared into the right tunnel portal.
const TRAIN_EXIT_X: i32 = 340;

/// Exact virtual X centers of the three sliding double doors when the train is stopped.
pub(super) const DOOR_CENTERS_X: [i32; 3] = [60, 152, 244];

/// Maximum sliding leaf offset per door half in virtual pixels (`8` px -> `16` px wide doorway).
pub(super) const DOOR_MAX_OPEN: u8 = 8;

/// Platform X position of the railway attendant (*Bahnbediensteter*) next to the front cab.
pub(super) const ATTENDANT_X: i32 = 296;

/// Platform feet Y coordinate of the railway attendant.
pub(super) const ATTENDANT_FEET_Y: i32 = 148;

/// Boombox resting position on the platform during a party.
pub(super) const BOOMBOX_X: i32 = 152;
pub(super) const BOOMBOX_Y: i32 = 161;

/// Duration of the initial platform party phase in 20 FPS frames (`5.5 s`).
const INITIAL_PARTY_TICKS: u16 = 110;

/// Duration of subsequent platform party phases in 20 FPS frames (`6.0 s`).
const NEXT_PARTY_TICKS: u16 = 120;

/// Duration of smooth U-Bahn arrival deceleration (`2.8 s`).
const TRAIN_ARRIVE_TICKS: u16 = 56;

/// Duration the railway attendant holds the departure sign up before the train pulls out (`1.5 s`).
const DISPATCH_TICKS: u16 = 30;

/// Duration of smooth U-Bahn departure acceleration (`2.8 s`).
const TRAIN_DEPART_TICKS: u16 = 56;

/// Brief quiet empty-platform pause before the next wave of commuters enters (`2.3 s`).
const EMPTY_PLATFORM_TICKS: u16 = 46;

/// Nominal dance spots `(x, feet_y, door_idx)` across the U-Bahn platform.
const PARTY_SPOTS: [(i32, i32, usize); MAX_GUESTS] = [
    (132, 160, 1), // Slot 0: Boombox carrier near center
    (56, 152, 0),  // Slot 1: Left door area
    (96, 162, 0),  // Slot 2: Left-center foreground
    (176, 158, 1), // Slot 3: Right-center
    (216, 150, 2), // Slot 4: Right-mid near right door
    (248, 162, 2), // Slot 5: Right foreground
];

/// High-level choreography state of the U-Bahn station loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StationPhase {
    /// Commuters are dancing energetically on the platform around the boombox.
    Party { ticks_left: u16 },
    /// The yellow U-Bahn train glides smoothly in from the left tunnel and brakes to a halt.
    TrainArriving { ticks: u16 },
    /// Sliding doors open and all platform partygoers walk over and board the train.
    Boarding { ticks: u16, settle_ticks: u16 },
    /// Platform is cleared; the railway attendant raises the departure sign (*Abfahrtsstab*)
    /// while the doors slide shut and the trackside signal turns green.
    Dispatching { ticks: u16 },
    /// The U-Bahn accelerates smoothly out into the right tunnel while the attendant signals clear.
    TrainDeparting { ticks: u16 },
    /// The platform is briefly quiet and empty (only the attendant remains on watch).
    EmptyPlatform { ticks_left: u16 },
    /// A fresh wave of commuters walks onto the platform to kick off the next party.
    GuestsArriving,
}

/// Posture of the railway attendant (*Bahnbediensteter*) at the front end of the platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AttendantPose {
    /// Standing watch on the platform with the departure paddle resting at his side.
    Watching,
    /// Checking the open doors while passengers step aboard; paddle held ready at waist height.
    CheckingDoors,
    /// Holding the round white-and-green departure sign (*Abfahrtsstab*) high overhead!
    SignRaised,
}

/// Lifecycle state of a single commuter / platform dancer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GuestMode {
    /// Waiting off-screen before walking onto the platform.
    WaitingToEnter { delay: u16 },
    /// Walking from the station entrance stairs to their dance spot.
    Entering,
    /// Dancing enthusiastically on the platform.
    Dancing,
    /// Walking toward their nearest open U-Bahn door and stepping inside.
    Boarding { delay: u16 },
    /// Safely inside the U-Bahn car (drawn as a silhouette inside the train windows).
    Boarded,
}

/// One commuter / dancer on the U-Bahn platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PlatformGuest {
    x_fp: i32,
    y_fp: i32,
    spot_x: i32,
    spot_y: i32,
    door_x: i32,
    mode: GuestMode,
    palette_idx: u8,
    hair_style: u8,
    dance_phase: u8,
    facing_right: bool,
    carries_boombox: bool,
    is_badger: bool,
}

impl PlatformGuest {
    /// Spawns a guest already dancing on the platform for wave 0 so frame 0 opens mid-party.
    fn spawn_dancing(slot: usize, wave: u32, rng: &mut Rng32) -> Self {
        let mut guest = Self::spawn_for_wave(slot, wave, rng);
        guest.x_fp = guest.spot_x << FP_SHIFT;
        guest.y_fp = guest.spot_y << FP_SHIFT;
        guest.mode = GuestMode::Dancing;
        guest
    }

    /// Spawns a fresh commuter entering from the left or lower-right platform entrances.
    fn spawn_for_wave(slot: usize, wave: u32, rng: &mut Rng32) -> Self {
        let (base_x, base_y, door_idx) = PARTY_SPOTS[slot % MAX_GUESTS];
        let jitter_x = rng.range_i32(-5, 5);
        let spot_x = (base_x + jitter_x).clamp(42, 260);
        let spot_y = base_y;
        let from_left = slot < 3 || (rng.next_u32() & 1) == 0;
        let start_x = if from_left {
            -12
        } else {
            (VIRTUAL_WIDTH as i32) + 12
        };
        let start_y = if from_left { 154 } else { 164 };

        // Every even wave (starting from wave 1) brings a cheerful Badger mascot commuter!
        let is_badger = slot == 3 && (wave % 2 == 1);

        Self {
            x_fp: start_x << FP_SHIFT,
            y_fp: start_y << FP_SHIFT,
            spot_x,
            spot_y,
            door_x: DOOR_CENTERS_X[door_idx],
            mode: GuestMode::WaitingToEnter {
                delay: (slot as u16) * 5 + (rng.next_u32() % 6) as u16,
            },
            palette_idx: ((slot as u8)
                .wrapping_add((wave as u8).wrapping_mul(3))
                .wrapping_add(rng.next_u32() as u8))
                % 8,
            hair_style: (rng.next_u32() % 5) as u8,
            dance_phase: ((slot as u8)
                .wrapping_mul(2)
                .wrapping_add(rng.next_u32() as u8))
                & 15,
            facing_right: from_left,
            carries_boombox: slot == 0,
            is_badger,
        }
    }

    #[must_use]
    pub(super) const fn x(self) -> i32 {
        self.x_fp >> FP_SHIFT
    }

    #[must_use]
    pub(super) const fn y(self) -> i32 {
        self.y_fp >> FP_SHIFT
    }

    #[must_use]
    pub(super) const fn mode(self) -> GuestMode {
        self.mode
    }

    #[must_use]
    pub(super) const fn palette_idx(self) -> u8 {
        self.palette_idx
    }

    #[must_use]
    pub(super) const fn hair_style(self) -> u8 {
        self.hair_style
    }

    #[must_use]
    pub(super) const fn dance_phase(self) -> u8 {
        self.dance_phase
    }

    #[must_use]
    pub(super) const fn facing_right(self) -> bool {
        self.facing_right
    }

    #[must_use]
    pub(super) const fn carries_boombox(self) -> bool {
        self.carries_boombox
    }

    #[must_use]
    pub(super) const fn is_badger(self) -> bool {
        self.is_badger
    }

    #[must_use]
    pub(super) const fn is_on_platform(self) -> bool {
        matches!(
            self.mode,
            GuestMode::Entering | GuestMode::Dancing | GuestMode::Boarding { .. }
        )
    }

    /// Commands this guest to head for their nearest open U-Bahn door after `delay` frames.
    fn begin_boarding(&mut self, delay: u16) {
        if self.mode != GuestMode::Boarded {
            self.mode = GuestMode::Boarding { delay };
        }
    }

    /// Advances movement toward the dance spot or open train door; returns `true` if the guest
    /// just stepped inside the train on this frame.
    fn step(&mut self, doors_open: bool) -> bool {
        match self.mode {
            GuestMode::WaitingToEnter { delay } => {
                if delay == 0 {
                    self.mode = GuestMode::Entering;
                } else {
                    self.mode = GuestMode::WaitingToEnter { delay: delay - 1 };
                }
                false
            }
            GuestMode::Entering => {
                let reached_x = self.move_x_toward(self.spot_x, 580);
                let reached_y = self.move_y_toward(self.spot_y, 260);
                if reached_x && reached_y {
                    self.mode = GuestMode::Dancing;
                }
                false
            }
            GuestMode::Dancing | GuestMode::Boarded => false,
            GuestMode::Boarding { delay } => {
                if !doors_open {
                    return false;
                }
                if delay > 0 {
                    self.mode = GuestMode::Boarding { delay: delay - 1 };
                    return false;
                }
                // Walk briskly toward the nearest open U-Bahn door, then step up across the yellow line.
                let reached_x = self.move_x_toward(self.door_x, 680);
                let door_entry_y = 123;
                let y_speed = if (self.x() - self.door_x).abs() < 18 {
                    420
                } else {
                    180
                };
                let reached_y = self.move_y_toward(door_entry_y, y_speed);
                if reached_x && reached_y {
                    self.mode = GuestMode::Boarded;
                    return true;
                }
                false
            }
        }
    }

    fn move_x_toward(&mut self, target_x: i32, speed_fp: i32) -> bool {
        let target_fp = target_x << FP_SHIFT;
        let diff = target_fp - self.x_fp;
        if diff.abs() <= speed_fp {
            self.x_fp = target_fp;
            true
        } else if diff > 0 {
            self.x_fp += speed_fp;
            self.facing_right = true;
            false
        } else {
            self.x_fp -= speed_fp;
            self.facing_right = false;
            false
        }
    }

    fn move_y_toward(&mut self, target_y: i32, speed_fp: i32) -> bool {
        let target_fp = target_y << FP_SHIFT;
        let diff = target_fp - self.y_fp;
        if diff.abs() <= speed_fp {
            self.y_fp = target_fp;
            true
        } else if diff > 0 {
            self.y_fp += speed_fp;
            false
        } else {
            self.y_fp -= speed_fp;
            false
        }
    }
}

/// Hardware-blind, zero-heap U-Bahn Station Party screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(super) struct SubwayScene {
    frame: u32,
    rng: Rng32,
    phase: StationPhase,
    wave: u32,
    train_x: i32,
    door_open: u8,
    boarded_count: u8,
    boombox_on_floor: bool,
    boombox_color_idx: u8,
    guests: [PlatformGuest; MAX_GUESTS],
    audio: SubwayAudioSynth,
}

impl SubwayScene {
    /// Seeds a deterministic U-Bahn Station Party scene from monotonic `seed_ms`.
    #[must_use]
    pub(super) fn seeded(seed_ms: u64) -> Self {
        let seed = SUBWAY_INITIAL_SEED ^ (seed_ms as u32) ^ ((seed_ms >> 32) as u32);
        let mut rng = Rng32::new(seed);
        let track = ((seed_ms / 1_000) as usize) % SUBWAY_TRACK_COUNT;
        let guests = core::array::from_fn(|slot| PlatformGuest::spawn_dancing(slot, 0, &mut rng));

        Self {
            frame: 0,
            rng,
            phase: StationPhase::Party {
                ticks_left: INITIAL_PARTY_TICKS,
            },
            wave: 0,
            train_x: TRAIN_START_X,
            door_open: 0,
            boarded_count: 0,
            boombox_on_floor: true,
            boombox_color_idx: (seed & 3) as u8,
            guests,
            audio: SubwayAudioSynth::with_track(track),
        }
    }

    #[must_use]
    pub(super) const fn phase(&self) -> StationPhase {
        self.phase
    }

    #[must_use]
    pub(super) const fn train_x(&self) -> i32 {
        self.train_x
    }

    #[must_use]
    pub(super) const fn door_open(&self) -> u8 {
        self.door_open
    }

    #[must_use]
    pub(super) const fn boarded_count(&self) -> u8 {
        self.boarded_count
    }

    #[must_use]
    pub(super) const fn boombox_on_floor(&self) -> bool {
        self.boombox_on_floor
    }

    #[must_use]
    pub(super) const fn boombox_color_idx(&self) -> u8 {
        self.boombox_color_idx
    }

    #[must_use]
    pub(super) const fn guests(&self) -> &[PlatformGuest; MAX_GUESTS] {
        &self.guests
    }

    /// Returns `true` when the U-Bahn is visible inside the station bounds.
    #[must_use]
    pub(super) const fn is_train_visible(&self) -> bool {
        matches!(
            self.phase,
            StationPhase::TrainArriving { .. }
                | StationPhase::Boarding { .. }
                | StationPhase::Dispatching { .. }
                | StationPhase::TrainDeparting { .. }
        )
    }

    /// Returns `true` when the platform party groove & lights are actively pulsing.
    #[must_use]
    pub(super) fn is_party_live(&self) -> bool {
        self.boombox_on_floor
            && self
                .guests
                .iter()
                .any(|g| matches!(g.mode(), GuestMode::Dancing))
    }

    /// Returns `true` when no commuters are currently standing on the platform.
    #[cfg(test)]
    #[must_use]
    pub(super) fn is_platform_empty(&self) -> bool {
        self.guests.iter().all(|g| !g.is_on_platform())
    }

    /// Returns the current posture of the railway attendant (*Bahnbediensteter*).
    #[must_use]
    pub(super) const fn attendant_pose(&self) -> AttendantPose {
        match self.phase {
            StationPhase::Boarding { .. } => AttendantPose::CheckingDoors,
            StationPhase::Dispatching { .. } => AttendantPose::SignRaised,
            StationPhase::TrainDeparting { ticks } if ticks < 26 => AttendantPose::SignRaised,
            _ => AttendantPose::Watching,
        }
    }

    /// Returns `true` when the trackside departure signal (*Zp 9*) shows green / clear to depart.
    #[must_use]
    pub(super) const fn signal_go(&self) -> bool {
        matches!(
            self.phase,
            StationPhase::Dispatching { .. } | StationPhase::TrainDeparting { .. }
        )
    }

    /// Computes LED display minutes/status indicator (`0` = train here/arriving, `1..=3` = countdown).
    #[must_use]
    pub(super) const fn next_train_minutes(&self) -> u8 {
        match self.phase {
            StationPhase::Party { ticks_left } => {
                if ticks_left > 75 {
                    2
                } else if ticks_left > 30 {
                    1
                } else {
                    0
                }
            }
            StationPhase::TrainArriving { .. }
            | StationPhase::Boarding { .. }
            | StationPhase::Dispatching { .. } => 0,
            StationPhase::TrainDeparting { .. } | StationPhase::EmptyPlatform { .. } => 3,
            StationPhase::GuestsArriving => 2,
        }
    }

    /// Smooth quadratic ease-out from `TRAIN_START_X` to `TRAIN_STOPPED_X`.
    const fn arrive_train_x(ticks: u16) -> i32 {
        let t = if ticks >= TRAIN_ARRIVE_TICKS {
            TRAIN_ARRIVE_TICKS as i32
        } else {
            ticks as i32
        };
        let dur = TRAIN_ARRIVE_TICKS as i32;
        let rem = dur - t;
        let span = TRAIN_STOPPED_X - TRAIN_START_X;
        TRAIN_STOPPED_X - (span * rem * rem) / (dur * dur)
    }

    /// Smooth quadratic ease-in from `TRAIN_STOPPED_X` to `TRAIN_EXIT_X`.
    const fn depart_train_x(ticks: u16) -> i32 {
        let t = if ticks >= TRAIN_DEPART_TICKS {
            TRAIN_DEPART_TICKS as i32
        } else {
            ticks as i32
        };
        let dur = TRAIN_DEPART_TICKS as i32;
        let span = TRAIN_EXIT_X - TRAIN_STOPPED_X;
        TRAIN_STOPPED_X + (span * t * t) / (dur * dur)
    }

    fn spawn_next_wave(&mut self) {
        self.wave = self.wave.wrapping_add(1);
        self.boarded_count = 0;
        self.boombox_on_floor = false;
        self.boombox_color_idx = (self.boombox_color_idx + 1) % 4;
        for slot in 0..MAX_GUESTS {
            self.guests[slot] = PlatformGuest::spawn_for_wave(slot, self.wave, &mut self.rng);
        }
    }
}

impl ScreensaverScene for SubwayScene {
    fn frame(&self) -> u32 {
        self.frame
    }

    fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);

        let doors_ready =
            matches!(self.phase, StationPhase::Boarding { .. }) && self.door_open >= 5;
        for guest in &mut self.guests {
            if guest.step(doors_ready) {
                self.boarded_count = self.boarded_count.saturating_add(1);
            }
        }

        // Boombox sits on the platform once the carrier reaches their dance spot, and gets picked
        // up again as soon as boarding begins!
        let carrier = self.guests[0];
        if carrier.mode() == GuestMode::Dancing {
            self.boombox_on_floor = true;
        } else if matches!(
            carrier.mode(),
            GuestMode::Boarding { .. } | GuestMode::Boarded
        ) {
            self.boombox_on_floor = false;
        }

        match self.phase {
            StationPhase::Party { ticks_left } => {
                self.train_x = TRAIN_START_X;
                self.door_open = 0;
                self.audio.set_party_energy(255);
                if ticks_left <= 1 {
                    self.phase = StationPhase::TrainArriving { ticks: 0 };
                    self.audio
                        .trigger_fx(SubwayFxKind::TrainArrive, StereoPan::clamped(32));
                } else {
                    self.phase = StationPhase::Party {
                        ticks_left: ticks_left - 1,
                    };
                }
            }
            StationPhase::TrainArriving { ticks } => {
                let next = ticks + 1;
                self.train_x = Self::arrive_train_x(next);
                self.door_open = 0;
                // Boombox stays lively while the train approaches, softening slightly as it brakes.
                let energy = 255u8.saturating_sub((next * 2).min(95) as u8);
                self.audio.set_party_energy(energy);
                if next >= TRAIN_ARRIVE_TICKS {
                    self.train_x = TRAIN_STOPPED_X;
                    self.phase = StationPhase::Boarding {
                        ticks: 0,
                        settle_ticks: 0,
                    };
                    self.audio
                        .trigger_fx(SubwayFxKind::DoorChime, StereoPan::clamped(128));
                    for (idx, guest) in self.guests.iter_mut().enumerate() {
                        let delay = (idx as u16) * 4;
                        guest.begin_boarding(delay);
                    }
                } else {
                    self.phase = StationPhase::TrainArriving { ticks: next };
                }
            }
            StationPhase::Boarding {
                ticks,
                settle_ticks,
            } => {
                self.train_x = TRAIN_STOPPED_X;
                if self.door_open < DOOR_MAX_OPEN {
                    self.door_open += 1;
                }
                let remaining = self
                    .guests
                    .iter()
                    .filter(|g| g.mode() != GuestMode::Boarded)
                    .count() as u8;
                self.audio.set_party_energy(remaining.saturating_mul(22));

                if remaining == 0 {
                    if settle_ticks >= 8 {
                        self.phase = StationPhase::Dispatching { ticks: 0 };
                        self.audio.trigger_fx(
                            SubwayFxKind::DispatchWhistle,
                            StereoPan::from_virtual_x(ATTENDANT_X),
                        );
                    } else {
                        self.phase = StationPhase::Boarding {
                            ticks: ticks.saturating_add(1),
                            settle_ticks: settle_ticks + 1,
                        };
                    }
                } else {
                    self.phase = StationPhase::Boarding {
                        ticks: ticks.saturating_add(1),
                        settle_ticks: 0,
                    };
                }
            }
            StationPhase::Dispatching { ticks } => {
                self.train_x = TRAIN_STOPPED_X;
                self.audio.set_party_energy(0);
                // Doors slide shut once the attendant blows the whistle and holds the sign up.
                if ticks >= 4 && self.door_open > 0 {
                    self.door_open -= 1;
                }
                let next = ticks + 1;
                if next >= DISPATCH_TICKS {
                    self.door_open = 0;
                    self.phase = StationPhase::TrainDeparting { ticks: 0 };
                    self.audio
                        .trigger_fx(SubwayFxKind::TrainDepart, StereoPan::clamped(140));
                } else {
                    self.phase = StationPhase::Dispatching { ticks: next };
                }
            }
            StationPhase::TrainDeparting { ticks } => {
                let next = ticks + 1;
                self.door_open = 0;
                self.train_x = Self::depart_train_x(next);
                self.audio.set_party_energy(0);
                if next >= TRAIN_DEPART_TICKS {
                    self.train_x = TRAIN_EXIT_X;
                    self.boarded_count = 0;
                    self.phase = StationPhase::EmptyPlatform {
                        ticks_left: EMPTY_PLATFORM_TICKS,
                    };
                } else {
                    self.phase = StationPhase::TrainDeparting { ticks: next };
                }
            }
            StationPhase::EmptyPlatform { ticks_left } => {
                self.train_x = TRAIN_START_X;
                self.door_open = 0;
                self.audio.set_party_energy(0);
                if ticks_left <= 1 {
                    self.spawn_next_wave();
                    self.phase = StationPhase::GuestsArriving;
                } else {
                    self.phase = StationPhase::EmptyPlatform {
                        ticks_left: ticks_left - 1,
                    };
                }
            }
            StationPhase::GuestsArriving => {
                self.train_x = TRAIN_START_X;
                self.door_open = 0;
                let dancing_count = self
                    .guests
                    .iter()
                    .filter(|g| g.mode() == GuestMode::Dancing)
                    .count() as u8;
                let energy = if self.boombox_on_floor {
                    120u8.saturating_add(dancing_count.saturating_mul(22))
                } else {
                    dancing_count.saturating_mul(16)
                };
                self.audio.set_party_energy(energy);

                if dancing_count as usize == MAX_GUESTS {
                    self.phase = StationPhase::Party {
                        ticks_left: NEXT_PARTY_TICKS,
                    };
                }
            }
        }
    }

    fn mix_audio(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        SubwayStage::new(self).draw(canvas);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subway_scene_completes_full_party_boarding_dispatch_empty_and_next_wave_cycle() {
        let mut scene = SubwayScene::seeded(13_370);
        assert!(matches!(scene.phase(), StationPhase::Party { .. }));
        assert!(scene.is_party_live());
        assert!(!scene.is_platform_empty());
        assert_eq!(scene.attendant_pose(), AttendantPose::Watching);

        let mut saw_arriving = false;
        let mut saw_boarding = false;
        let mut saw_doors_open = false;
        let mut saw_dispatch_sign_up = false;
        let mut saw_signal_go = false;
        let mut saw_departing = false;
        let mut saw_empty_platform = false;
        let mut saw_guests_arriving = false;
        let mut saw_second_party_wave = false;
        let mut max_boarded = 0u8;

        for _ in 0..560 {
            scene.step();
            max_boarded = max_boarded.max(scene.boarded_count());
            if scene.door_open() == DOOR_MAX_OPEN {
                saw_doors_open = true;
            }
            if scene.attendant_pose() == AttendantPose::SignRaised {
                saw_dispatch_sign_up = true;
            }
            if scene.signal_go() {
                saw_signal_go = true;
            }
            match scene.phase() {
                StationPhase::TrainArriving { .. } => saw_arriving = true,
                StationPhase::Boarding { .. } => saw_boarding = true,
                StationPhase::TrainDeparting { .. } => saw_departing = true,
                StationPhase::EmptyPlatform { .. } => {
                    assert!(
                        scene.is_platform_empty(),
                        "platform must be empty during EmptyPlatform pause"
                    );
                    assert!(
                        !scene.boombox_on_floor(),
                        "boombox must be gone while platform is empty"
                    );
                    saw_empty_platform = true;
                }
                StationPhase::GuestsArriving => saw_guests_arriving = true,
                StationPhase::Party { .. } if scene.wave >= 1 => {
                    assert!(scene.is_party_live());
                    saw_second_party_wave = true;
                }
                _ => {}
            }
        }

        assert!(saw_arriving, "U-Bahn train must roll into the station");
        assert!(saw_boarding, "dancers must board the U-Bahn");
        assert!(saw_doors_open, "U-Bahn sliding doors must open fully");
        assert_eq!(
            max_boarded, MAX_GUESTS as u8,
            "all platform dancers must board the U-Bahn"
        );
        assert!(
            saw_dispatch_sign_up,
            "Bahnbediensteter must raise the departure sign when the train can depart"
        );
        assert!(
            saw_signal_go,
            "trackside signal must turn green on dispatch"
        );
        assert!(saw_departing, "U-Bahn must depart into the right tunnel");
        assert!(
            saw_empty_platform,
            "platform must remain briefly empty after the U-Bahn departs"
        );
        assert!(
            saw_guests_arriving,
            "new commuters must walk onto the platform after the empty pause"
        );
        assert!(
            saw_second_party_wave,
            "new commuters must start another party until the next U-Bahn arrives"
        );

        let mut pcm = [[0i16; 2]; 256];
        scene.mix_audio(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(
            peak > 500,
            "Subway boombox & station soundscape must be clearly audible (peak={peak})"
        );
    }
}
