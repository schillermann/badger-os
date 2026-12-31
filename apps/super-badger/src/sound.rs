//! Pure integer 48 kHz stereo SNES-inspired platformer synthesizer (`#![no_std]`, zero-float,
//! zero-heap) implementing [`badger_abi::AudioSource`] for Super Badger.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use crate::level::StageId;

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

/// Active background music track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicTrack {
    Silent,
    Title,
    WorldMap,
    Overworld,
    Underground,
    Athletic,
    Castle,
    StarPower,
}

impl MusicTrack {
    #[must_use]
    pub const fn for_stage(stage: StageId) -> Self {
        match stage {
            StageId::BadgerIsland | StageId::SkywayHills | StageId::TwinPeakGate => Self::Overworld,
            StageId::DonutCavern | StageId::CrystalDepths => Self::Underground,
            StageId::SkylineBridge | StageId::StarlightRidge => Self::Athletic,
            StageId::BowserKeep => Self::Castle,
        }
    }
}

/// Discrete classic SNES platformer sound effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuperBadgerSfx {
    Jump,
    SpinJump,
    Coin,
    PowerUp,
    BlockBump,
    BrickBreak,
    Stomp,
    Kick,
    Fireball,
    Hurt,
    OneUp,
    Checkpoint,
    StageClear,
    GameOver,
}

/// Rest (silence) marker.
const R: u8 = 0;
/// Tie (hold previous pitch) marker.
const T: u8 = 1;

const MIDI_BASE: u8 = 36; // C2

// Readable MIDI note constants (C2..=E6).
const C2: u8 = 36;
const D2: u8 = 38;
const EB2: u8 = 39;
const E2: u8 = 40;
const F2: u8 = 41;
const G2: u8 = 43;
const A2: u8 = 45;

const C3: u8 = 48;
const D3: u8 = 50;
const EB3: u8 = 51;
const E3: u8 = 52;
const F3: u8 = 53;
const G3: u8 = 55;
const A3: u8 = 57;
const BB3: u8 = 58;
const B3: u8 = 59;

const C4: u8 = 60;
const CS4: u8 = 61;
const D4: u8 = 62;
const EB4: u8 = 63;
const E4: u8 = 64;
const F4: u8 = 65;
const FS4: u8 = 66;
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
const BB5_NOTE: u8 = 82;
const B5: u8 = 83;
const C6: u8 = 84;
const E6: u8 = 88;

/// Equal-temperament frequency table in Hz for MIDI notes `36..=88` (`C2..=E6`).
const MIDI_HZ: [u16; 53] = [
    65, 69, 73, 78, 82, 87, 92, 98, 104, 110, 117, 123, // C2..B2
    131, 139, 147, 156, 165, 175, 185, 196, 208, 220, 233, 247, // C3..B3
    262, 277, 294, 311, 330, 349, 370, 392, 415, 440, 466, 494, // C4..B4
    523, 554, 587, 622, 659, 698, 740, 784, 831, 880, 932, 988, // C5..B5
    1047, 1109, 1175, 1245, 1319, // C6..E6
];

#[inline]
const fn midi_to_step(note: u8) -> u32 {
    if note < MIDI_BASE {
        return 0;
    }
    let idx = (note - MIDI_BASE) as usize;
    if idx >= MIDI_HZ.len() {
        return 0;
    }
    let hz = MIDI_HZ[idx] as u64;
    ((hz << 32) / (AUDIO_SAMPLE_RATE_HZ as u64)) as u32
}

// 32-step bouncy SNES Overworld melody (C major / ragtime bounce).
const OVERWORLD_LEAD: [u8; 32] = [
    E5, R, G5, R, C6, R, A5, G5, E5, R, C5, D5, E5, R, R, R, F5, R, A5, R, G5, R, E5, D5, C5, R,
    D5, E5, G5, R, R, R,
];
const OVERWORLD_BASS: [u8; 32] = [
    C3, R, G3, R, C3, R, G3, R, A2, R, E3, R, A2, R, E3, R, F2, R, C3, R, G2, R, D3, R, C3, R, G2,
    R, C3, G2, C3, R,
];

// 32-step Underground Cavern riff (C minor groove).
const CAVERN_LEAD: [u8; 32] = [
    C4, C5, A3, A4, BB3, BB4, R, R, R, R, R, R, C4, C5, A3, A4, BB3, BB4, R, R, R, R, F3, F4, D3,
    D4, EB3, EB4, R, R, G3, R,
];
const CAVERN_BASS: [u8; 32] = [
    C2, R, G2, R, C2, R, R, R, C2, R, G2, R, C2, R, R, R, F2, R, C3, R, F2, R, R, R, G2, R, D3, R,
    G2, F2, EB2, D2,
];

// 32-step Athletic Skyline Bridge theme (bright F major syncopation).
const ATHLETIC_LEAD: [u8; 32] = [
    A5, G5, F5, R, C5, D5, F5, A5, G5, R, E5, R, C5, R, R, R, BB5_NOTE, A5, G5, R, D5, E5, G5,
    BB5_NOTE, A5, R, F5, G5, A5, R, C6, R,
];

const ATHLETIC_BASS: [u8; 32] = [
    F2, C3, A2, C3, F2, C3, A2, C3, C2, G2, E2, G2, C2, G2, E2, G2, G2, D3, BB3, D3, C2, G2, E2,
    G2, F2, C3, A2, C3, F2, R, C3, R,
];

// 32-step Castle tension theme (D minor chromatic pulse).
const CASTLE_LEAD: [u8; 32] = [
    D4, F4, A4, GS4, A4, F4, D4, CS4, D4, F4, A4, BB4, A4, G4, F4, E4, D4, F4, A4, GS4, A4, C5,
    BB4, A4, G4, FS4, G4, A4, E4, CS4, D4, R,
];
const CASTLE_BASS: [u8; 32] = [
    D2, R, D2, D2, A2, R, A2, R, D2, R, D2, D2, G2, R, A2, R, D2, R, D2, D2, F2, R, G2, R, A2, R,
    E2, R, A2, G2, F2, E2,
];

// 16-step fast Star Power invincibility theme.
const STAR_LEAD: [u8; 16] = [C5, C5, C5, R, C5, R, C5, C5, B4, B4, B4, R, B4, R, B4, B4];
const STAR_BASS: [u8; 16] = [F3, R, C4, R, F3, R, C4, R, E3, R, B3, R, E3, R, B3, R];

// 16-step cheerful Title screen theme.
const TITLE_LEAD: [u8; 16] = [G4, C5, E5, G5, E5, R, C5, R, A4, C5, F5, A5, G5, R, E5, R];
const TITLE_BASS: [u8; 16] = [C3, R, G2, R, C3, R, G2, R, F2, R, C3, R, G2, R, C3, R];

// 16-step breezy SMW-style Overworld Map island stroll theme.
const WORLD_MAP_LEAD: [u8; 16] = [C5, R, E5, G5, A5, R, G5, R, F5, E5, D5, C5, D5, R, G4, R];
const WORLD_MAP_BASS: [u8; 16] = [C3, R, R, G2, F2, R, C3, R, D3, R, G2, R, G2, R, C3, R];

#[derive(Clone, Copy, Debug)]
struct SfxChannel {
    active: bool,
    kind: SuperBadgerSfx,
    sample_idx: u32,
    duration_samples: u32,
    phase: u32,
    rng: u32,
}

impl SfxChannel {
    const fn idle() -> Self {
        Self {
            active: false,
            kind: SuperBadgerSfx::Coin,
            sample_idx: 0,
            duration_samples: 0,
            phase: 0,
            rng: 0x1234_5678,
        }
    }

    fn trigger(&mut self, kind: SuperBadgerSfx) {
        self.active = true;
        self.kind = kind;
        self.sample_idx = 0;
        self.phase = 0;
        self.duration_samples = match kind {
            SuperBadgerSfx::Jump => 8_000,
            SuperBadgerSfx::SpinJump => 9_500,
            SuperBadgerSfx::Coin => 12_000,
            SuperBadgerSfx::PowerUp => 22_000,
            SuperBadgerSfx::BlockBump => 4_800,
            SuperBadgerSfx::BrickBreak => 9_000,
            SuperBadgerSfx::Stomp => 5_600,
            SuperBadgerSfx::Kick => 6_200,
            SuperBadgerSfx::Fireball => 5_200,
            SuperBadgerSfx::Hurt => 16_000,
            SuperBadgerSfx::OneUp => 28_000,
            SuperBadgerSfx::Checkpoint => 18_000,
            SuperBadgerSfx::StageClear => 48_000,
            SuperBadgerSfx::GameOver => 44_000,
        };
    }

    fn next_sample(&mut self) -> i32 {
        if !self.active {
            return 0;
        }
        let i = self.sample_idx;
        let dur = self.duration_samples.max(1);
        if i >= dur {
            self.active = false;
            return 0;
        }
        self.sample_idx = i + 1;
        let env = ((dur - i) as i32 * 255 / dur as i32).clamp(0, 255);

        match self.kind {
            SuperBadgerSfx::Jump => {
                // Rising pitch sweep 240 Hz -> 720 Hz
                let hz = 240 + (i * 480) / dur;
                let step = ((u64::from(hz) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ)) as u32;
                self.phase = self.phase.wrapping_add(step);
                let wave = if (self.phase >> 30) == 0 { 1 } else { -1 };
                (wave * 4200 * env) >> 8
            }
            SuperBadgerSfx::SpinJump => {
                // Fast oscillating SMW spin whistle
                let wobble = if ((i / 900) & 1) == 0 { 520 } else { 780 };
                let hz = wobble + (i * 340) / dur;
                let step = ((u64::from(hz) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ)) as u32;
                self.phase = self.phase.wrapping_add(step);
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 3800 * env) >> 8
            }
            SuperBadgerSfx::Coin => {
                // Classic B5 (988 Hz) -> E6 (1319 Hz) two-tone chime!
                let note = if i < 2_600 { B5 } else { E6 };
                self.phase = self.phase.wrapping_add(midi_to_step(note));
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 4600 * env) >> 8
            }
            SuperBadgerSfx::PowerUp => {
                // Rapid ascending SNES arpeggio
                const NOTES: [u8; 9] = [C4, E4, G4, C5, E5, G5, C5, E5, C6];
                let slot = ((i as usize) * NOTES.len() / (dur as usize)).min(NOTES.len() - 1);
                self.phase = self.phase.wrapping_add(midi_to_step(NOTES[slot]));
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 4400 * env) >> 8
            }
            SuperBadgerSfx::BlockBump => {
                let hz = 150u32.saturating_sub((i * 80) / dur).max(60);
                let step = ((u64::from(hz) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ)) as u32;
                self.phase = self.phase.wrapping_add(step);
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 4600 * env) >> 8
            }
            SuperBadgerSfx::BrickBreak => {
                // Crunchy filtered noise burst
                self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = ((self.rng >> 16) as i16) as i32;
                ((noise >> 3) * env) >> 8
            }
            SuperBadgerSfx::Stomp => {
                // Punchy pop upward
                let hz = 180 + (i * 520) / dur;
                let step = ((u64::from(hz) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ)) as u32;
                self.phase = self.phase.wrapping_add(step);
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 4800 * env) >> 8
            }
            SuperBadgerSfx::Kick => {
                let hz = 320 + (i * 360) / dur;
                let step = ((u64::from(hz) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ)) as u32;
                self.phase = self.phase.wrapping_add(step);
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 4600 * env) >> 8
            }
            SuperBadgerSfx::Fireball => {
                let hz = 880u32.saturating_sub((i * 520) / dur).max(200);
                let step = ((u64::from(hz) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ)) as u32;
                self.phase = self.phase.wrapping_add(step);
                let wave = if (self.phase >> 30) == 0 { 1 } else { -1 };
                (wave * 3800 * env) >> 8
            }
            SuperBadgerSfx::Hurt => {
                // Descending pipe/shrink warble
                let hz = 460u32.saturating_sub((i * 320) / dur).max(110);
                let step = ((u64::from(hz) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ)) as u32;
                self.phase = self.phase.wrapping_add(step);
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 4600 * env) >> 8
            }
            SuperBadgerSfx::OneUp => {
                const NOTES: [u8; 6] = [E5, G5, E6, C6, D5, G5];
                let slot = ((i as usize) * NOTES.len() / (dur as usize)).min(NOTES.len() - 1);
                self.phase = self.phase.wrapping_add(midi_to_step(NOTES[slot]));
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 4800 * env) >> 8
            }
            SuperBadgerSfx::Checkpoint => {
                const NOTES: [u8; 4] = [C5, E5, G5, C6];
                let slot = ((i as usize) * NOTES.len() / (dur as usize)).min(NOTES.len() - 1);
                self.phase = self.phase.wrapping_add(midi_to_step(NOTES[slot]));
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 4400 * env) >> 8
            }
            SuperBadgerSfx::StageClear => {
                const NOTES: [u8; 8] = [C5, E5, G5, C6, G5, A5, B5, C6];
                let slot = ((i as usize) * NOTES.len() / (dur as usize)).min(NOTES.len() - 1);
                self.phase = self.phase.wrapping_add(midi_to_step(NOTES[slot]));
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 5000 * env) >> 8
            }
            SuperBadgerSfx::GameOver => {
                const NOTES: [u8; 6] = [C5, G4, E4, A4, G4, C4];
                let slot = ((i as usize) * NOTES.len() / (dur as usize)).min(NOTES.len() - 1);
                self.phase = self.phase.wrapping_add(midi_to_step(NOTES[slot]));
                let wave = if (self.phase >> 31) == 0 { 1 } else { -1 };
                (wave * 4600 * env) >> 8
            }
        }
    }
}

/// 48 kHz integer stereo SNES-style chiptune + SFX engine for Super Badger.
#[derive(Clone, Debug)]
pub struct SuperBadgerSynth {
    toggle: SoundToggle,
    track: MusicTrack,
    step_idx: usize,
    samples_in_step: u32,
    lead_phase: u32,
    lead_step: u32,
    lead_env: i32,
    bass_phase: u32,
    bass_step: u32,
    bass_env: i32,
    sfx: [SfxChannel; 2],
    sfx_cursor: usize,
}

impl SuperBadgerSynth {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::On,
            track: MusicTrack::Title,
            step_idx: 0,
            samples_in_step: 0,
            lead_phase: 0,
            lead_step: 0,
            lead_env: 0,
            bass_phase: 0,
            bass_step: 0,
            bass_env: 0,
            sfx: [SfxChannel::idle(), SfxChannel::idle()],
            sfx_cursor: 0,
        }
    }

    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.toggle
    }

    pub fn toggle_mute(&mut self) {
        self.toggle = self.toggle.toggled();
    }

    pub fn set_track(&mut self, track: MusicTrack) {
        if self.track != track {
            self.track = track;
            self.step_idx = 0;
            self.samples_in_step = 0;
            self.lead_env = 0;
            self.bass_env = 0;
        }
    }

    pub fn trigger_sfx(&mut self, kind: SuperBadgerSfx) {
        if !self.toggle.is_on() {
            return;
        }
        let slot = self.sfx_cursor % self.sfx.len();
        self.sfx_cursor = self.sfx_cursor.wrapping_add(1);
        self.sfx[slot].trigger(kind);
    }

    fn step_duration_samples(&self) -> u32 {
        match self.track {
            MusicTrack::StarPower => 4_800,   // ~150 BPM sixteenth
            MusicTrack::Athletic => 6_000,    // upbeat
            MusicTrack::Overworld => 6_800,   // bouncy SMW groove
            MusicTrack::Title => 7_200,       // cheerful
            MusicTrack::WorldMap => 8_400,    // relaxed island map stroll
            MusicTrack::Castle => 6_400,      // driving tension
            MusicTrack::Underground => 7_200, // cavern groove
            MusicTrack::Silent => 8_000,
        }
    }

    fn advance_sequencer_step(&mut self) {
        let (lead, bass): (&[u8], &[u8]) = match self.track {
            MusicTrack::Silent => {
                self.lead_env = 0;
                self.bass_env = 0;
                return;
            }
            MusicTrack::Title => (&TITLE_LEAD, &TITLE_BASS),
            MusicTrack::WorldMap => (&WORLD_MAP_LEAD, &WORLD_MAP_BASS),
            MusicTrack::Overworld => (&OVERWORLD_LEAD, &OVERWORLD_BASS),
            MusicTrack::Underground => (&CAVERN_LEAD, &CAVERN_BASS),
            MusicTrack::Athletic => (&ATHLETIC_LEAD, &ATHLETIC_BASS),
            MusicTrack::Castle => (&CASTLE_LEAD, &CASTLE_BASS),
            MusicTrack::StarPower => (&STAR_LEAD, &STAR_BASS),
        };
        let idx = self.step_idx % lead.len();
        let l_note = lead[idx];
        let b_note = bass[idx];
        self.step_idx = (self.step_idx + 1) % lead.len();

        if l_note == R {
            self.lead_env = 0;
        } else if l_note != T {
            self.lead_step = midi_to_step(l_note);
            self.lead_env = 255;
        }

        if b_note == R {
            self.bass_env = 0;
        } else if b_note != T {
            self.bass_step = midi_to_step(b_note);
            self.bass_env = 255;
        }
    }
}

impl Default for SuperBadgerSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for SuperBadgerSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if !self.toggle.is_on() {
            out.fill([0, 0]);
            return;
        }
        let step_len = self.step_duration_samples();
        for frame in out.iter_mut() {
            if self.samples_in_step == 0 {
                self.advance_sequencer_step();
            }
            self.samples_in_step += 1;
            if self.samples_in_step >= step_len {
                self.samples_in_step = 0;
            }

            // Lead: crisp 25% duty pulse wave with gentle decay.
            let mut lead_sample = 0i32;
            if self.lead_env > 0 && self.lead_step > 0 {
                self.lead_phase = self.lead_phase.wrapping_add(self.lead_step);
                let wave = if (self.lead_phase >> 30) == 0 { 1 } else { -1 };
                lead_sample = (wave * 2400 * self.lead_env) >> 8;
                if (self.samples_in_step & 0x3F) == 0 && self.lead_env > 32 {
                    self.lead_env -= 1;
                }
            }

            // Bass: warm SNES triangle wave.
            let mut bass_sample = 0i32;
            if self.bass_env > 0 && self.bass_step > 0 {
                self.bass_phase = self.bass_phase.wrapping_add(self.bass_step);
                let top = (self.bass_phase >> 24) as i32; // 0..255
                let tri = if top < 128 {
                    top * 2 - 128
                } else {
                    (255 - top) * 2 - 128
                };
                bass_sample = (tri * 22 * self.bass_env) >> 8;
                if (self.samples_in_step & 0x7F) == 0 && self.bass_env > 40 {
                    self.bass_env -= 1;
                }
            }

            let sfx_mix = self.sfx[0].next_sample() + self.sfx[1].next_sample();

            // Gentle stereo width: lead slightly left, bass slightly right, SFX centered.
            let left = (lead_sample * 11 / 10 + bass_sample * 9 / 10 + sfx_mix)
                .clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            let right = (lead_sample * 9 / 10 + bass_sample * 11 / 10 + sfx_mix)
                .clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            *frame = [left, right];
        }
    }
}
