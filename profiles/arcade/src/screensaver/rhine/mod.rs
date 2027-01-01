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

/// Fixed number of dancing partygoers on the ship's open sun deck (zero-heap).
pub(super) const MAX_DECK_GUESTS: usize = 6;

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

/// Duration the party boat stays moored at the pier for the deck celebration (`5.8 s`).
const SHIP_DOCKED_TICKS: u16 = 116;

/// Duration of smooth ship departure acceleration (`2.8 s`).
const SHIP_DEPART_TICKS: u16 = 56;

/// Brief calm river pause between consecutive party ships (`1.6 s`).
const SHIP_AWAY_TICKS: u16 = 32;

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
    ship_x: i32,
    gangway_open: u8,
    hull_accent_idx: u8,
    guests: [DeckGuest; MAX_DECK_GUESTS],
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

        // Open frame 0 with the first party boat already gliding visibly into the Rhine toward the pier.
        let initial_ticks = 16u16;
        let ship_x = Self::approach_ship_x(initial_ticks);
        let guests = core::array::from_fn(|slot| DeckGuest::spawn(slot, 0, &mut rng));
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
            ship_x,
            gangway_open: 0,
            hull_accent_idx: (seed & 3) as u8,
            guests,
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
        for slot in 0..MAX_DECK_GUESTS {
            self.guests[slot] = DeckGuest::spawn(slot, self.cruise, &mut self.rng);
        }
    }
}

impl ScreensaverScene for RhineScene {
    fn frame(&self) -> u32 {
        self.frame
    }

    fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);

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
                } else {
                    self.ship_phase = ShipPhase::Approaching { ticks: next };
                }
            }
            ShipPhase::Docked { ticks_left } => {
                self.ship_x = SHIP_DOCKED_X;
                if ticks_left > 12 {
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

                if ticks_left <= 1 {
                    self.gangway_open = 0;
                    self.ship_phase = ShipPhase::Departing { ticks: 0 };
                    self.audio.trigger_fx(
                        RhineFxKind::ShipHornDepart,
                        StereoPan::from_virtual_x(SHIP_DOCKED_X + SHIP_WIDTH / 2),
                    );
                } else {
                    self.ship_phase = ShipPhase::Docked {
                        ticks_left: ticks_left - 1,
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

                if next >= SHIP_DEPART_TICKS {
                    self.ship_x = SHIP_EXIT_X;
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

        let mut saw_day = false;
        let mut saw_sunset = false;
        let mut saw_night = false;
        let mut saw_dawn = false;
        let mut saw_day_again = false;
        let mut saw_docked = false;
        let mut saw_gangway_full = false;
        let mut saw_departing = false;
        let mut saw_away = false;
        let mut saw_second_cruise_docked = false;

        for _ in 0..460 {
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
        assert!(saw_departing, "party ship must depart downstream");
        assert!(saw_away, "river must briefly clear between ships");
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
