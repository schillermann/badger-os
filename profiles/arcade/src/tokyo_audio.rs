//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Tokyo Rain & Neon Ramen Stand Lo-Fi
//! synthesizer (`48 kHz` stereo PCM) for the Badger Arcade Tokyo screensaver:
//! - Warm 4-voice Lo-Fi Rhodes electric piano chords with gentle vinyl pitch wobble
//! - Mellow late-night Tokyo jazz/pentatonic melody voice & deep rounded sub-bass
//! - Relaxed dusty boom-bap beat (soft kick, brushed rimshot, subtle hi-hat)
//! - Continuous stereo rainfall bed with soft filtered raindrop plinks
//! - Dynamic stereo ambient FX: sizzling wok/broth steam, distant passing Shinkansen whoosh,
//!   umbrella rain patter, and cute alley cat / badger visitor chirps.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use crate::screensaver::Rng32;
use crate::screensaver_audio::{StereoPan, WAVE_TRI};

/// Number of rotating late-night Tokyo Lo-Fi chord progressions.
pub(crate) const TOKYO_TRACK_COUNT: usize = 3;

/// Number of 8th-note steps per bar (`8` steps = 1 bar of 4/4).
const STEPS_PER_BAR: usize = 8;

/// Number of bars per Lo-Fi progression.
const BARS_PER_TRACK: usize = 4;

/// Number of 4-bar repetitions before rotating to the next late-night Lo-Fi progression.
const REPEATS_PER_TRACK: u8 = 2;

/// 8th-note step duration at ~75 BPM (`400 ms` = `19_200` samples at `48 kHz`).
const STEP_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 40) / 100;

/// Soft Lo-Fi kick duration (~120 ms).
const KICK_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 12) / 100;

/// Brushed rimshot / dusty snare duration (~75 ms).
const SNARE_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 75) / 1000;

/// Soft dusty hi-hat tick duration (~30 ms).
const HAT_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 30) / 1000;

/// One-shot ambient FX kind triggered by [`crate::tokyo_screensaver::TokyoScene`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TokyoFxKind {
    /// Warm broth/wok sizzle rising from the ramen stall.
    WokSizzle,
    /// Distant Shinkansen / elevated monorail whooshing across the viaduct.
    TrainPass { from_left: bool },
    /// Soft rain pattering on a passing pedestrian's umbrella.
    UmbrellaPatter,
    /// Gentle double-note chirp/meow from the alley cat or little badger visitor.
    VisitorChirp { is_badger: bool },
}

/// One 4-voice Lo-Fi Rhodes chord voicing + sub-bass root frequency in Hz.
#[derive(Clone, Copy)]
struct LofiChord {
    notes_hz: [u16; 4],
    bass_hz: u16,
}

impl LofiChord {
    const fn new(notes_hz: [u16; 4], bass_hz: u16) -> Self {
        Self { notes_hz, bass_hz }
    }
}

/// One 8-step Lo-Fi bar pairing a Rhodes jazz chord with a sparse bell-like melody line (`0` = rest).
#[derive(Clone, Copy)]
struct LofiBar {
    chord: LofiChord,
    melody_hz: [u16; STEPS_PER_BAR],
}

impl LofiBar {
    const fn new(chord: LofiChord, melody_hz: [u16; STEPS_PER_BAR]) -> Self {
        Self { chord, melody_hz }
    }
}

// Warm Tokyo midnight jazz-hop chord voicings (Hz):
const CHORD_DM9: LofiChord = LofiChord::new([294, 349, 440, 523], 73);
const CHORD_G13: LofiChord = LofiChord::new([247, 330, 392, 440], 98);
const CHORD_CMAJ9: LofiChord = LofiChord::new([262, 330, 392, 494], 65);
const CHORD_A7B9: LofiChord = LofiChord::new([220, 277, 330, 466], 110);

const CHORD_FMAJ7: LofiChord = LofiChord::new([262, 330, 349, 440], 87);
const CHORD_EM7: LofiChord = LofiChord::new([247, 294, 330, 392], 82);
const CHORD_AM9: LofiChord = LofiChord::new([220, 262, 330, 494], 110);
const CHORD_D9: LofiChord = LofiChord::new([262, 294, 370, 440], 73);
const CHORD_GMAJ7: LofiChord = LofiChord::new([247, 294, 370, 392], 98);
const CHORD_E7ALT: LofiChord = LofiChord::new([247, 311, 392, 466], 82);

/// Three rotating 4-bar late-night Tokyo Lo-Fi progressions.
const TOKYO_TRACKS: [[LofiBar; BARS_PER_TRACK]; TOKYO_TRACK_COUNT] = [
    // Track 0: "Shinjuku Drizzle" — Dm9 -> G13 -> Cmaj9 -> A7b9
    [
        LofiBar::new(CHORD_DM9, [659, 0, 587, 523, 0, 440, 523, 0]),
        LofiBar::new(CHORD_G13, [587, 0, 523, 440, 0, 392, 440, 0]),
        LofiBar::new(CHORD_CMAJ9, [659, 0, 784, 659, 0, 587, 523, 0]),
        LofiBar::new(CHORD_A7B9, [523, 0, 440, 0, 392, 0, 440, 0]),
    ],
    // Track 1: "Yatai Lanterns" — Fmaj7 -> Em7 -> Dm9 -> G13
    [
        LofiBar::new(CHORD_FMAJ7, [698, 0, 659, 523, 0, 440, 0, 523]),
        LofiBar::new(CHORD_EM7, [587, 0, 523, 494, 0, 392, 0, 440]),
        LofiBar::new(CHORD_DM9, [523, 0, 587, 659, 0, 523, 440, 0]),
        LofiBar::new(CHORD_G13, [494, 0, 440, 392, 0, 440, 494, 0]),
    ],
    // Track 2: "Last Train Home" — Am9 -> D9 -> Gmaj7 -> E7alt
    [
        LofiBar::new(CHORD_AM9, [659, 0, 587, 494, 0, 440, 494, 0]),
        LofiBar::new(CHORD_D9, [587, 0, 523, 440, 0, 370, 440, 0]),
        LofiBar::new(CHORD_GMAJ7, [587, 0, 659, 740, 0, 587, 494, 0]),
        LofiBar::new(CHORD_E7ALT, [494, 0, 440, 0, 392, 0, 440, 0]),
    ],
];

/// Converts a frequency in Hz into a 32-bit phase increment at `48 kHz`.
#[inline]
const fn phase_inc_hz(hz: u32) -> u32 {
    if hz == 0 {
        return 0;
    }
    (((hz as u64) << 32) / (AUDIO_SAMPLE_RATE_HZ as u64)) as u32
}

/// Samples the warm 32-entry sine-like wavetable from the upper 5 bits of `phase`.
#[inline]
const fn sample_tri(phase: u32) -> i32 {
    WAVE_TRI[(phase >> 27) as usize] as i32
}

/// One warm Lo-Fi Rhodes electric piano chord voice with gentle tine bell attack & smooth decay.
#[derive(Clone, Copy, Debug)]
struct RhodesVoice {
    phase: u32,
    inc: u32,
    env: u32,
    pan: StereoPan,
}

impl RhodesVoice {
    const fn silent(pan: StereoPan) -> Self {
        Self {
            phase: 0,
            inc: 0,
            env: 0,
            pan,
        }
    }

    fn strike(&mut self, hz: u16) {
        self.inc = phase_inc_hz(u32::from(hz));
        self.env = 48_000;
    }

    fn next_stereo(&mut self, wobble_delta: i32) -> [i32; 2] {
        if self.env == 0 || self.inc == 0 {
            return [0, 0];
        }
        let modulated_inc = self.inc.wrapping_add(wobble_delta as u32);
        self.phase = self.phase.wrapping_add(modulated_inc);

        // Warm fundamental + gentle 2nd-harmonic bell tine that fades faster than the body.
        let fund = sample_tri(self.phase);
        let tine = sample_tri(self.phase.wrapping_mul(2)) >> 2;
        let tine_weight = if self.env > 30_000 { 2 } else { 1 };

        // Soft envelope scaling (`0..=28`).
        let amp = ((self.env >> 11) as i32).min(24);
        self.env = self.env.saturating_sub(1);

        let mono = ((fund + ((tine * tine_weight) >> 1)) * amp) >> 3;
        self.pan.apply(mono)
    }
}

/// Mellow high-register Lo-Fi melody voice with soft bell shimmer.
#[derive(Clone, Copy, Debug)]
struct MelodyVoice {
    phase: u32,
    inc: u32,
    env: u32,
    pan: StereoPan,
}

impl MelodyVoice {
    const fn silent() -> Self {
        Self {
            phase: 0,
            inc: 0,
            env: 0,
            pan: StereoPan::clamped(148),
        }
    }

    fn trigger(&mut self, hz: u16, pan: StereoPan) {
        self.inc = phase_inc_hz(u32::from(hz));
        self.env = 22_000;
        self.pan = pan;
    }

    fn next_stereo(&mut self, wobble_delta: i32) -> [i32; 2] {
        if self.env == 0 || self.inc == 0 {
            return [0, 0];
        }
        self.phase = self
            .phase
            .wrapping_add(self.inc.wrapping_add(wobble_delta as u32));
        let fund = sample_tri(self.phase);
        let harmonic = sample_tri(self.phase.wrapping_mul(3)) >> 3;
        let amp = ((self.env >> 9) as i32).min(36);
        self.env = self.env.saturating_sub(1);
        let mono = ((fund + harmonic) * amp) >> 3;
        self.pan.apply(mono)
    }
}

/// Continuous stereo Tokyo rainfall bed with soft low-pass filtered patter and gentle plinks.
#[derive(Clone, Copy, Debug)]
struct RainBed {
    rng: Rng32,
    lp_left: i32,
    lp_right: i32,
    plink_phase: u32,
    plink_inc: u32,
    plink_env: u32,
    plink_pan: StereoPan,
}

impl RainBed {
    const fn new(seed: u32) -> Self {
        Self {
            rng: Rng32::new(seed),
            lp_left: 0,
            lp_right: 0,
            plink_phase: 0,
            plink_inc: 0,
            plink_env: 0,
            plink_pan: StereoPan::clamped(128),
        }
    }

    fn next_stereo(&mut self) -> [i32; 2] {
        // Two independent soft filtered noise channels for wide stereo rain patter.
        let n_l = (self.rng.next_u32() as i32) >> 22;
        let n_r = (self.rng.next_u32() as i32) >> 22;
        self.lp_left = ((self.lp_left * 7) + n_l) >> 3;
        self.lp_right = ((self.lp_right * 7) + n_r) >> 3;

        let mut left = self.lp_left >> 1;
        let mut right = self.lp_right >> 1;

        // Occasional delicate water droplet plink on the ramen stall awning.
        if self.plink_env == 0 && (self.rng.next_u32() & 0x3FFF) == 0 {
            let hz = 1_100 + (self.rng.next_u32() % 900);
            self.plink_inc = phase_inc_hz(hz);
            self.plink_env = 1_400;
            self.plink_pan = StereoPan::clamped(32 + (self.rng.next_u32() % 192) as u16);
        }

        if self.plink_env > 0 {
            self.plink_phase = self.plink_phase.wrapping_add(self.plink_inc);
            let s = (sample_tri(self.plink_phase) * ((self.plink_env >> 6) as i32)) >> 4;
            let [pl, pr] = self.plink_pan.apply(s);
            left += pl >> 1;
            right += pr >> 1;
            self.plink_env -= 1;
        }

        [left, right]
    }
}

/// Active one-shot Tokyo alley ambient FX voice.
#[derive(Clone, Copy, Debug)]
struct ActiveTokyoFx {
    kind: TokyoFxKind,
    pan: StereoPan,
    sample: u32,
    duration: u32,
    phase: u32,
    lp: i32,
}

impl ActiveTokyoFx {
    fn start(kind: TokyoFxKind, pan: StereoPan) -> Self {
        let duration = match kind {
            TokyoFxKind::WokSizzle => (AUDIO_SAMPLE_RATE_HZ * 9) / 10,
            TokyoFxKind::TrainPass { .. } => AUDIO_SAMPLE_RATE_HZ * 3,
            TokyoFxKind::UmbrellaPatter => (AUDIO_SAMPLE_RATE_HZ * 7) / 10,
            TokyoFxKind::VisitorChirp { .. } => (AUDIO_SAMPLE_RATE_HZ * 45) / 100,
        };
        Self {
            kind,
            pan,
            sample: 0,
            duration,
            phase: 0,
            lp: 0,
        }
    }

    fn next_stereo(&mut self, rng: &mut Rng32) -> Option<[i32; 2]> {
        if self.sample >= self.duration {
            return None;
        }
        let s = self.sample;
        let dur = self.duration;
        self.sample += 1;

        // Smooth triangle rise/fall envelope (`0..=256`).
        let half = (dur / 2).max(1);
        let dist = s.abs_diff(half);
        let env = (((half.saturating_sub(dist)) * 256) / half) as i32;

        match self.kind {
            TokyoFxKind::WokSizzle => {
                // High-passed warm broth/wok sizzle hiss.
                let raw = (rng.next_u32() as i32) >> 21;
                let hp = raw - self.lp;
                self.lp = ((self.lp * 3) + raw) >> 2;
                let mono = (hp * env) >> 8;
                Some(self.pan.apply(mono))
            }
            TokyoFxKind::TrainPass { from_left } => {
                // Distant elevated Shinkansen whoosh panning smoothly across the stereo field.
                let raw = (rng.next_u32() as i32) >> 21;
                self.lp = ((self.lp * 15) + raw) >> 4;
                // Gentle electric motor hum beneath the rail rumble.
                self.phase = self.phase.wrapping_add(phase_inc_hz(140));
                let hum = sample_tri(self.phase) >> 1;
                let mono = ((self.lp + hum) * env) >> 7;
                let progress = ((s * 256) / dur.max(1)) as u16;
                let sweep_pan = if from_left {
                    StereoPan::clamped(progress)
                } else {
                    StereoPan::clamped(256u16.saturating_sub(progress))
                };
                Some(sweep_pan.apply(mono))
            }
            TokyoFxKind::UmbrellaPatter => {
                let raw = (rng.next_u32() as i32) >> 22;
                self.lp = ((self.lp * 5) + raw) >> 3;
                let mono = (self.lp * env) >> 8;
                Some(self.pan.apply(mono))
            }
            TokyoFxKind::VisitorChirp { is_badger } => {
                // Cute soft rising-then-falling cat meow or playful double badger chirp.
                let (base_hz, bend_hz) = if is_badger {
                    // Playful two-syllable badger chirp.
                    let second = s > dur / 2;
                    if second {
                        (520u32, 140u32)
                    } else {
                        (440u32, 120u32)
                    }
                } else {
                    // Soft gentle alley cat meow.
                    (620u32, 180u32)
                };
                let hz = base_hz + ((bend_hz * (env as u32)) >> 8);
                self.phase = self.phase.wrapping_add(phase_inc_hz(hz));
                let tone = sample_tri(self.phase);
                let mono = (tone * env) >> 6;
                Some(self.pan.apply(mono))
            }
        }
    }
}

/// Zero-heap, `#![no_std]` Tokyo Rain & Neon Ramen Stand Lo-Fi stereo synthesizer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TokyoAudioSynth {
    track_idx: usize,
    bar_idx: usize,
    step_idx: usize,
    repeat_idx: u8,
    step_sample: u32,
    wobble_phase: u32,
    rhodes: [RhodesVoice; 4],
    melody: MelodyVoice,
    bass_phase: u32,
    bass_inc: u32,
    bass_env: u32,
    kick_phase: u32,
    kick_sample: u32,
    snare_sample: u32,
    hat_sample: u32,
    rain: RainBed,
    fx_rng: Rng32,
    active_fx: Option<ActiveTokyoFx>,
}

impl TokyoAudioSynth {
    /// Creates a Tokyo Lo-Fi synth starting on `initial_track % TOKYO_TRACK_COUNT`.
    #[must_use]
    pub(crate) const fn with_track(initial_track: usize) -> Self {
        Self {
            track_idx: initial_track % TOKYO_TRACK_COUNT,
            bar_idx: 0,
            step_idx: 0,
            repeat_idx: 0,
            step_sample: 0,
            wobble_phase: 0,
            rhodes: [
                RhodesVoice::silent(StereoPan::clamped(96)),
                RhodesVoice::silent(StereoPan::clamped(116)),
                RhodesVoice::silent(StereoPan::clamped(140)),
                RhodesVoice::silent(StereoPan::clamped(160)),
            ],
            melody: MelodyVoice::silent(),
            bass_phase: 0,
            bass_inc: 0,
            bass_env: 0,
            kick_phase: 0,
            kick_sample: KICK_SAMPLES,
            snare_sample: SNARE_SAMPLES,
            hat_sample: HAT_SAMPLES,
            rain: RainBed::new(0x70C7_0A11),
            fx_rng: Rng32::new(0x5241_4D4E),
            active_fx: None,
        }
    }

    /// Triggers a one-shot Tokyo alley ambient sound effect panned at `pan`.
    pub(crate) fn trigger_fx(&mut self, kind: TokyoFxKind, pan: StereoPan) {
        self.active_fx = Some(ActiveTokyoFx::start(kind, pan));
    }

    fn trigger_current_step(&mut self) {
        let bar = TOKYO_TRACKS[self.track_idx][self.bar_idx];

        // Strike warm Lo-Fi Rhodes chord on beat 1 (step 0) and a gentle re-voicing on step 5.
        if self.step_idx == 0 || self.step_idx == 5 {
            for (voice, &hz) in self.rhodes.iter_mut().zip(bar.chord.notes_hz.iter()) {
                voice.strike(hz);
            }
        }

        // Warm sub-bass on steps 0 and 4.
        if self.step_idx == 0 || self.step_idx == 4 {
            self.bass_inc = phase_inc_hz(u32::from(bar.chord.bass_hz));
            self.bass_env = 28_000;
        }

        // Mellow bell melody note.
        let mel_hz = bar.melody_hz[self.step_idx];
        if mel_hz != 0 {
            let pan = if self.step_idx % 2 == 0 {
                StereoPan::clamped(112)
            } else {
                StereoPan::clamped(152)
            };
            self.melody.trigger(mel_hz, pan);
        }

        // Relaxed boom-bap Lo-Fi drum pattern.
        match self.step_idx {
            0 | 3 => {
                self.kick_sample = 0;
                self.kick_phase = 0;
                self.hat_sample = 0;
            }
            2 | 6 => {
                self.snare_sample = 0;
                self.hat_sample = 0;
            }
            1 | 4 | 5 | 7 => {
                self.hat_sample = 0;
            }
            _ => {}
        }
    }

    fn advance_step(&mut self) {
        self.step_idx += 1;
        if self.step_idx >= STEPS_PER_BAR {
            self.step_idx = 0;
            self.bar_idx += 1;
            if self.bar_idx >= BARS_PER_TRACK {
                self.bar_idx = 0;
                self.repeat_idx += 1;
                if self.repeat_idx >= REPEATS_PER_TRACK {
                    self.repeat_idx = 0;
                    self.track_idx = (self.track_idx + 1) % TOKYO_TRACK_COUNT;
                }
            }
        }
    }

    fn next_drums(&mut self) -> [i32; 2] {
        let mut mono = 0i32;

        // Soft warm Lo-Fi kick.
        if self.kick_sample < KICK_SAMPLES {
            let rem = KICK_SAMPLES - self.kick_sample;
            let hz = 46 + (rem * 55) / KICK_SAMPLES;
            self.kick_phase = self.kick_phase.wrapping_add(phase_inc_hz(hz));
            let env = ((rem * 20) / KICK_SAMPLES) as i32;
            mono += (sample_tri(self.kick_phase) * env) >> 3;
            self.kick_sample += 1;
        }

        // Brushed dusty rimshot/snare.
        if self.snare_sample < SNARE_SAMPLES {
            let rem = SNARE_SAMPLES - self.snare_sample;
            let noise = (self.fx_rng.next_u32() as i32) >> 22;
            let env = ((rem * 16) / SNARE_SAMPLES) as i32;
            mono += (noise * env) >> 4;
            self.snare_sample += 1;
        }

        // Subtle hi-hat tick.
        let mut hat = 0i32;
        if self.hat_sample < HAT_SAMPLES {
            let rem = HAT_SAMPLES - self.hat_sample;
            let noise = (self.fx_rng.next_u32() as i32) >> 23;
            let env = ((rem * 10) / HAT_SAMPLES) as i32;
            hat = (noise * env) >> 4;
            self.hat_sample += 1;
        }

        [mono + (hat >> 1), mono + hat]
    }
}

impl AudioSource for TokyoAudioSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        for frame in out.iter_mut() {
            if self.step_sample == 0 {
                self.trigger_current_step();
            }
            self.step_sample += 1;
            if self.step_sample >= STEP_SAMPLES {
                self.step_sample = 0;
                self.advance_step();
            }

            // Very subtle ~0.6 Hz vinyl tape pitch wobble.
            self.wobble_phase = self.wobble_phase.wrapping_add(53_687);
            let wobble = sample_tri(self.wobble_phase) * 140;

            let mut left = 0i32;
            let mut right = 0i32;

            // 1. Warm 4-voice Lo-Fi Rhodes electric piano chords.
            for voice in &mut self.rhodes {
                let [vl, vr] = voice.next_stereo(wobble);
                left += vl;
                right += vr;
            }

            // 2. Mellow Lo-Fi melody.
            let [ml, mr] = self.melody.next_stereo(wobble);
            left += ml;
            right += mr;

            // 3. Rounded sub-bass.
            if self.bass_env > 0 && self.bass_inc != 0 {
                self.bass_phase = self.bass_phase.wrapping_add(self.bass_inc);
                let amp = ((self.bass_env >> 10) as i32).min(24);
                let bass = (sample_tri(self.bass_phase) * amp) >> 3;
                left += bass;
                right += bass;
                self.bass_env -= 1;
            }

            // 4. Chill boom-bap drums.
            let [dl, dr] = self.next_drums();
            left += dl;
            right += dr;

            // 5. Continuous stereo rainfall bed.
            let [rl, rr] = self.rain.next_stereo();
            left += rl;
            right += rr;

            // 6. Optional active Tokyo alley ambient FX.
            if let Some(mut fx) = self.active_fx {
                if let Some([fl, fr]) = fx.next_stereo(&mut self.fx_rng) {
                    left += fl;
                    right += fr;
                    self.active_fx = Some(fx);
                } else {
                    self.active_fx = None;
                }
            }

            // Soft gain scaling & clamping into 16-bit stereo PCM.
            let out_l = (left * 6).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            let out_r = (right * 6).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            *frame = [out_l, out_r];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesizes_audible_stereo_tokyo_lofi_rain_and_ambient_fx() {
        let mut synth = TokyoAudioSynth::with_track(0);
        synth.trigger_fx(TokyoFxKind::WokSizzle, StereoPan::clamped(128));

        let mut buf = [[0i16; 2]; 512];
        let mut peak = 0u16;
        let mut stereo_diff = false;

        for _ in 0..20 {
            synth.mix_stereo_i16(&mut buf);
            for &[l, r] in &buf {
                peak = peak.max(l.unsigned_abs()).max(r.unsigned_abs());
                if l != r {
                    stereo_diff = true;
                }
            }
        }

        assert!(
            peak > 1_200,
            "Tokyo Lo-Fi & rain audio must be clearly audible (peak={peak})"
        );
        assert!(stereo_diff, "Tokyo Lo-Fi chords and rain must be stereo");

        // Trigger Shinkansen pass and visitor chirp cleanly without panicking.
        synth.trigger_fx(
            TokyoFxKind::TrainPass { from_left: true },
            StereoPan::clamped(64),
        );
        synth.mix_stereo_i16(&mut buf);
        synth.trigger_fx(
            TokyoFxKind::VisitorChirp { is_badger: true },
            StereoPan::clamped(192),
        );
        synth.mix_stereo_i16(&mut buf);
    }
}
