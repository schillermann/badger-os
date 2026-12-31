//! Pure integer 48 kHz stereo retro racing synthesizer (`#![no_std]`, zero-float, zero-heap)
//! implementing [`badger_abi::AudioSource`] for Badger Kart.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use crate::track::TrackId;

/// Sound mute toggle state (zero naked booleans).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    On,
    Muted,
}

impl SoundToggle {
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::On => Self::Muted,
            Self::Muted => Self::On,
        }
    }

    #[must_use]
    pub const fn is_on(self) -> bool {
        matches!(self, Self::On)
    }
}

/// Discrete racing sound effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KartSfx {
    CountdownBeep,
    CountdownGo,
    Hop,
    Boost,
    Bump,
    ItemPickup,
    ItemFire,
    Spinout,
    StarPower,
    Lightning,
    FeatherJump,
    GhostSteal,
    LapFanfare,
    FinishFanfare,
}

/// Silence marker in note patterns (triggers smooth release).
const R: u8 = 0;
/// Sustain/tie marker in note patterns (holds previous pitch without re-attack).
const T: u8 = 1;

/// Lowest MIDI note represented in [`MIDI_HZ`] (`C2 = 36`).
const MIDI_BASE: u8 = 36;

// Readable MIDI note constants (C2..C6) for musical phrase tables.
const C2: u8 = 36;
const D2: u8 = 38;
const E2: u8 = 40;
const F2: u8 = 41;
const G2: u8 = 43;
const GS2: u8 = 44;
const A2: u8 = 45;
const BB2: u8 = 46;
const B2: u8 = 47;

const C3: u8 = 48;
const D3: u8 = 50;
const E3: u8 = 52;
const F3: u8 = 53;
const G3: u8 = 55;
const GS3: u8 = 56;
const A3: u8 = 57;
const BB3: u8 = 58;
const B3: u8 = 59;

const C4: u8 = 60;
const CS4: u8 = 61;
const D4: u8 = 62;
const E4: u8 = 64;
const F4: u8 = 65;
const G4: u8 = 67;
const GS4: u8 = 68;
const A4: u8 = 69;
const BB4: u8 = 70;
const B4: u8 = 71;

const C5: u8 = 72;
const D5: u8 = 74;
const E5: u8 = 76;
const F5: u8 = 77;
const G5: u8 = 79;
const A5: u8 = 81;
const BB5: u8 = 82;
const B5: u8 = 83;
const C6: u8 = 84;

/// Equal-temperament frequency table in Hz for MIDI notes `36..=84` (`C2..=C6`).
const MIDI_HZ: [u16; 49] = [
    65, 69, 73, 78, 82, 87, 92, 98, 104, 110, 117, 123, // C2..B2
    131, 139, 147, 156, 165, 175, 185, 196, 208, 220, 233, 247, // C3..B3
    262, 277, 294, 311, 330, 349, 370, 392, 415, 440, 466, 494, // C4..B4
    523, 554, 587, 622, 659, 698, 740, 784, 831, 880, 932, 988,  // C5..B5
    1047, // C6
];

#[inline]
const fn midi_to_hz(note: u8) -> u16 {
    if note < MIDI_BASE {
        return 0;
    }
    let idx = (note - MIDI_BASE) as usize;
    if idx < MIDI_HZ.len() {
        MIDI_HZ[idx]
    } else {
        0
    }
}

/// Number of eighth-note steps per musical phrase (2 bars of 4/4).
const PHRASE_STEPS: usize = 16;
/// Number of distinct phrases per circuit theme.
const PHRASES_PER_TRACK: usize = 6;
/// Number of phrases in a full song cycle (`12 × 16 = 192` steps ≈ 40–44 s before repeating).
const SONG_ORDER_LEN: usize = 12;

/// Standard 12-phrase song form:
/// Verse (`0, 1`), Verse reprise (`0, 1` -> `2, 3` Chorus), Bridge (`4, 5`),
/// Return (`0, 1`), Final Chorus & Turnaround (`2, 5`).
const SONG_ORDER: [usize; SONG_ORDER_LEN] = [0, 1, 0, 2, 3, 2, 4, 5, 0, 1, 3, 5];

/// One 2-bar (16 eighth-note) 3-voice chiptune phrase.
#[derive(Clone, Copy)]
struct Phrase {
    lead: [u8; PHRASE_STEPS],
    harmony: [u8; PHRASE_STEPS],
    bass: [u8; PHRASE_STEPS],
}

/// Complete multi-section soundtrack definition for one racing circuit.
#[derive(Clone, Copy)]
struct TrackSong {
    /// Samples per eighth-note step at 48 kHz.
    step_samples: u32,
    phrases: [Phrase; PHRASES_PER_TRACK],
}

impl TrackSong {
    /// Total duration of one full song cycle in samples before repeating.
    #[cfg(test)]
    const fn total_loop_samples(&self) -> u64 {
        (self.step_samples as u64) * (PHRASE_STEPS as u64) * (SONG_ORDER_LEN as u64)
    }
}

/// Circuit 1 — Badger Circuit (C major, ~138 BPM, ~41.7 s full loop).
/// Cheerful, melodic classic kart-racer theme.
const SONG_BADGER_CIRCUIT: TrackSong = TrackSong {
    step_samples: (AUDIO_SAMPLE_RATE_HZ * 60) / (138 * 2),
    phrases: [
        // 0: Verse A1 (C - G - Am - Em)
        Phrase {
            lead: [E5, T, G5, E5, D5, T, B4, R, C5, D5, E5, G5, E5, T, R, R],
            harmony: [C4, T, E4, T, B3, T, D4, T, A3, T, C4, T, G3, T, B3, T],
            bass: [C3, R, G2, R, G2, R, D3, R, A2, R, E2, R, E2, R, B2, R],
        },
        // 1: Verse A2 (F - C - Dm - G)
        Phrase {
            lead: [F5, T, A5, F5, E5, T, C5, R, D5, E5, F5, D5, G5, T, R, R],
            harmony: [A3, T, C4, T, G3, T, C4, T, F3, T, A3, T, B3, T, D4, T],
            bass: [F2, R, C3, R, C3, R, G2, R, D2, R, A2, R, G2, R, D3, R],
        },
        // 2: Chorus B1 (F - G - Em - Am)
        Phrase {
            lead: [A5, T, G5, F5, G5, T, D5, R, G5, T, F5, E5, E5, T, C5, R],
            harmony: [C4, T, F4, T, D4, T, G4, T, B3, T, E4, T, C4, T, E4, T],
            bass: [F2, F2, C3, R, G2, G2, D3, R, E2, E2, B2, R, A2, A2, E3, R],
        },
        // 3: Chorus B2 (Dm - G - C - G)
        Phrase {
            lead: [F5, E5, D5, C5, D5, T, G5, R, E5, T, C5, T, R, R, D5, R],
            harmony: [A3, T, D4, T, B3, T, D4, T, C4, T, E4, T, B3, T, D4, R],
            bass: [D2, R, A2, R, G2, R, D3, R, C3, R, G2, R, G2, A2, B2, R],
        },
        // 4: Bridge C1 (Am - Em - F - C)
        Phrase {
            lead: [A4, T, C5, E5, G5, T, E5, R, F5, T, E5, D5, E5, T, R, R],
            harmony: [C4, T, E4, T, B3, T, E4, T, A3, T, C4, T, G3, T, C4, T],
            bass: [A2, R, E3, R, E2, R, B2, R, F2, R, C3, R, C3, R, G2, R],
        },
        // 5: Turnaround C2 (Dm - Em - F - G7)
        Phrase {
            lead: [D5, T, F5, A5, G5, T, E5, R, F5, G5, A5, B5, G5, T, R, R],
            harmony: [A3, T, D4, T, B3, T, E4, T, C4, T, F4, T, D4, T, F4, R],
            bass: [D2, R, A2, R, E2, R, B2, R, F2, R, C3, R, G2, B2, D3, R],
        },
    ],
};

/// Circuit 2 — Dune Drift (D Dorian / D minor, ~134 BPM, ~43.0 s full loop).
/// Warm desert groove with syncopated bass.
const SONG_DUNE_DRIFT: TrackSong = TrackSong {
    step_samples: (AUDIO_SAMPLE_RATE_HZ * 60) / (134 * 2),
    phrases: [
        // 0: Verse A1 (Dm - C - Bb - A)
        Phrase {
            lead: [D5, T, F5, E5, C5, T, G4, R, BB4, C5, D5, C5, A4, T, R, R],
            harmony: [F3, T, A3, T, E3, T, G3, T, D3, T, F3, T, CS4, T, E4, R],
            bass: [D2, R, A2, D3, C2, R, G2, C3, BB2, R, F2, R, A2, R, E2, R],
        },
        // 1: Verse A2 (Dm - F - G - A)
        Phrase {
            lead: [D5, E5, F5, G5, A5, T, F5, R, G5, T, E5, D5, E5, T, R, R],
            harmony: [A3, T, D4, T, C4, T, F4, T, B3, T, D4, T, CS4, T, E4, R],
            bass: [D2, R, A2, R, F2, R, C3, R, G2, R, D3, R, A2, E2, A2, R],
        },
        // 2: Chorus B1 (F - C - Dm - Am)
        Phrase {
            lead: [A5, T, G5, F5, G5, T, E5, R, F5, E5, D5, C5, E5, T, R, R],
            harmony: [C4, T, F4, T, G3, T, C4, T, A3, T, D4, T, C4, T, E4, T],
            bass: [F2, F2, C3, R, C2, C2, G2, R, D2, D2, A2, R, A2, R, E2, R],
        },
        // 3: Chorus B2 (Bb - C - Dm - A)
        Phrase {
            lead: [F5, T, D5, BB4, E5, T, C5, R, D5, T, A4, T, R, R, C5, R],
            harmony: [D4, T, F4, T, C4, T, E4, T, A3, T, D4, T, CS4, T, E4, R],
            bass: [BB2, R, F2, R, C3, R, G2, R, D2, R, A2, R, A2, G2, E2, R],
        },
        // 4: Bridge C1 (Gm - Dm - C - Dm)
        Phrase {
            lead: [G4, BB4, D5, F5, E5, D5, A4, R, C5, D5, E5, G5, F5, T, R, R],
            harmony: [BB3, T, D4, T, A3, T, D4, T, G3, T, C4, T, A3, T, D4, T],
            bass: [G2, R, D3, R, D2, R, A2, R, C2, R, G2, R, D2, R, A2, R],
        },
        // 5: Turnaround C2 (Bb - C - G - A)
        Phrase {
            lead: [D5, F5, BB5, A5, G5, T, E5, R, D5, E5, F5, G5, A5, T, R, R],
            harmony: [D4, T, F4, T, C4, T, E4, T, B3, T, D4, T, CS4, T, E4, R],
            bass: [BB2, R, F2, R, C3, R, G2, R, G2, R, D3, R, A2, C3, E3, R],
        },
    ],
};

/// Circuit 3 — Frost Lake (F major, ~132 BPM, ~43.6 s full loop).
/// Crisp, airy alpine melody with crystalline leaps.
const SONG_FROST_LAKE: TrackSong = TrackSong {
    step_samples: (AUDIO_SAMPLE_RATE_HZ * 60) / (132 * 2),
    phrases: [
        // 0: Verse A1 (F - C - Dm - Am)
        Phrase {
            lead: [C5, T, F5, A5, G5, T, E5, R, F5, E5, D5, C5, E5, T, R, R],
            harmony: [A3, T, C4, T, G3, T, C4, T, A3, T, D4, T, C4, T, E4, R],
            bass: [F2, R, C3, R, C2, R, G2, R, D2, R, A2, R, A2, R, E2, R],
        },
        // 1: Verse A2 (Bb - F - Gm - C)
        Phrase {
            lead: [D5, T, F5, BB5, A5, T, F5, R, G5, A5, BB5, G5, C6, T, R, R],
            harmony: [D4, T, F4, T, C4, T, F4, T, BB3, T, D4, T, C4, T, E4, R],
            bass: [BB2, R, F2, R, F2, R, C3, R, G2, R, D3, R, C3, R, G2, R],
        },
        // 2: Chorus B1 (Bb - C - Am - Dm)
        Phrase {
            lead: [BB5, T, A5, G5, A5, T, G5, R, A5, T, G5, F5, F5, T, D5, R],
            harmony: [D4, T, F4, T, C4, T, E4, T, C4, T, E4, T, A3, T, D4, T],
            bass: [BB2, BB2, F2, R, C3, C3, G2, R, A2, A2, E2, R, D2, D2, A2, R],
        },
        // 3: Chorus B2 (Gm - C - F - C)
        Phrase {
            lead: [G5, F5, E5, D5, E5, T, G5, R, F5, T, C5, T, R, R, E5, R],
            harmony: [BB3, T, D4, T, C4, T, E4, T, A3, T, C4, T, G3, T, C4, R],
            bass: [G2, R, D3, R, C3, R, G2, R, F2, R, C3, R, C2, E2, G2, R],
        },
        // 4: Bridge C1 (Dm - Am - Bb - F)
        Phrase {
            lead: [A4, D5, F5, A5, G5, T, E5, R, F5, T, D5, BB4, C5, T, R, R],
            harmony: [A3, T, D4, T, C4, T, E4, T, D4, T, F4, T, A3, T, C4, T],
            bass: [D2, R, A2, R, A2, R, E2, R, BB2, R, F2, R, F2, R, C3, R],
        },
        // 5: Turnaround C2 (Gm - Am - Bb - C7)
        Phrase {
            lead: [G5, T, BB5, A5, A5, T, E5, R, F5, G5, A5, BB5, G5, T, R, R],
            harmony: [BB3, T, D4, T, C4, T, E4, T, D4, T, F4, T, C4, T, E4, R],
            bass: [G2, R, D3, R, A2, R, E2, R, BB2, R, F2, R, C3, E2, G2, R],
        },
    ],
};

/// Circuit 4 — Starlight Raceway (A minor, ~144 BPM, ~40.0 s full loop).
/// Energetic cosmic speedway theme.
const SONG_STARLIGHT: TrackSong = TrackSong {
    step_samples: (AUDIO_SAMPLE_RATE_HZ * 60) / (144 * 2),
    phrases: [
        // 0: Verse A1 (Am - F - C - G)
        Phrase {
            lead: [E5, T, A5, G5, F5, T, C5, R, E5, F5, G5, E5, D5, T, R, R],
            harmony: [C4, T, E4, T, A3, T, C4, T, G3, T, C4, T, B3, T, D4, R],
            bass: [A2, R, E2, A2, F2, R, C3, R, C3, R, G2, R, G2, R, D3, R],
        },
        // 1: Verse A2 (Am - F - Dm - E)
        Phrase {
            lead: [C5, D5, E5, A5, A5, T, F5, R, F5, E5, D5, C5, B4, T, R, R],
            harmony: [C4, T, E4, T, A3, T, C4, T, A3, T, D4, T, GS4, T, B4, R],
            bass: [A2, R, E2, R, F2, R, C3, R, D2, R, A2, R, E2, GS2, B2, R],
        },
        // 2: Chorus B1 (F - G - Em - Am)
        Phrase {
            lead: [A5, T, G5, F5, G5, T, B5, R, G5, T, F5, E5, E5, T, C5, R],
            harmony: [C4, T, F4, T, D4, T, G4, T, B3, T, E4, T, C4, T, E4, T],
            bass: [F2, F2, C3, R, G2, G2, D3, R, E2, E2, B2, R, A2, A2, E3, R],
        },
        // 3: Chorus B2 (F - G - Am - E)
        Phrase {
            lead: [F5, E5, D5, C5, D5, T, G5, R, A5, T, E5, T, R, R, D5, R],
            harmony: [A3, T, C4, T, B3, T, D4, T, C4, T, E4, T, GS3, T, B3, R],
            bass: [F2, R, C3, R, G2, R, D3, R, A2, R, E3, R, E2, GS2, B2, R],
        },
        // 4: Bridge C1 (Dm - Am - F - C)
        Phrase {
            lead: [D5, F5, A5, G5, E5, T, C5, R, F5, T, A5, G5, E5, T, R, R],
            harmony: [A3, T, D4, T, C4, T, E4, T, A3, T, C4, T, G3, T, C4, T],
            bass: [D2, R, A2, R, A2, R, E2, R, F2, R, C3, R, C3, R, G2, R],
        },
        // 5: Turnaround C2 (Dm - Em - F - G)
        Phrase {
            lead: [F5, T, A5, G5, G5, T, E5, R, A5, G5, F5, E5, D5, T, R, R],
            harmony: [A3, T, D4, T, B3, T, E4, T, C4, T, F4, T, B3, T, D4, R],
            bass: [D2, R, A2, R, E2, R, B2, R, F2, R, C3, R, G2, B2, D3, R],
        },
    ],
};

const fn song_for_track(track: TrackId) -> &'static TrackSong {
    match track {
        TrackId::BadgerCircuit => &SONG_BADGER_CIRCUIT,
        TrackId::DuneDrift => &SONG_DUNE_DRIFT,
        TrackId::FrostLake => &SONG_FROST_LAKE,
        TrackId::StarlightRaceway => &SONG_STARLIGHT,
    }
}

/// Zero-DC-offset triangle wave in `[-amp, +amp]`.
#[inline]
const fn triangle_wave(phase: u32, amp: i32) -> i32 {
    let p = (phase >> 16) as i32;
    let tri = if p < 32_768 { p - 16_384 } else { 49_152 - p };
    (tri * amp) >> 14
}

/// Zero-DC-offset 25% pulse wave (bright retro lead without harsh 50% square buzz).
#[inline]
const fn pulse25_wave(phase: u32, amp: i32) -> i32 {
    if (phase >> 30) == 0 {
        (amp * 3) / 2
    } else {
        -amp / 2
    }
}

/// Single-channel melodic voice with click-free attack, decay, sustain, and release.
#[derive(Clone, Copy, Debug)]
struct MelodicChannel {
    phase: u32,
    hz: u16,
    /// Q10 envelope gain (`0..=1024`).
    env: i32,
    /// Sustain floor in Q10 (`0..=1024`).
    sustain: i32,
    /// Samples elapsed since last note attack.
    age: u32,
    /// Whether the current note is actively held (not resting/releasing).
    gate: bool,
    /// Whether the upcoming step is a `T` (tie) so articulation release is skipped.
    tied_next: bool,
}

impl MelodicChannel {
    const fn new(sustain: i32) -> Self {
        Self {
            phase: 0,
            hz: 0,
            env: 0,
            sustain,
            age: 0,
            gate: false,
            tied_next: false,
        }
    }

    fn reset(&mut self) {
        self.phase = 0;
        self.hz = 0;
        self.env = 0;
        self.age = 0;
        self.gate = false;
        self.tied_next = false;
    }

    fn trigger_step(&mut self, note: u8, next_note: u8) {
        self.tied_next = next_note == T;
        match note {
            R => {
                self.gate = false;
            }
            T => {
                // Keep sustaining current pitch & envelope without re-attacking.
            }
            midi => {
                let hz = midi_to_hz(midi);
                if hz > 0 {
                    self.hz = hz;
                    self.age = 0;
                    self.gate = true;
                } else {
                    self.gate = false;
                }
            }
        }
    }

    /// Advances phase and envelope by one sample; returns scaled amplitude in `0..=peak_amp`.
    #[inline]
    fn step_envelope(&mut self, step_samples: u32, release_start: u32) -> (u32, i32) {
        let releasing = !self.gate || (!self.tied_next && step_samples >= release_start);
        if releasing {
            if self.env > 0 {
                // ~12 ms smooth exponential release (zero click).
                let drop = (self.env >> 7).max(1);
                self.env = (self.env - drop).max(0);
            }
        } else if self.age < 144 {
            // Soft ~3 ms attack ramp to peak (1024).
            self.env = (self.env + 8).min(1024);
        } else if (self.age & 15) == 0 && self.env > self.sustain {
            // Gentle natural pluck decay toward sustain level.
            let drop = ((self.env - self.sustain) >> 6).max(1);
            self.env = (self.env - drop).max(self.sustain);
        }
        self.age = self.age.saturating_add(1);

        if self.env == 0 || self.hz == 0 {
            return (self.phase, 0);
        }
        let inc = ((u64::from(self.hz)) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ);
        self.phase = self.phase.wrapping_add(inc as u32);
        (self.phase, self.env)
    }
}

#[derive(Clone, Copy, Debug)]
struct EngineVoice {
    hz: u32,
    phase: u32,
    active: bool,
    drifting: bool,
    lfsr: u16,
}

impl EngineVoice {
    const fn new() -> Self {
        Self {
            hz: 70,
            phase: 0,
            active: false,
            drifting: false,
            lfsr: 0xACE1,
        }
    }

    fn update(&mut self, speed_q8: i32, drifting: bool, active: bool) {
        self.active = active;
        self.drifting = drifting;
        let abs_spd = speed_q8.unsigned_abs().min(1200);
        self.hz = 62 + (abs_spd * 138) / 1200;
    }

    fn next_sample(&mut self) -> i32 {
        if !self.active {
            return 0;
        }
        let inc = ((self.hz as u64) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ);
        self.phase = self.phase.wrapping_add(inc as u32);
        let mut out = if (self.phase >> 29) < 2 { 1_250 } else { -950 };
        if self.drifting {
            let bit = (self.lfsr ^ (self.lfsr >> 2) ^ (self.lfsr >> 3)) & 1;
            self.lfsr = (self.lfsr >> 1) | (bit << 15);
            out += if (self.lfsr & 1) == 0 { 700 } else { -700 };
        }
        out
    }
}

/// 3-voice multi-section chiptune sequencer playing a ~40–44 s track-specific song.
#[derive(Clone, Copy, Debug)]
struct MusicVoice {
    track: TrackId,
    lead: MelodicChannel,
    harmony: MelodicChannel,
    bass: MelodicChannel,
    order_idx: usize,
    step_idx: usize,
    step_samples: u32,
    primed: bool,
    active: bool,
}

impl MusicVoice {
    const fn new() -> Self {
        Self {
            track: TrackId::BadgerCircuit,
            lead: MelodicChannel::new(420),
            harmony: MelodicChannel::new(560),
            bass: MelodicChannel::new(520),
            order_idx: 0,
            step_idx: 0,
            step_samples: 0,
            primed: false,
            active: false,
        }
    }

    fn set_track(&mut self, track: TrackId) {
        self.track = track;
        self.order_idx = 0;
        self.step_idx = 0;
        self.step_samples = 0;
        self.primed = false;
        self.lead.reset();
        self.harmony.reset();
        self.bass.reset();
    }

    fn trigger_current_step(&mut self) {
        let song = song_for_track(self.track);
        let cur_phrase = &song.phrases[SONG_ORDER[self.order_idx]];
        let (next_order, next_step) = if self.step_idx + 1 < PHRASE_STEPS {
            (self.order_idx, self.step_idx + 1)
        } else {
            ((self.order_idx + 1) % SONG_ORDER_LEN, 0)
        };
        let next_phrase = &song.phrases[SONG_ORDER[next_order]];

        self.lead
            .trigger_step(cur_phrase.lead[self.step_idx], next_phrase.lead[next_step]);
        self.harmony.trigger_step(
            cur_phrase.harmony[self.step_idx],
            next_phrase.harmony[next_step],
        );
        self.bass
            .trigger_step(cur_phrase.bass[self.step_idx], next_phrase.bass[next_step]);
    }

    fn next_stereo_sample(&mut self) -> [i32; 2] {
        if !self.active {
            return [0, 0];
        }
        let step_len = song_for_track(self.track).step_samples;
        if !self.primed {
            self.primed = true;
            self.trigger_current_step();
        } else {
            self.step_samples += 1;
            if self.step_samples >= step_len {
                self.step_samples = 0;
                self.step_idx += 1;
                if self.step_idx >= PHRASE_STEPS {
                    self.step_idx = 0;
                    self.order_idx = (self.order_idx + 1) % SONG_ORDER_LEN;
                }
                self.trigger_current_step();
            }
        }

        // Start gentle articulation release in the last ~14% of non-tied steps.
        let release_start = step_len - (step_len / 7);

        let (l_phase, l_env) = self.lead.step_envelope(self.step_samples, release_start);
        let lead_s = if l_env > 0 {
            pulse25_wave(l_phase, (1_050 * l_env) >> 10)
        } else {
            0
        };

        let (h_phase, h_env) = self.harmony.step_envelope(self.step_samples, release_start);
        let harm_s = if h_env > 0 {
            triangle_wave(h_phase, (680 * h_env) >> 10)
        } else {
            0
        };

        let (b_phase, b_env) = self.bass.step_envelope(self.step_samples, release_start);
        let bass_s = if b_env > 0 {
            triangle_wave(b_phase, (1_050 * b_env) >> 10)
        } else {
            0
        };

        // Subtle stereo spread: lead slightly left, harmony slightly right, bass centered.
        let left = lead_s + ((harm_s * 3) >> 2) + bass_s;
        let right = ((lead_s * 3) >> 2) + harm_s + bass_s;
        [left, right]
    }
}

#[derive(Clone, Copy, Debug)]
struct SfxVoice {
    phase: u32,
    hz: u32,
    sweep: i32,
    samples_left: u32,
}

impl SfxVoice {
    const fn new() -> Self {
        Self {
            phase: 0,
            hz: 0,
            sweep: 0,
            samples_left: 0,
        }
    }

    fn trigger(&mut self, hz: u32, sweep: i32, samples: u32) {
        self.hz = hz;
        self.sweep = sweep;
        self.samples_left = samples;
    }

    fn next_sample(&mut self) -> i32 {
        if self.samples_left == 0 {
            return 0;
        }
        self.samples_left -= 1;
        if (self.samples_left & 63) == 0 {
            self.hz = (self.hz as i32 + self.sweep).clamp(110, 2_400) as u32;
        }
        let inc = ((self.hz as u64) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ);
        self.phase = self.phase.wrapping_add(inc as u32);
        if (self.phase >> 31) == 0 {
            2_900
        } else {
            -2_900
        }
    }
}

/// Zero-heap 48 kHz racing synthesizer composed of engine, 3-voice BGM, and SFX channels.
#[derive(Clone, Copy, Debug)]
pub struct BadgerKartSynth {
    toggle: SoundToggle,
    engine: EngineVoice,
    music: MusicVoice,
    sfx: SfxVoice,
}

impl Default for BadgerKartSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl BadgerKartSynth {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::On,
            engine: EngineVoice::new(),
            music: MusicVoice::new(),
            sfx: SfxVoice::new(),
        }
    }

    #[must_use]
    pub const fn toggle_state(&self) -> SoundToggle {
        self.toggle
    }

    pub fn toggle_mute(&mut self) {
        self.toggle = self.toggle.toggled();
    }

    /// Selects the circuit theme and resets the song sequencer to bar 1.
    pub fn set_track(&mut self, track: TrackId) {
        self.music.set_track(track);
    }

    /// Updates continuous engine pitch and racing BGM state.
    pub fn update_engine(&mut self, speed_q8: i32, drifting: bool, racing: bool) {
        self.engine.update(speed_q8, drifting, racing);
        self.music.active = racing;
    }

    /// Triggers a one-shot racing SFX.
    pub fn play(&mut self, sfx: KartSfx) {
        let sr = AUDIO_SAMPLE_RATE_HZ;
        match sfx {
            KartSfx::CountdownBeep => self.sfx.trigger(440, 0, sr / 7),
            KartSfx::CountdownGo => self.sfx.trigger(880, 1, sr / 3),
            KartSfx::Hop => self.sfx.trigger(280, 3, sr / 14),
            KartSfx::Boost => self.sfx.trigger(320, 4, sr / 4),
            KartSfx::Bump => self.sfx.trigger(150, -6, sr / 18),
            KartSfx::ItemPickup => self.sfx.trigger(660, 5, sr / 8),
            KartSfx::ItemFire => self.sfx.trigger(520, -4, sr / 9),
            KartSfx::Spinout => self.sfx.trigger(480, -3, sr / 3),
            KartSfx::StarPower => self.sfx.trigger(523, 7, sr / 3),
            KartSfx::Lightning => self.sfx.trigger(1_320, -14, sr / 2),
            KartSfx::FeatherJump => self.sfx.trigger(360, 9, sr / 7),
            KartSfx::GhostSteal => self.sfx.trigger(740, -5, sr / 4),
            KartSfx::LapFanfare => self.sfx.trigger(587, 3, sr / 3),
            KartSfx::FinishFanfare => self.sfx.trigger(784, 2, sr / 2),
        }
    }
}

impl AudioSource for BadgerKartSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if !self.toggle.is_on() {
            out.fill([0, 0]);
            return;
        }
        for frame in out.iter_mut() {
            let mono = self.engine.next_sample() + self.sfx.next_sample();
            let [bgm_l, bgm_r] = self.music.next_stereo_sample();
            let left = (mono + bgm_l).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            let right = (mono + bgm_r).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            *frame = [left, right];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_track_song_loops_after_at_least_38_seconds() {
        let min_samples = u64::from(AUDIO_SAMPLE_RATE_HZ) * 38;
        for track in TrackId::ALL {
            let song = song_for_track(track);
            assert!(
                song.total_loop_samples() >= min_samples,
                "track {:?} BGM loop too short: {} samples",
                track,
                song.total_loop_samples()
            );
        }
    }

    #[test]
    fn music_does_not_repeat_within_first_ten_seconds() {
        let mut music = MusicVoice::new();
        music.active = true;
        music.set_track(TrackId::BadgerCircuit);

        // Capture a 256-sample window at t=0.5s and compare against t=3.0s and t=6.0s.
        let mut window_a = [[0i32; 2]; 256];
        let mut window_b = [[0i32; 2]; 256];
        let sr = AUDIO_SAMPLE_RATE_HZ as usize;

        for _ in 0..(sr / 2) {
            let _ = music.next_stereo_sample();
        }
        for slot in &mut window_a {
            *slot = music.next_stereo_sample();
        }
        for _ in 0..(sr * 2) {
            let _ = music.next_stereo_sample();
        }
        for slot in &mut window_b {
            *slot = music.next_stereo_sample();
        }

        assert!(window_a.iter().any(|&[l, r]| l != 0 || r != 0));
        assert_ne!(
            window_a, window_b,
            "BGM must evolve musically rather than repeating every ~2 seconds"
        );
    }

    #[test]
    fn distinct_tracks_emit_distinct_soundtracks() {
        let mut a = MusicVoice::new();
        a.active = true;
        a.set_track(TrackId::BadgerCircuit);

        let mut b = MusicVoice::new();
        b.active = true;
        b.set_track(TrackId::StarlightRaceway);

        let mut buf_a = [[0i32; 2]; 512];
        let mut buf_b = [[0i32; 2]; 512];
        for i in 0..512 {
            buf_a[i] = a.next_stereo_sample();
            buf_b[i] = b.next_stereo_sample();
        }
        assert_ne!(buf_a, buf_b);
    }

    #[test]
    fn muted_synth_outputs_silence() {
        let mut synth = BadgerKartSynth::new();
        synth.update_engine(400, false, true);
        synth.toggle_mute();
        let mut pcm = [[123i16; 2]; 128];
        synth.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().all(|&[l, r]| l == 0 && r == 0));
    }
}
