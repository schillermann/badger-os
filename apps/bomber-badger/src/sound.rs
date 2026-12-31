//! Zero-heap, pure `#![no_std]` polyphonic 16-bit retro SNES-style audio synthesizer for
//! [`crate::BomberBadgerSession`].
//!
//! Architecture:
//! - [`ExplosionBank`]: 2 overlapping explosion voices with distinct noise seeds.
//! - [`FanfareVoice`]: 1 dedicated round-event channel (`Hurry Up` / `Victory`).
//! - [`SfxBank`]: 3 polyphonic gameplay SFX voices (`BombPlace`, `Kick`, `Spring`, `Warp`,
//!   `PowerUp`, `Skull`, `PlayerKo`).
//! - [`DeclickTail`]: shift-only exponential decay absorbing any stolen voice's last sample,
//!   followed by a master [`soft_clip`] limiter.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// Soft 2 ms attack ramp (`96` samples at 48 kHz) preventing DC step clicks.
const ATTACK_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ / 500;

/// Fast 1 ms attack ramp (`48` samples at 48 kHz) for punchy explosion impact without DC clicks.
const EXPLOSION_ATTACK_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ / 1000;

/// Total explosion duration (~520 ms at 48 kHz) for punchy impact + rolling rumble tail.
const EXPLOSION_TOTAL_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 13) / 25;

/// Sub-bass pitch-drop thump duration (~260 ms at 48 kHz).
const EXPLOSION_SUB_SAMPLES: u32 = EXPLOSION_TOTAL_SAMPLES / 2;

/// Brief initial blast punch duration (~30 ms at 48 kHz).
const EXPLOSION_CRACK_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ / 33;

/// Short coalescing window (~40 ms) preventing same-tick chain detonations from double-stacking.
const EXPLOSION_COALESCE_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ / 25;

/// Number of simultaneous overlapping explosion voices.
const EXPLOSION_VOICES: usize = 2;

/// Number of simultaneous short gameplay SFX voices.
const SFX_VOICES: usize = 3;

/// Duration of each ascending staccato note in the `Hurry Up` tension motif (125 ms at 48 kHz).
const HURRY_UP_STEP_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ / 8;

/// Total `Hurry Up` sudden-death fanfare duration (1.35 s at 48 kHz: 7 rising steps + climax hold).
const HURRY_UP_TOTAL_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 27) / 20;

/// Dramatic minor/diminished ascending `(lead_hz, bass_hz)` note table for the `Hurry Up` fanfare.
const HURRY_UP_NOTES: [(u32, u32); 8] = [
    (294, 73),  // D4 / D2
    (349, 87),  // F4 / F2 (minor 3rd tension)
    (415, 104), // G#4 / G#2 (tritone drama)
    (440, 110), // A4 / A2
    (523, 131), // C5 / C3
    (587, 147), // D5 / D3
    (698, 175), // F5 / F3
    (831, 110), // G#5 climax + A2 tension bass
];

/// 64-entry quarter-wave-symmetric sine table (`[-32767, 32767]`) for clean sub-bass boom.
const SINE_64: [i16; 64] = [
    0, 3212, 6393, 9512, 12539, 15446, 18204, 20787, 23170, 25329, 27245, 28898, 30273, 31356,
    32137, 32609, 32767, 32609, 32137, 31356, 30273, 28898, 27245, 25329, 23170, 20787, 18204,
    15446, 12539, 9512, 6393, 3212, 0, -3212, -6393, -9512, -12539, -15446, -18204, -20787, -23170,
    -25329, -27245, -28898, -30273, -31356, -32137, -32609, -32767, -32609, -32137, -31356, -30273,
    -28898, -27245, -25329, -23170, -20787, -18204, -15446, -12539, -9512, -6393, -3212,
];

/// Sound mute toggle preserved across rounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    Enabled,
    Muted,
}

impl SoundToggle {
    /// Returns `true` when audio output is muted.
    #[must_use]
    pub const fn is_muted(self) -> bool {
        matches!(self, Self::Muted)
    }

    /// Toggles between [`Self::Enabled`] and [`Self::Muted`].
    #[must_use]
    pub const fn flipped(self) -> Self {
        match self {
            Self::Enabled => Self::Muted,
            Self::Muted => Self::Enabled,
        }
    }
}

/// Priority-ordered short gameplay SFX category for [`SfxBank`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SfxKind {
    BombPlace,
    Kick,
    Spring,
    Warp,
    PowerUp,
    Skull,
    PlayerKo,
}

impl SfxKind {
    /// Higher numbers take precedence when all polyphonic SFX slots are occupied.
    const fn priority(self) -> u8 {
        match self {
            Self::BombPlace => 1,
            Self::Kick => 2,
            Self::Spring | Self::Warp => 3,
            Self::PowerUp | Self::Skull => 4,
            Self::PlayerKo => 6,
        }
    }

    /// Short anti-duplicate coalescing window preventing same-tick double triggers.
    const fn coalesce_samples(self) -> u32 {
        match self {
            Self::BombPlace | Self::Kick => AUDIO_SAMPLE_RATE_HZ / 30, // ~33 ms
            Self::Spring | Self::Warp | Self::PowerUp | Self::Skull => AUDIO_SAMPLE_RATE_HZ / 20, // 50 ms
            Self::PlayerKo => AUDIO_SAMPLE_RATE_HZ / 12, // ~83 ms
        }
    }
}

/// 24-bit fixed-point phase accumulator for clean integer oscillators at 48 kHz.
#[derive(Clone, Copy, Debug)]
struct Phase(u32);

impl Phase {
    const fn zero() -> Self {
        Self(0)
    }

    fn advance(&mut self, hz: u32) -> u32 {
        let step = (((hz as u64) << 24) / AUDIO_SAMPLE_RATE_HZ as u64) as u32;
        self.0 = self.0.wrapping_add(step);
        self.0
    }

    fn sine(&mut self, hz: u32) -> i32 {
        let p = self.advance(hz);
        i32::from(SINE_64[((p >> 18) & 63) as usize])
    }
}

/// 1-pole integer low-pass filter (`alpha_q12` in `0..=4096`).
#[derive(Clone, Copy, Debug)]
struct LowPass(i32);

impl LowPass {
    const fn zero() -> Self {
        Self(0)
    }

    fn filter(&mut self, input: i32, alpha_q12: i32) -> i32 {
        self.0 += ((input - self.0) * alpha_q12) >> 12;
        self.0
    }
}

/// 32-bit xorshift white-noise generator emitting signed samples in `[-65536, 65535]`.
#[derive(Clone, Copy, Debug)]
struct WhiteNoise(u32);

impl WhiteNoise {
    const fn seeded(seed: u32) -> Self {
        Self(if seed == 0 { 0xACE1_BEEF } else { seed })
    }

    fn next_sample(&mut self) -> i32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as i32) >> 15
    }
}

/// Division-free exponential decay absorbing any stolen voice's last sample so voice stealing
/// never introduces a DC click.
#[derive(Clone, Copy, Debug)]
struct DeclickTail(i32);

impl DeclickTail {
    const fn silent() -> Self {
        Self(0)
    }

    fn absorb(&mut self, stolen_sample: i32) {
        self.0 = (self.0 + stolen_sample).clamp(-16_000, 16_000);
    }

    fn next_sample(&mut self) -> i32 {
        let out = self.0;
        if out.abs() < 32 {
            self.0 = 0;
        } else {
            self.0 -= out >> 5;
        }
        out
    }
}

/// Warmed 24-bit fixed-point sweeping tone voice with click-free attack and release.
#[derive(Clone, Copy, Debug)]
struct ToneVoice {
    freq_hz: u32,
    end_freq_hz: u32,
    elapsed: u32,
    total_samples: u32,
    phase: Phase,
    lp: LowPass,
    last_sample: i32,
}

impl ToneVoice {
    const fn new(freq_hz: u32, end_freq_hz: u32, duration_div: u32) -> Self {
        Self {
            freq_hz,
            end_freq_hz,
            elapsed: 0,
            total_samples: AUDIO_SAMPLE_RATE_HZ / duration_div,
            phase: Phase::zero(),
            lp: LowPass::zero(),
            last_sample: 0,
        }
    }

    fn next_sample(&mut self) -> Option<i32> {
        if self.total_samples == 0 || self.elapsed >= self.total_samples {
            self.last_sample = 0;
            return None;
        }
        let cur_freq = if self.end_freq_hz >= self.freq_hz {
            self.freq_hz
                + (((self.end_freq_hz - self.freq_hz) as u64 * self.elapsed as u64)
                    / self.total_samples as u64) as u32
        } else {
            self.freq_hz
                - (((self.freq_hz - self.end_freq_hz) as u64 * self.elapsed as u64)
                    / self.total_samples as u64) as u32
        };
        let p = self.phase.advance(cur_freq.max(40));
        let env = envelope(self.elapsed, self.total_samples, 4_200);
        self.elapsed += 1;

        let raw = if (p & 0x0080_0000) != 0 { env } else { -env };
        let warmed = self.lp.filter(raw, 1_100);
        self.last_sample = warmed;
        Some(warmed)
    }
}

/// Layered bomb explosion voice: pitch-dropping sine sub-bass (`145 Hz -> 34 Hz`, ~260 ms),
/// sweeping 2-pole low-pass filtered rumble (`~1000 Hz -> ~105 Hz`, ~520 ms), and brief initial
/// blast crack (~30 ms).
#[derive(Clone, Copy, Debug)]
struct ExplosionVoice {
    elapsed: u32,
    noise: WhiteNoise,
    sub: Phase,
    rumble: [LowPass; 2],
    crack: LowPass,
    last_sample: i32,
}

impl ExplosionVoice {
    const fn new(seed: u32) -> Self {
        Self {
            elapsed: 0,
            noise: WhiteNoise::seeded(seed),
            sub: Phase::zero(),
            rumble: [LowPass::zero(), LowPass::zero()],
            crack: LowPass::zero(),
            last_sample: 0,
        }
    }

    fn next_sample(&mut self) -> Option<i32> {
        if self.elapsed >= EXPLOSION_TOTAL_SAMPLES {
            self.last_sample = 0;
            return None;
        }
        let elapsed = self.elapsed;
        self.elapsed += 1;

        let white = self.noise.next_sample();
        let rem_q10 = decay_q10(EXPLOSION_TOTAL_SAMPLES - elapsed, EXPLOSION_TOTAL_SAMPLES);
        let curve_q10 = (rem_q10 * rem_q10) >> 10;

        // 1. Cascaded 2-pole low-pass filtered rumble with downward cutoff sweep (~1000 Hz -> ~105 Hz).
        let alpha_q12 = 55 + ((405 * curve_q10) >> 10) as i32;
        let lp1 = self.rumble[0].filter(white, alpha_q12);
        let lp2 = self.rumble[1].filter(lp1, alpha_q12);
        let rumble = (lp2 * ((rem_q10 + curve_q10) >> 1) as i32) >> 10;

        // 2. Pitch-dropping sine sub-bass boom (145 Hz -> 34 Hz over the first half).
        let sub_bass = if elapsed < EXPLOSION_SUB_SAMPLES {
            let sub_curve = quad_decay_q10(EXPLOSION_SUB_SAMPLES - elapsed, EXPLOSION_SUB_SAMPLES);
            let sub_freq = 34 + ((111 * sub_curve) >> 10);
            let sub_env = ((8200 * sub_curve) >> 10) as i32;
            (self.sub.sine(sub_freq) * sub_env) >> 15
        } else {
            0
        };

        // 3. Brief initial blast punch (~1500 Hz 1-pole LPF, fast quadratic decay over ~30 ms).
        let crack = if elapsed < EXPLOSION_CRACK_SAMPLES {
            let c_curve =
                quad_decay_q10(EXPLOSION_CRACK_SAMPLES - elapsed, EXPLOSION_CRACK_SAMPLES) as i32;
            (self.crack.filter(white, 650) * c_curve) >> 14
        } else {
            0
        };

        let mixed = soft_clip(rumble + sub_bass + crack);
        let out = if elapsed < EXPLOSION_ATTACK_SAMPLES {
            ((mixed as i64 * (elapsed + 1) as i64) / EXPLOSION_ATTACK_SAMPLES as i64) as i32
        } else {
            mixed
        };
        self.last_sample = out;
        Some(out)
    }
}

/// Dramatic `Hurry Up` sudden-death fanfare voice: brassy 25% pulse lead climbing a 7-note
/// minor/diminished motif into a 12 Hz vibrato climax (`294 Hz -> 831 Hz`, `1.35 s`) layered over
/// a pounding sine sub-bass pulse.
#[derive(Clone, Copy, Debug)]
struct HurryUpVoice {
    elapsed: u32,
    lead: Phase,
    bass: Phase,
    lfo: Phase,
    lead_lp: LowPass,
    last_sample: i32,
}

impl HurryUpVoice {
    const fn new() -> Self {
        Self {
            elapsed: 0,
            lead: Phase::zero(),
            bass: Phase::zero(),
            lfo: Phase::zero(),
            lead_lp: LowPass::zero(),
            last_sample: 0,
        }
    }

    fn step_envelope_q10(in_step: u32, step_len: u32, is_climax: bool) -> i32 {
        if in_step < ATTACK_SAMPLES {
            (((in_step + 1) as u64 * 1024) / ATTACK_SAMPLES as u64) as i32
        } else if is_climax {
            quad_decay_q10(step_len.saturating_sub(in_step), step_len) as i32
        } else {
            let release_start = (step_len * 17) / 20;
            if in_step < release_start {
                1024 - (((in_step as u64) * 256) / release_start as u64) as i32
            } else {
                let rel_len = step_len.saturating_sub(release_start).max(1);
                ((step_len.saturating_sub(in_step) as u64 * 768) / rel_len as u64) as i32
            }
        }
    }

    fn next_sample(&mut self) -> Option<i32> {
        if self.elapsed >= HURRY_UP_TOTAL_SAMPLES {
            self.last_sample = 0;
            return None;
        }
        let elapsed = self.elapsed;
        self.elapsed += 1;

        let raw_step = (elapsed / HURRY_UP_STEP_SAMPLES) as usize;
        let is_climax = raw_step >= HURRY_UP_NOTES.len() - 1;
        let step_idx = raw_step.min(HURRY_UP_NOTES.len() - 1);
        let step_start = (step_idx as u32) * HURRY_UP_STEP_SAMPLES;
        let in_step = elapsed - step_start;
        let step_len = if is_climax {
            HURRY_UP_TOTAL_SAMPLES.saturating_sub(step_start).max(1)
        } else {
            HURRY_UP_STEP_SAMPLES
        };

        let (base_lead_hz, bass_hz) = HURRY_UP_NOTES[step_idx];
        let lead_hz = if is_climax {
            let vib = (self.lfo.sine(12) * 18) >> 15;
            (base_lead_hz as i32 + vib).max(100) as u32
        } else {
            base_lead_hz
        };

        let env_q10 = Self::step_envelope_q10(in_step, step_len, is_climax);
        let raw_pulse = if (self.lead.advance(lead_hz) >> 22) == 0 {
            4_800
        } else {
            -1_600
        };
        let lead = (self.lead_lp.filter(raw_pulse, 760) * env_q10) >> 10;
        let bass_peak = if is_climax { 3_600 } else { 4_400 };
        let bass = (((self.bass.sine(bass_hz) * bass_peak) >> 15) * env_q10) >> 10;

        let out = soft_clip(lead + bass);
        self.last_sample = out;
        Some(out)
    }
}

/// Polyphonic bank of overlapping [`ExplosionVoice`] slots with distinct PRNG seeds.
#[derive(Clone, Copy, Debug)]
struct ExplosionBank {
    slots: [Option<ExplosionVoice>; EXPLOSION_VOICES],
    counter: u32,
}

impl ExplosionBank {
    const fn new() -> Self {
        Self {
            slots: [None; EXPLOSION_VOICES],
            counter: 0,
        }
    }

    fn clear(&mut self) {
        self.slots = [None; EXPLOSION_VOICES];
    }

    /// Triggers a new explosion, returning the last sample of any stolen voice for de-clicking.
    fn trigger(&mut self) -> i32 {
        for voice in self.slots.iter().flatten() {
            if voice.elapsed < EXPLOSION_COALESCE_SAMPLES {
                return 0;
            }
        }
        self.counter = self.counter.wrapping_add(1);
        let seed = 0xACE1_BEEFu32 ^ self.counter.wrapping_mul(0x9E37_79B9);
        let incoming = ExplosionVoice::new(seed);

        for slot in &mut self.slots {
            if slot.is_none() {
                *slot = Some(incoming);
                return 0;
            }
        }

        let mut oldest_idx = 0usize;
        let mut oldest_elapsed = 0u32;
        for (idx, slot) in self.slots.iter().enumerate() {
            if let Some(voice) = slot {
                if voice.elapsed >= oldest_elapsed {
                    oldest_elapsed = voice.elapsed;
                    oldest_idx = idx;
                }
            }
        }
        let stolen = self.slots[oldest_idx].replace(incoming);
        stolen.map_or(0, |v| v.last_sample)
    }

    fn next_sample(&mut self) -> i32 {
        let mut sum = 0;
        for slot in &mut self.slots {
            if let Some(voice) = slot {
                match voice.next_sample() {
                    Some(s) => sum += s,
                    None => *slot = None,
                }
            }
        }
        sum
    }
}

/// Active slot entry in [`SfxBank`].
#[derive(Clone, Copy, Debug)]
struct SfxSlot {
    kind: SfxKind,
    voice: ToneVoice,
}

/// Polyphonic bank of short gameplay SFX voices with priority-aware voice stealing.
#[derive(Clone, Copy, Debug)]
struct SfxBank {
    slots: [Option<SfxSlot>; SFX_VOICES],
}

impl SfxBank {
    const fn new() -> Self {
        Self {
            slots: [None; SFX_VOICES],
        }
    }

    fn clear(&mut self) {
        self.slots = [None; SFX_VOICES];
    }

    /// Triggers a gameplay SFX, returning the last sample of any stolen voice for de-clicking.
    fn trigger(&mut self, kind: SfxKind, voice: ToneVoice) -> i32 {
        let coalesce = kind.coalesce_samples();
        for active in self.slots.iter().flatten() {
            if active.kind == kind && active.voice.elapsed < coalesce {
                return 0;
            }
        }

        let incoming = SfxSlot { kind, voice };
        for slot in &mut self.slots {
            if slot.is_none() {
                *slot = Some(incoming);
                return 0;
            }
        }

        let mut victim: Option<(usize, u8, u32)> = None;
        for (idx, slot) in self.slots.iter().enumerate() {
            if let Some(active) = slot {
                let prio = active.kind.priority();
                if prio <= kind.priority() {
                    let better = match victim {
                        None => true,
                        Some((_, v_prio, v_elapsed)) => {
                            prio < v_prio || (prio == v_prio && active.voice.elapsed > v_elapsed)
                        }
                    };
                    if better {
                        victim = Some((idx, prio, active.voice.elapsed));
                    }
                }
            }
        }

        match victim {
            Some((idx, _, _)) => self.slots[idx]
                .replace(incoming)
                .map_or(0, |s| s.voice.last_sample),
            None => 0,
        }
    }

    fn next_sample(&mut self) -> i32 {
        let mut sum = 0;
        for slot in &mut self.slots {
            if let Some(active) = slot {
                match active.voice.next_sample() {
                    Some(s) => sum += s,
                    None => *slot = None,
                }
            }
        }
        sum
    }
}

/// Dedicated round-event fanfare channel (`HurryUp` / `Victory`) isolated from explosions and
/// gameplay SFX.
#[derive(Clone, Copy, Debug)]
enum FanfareVoice {
    Silent,
    HurryUp(HurryUpVoice),
    Victory(ToneVoice),
}

impl FanfareVoice {
    const fn last_sample(&self) -> i32 {
        match *self {
            Self::Silent => 0,
            Self::HurryUp(voice) => voice.last_sample,
            Self::Victory(voice) => voice.last_sample,
        }
    }

    fn clear(&mut self) {
        *self = Self::Silent;
    }

    fn trigger_hurry_up(&mut self) -> i32 {
        if matches!(*self, Self::Victory(_)) {
            return 0;
        }
        if let Self::HurryUp(active) = *self {
            if active.elapsed < HURRY_UP_STEP_SAMPLES {
                return 0;
            }
        }
        let stolen = self.last_sample();
        *self = Self::HurryUp(HurryUpVoice::new());
        stolen
    }

    fn trigger_victory(&mut self) -> i32 {
        let stolen = self.last_sample();
        *self = Self::Victory(ToneVoice::new(440, 880, 2));
        stolen
    }

    fn next_sample(&mut self) -> i32 {
        let sample = match self {
            Self::Silent => return 0,
            Self::HurryUp(voice) => voice.next_sample(),
            Self::Victory(voice) => voice.next_sample(),
        };
        match sample {
            Some(s) => s,
            None => {
                *self = Self::Silent;
                0
            }
        }
    }
}

/// Polyphonic 6-voice zero-heap retro synthesizer implementing [`AudioSource`] at 48 kHz:
/// 2 explosion voices + 1 round fanfare voice + 3 gameplay SFX voices + click-free voice stealing.
#[derive(Clone, Copy, Debug)]
pub struct BomberBadgerSynth {
    toggle: SoundToggle,
    explosions: ExplosionBank,
    fanfare: FanfareVoice,
    sfx: SfxBank,
    declick: DeclickTail,
}

impl BomberBadgerSynth {
    /// Creates a quiet synth with the given `toggle`.
    #[must_use]
    pub const fn new(toggle: SoundToggle) -> Self {
        Self {
            toggle,
            explosions: ExplosionBank::new(),
            fanfare: FanfareVoice::Silent,
            sfx: SfxBank::new(),
            declick: DeclickTail::silent(),
        }
    }

    /// Current mute preference.
    #[must_use]
    pub const fn toggle(&self) -> SoundToggle {
        self.toggle
    }

    /// Flips mute state and silences all active voices when muting.
    pub fn flip_mute(&mut self) {
        self.toggle = self.toggle.flipped();
        if self.toggle.is_muted() {
            self.silence();
        }
    }

    /// Immediately silences all currently playing sound effects (e.g. on round transition).
    pub fn silence(&mut self) {
        self.explosions.clear();
        self.fanfare.clear();
        self.sfx.clear();
        self.declick = DeclickTail::silent();
    }

    fn play_sfx(&mut self, kind: SfxKind, freq_hz: u32, end_freq_hz: u32, duration_div: u32) {
        let stolen = self
            .sfx
            .trigger(kind, ToneVoice::new(freq_hz, end_freq_hz, duration_div));
        self.declick.absorb(stolen);
    }

    /// Triggers a short "pop/thump" when placing a bomb.
    pub fn play_bomb_place(&mut self) {
        self.play_sfx(SfxKind::BombPlace, 320, 150, 14);
    }

    /// Triggers a deep, punchy bomb explosion on the polyphonic explosion bank.
    pub fn play_explosion(&mut self) {
        let stolen = self.explosions.trigger();
        self.declick.absorb(stolen);
    }

    /// Triggers a bright rising chime on power-up pickup.
    pub fn play_powerup(&mut self) {
        self.play_sfx(SfxKind::PowerUp, 520, 1040, 6);
    }

    /// Triggers a descending defeat tone when a player is eliminated.
    pub fn play_player_ko(&mut self) {
        self.play_sfx(SfxKind::PlayerKo, 440, 110, 3);
    }

    /// Triggers a cheerful victory tone when a round finishes.
    pub fn play_victory(&mut self) {
        let stolen = self.fanfare.trigger_victory();
        self.declick.absorb(stolen);
    }

    /// Triggers a springy upward boing when launched by a Jump Zone spring pad.
    pub fn play_spring(&mut self) {
        self.play_sfx(SfxKind::Spring, 260, 960, 7);
    }

    /// Triggers a sci-fi warp shimmer when stepping on a Warp Zone teleporter.
    pub fn play_warp(&mut self) {
        self.play_sfx(SfxKind::Warp, 880, 330, 8);
    }

    /// Triggers a snappy kick/punch thwack when sliding or punching a bomb.
    pub fn play_kick(&mut self) {
        self.play_sfx(SfxKind::Kick, 480, 200, 16);
    }

    /// Triggers an eerie low-pitched warble when picking up a Skull curse.
    pub fn play_skull(&mut self) {
        self.play_sfx(SfxKind::Skull, 240, 120, 5);
    }

    /// Triggers the dramatic ascending sudden-death alarm fanfare when `Hurry Up` appears.
    pub fn play_hurry_up(&mut self) {
        let stolen = self.fanfare.trigger_hurry_up();
        self.declick.absorb(stolen);
    }

    fn next_sample(&mut self) -> i16 {
        let sum = self.declick.next_sample()
            + self.explosions.next_sample()
            + self.fanfare.next_sample()
            + self.sfx.next_sample();
        soft_clip(sum) as i16
    }
}

impl AudioSource for BomberBadgerSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.toggle.is_muted() {
            out.fill([0, 0]);
            return;
        }
        for frame in out.iter_mut() {
            let sample = self.next_sample();
            *frame = [sample, sample];
        }
    }
}

const fn decay_q10(rem: u32, total: u32) -> u32 {
    if total == 0 {
        0
    } else {
        ((rem as u64 * 1024) / total as u64) as u32
    }
}

const fn quad_decay_q10(rem: u32, total: u32) -> u32 {
    let q = decay_q10(rem, total);
    (q * q) >> 10
}

const fn envelope(elapsed: u32, total_samples: u32, peak: u32) -> i32 {
    if total_samples == 0 || elapsed >= total_samples {
        return 0;
    }
    let rem = total_samples - elapsed;
    let decayed = ((rem as u64 * peak as u64) / total_samples as u64) as u32;
    if elapsed < ATTACK_SAMPLES {
        ((decayed as u64 * (elapsed + 1) as u64) / ATTACK_SAMPLES as u64) as i32
    } else {
        decayed as i32
    }
}

/// Gentle integer soft-clipper preserving analog-like punch above `±11_000` without harsh digital
/// clipping (always bounded to `[-16_000, 16_000]`).
const fn soft_clip(sample: i32) -> i32 {
    const KNEE: i32 = 11_000;
    const CEIL: i32 = 16_000;
    if sample > KNEE {
        let compressed = KNEE + ((sample - KNEE) >> 2);
        if compressed > CEIL {
            CEIL
        } else {
            compressed
        }
    } else if sample < -KNEE {
        let compressed = -KNEE + ((sample + KNEE) >> 2);
        if compressed < -CEIL {
            -CEIL
        } else {
            compressed
        }
    } else {
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polyphonic_channels_layer_without_cutting_off_explosions_or_fanfares() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        synth.play_explosion();
        let mut buf = [[0i16; 2]; 256];
        synth.mix_stereo_i16(&mut buf);
        assert!(synth.explosions.slots[0].is_some());

        // Gameplay SFX and PlayerKo play on the SFX bank without cutting the explosion.
        synth.play_bomb_place();
        synth.play_player_ko();
        assert!(synth.explosions.slots[0].is_some());
        assert_eq!(synth.sfx.slots.iter().flatten().count(), 2);

        // HurryUp plays on the dedicated fanfare channel without cutting explosions or SFX.
        synth.play_hurry_up();
        assert!(matches!(synth.fanfare, FanfareVoice::HurryUp(_)));
        assert!(synth.explosions.slots[0].is_some());

        // Victory supersedes HurryUp cleanly and cannot be interrupted by HurryUp.
        synth.play_victory();
        synth.play_hurry_up();
        assert!(matches!(synth.fanfare, FanfareVoice::Victory(_)));
    }

    #[test]
    fn overlapping_explosions_coalesce_within_window_then_layer_polyphonically() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        synth.play_explosion();
        let mut buf = [[0i16; 2]; 1024];
        synth.mix_stereo_i16(&mut buf);
        assert_eq!(synth.explosions.slots.iter().flatten().count(), 1);

        // Within 40 ms (1920 samples), a simultaneous chain detonation coalesces instead of stacking.
        synth.play_explosion();
        assert_eq!(synth.explosions.slots.iter().flatten().count(), 1);
        assert_eq!(synth.explosions.slots[0].unwrap().elapsed, 1024);

        // Past 40 ms, a second explosion uses slot 1 so the first explosion finishes its rumble tail!
        let mut advance = [[0i16; 2]; 1024];
        synth.mix_stereo_i16(&mut advance);
        synth.play_explosion();
        assert_eq!(synth.explosions.slots.iter().flatten().count(), 2);
        assert_eq!(synth.explosions.slots[0].unwrap().elapsed, 2048);
        assert_eq!(synth.explosions.slots[1].unwrap().elapsed, 0);
        assert_ne!(
            synth.explosions.slots[0].unwrap().noise.0,
            synth.explosions.slots[1].unwrap().noise.0
        );
    }

    #[test]
    fn full_polyphonic_load_stays_within_soft_clip_ceiling() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        synth.play_explosion();
        synth.play_hurry_up();
        synth.play_powerup();
        synth.play_player_ko();
        synth.play_spring();

        let mut chunk = [[0i16; 2]; 256];
        let mut peak = 0u16;
        for step in 0..40 {
            if step == 10 {
                synth.play_explosion();
            }
            synth.mix_stereo_i16(&mut chunk);
            for &[l, r] in &chunk {
                assert_eq!(l, r);
                peak = peak.max(l.unsigned_abs());
            }
        }
        assert!(peak >= 6_000, "polyphonic mix too quiet: {peak}");
        assert!(
            peak <= 16_000,
            "polyphonic mix exceeded soft ceiling: {peak}"
        );
    }

    #[test]
    fn silence_and_mute_clear_active_voices() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        synth.play_victory();
        synth.play_explosion();
        synth.play_powerup();
        synth.silence();
        let mut buf = [[99i16; 2]; 64];
        synth.mix_stereo_i16(&mut buf);
        assert_eq!(buf, [[0, 0]; 64]);

        synth.play_powerup();
        synth.flip_mute();
        synth.flip_mute();
        synth.mix_stereo_i16(&mut buf);
        assert_eq!(buf, [[0, 0]; 64]);
    }

    #[test]
    fn explosion_is_deep_punchy_darkening_rumble_without_high_freq_rattle() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        synth.play_explosion();

        let total = EXPLOSION_TOTAL_SAMPLES as usize;
        let impact_end = (AUDIO_SAMPLE_RATE_HZ as usize * 120) / 1000;
        let mid_end = (AUDIO_SAMPLE_RATE_HZ as usize * 300) / 1000;

        let mut chunk = [[0i16; 2]; 256];
        let mut idx = 0usize;
        let mut first_abs = 0u16;
        let mut peak = 0u16;
        let mut tail_silent = true;

        let mut impact_sq = 0u64;
        let mut mid_sq = 0u64;
        let mut tail_sq = 0u64;
        let mut early_crossings = 0u64;
        let mut tail_crossings = 0u64;
        let mut prev_sample = 0i16;

        while idx < total + 256 {
            synth.mix_stereo_i16(&mut chunk);
            for &[s, _] in &chunk {
                if idx == 0 {
                    first_abs = s.unsigned_abs();
                }
                if idx < total {
                    let abs = s.unsigned_abs();
                    if abs > peak {
                        peak = abs;
                    }
                    let sq = (i64::from(s) * i64::from(s)) as u64;
                    let crossed = idx > 0 && ((prev_sample >= 0) != (s >= 0));
                    if idx < impact_end {
                        impact_sq += sq;
                        if crossed {
                            early_crossings += 1;
                        }
                    } else if idx < mid_end {
                        mid_sq += sq;
                    } else {
                        tail_sq += sq;
                        if crossed {
                            tail_crossings += 1;
                        }
                    }
                } else if s != 0 {
                    tail_silent = false;
                }
                prev_sample = s;
                idx += 1;
            }
        }

        // Click-free soft attack on sample 0, bounded peak, and clean silence after completion.
        assert!(first_abs < 600, "initial sample too loud: {first_abs}");
        assert!(peak >= 6_000, "explosion peak too quiet: {peak}");
        assert!(
            peak <= 16_000,
            "explosion peak exceeded soft ceiling: {peak}"
        );
        assert!(tail_silent, "explosion did not reach clean silence");

        // Mean squared energy must decay smoothly from impact -> mid -> tail.
        let e_impact = impact_sq / impact_end as u64;
        let e_mid = mid_sq / (mid_end - impact_end) as u64;
        let e_tail = tail_sq / (total - mid_end) as u64;
        assert!(
            e_impact > e_mid && e_mid > e_tail && e_tail > 0,
            "expected smooth impact -> mid -> tail decay: {e_impact}, {e_mid}, {e_tail}"
        );

        // Zero-crossing rate proxy: unfiltered 12 kHz LFSR noise has ~6000 Hz ZCR; our low-passed
        // explosion must stay deep and darken further into the rumble tail.
        let early_zcr =
            ((early_crossings * AUDIO_SAMPLE_RATE_HZ as u64) / (2 * impact_end as u64)) as u32;
        let tail_zcr = ((tail_crossings * AUDIO_SAMPLE_RATE_HZ as u64)
            / (2 * (total - mid_end) as u64)) as u32;
        assert!(
            early_zcr < 1_000,
            "early explosion too bright/tinny: {early_zcr} Hz"
        );
        assert!(
            tail_zcr < early_zcr && tail_zcr < 400,
            "explosion tail should darken into deep rumble: early={early_zcr} Hz, tail={tail_zcr} Hz"
        );
    }

    #[test]
    fn hurry_up_is_dramatic_multi_step_rising_tension_fanfare() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        // Must play on the dedicated fanfare channel alongside an active explosion.
        synth.play_explosion();
        synth.play_hurry_up();
        assert!(matches!(synth.fanfare, FanfareVoice::HurryUp(_)));

        // Lower-priority bomb place must not interrupt the dramatic Hurry Up fanfare.
        synth.play_bomb_place();
        assert!(matches!(synth.fanfare, FanfareVoice::HurryUp(_)));

        // Isolate HurryUp alone for spectral & envelope verification.
        synth.silence();
        synth.play_hurry_up();

        let total = HURRY_UP_TOTAL_SAMPLES as usize;
        let first_step = HURRY_UP_STEP_SAMPLES as usize;
        let climax_start = (HURRY_UP_NOTES.len() - 1) * first_step;
        let climax_end = climax_start + first_step;

        let mut chunk = [[0i16; 2]; 256];
        let mut idx = 0usize;
        let mut first_abs = 0u16;
        let mut peak = 0u16;
        let mut tail_silent = true;
        let mut early_crossings = 0u64;
        let mut climax_crossings = 0u64;
        let mut prev_sample = 0i16;

        while idx < total + 256 {
            synth.mix_stereo_i16(&mut chunk);
            for &[s, _] in &chunk {
                if idx == 0 {
                    first_abs = s.unsigned_abs();
                }
                if idx < total {
                    peak = peak.max(s.unsigned_abs());
                    let crossed = idx > 0 && ((prev_sample >= 0) != (s >= 0));
                    if idx < first_step && crossed {
                        early_crossings += 1;
                    } else if idx >= climax_start && idx < climax_end && crossed {
                        climax_crossings += 1;
                    }
                } else if s != 0 {
                    tail_silent = false;
                }
                prev_sample = s;
                idx += 1;
            }
        }

        assert!(first_abs < 500, "initial sample too loud: {first_abs}");
        assert!(peak >= 4_000, "hurry up peak too quiet: {peak}");
        assert!(peak <= 16_000, "hurry up peak exceeded ceiling: {peak}");
        assert!(tail_silent, "hurry up fanfare did not end in clean silence");
        assert!(
            climax_crossings > early_crossings,
            "hurry up pitch must climb dramatically into climax: early={early_crossings}, climax={climax_crossings}"
        );
    }
}
