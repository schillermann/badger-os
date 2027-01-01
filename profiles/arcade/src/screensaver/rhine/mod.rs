//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! Rhine Party Pier (*Steg am Rhein*) screensaver:
//! - Foreground wooden Rhine pier (*Steg*) with mooring bollards, vintage pier lanterns, a classic
//!   blue-and-white Rhine sign, and a waving Badger mascot
//! - A festive white-and-blue Rhine party boat (*Partyschiff*) repeatedly glides down the river,
//!   blows its riverboat horn, moors at the pier, lowers its gangway, and hosts an energetic party
//!   on the open sun deck with dancing guests, colorful string lights, sweeping night spotlights,
//!   confetti, and funnel smoke puffs ([`RisingPuff`]) before casting off again
//! - Continuous smooth **Day -> Sunset -> Night -> Dawn -> Day** cycle transforming the sky
//!   ([`SkyBands`]), sun & moon, twinkling stars ([`Starfield`]), Rhine river reflections, distant
//!   cathedral & castle windows, pier lanterns, and party-boat illumination
//! - Live stereo Rhineland party-boat music, river lapping ambience & nautical horn/bell FX via
//!   [`RhineAudioSynth`].

mod audio;
mod stage;

use badger_abi::AudioSource;
use badger_compositor::Framebuffer;

use audio::{RhineAudioSynth, RhineFxKind, RHINE_TRACK_COUNT};
use stage::RhineStage;

use super::canvas::{PixelCanvas, Wave16, FP_SHIFT, VIRTUAL_WIDTH};
use super::dsp::StereoPan;
use super::particles::{PuffProfile, RisingPuff, Rng32};
use super::ScreensaverScene;

const RHINE_INITIAL_SEED: u32 = 0x5248_114E;

/// Full Day -> Sunset -> Night -> Dawn -> Day cycle length in 20 FPS frames (`20.0 s`).
pub(super) const DAY_CYCLE_FRAMES: u32 = 400;

/// Fixed number of dancing partygoers already on the ship's open sun deck (zero-heap).
pub(super) const MAX_DECK_GUESTS: usize = 6;

/// Fixed number of partygoers waiting on the wooden Rhine pier to board the next ship.
pub(super) const MAX_PIER_GUESTS: usize = 5;

/// Center X coordinate of the wooden gangway lowering onto the Rhine pier.
pub(super) const GANGWAY_CENTER_X: i32 = 159;

/// Pier waiting spots `(x, feet_y)` framing the gangway without blocking lanterns or Badger.
const PIER_WAIT_SPOTS: [(i32, i32); MAX_PIER_GUESTS] =
    [(82, 161), (112, 159), (138, 162), (186, 160), (222, 162)];

/// Upper-deck `rel_x` offsets assigned to newly boarded pier guests so they join the deck party.
const BOARDED_DECK_OFFSETS: [i32; MAX_PIER_GUESTS] = [24, 42, 60, 96, 124];

/// Number of rising funnel smoke puffs emitted by the party boat (shared [`RisingPuff`]).
pub(super) const MAX_FUNNEL_PUFFS: usize = 5;

/// Number of festive confetti motes fluttering over the party deck while docked.
pub(super) const MAX_CONFETTI: usize = 16;

/// Ship hull width in virtual pixels.
pub(super) const SHIP_WIDTH: i32 = 176;

/// X coordinate where the party boat moors cleanly alongside the foreground Rhine pier.
pub(super) const SHIP_DOCKED_X: i32 = 72;

/// X coordinate completely off-screen to the left before approaching the pier.
const SHIP_START_X: i32 = -196;

/// X coordinate completely off-screen to the right after departing downstream.
const SHIP_EXIT_X: i32 = 340;

/// Duration of smooth ship approach deceleration (`2.8 s`).
const SHIP_APPROACH_TICKS: u16 = 56;

/// Duration the party boat stays moored at the pier for boarding & deck celebration (`6.6 s`).
const SHIP_DOCKED_TICKS: u16 = 132;

/// Duration of smooth ship departure acceleration (`2.8 s`).
const SHIP_DEPART_TICKS: u16 = 56;

/// Brief calm river pause between consecutive party ships (`2.4 s`) while new pier guests gather.
const SHIP_AWAY_TICKS: u16 = 48;

/// Maximum gangway extension (`0` = stowed, `8` = fully lowered onto the pier).
pub(super) const GANGWAY_MAX_OPEN: u8 = 8;

/// Funnel smoke puff profile shared with [`RisingPuff`].
const FUNNEL_PUFF_PROFILE: PuffProfile = PuffProfile::new(5, 20, 14);

/// Four-stage time-of-day classification for the continuous Rhine day/night cycle.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TimeOfDay {
    Day,
    Sunset,
    Night,
    Dawn,
}

/// High-level lifecycle of the Rhine party boat visiting the foreground pier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShipPhase {
    /// Gliding smoothly in from the left and decelerating toward the pier.
    Approaching { ticks: u16 },
    /// Moored at the pier with gangway lowered and full party celebration on deck.
    Docked { ticks_left: u16 },
    /// Retracting the gangway and accelerating downstream to the right.
    Departing { ticks: u16 },
    /// Calm Rhine river moment before the next party ship arrives.
    Away { ticks_left: u16 },
}

/// One dancing partygoer celebrating on the open sun deck of the Rhine party ship.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DeckGuest {
    /// Horizontal offset relative to `ship_x` on the upper sun deck (`26..=126`).
    rel_x: i32,
    palette_idx: u8,
    hair_style: u8,
    dance_phase: u8,
    is_badger: bool,
}

impl DeckGuest {
    fn spawn(slot: usize, cruise: u32, rng: &mut Rng32) -> Self {
        let base_offsets = [32, 48, 66, 84, 102, 118];
        let jitter = rng.range_i32(-2, 2);
        // Every second cruise features a party Badger dancing right on the upper deck!
        let is_badger = slot == 2 && (cruise % 2 == 1);
        Self {
            rel_x: base_offsets[slot % base_offsets.len()] + jitter,
            palette_idx: ((slot as u8)
                .wrapping_add((cruise as u8).wrapping_mul(3))
                .wrapping_add(rng.next_u32() as u8))
                % 8,
            hair_style: (rng.next_u32() % 5) as u8,
            dance_phase: ((slot as u8)
                .wrapping_mul(3)
                .wrapping_add(rng.next_u32() as u8))
                & 15,
            is_badger,
        }
    }

    #[must_use]
    pub(super) const fn rel_x(self) -> i32 {
        self.rel_x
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
    pub(super) const fn is_badger(self) -> bool {
        self.is_badger
    }

    const fn from_pier_guest(guest: PierGuest, deck_slot: usize) -> Self {
        Self {
            rel_x: BOARDED_DECK_OFFSETS[deck_slot % BOARDED_DECK_OFFSETS.len()],
            palette_idx: guest.palette_idx,
            hair_style: guest.hair_style,
            dance_phase: guest.dance_phase,
            is_badger: guest.is_badger,
        }
    }
}

/// Lifecycle state of a partygoer waiting on the wooden Rhine pier to board the next ship.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PierGuestMode {
    /// Waiting off-screen briefly before walking onto the Rhine pier.
    WaitingToArrive { delay: u16 },
    /// Walking onto the wooden pier to claim a waiting spot near the railing.
    WalkingToPier,
    /// Standing eagerly on the pier waiting for the next party ship to dock.
    WaitingOnPier,
    /// Celebrating with raised arms while walking up the gangway onto the docked party boat.
    Boarding { delay: u16 },
    /// Already aboard the party boat (now dancing on the upper sun deck).
    Boarded,
}

/// One partygoer waiting on the Rhine pier who boards celebrating as soon as a ship docks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PierGuest {
    x_fp: i32,
    y_fp: i32,
    spot_x: i32,
    spot_y: i32,
    mode: PierGuestMode,
    palette_idx: u8,
    hair_style: u8,
    dance_phase: u8,
    is_badger: bool,
}

impl PierGuest {
    /// Spawns a guest already standing eagerly on the pier on frame 0.
    fn spawn_waiting(slot: usize, wave: u32, rng: &mut Rng32) -> Self {
        let mut guest = Self::spawn_arriving(slot, wave, rng);
        guest.x_fp = guest.spot_x << FP_SHIFT;
        guest.y_fp = guest.spot_y << FP_SHIFT;
        guest.mode = PierGuestMode::WaitingOnPier;
        guest
    }

    /// Spawns a fresh guest walking onto the pier from the left or right promenade.
    fn spawn_arriving(slot: usize, wave: u32, rng: &mut Rng32) -> Self {
        let (base_x, spot_y) = PIER_WAIT_SPOTS[slot % MAX_PIER_GUESTS];
        let spot_x = (base_x + rng.range_i32(-3, 3)).clamp(68, 250);
        let from_left = slot < 3;
        let start_x = if from_left {
            -10
        } else {
            (VIRTUAL_WIDTH as i32) + 10
        };
        Self {
            x_fp: start_x << FP_SHIFT,
            y_fp: (spot_y + 2) << FP_SHIFT,
            spot_x,
            spot_y,
            mode: PierGuestMode::WaitingToArrive {
                delay: (slot as u16) * 5 + (rng.next_u32() % 5) as u16,
            },
            palette_idx: ((slot as u8)
                .wrapping_add((wave as u8).wrapping_mul(5))
                .wrapping_add(rng.next_u32() as u8))
                % 8,
            hair_style: (rng.next_u32() % 5) as u8,
            dance_phase: ((slot as u8)
                .wrapping_mul(3)
                .wrapping_add(rng.next_u32() as u8))
                & 15,
            is_badger: false,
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
    pub(super) const fn mode(self) -> PierGuestMode {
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
    pub(super) const fn is_visible_on_pier(self) -> bool {
        matches!(
            self.mode,
            PierGuestMode::WalkingToPier
                | PierGuestMode::WaitingOnPier
                | PierGuestMode::Boarding { .. }
        )
    }

    fn begin_boarding(&mut self, delay: u16) {
        if self.mode != PierGuestMode::Boarded {
            self.mode = PierGuestMode::Boarding { delay };
        }
    }

    /// Steps guest movement; returns `true` on the exact frame the guest steps aboard the ship.
    fn step(&mut self, gangway_ready: bool) -> bool {
        match self.mode {
            PierGuestMode::WaitingToArrive { delay } => {
                if delay == 0 {
                    self.mode = PierGuestMode::WalkingToPier;
                } else {
                    self.mode = PierGuestMode::WaitingToArrive { delay: delay - 1 };
                }
                false
            }
            PierGuestMode::WalkingToPier => {
                let rx = self.move_x_toward(self.spot_x, 640);
                let ry = self.move_y_toward(self.spot_y, 260);
                if rx && ry {
                    self.mode = PierGuestMode::WaitingOnPier;
                }
                false
            }
            PierGuestMode::WaitingOnPier | PierGuestMode::Boarded => false,
            PierGuestMode::Boarding { delay } => {
                if !gangway_ready {
                    return false;
                }
                if delay > 0 {
                    self.mode = PierGuestMode::Boarding { delay: delay - 1 };
                    return false;
                }
                // Walk celebrating toward the gangway center, then march right up onto the ship!
                let rx = self.move_x_toward(GANGWAY_CENTER_X, 680);
                let near_gangway = (self.x() - GANGWAY_CENTER_X).abs() <= 8;
                let ry = if near_gangway {
                    self.move_y_toward(126, 460)
                } else {
                    self.move_y_toward(154, 240);
                    false
                };
                if rx && ry {
                    self.mode = PierGuestMode::Boarded;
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
            false
        } else {
            self.x_fp -= speed_fp;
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

/// Festive confetti mote fluttering over the party-boat sun deck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DeckConfetti {
    x_fp: i32,
    y_fp: i32,
    vy_fp: i32,
    sway_phase: u8,
    color_idx: u8,
}

impl DeckConfetti {
    fn spawn(ship_x: i32, rng: &mut Rng32, random_y: bool) -> Self {
        let rel_x = rng.range_i32(22, SHIP_WIDTH - 24);
        let y = if random_y {
            rng.range_i32(78, 114)
        } else {
            rng.range_i32(74, 86)
        };
        Self {
            x_fp: (ship_x + rel_x) << FP_SHIFT,
            y_fp: y << FP_SHIFT,
            vy_fp: 72 + (rng.next_u32() % 64) as i32,
            sway_phase: (rng.next_u32() & 0x0F) as u8,
            color_idx: (rng.next_u32() % 6) as u8,
        }
    }

    fn step(&mut self, ship_x: i32, frame: u32, rng: &mut Rng32) {
        let sway = Wave16::GENTLE.at(((frame / 3) as usize).wrapping_add(self.sway_phase as usize));
        self.x_fp += sway * 20;
        self.y_fp += self.vy_fp;
        let y = self.y_fp >> FP_SHIFT;
        if y > 120 {
            *self = Self::spawn(ship_x, rng, false);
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
    pub(super) const fn color_idx(self) -> u8 {
        self.color_idx
    }
}

/// Hardware-blind, zero-heap Rhine Party Pier screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(super) struct RhineScene {
    frame: u32,
    rng: Rng32,
    ship_phase: ShipPhase,
    cruise: u32,
    pier_wave: u32,
    ship_x: i32,
    gangway_open: u8,
    hull_accent_idx: u8,
    guests: [DeckGuest; MAX_DECK_GUESTS],
    pier_guests: [PierGuest; MAX_PIER_GUESTS],
    boarded_deck: [DeckGuest; MAX_PIER_GUESTS],
    boarded_count: u8,
    funnel_puffs: [RisingPuff; MAX_FUNNEL_PUFFS],
    confetti: [DeckConfetti; MAX_CONFETTI],
    audio: RhineAudioSynth,
}

impl RhineScene {
    /// Deterministic constructor seeded from monotonic `seed_ms`.
    #[must_use]
    pub(super) fn seeded(seed_ms: u64) -> Self {
        let seed = RHINE_INITIAL_SEED ^ (seed_ms as u32) ^ ((seed_ms >> 32) as u32);
        let mut rng = Rng32::new(seed);
        let track = ((seed_ms / 1_000) as usize) % RHINE_TRACK_COUNT;

        // Open frame 0 with the first party boat already gliding visibly into the Rhine toward the pier
        // while the first wave of excited partygoers waits on the wooden pier.
        let initial_ticks = 16u16;
        let ship_x = Self::approach_ship_x(initial_ticks);
        let guests = core::array::from_fn(|slot| DeckGuest::spawn(slot, 0, &mut rng));
        let pier_guests = core::array::from_fn(|slot| PierGuest::spawn_waiting(slot, 0, &mut rng));
        let boarded_deck =
            core::array::from_fn(|slot| DeckGuest::from_pier_guest(pier_guests[slot], slot));
        let funnel_origin = Self::funnel_origin_for(ship_x);
        let funnel_puffs = core::array::from_fn(|idx| {
            RisingPuff::spawn_staggered(
                funnel_origin.0,
                funnel_origin.1,
                FUNNEL_PUFF_PROFILE,
                (idx as u16) * 5,
                &mut rng,
            )
        });
        let confetti = core::array::from_fn(|_| DeckConfetti::spawn(SHIP_DOCKED_X, &mut rng, true));

        let mut audio = RhineAudioSynth::with_track(track);
        audio.set_party_mix(160, StereoPan::from_virtual_x(ship_x + SHIP_WIDTH / 2));

        Self {
            frame: 0,
            rng,
            ship_phase: ShipPhase::Approaching {
                ticks: initial_ticks,
            },
            cruise: 0,
            pier_wave: 0,
            ship_x,
            gangway_open: 0,
            hull_accent_idx: (seed & 3) as u8,
            guests,
            pier_guests,
            boarded_deck,
            boarded_count: 0,
            funnel_puffs,
            confetti,
            audio,
        }
    }

    #[must_use]
    pub(super) const fn day_tick(&self) -> u32 {
        self.frame % DAY_CYCLE_FRAMES
    }

    /// Current coarse phase of the continuous Day -> Sunset -> Night -> Dawn cycle.
    #[cfg(test)]
    #[must_use]
    pub(super) const fn time_of_day(&self) -> TimeOfDay {
        match self.day_tick() {
            0..=119 => TimeOfDay::Day,
            120..=199 => TimeOfDay::Sunset,
            200..=319 => TimeOfDay::Night,
            _ => TimeOfDay::Dawn,
        }
    }

    /// Smooth darkness factor in `0..=256` (`0` = bright midday, `256` = full starry night).
    #[must_use]
    pub(super) const fn night_factor(&self) -> u16 {
        let t = self.day_tick();
        if t < 120 {
            0
        } else if t < 200 {
            (((t - 120) * 256) / 80) as u16
        } else if t < 320 {
            256
        } else {
            (((400 - t) * 256) / 80) as u16
        }
    }

    /// Smooth warm sunset/dawn twilight glow factor in `0..=256` (peaks at sunset & dawn).
    #[must_use]
    pub(super) const fn twilight_factor(&self) -> u16 {
        let t = self.day_tick();
        if matches!(t, 120..200) {
            let local = t - 120;
            let tri = if local <= 40 { local } else { 80 - local };
            ((tri * 256) / 40) as u16
        } else if t >= 320 {
            let local = t - 320;
            let tri = if local <= 40 { local } else { 80 - local };
            ((tri * 256) / 40) as u16
        } else {
            0
        }
    }

    /// Returns `true` when pier lanterns, distant town windows, and ship spotlights illuminate.
    #[must_use]
    pub(super) const fn lights_on(&self) -> bool {
        self.night_factor() >= 96
    }

    #[must_use]
    pub(super) const fn ship_phase(&self) -> ShipPhase {
        self.ship_phase
    }

    #[must_use]
    pub(super) const fn ship_x(&self) -> i32 {
        self.ship_x
    }

    #[must_use]
    pub(super) const fn gangway_open(&self) -> u8 {
        self.gangway_open
    }

    #[must_use]
    pub(super) const fn hull_accent_idx(&self) -> u8 {
        self.hull_accent_idx
    }

    #[must_use]
    pub(super) const fn is_ship_visible(&self) -> bool {
        !matches!(self.ship_phase, ShipPhase::Away { .. })
    }

    #[must_use]
    pub(super) const fn is_ship_docked(&self) -> bool {
        matches!(self.ship_phase, ShipPhase::Docked { .. })
    }

    #[must_use]
    pub(super) const fn guests(&self) -> &[DeckGuest; MAX_DECK_GUESTS] {
        &self.guests
    }

    #[must_use]
    pub(super) const fn pier_guests(&self) -> &[PierGuest; MAX_PIER_GUESTS] {
        &self.pier_guests
    }

    #[must_use]
    pub(super) fn boarded_deck_guests(&self) -> &[DeckGuest] {
        &self.boarded_deck[..(self.boarded_count as usize).min(MAX_PIER_GUESTS)]
    }

    #[cfg(test)]
    #[must_use]
    pub(super) const fn boarded_count(&self) -> u8 {
        self.boarded_count
    }

    #[must_use]
    pub(super) const fn funnel_puffs(&self) -> &[RisingPuff; MAX_FUNNEL_PUFFS] {
        &self.funnel_puffs
    }

    #[must_use]
    pub(super) const fn confetti(&self) -> &[DeckConfetti; MAX_CONFETTI] {
        &self.confetti
    }

    const fn funnel_origin_for(ship_x: i32) -> (i32, i32) {
        (ship_x + 42, 82)
    }

    /// Smooth quadratic ease-out from `SHIP_START_X` to `SHIP_DOCKED_X`.
    const fn approach_ship_x(ticks: u16) -> i32 {
        let t = if ticks >= SHIP_APPROACH_TICKS {
            SHIP_APPROACH_TICKS as i32
        } else {
            ticks as i32
        };
        let dur = SHIP_APPROACH_TICKS as i32;
        let rem = dur - t;
        let span = SHIP_DOCKED_X - SHIP_START_X;
        SHIP_DOCKED_X - (span * rem * rem) / (dur * dur)
    }

    /// Smooth quadratic ease-in from `SHIP_DOCKED_X` to `SHIP_EXIT_X`.
    const fn depart_ship_x(ticks: u16) -> i32 {
        let t = if ticks >= SHIP_DEPART_TICKS {
            SHIP_DEPART_TICKS as i32
        } else {
            ticks as i32
        };
        let dur = SHIP_DEPART_TICKS as i32;
        let span = SHIP_EXIT_X - SHIP_DOCKED_X;
        SHIP_DOCKED_X + (span * t * t) / (dur * dur)
    }

    fn spawn_next_cruise(&mut self) {
        self.cruise = self.cruise.wrapping_add(1);
        self.hull_accent_idx = (self.hull_accent_idx + 1) % 4;
        self.boarded_count = 0;
        for slot in 0..MAX_DECK_GUESTS {
            self.guests[slot] = DeckGuest::spawn(slot, self.cruise, &mut self.rng);
        }
    }

    fn spawn_next_pier_wave(&mut self) {
        self.pier_wave = self.pier_wave.wrapping_add(1);
        for slot in 0..MAX_PIER_GUESTS {
            self.pier_guests[slot] = PierGuest::spawn_arriving(slot, self.pier_wave, &mut self.rng);
        }
    }
}

impl ScreensaverScene for RhineScene {
    fn frame(&self) -> u32 {
        self.frame
    }

    fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);

        let gangway_ready =
            matches!(self.ship_phase, ShipPhase::Docked { .. }) && self.gangway_open >= 5;
        for guest in &mut self.pier_guests {
            if guest.step(gangway_ready) {
                let slot = self.boarded_count as usize;
                if slot < MAX_PIER_GUESTS {
                    self.boarded_deck[slot] = DeckGuest::from_pier_guest(*guest, slot);
                    self.boarded_count += 1;
                }
            }
        }

        match self.ship_phase {
            ShipPhase::Approaching { ticks } => {
                let next = ticks + 1;
                self.ship_x = Self::approach_ship_x(next);
                self.gangway_open = 0;
                let center_x = self.ship_x + SHIP_WIDTH / 2;
                let energy =
                    90u8.saturating_add(((next as u32 * 165) / SHIP_APPROACH_TICKS as u32) as u8);
                self.audio
                    .set_party_mix(energy, StereoPan::from_virtual_x(center_x));

                if next == 20 {
                    self.audio.trigger_fx(
                        RhineFxKind::ShipHornArrive,
                        StereoPan::from_virtual_x(center_x),
                    );
                }

                if next >= SHIP_APPROACH_TICKS {
                    self.ship_x = SHIP_DOCKED_X;
                    self.ship_phase = ShipPhase::Docked {
                        ticks_left: SHIP_DOCKED_TICKS,
                    };
                    self.audio.trigger_fx(
                        RhineFxKind::DockBell,
                        StereoPan::from_virtual_x(SHIP_DOCKED_X + SHIP_WIDTH / 2),
                    );
                    for (idx, guest) in self.pier_guests.iter_mut().enumerate() {
                        guest.begin_boarding((idx as u16) * 5);
                    }
                } else {
                    self.ship_phase = ShipPhase::Approaching { ticks: next };
                }
            }
            ShipPhase::Docked { ticks_left } => {
                self.ship_x = SHIP_DOCKED_X;
                let still_boarding = self
                    .pier_guests
                    .iter()
                    .any(|g| g.mode() != PierGuestMode::Boarded);
                if ticks_left > 12 || still_boarding {
                    if self.gangway_open < GANGWAY_MAX_OPEN {
                        self.gangway_open += 1;
                    }
                } else if self.gangway_open > 0 {
                    self.gangway_open -= 1;
                }
                self.audio.set_party_mix(
                    255,
                    StereoPan::from_virtual_x(SHIP_DOCKED_X + SHIP_WIDTH / 2),
                );

                if ticks_left <= 1 && !still_boarding {
                    self.gangway_open = 0;
                    self.ship_phase = ShipPhase::Departing { ticks: 0 };
                    self.audio.trigger_fx(
                        RhineFxKind::ShipHornDepart,
                        StereoPan::from_virtual_x(SHIP_DOCKED_X + SHIP_WIDTH / 2),
                    );
                } else {
                    self.ship_phase = ShipPhase::Docked {
                        ticks_left: ticks_left.saturating_sub(1).max(1),
                    };
                }
            }
            ShipPhase::Departing { ticks } => {
                let next = ticks + 1;
                self.ship_x = Self::depart_ship_x(next);
                self.gangway_open = 0;
                let center_x = (self.ship_x + SHIP_WIDTH / 2).clamp(0, VIRTUAL_WIDTH as i32);
                let rem_frac = ((SHIP_DEPART_TICKS.saturating_sub(next) as u32) * 230)
                    / SHIP_DEPART_TICKS as u32;
                self.audio
                    .set_party_mix(rem_frac as u8, StereoPan::from_virtual_x(center_x));

                // As soon as the ship pulls away from the pier, fresh partygoers walk onto the pier
                // to wait for the next party boat!
                if next == 16 {
                    self.spawn_next_pier_wave();
                }

                if next >= SHIP_DEPART_TICKS {
                    self.ship_x = SHIP_EXIT_X;
                    self.boarded_count = 0;
                    self.ship_phase = ShipPhase::Away {
                        ticks_left: SHIP_AWAY_TICKS,
                    };
                } else {
                    self.ship_phase = ShipPhase::Departing { ticks: next };
                }
            }
            ShipPhase::Away { ticks_left } => {
                self.ship_x = SHIP_START_X;
                self.gangway_open = 0;
                self.audio.set_party_mix(0, StereoPan::clamped(128));
                if ticks_left <= 1 {
                    self.spawn_next_cruise();
                    self.ship_phase = ShipPhase::Approaching { ticks: 0 };
                } else {
                    self.ship_phase = ShipPhase::Away {
                        ticks_left: ticks_left - 1,
                    };
                }
            }
        }

        // Advance funnel smoke puffs when the ship is on the river.
        if self.is_ship_visible() {
            let (fx, fy) = Self::funnel_origin_for(self.ship_x);
            for puff in &mut self.funnel_puffs {
                puff.step(fx, fy, FUNNEL_PUFF_PROFILE, &mut self.rng);
            }
        }

        // Advance festive deck confetti whenever the party boat is visible.
        if self.is_ship_visible() {
            for mote in &mut self.confetti {
                mote.step(self.ship_x, self.frame, &mut self.rng);
            }
        }
    }

    fn mix_audio(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        RhineStage::new(self).draw(canvas);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rhine_scene_cycles_day_sunset_night_dawn_and_docks_multiple_party_ships() {
        let mut scene = RhineScene::seeded(9_876);
        assert_eq!(scene.time_of_day(), TimeOfDay::Day);
        assert!(matches!(scene.ship_phase(), ShipPhase::Approaching { .. }));
        assert!(
            scene
                .pier_guests()
                .iter()
                .all(|g| g.mode() == PierGuestMode::WaitingOnPier),
            "initial partygoers must already be waiting on the Rhine pier"
        );

        let mut saw_day = false;
        let mut saw_sunset = false;
        let mut saw_night = false;
        let mut saw_dawn = false;
        let mut saw_day_again = false;
        let mut saw_docked = false;
        let mut saw_gangway_full = false;
        let mut saw_boarding = false;
        let mut max_boarded = 0u8;
        let mut saw_departing = false;
        let mut saw_away = false;
        let mut saw_next_pier_wave_walking = false;
        let mut saw_next_pier_wave_waiting = false;
        let mut saw_second_cruise_docked = false;

        for _ in 0..480 {
            match scene.time_of_day() {
                TimeOfDay::Day => {
                    if saw_dawn {
                        saw_day_again = true;
                    } else {
                        saw_day = true;
                    }
                }
                TimeOfDay::Sunset => saw_sunset = true,
                TimeOfDay::Night => saw_night = true,
                TimeOfDay::Dawn => saw_dawn = true,
            }

            if scene.gangway_open() == GANGWAY_MAX_OPEN {
                saw_gangway_full = true;
            }
            max_boarded = max_boarded.max(scene.boarded_count());
            if scene
                .pier_guests()
                .iter()
                .any(|g| matches!(g.mode(), PierGuestMode::Boarding { .. }))
            {
                saw_boarding = true;
            }
            if scene.pier_wave >= 1 {
                if scene
                    .pier_guests()
                    .iter()
                    .any(|g| g.mode() == PierGuestMode::WalkingToPier)
                {
                    saw_next_pier_wave_walking = true;
                }
                if scene
                    .pier_guests()
                    .iter()
                    .all(|g| g.mode() == PierGuestMode::WaitingOnPier)
                {
                    saw_next_pier_wave_waiting = true;
                }
            }
            match scene.ship_phase() {
                ShipPhase::Docked { .. } => {
                    saw_docked = true;
                    if scene.cruise >= 1 {
                        saw_second_cruise_docked = true;
                    }
                }
                ShipPhase::Departing { .. } => saw_departing = true,
                ShipPhase::Away { .. } => saw_away = true,
                ShipPhase::Approaching { .. } => {}
            }

            scene.step();
        }

        assert!(saw_day, "must start in daytime");
        assert!(saw_sunset, "must transition through sunset");
        assert!(saw_night, "must transition into starry night");
        assert!(saw_dawn, "must transition through dawn");
        assert!(saw_day_again, "must return to bright day after night");
        assert!(saw_docked, "party ship must dock at the Rhine pier");
        assert!(
            saw_gangway_full,
            "gangway must lower onto the pier when docked"
        );
        assert!(
            saw_boarding,
            "waiting pier guests must walk celebrating up the gangway onto the ship"
        );
        assert_eq!(
            max_boarded, MAX_PIER_GUESTS as u8,
            "all waiting pier guests must board onto the docked party ship"
        );
        assert!(saw_departing, "party ship must depart downstream");
        assert!(saw_away, "river must briefly clear between ships");
        assert!(
            saw_next_pier_wave_walking,
            "new partygoers must walk onto the pier after the ship departs"
        );
        assert!(
            saw_next_pier_wave_waiting,
            "new partygoers must gather and wait on the pier for the next ship"
        );
        assert!(
            saw_second_cruise_docked,
            "a second party ship must arrive and dock again"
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
            "Rhine party-boat & river audio must be audible (peak={peak})"
        );
    }
}
