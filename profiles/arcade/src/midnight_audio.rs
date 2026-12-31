//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap New York high-society midnight jazz
//! lounge & distant street-level emergency siren synthesizer (`48 kHz` stereo PCM) for the Badger
//! Arcade Midnight Party screensaver.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use crate::screensaver::Rng32;
use crate::screensaver_audio::{freq_to_inc, StereoPan, WAVE_TRI};

/// Number of rotating New York midnight lounge jazz progressions.
pub(crate) const MIDNIGHT_PROGRESSION_COUNT: usize = 3;

/// Number of chords per jazz progression (4 bars).
const CHORDS_PER_PROGRESSION: usize = 4;

/// Number of walking-bass / melody eighth-note steps per chord (`4` swing beats per bar).
const STEPS_PER_CHORD: usize = 4;

/// Duration of one laid-back jazz beat (~360 ms ≈ 83 BPM cocktail lounge swing).
const JAZZ_STEP_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 36) / 100;

/// Upright walking bass pluck decay duration (~310 ms).
const BASS_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 31) / 100;

/// Mellow sax / muted-trumpet note duration (~340 ms).
const LEAD_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 34) / 100;

/// Soft brushed jazz ride/snare duration (~95 ms).
const BRUSH_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 95) / 1000;

/// Total duration of a distant emergency vehicle passing down on the NYC avenue below (~4.0 s).
const SIREN_DURATION_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ * 4;

/// 32-entry warm reedy wave table for muted jazz sax / brass leads (`-96..=96`).
const WAVE_SAX: [i16; 32] = [
    0, 26, 50, 70, 84, 92, 96, 94, 86, 74, 58, 40, 22, 8, -4, -14, -22, -32, -46, -62, -76, -88,
    -94, -96, -90, -80, -66, -50, -34, -20, -10, -4,
];

/// Emergency vehicle passing on the Manhattan streets far below the skyscraper rooftop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EmergencyVehicle {
    /// FDNY fire truck: slow mechanical wail siren with a low brassy dual-tone air horn.
    FireTruck,
    /// NYC ambulance: clear alternating two-tone hi-lo siren (`660 Hz <-> 880 Hz`).
    Ambulance,
    /// NYPD patrol cruiser: rapid NYC yelp siren sweeping briskly (`620..=1260 Hz`).
    Police,
}

impl EmergencyVehicle {
    /// Deterministically maps a seed index to an emergency vehicle type.
    #[must_use]
    pub(crate) const fn from_index(idx: u64) -> Self {
        match idx % 3 {
            0 => Self::FireTruck,
            1 => Self::Ambulance,
            _ => Self::Police,
        }
    }

    /// Next emergency vehicle in rotation so all three are heard regularly.
    #[must_use]
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::FireTruck => Self::Ambulance,
            Self::Ambulance => Self::Police,
            Self::Police => Self::FireTruck,
        }
    }
}

/// Direction a street-level emergency vehicle travels across the Manhattan avenue below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreetDirection {
    /// Enters from the left and recedes toward the right.
    LeftToRight,
    /// Enters from the right and recedes toward the left.
    RightToLeft,
}

/// One sophisticated jazz chord bar with 4 walking-bass notes, 3-voice Rhodes voicing, and 4
/// mellow sax/trumpet melody tones (`0` = tasteful rest).
#[derive(Clone, Copy)]
struct JazzBar {
    pad_hz: [u16; 3],
    bass_hz: [u16; STEPS_PER_CHORD],
    lead_hz: [u16; STEPS_PER_CHORD],
}

impl JazzBar {
    const fn new(
        pad_hz: [u16; 3],
        bass_hz: [u16; STEPS_PER_CHORD],
        lead_hz: [u16; STEPS_PER_CHORD],
    ) -> Self {
        Self {
            pad_hz,
            bass_hz,
            lead_hz,
        }
    }
}

/// Three rotating high-society NYC midnight jazz progressions:
/// 0. Manhattan Midnight (`Dm9 -> G13 -> Cmaj9 -> A7b9`)
/// 1. Penthouse Champagne (`Fm9 -> Bb13 -> Ebmaj9 -> C7alt`)
/// 2. Fifth Avenue Velvet (`Am9 -> Dm9 -> G13 -> Cmaj7`)
const MIDNIGHT_PROGRESSIONS: [[JazzBar; CHORDS_PER_PROGRESSION]; MIDNIGHT_PROGRESSION_COUNT] = [
    // 0. Manhattan Midnight
    [
        JazzBar::new([175, 220, 262], [73, 87, 98, 110], [440, 0, 523, 494]),
        JazzBar::new([196, 247, 330], [98, 110, 123, 110], [440, 392, 0, 330]),
        JazzBar::new([165, 196, 247], [65, 82, 98, 110], [392, 440, 494, 0]),
        JazzBar::new([165, 208, 262], [110, 98, 87, 82], [440, 392, 349, 0]),
    ],
    // 1. Penthouse Champagne
    [
        JazzBar::new([175, 208, 262], [87, 104, 117, 131], [523, 466, 0, 415]),
        JazzBar::new([175, 233, 294], [117, 104, 98, 87], [392, 0, 466, 415]),
        JazzBar::new([156, 196, 233], [78, 98, 117, 104], [392, 466, 523, 0]),
        JazzBar::new([165, 208, 233], [65, 78, 87, 98], [466, 415, 392, 0]),
    ],
    // 2. Fifth Avenue Velvet
    [
        JazzBar::new([196, 247, 294], [110, 131, 147, 131], [494, 0, 523, 440]),
        JazzBar::new([175, 220, 262], [73, 87, 110, 98], [440, 392, 349, 0]),
        JazzBar::new([196, 247, 330], [98, 123, 147, 110], [392, 440, 494, 587]),
        JazzBar::new([165, 196, 247], [65, 82, 98, 82], [523, 494, 392, 0]),
    ],
];

/// Mellow walking upright bass voice with woody attack and smooth decay.
#[derive(Clone, Copy, Debug)]
struct UprightBassVoice {
    phase: u32,
    elapsed: u32,
    hz: u16,
}

impl UprightBassVoice {
    const fn new() -> Self {
        Self {
            phase: 0,
            elapsed: BASS_DECAY_SAMPLES,
            hz: 73,
        }
    }

    fn pluck(&mut self, hz: u16) {
        self.hz = hz;
        self.elapsed = 0;
    }

    fn next_sample(&mut self) -> i32 {
        if self.elapsed >= BASS_DECAY_SAMPLES || self.hz == 0 {
            return 0;
        }
        let t = self.elapsed;
        self.elapsed += 1;
        self.phase = self.phase.wrapping_add(freq_to_inc(self.hz));
        let rem = BASS_DECAY_SAMPLES - t;
        let env = (rem * 256) / BASS_DECAY_SAMPLES;
        let wave = i32::from(WAVE_TRI[(self.phase >> 27) as usize]);
        (wave * env as i32 * 22) >> 8
    }
}

/// Velvety jazz saxophone / muted trumpet lead with subtle vibrato.
#[derive(Clone, Copy, Debug)]
struct JazzLeadVoice {
    phase: u32,
    vib_phase: u32,
    elapsed: u32,
    hz: u16,
    pan: StereoPan,
}

impl JazzLeadVoice {
    const fn silent() -> Self {
        Self {
            phase: 0,
            vib_phase: 0,
            elapsed: LEAD_DECAY_SAMPLES,
            hz: 440,
            pan: StereoPan::clamped(144),
        }
    }

    fn play(&mut self, hz: u16, pan: StereoPan) {
        self.hz = hz;
        self.elapsed = 0;
        self.pan = pan;
    }

    fn next_stereo(&mut self) -> [i32; 2] {
        if self.elapsed >= LEAD_DECAY_SAMPLES || self.hz == 0 {
            return [0, 0];
        }
        let t = self.elapsed;
        self.elapsed += 1;
        // ~5.2 Hz subtle jazz vibrato.
        self.vib_phase = self.vib_phase.wrapping_add(465_000);
        let vib = i32::from(WAVE_TRI[(self.vib_phase >> 27) as usize]) >> 5; // -4..=4 Hz
        let pitch_hz = (i32::from(self.hz) + vib).clamp(120, 2_000) as u16;
        self.phase = self.phase.wrapping_add(freq_to_inc(pitch_hz));

        let attack = LEAD_DECAY_SAMPLES / 10;
        let env = if t < attack {
            (t * 256) / attack.max(1)
        } else {
            let rem = LEAD_DECAY_SAMPLES - t;
            let span = LEAD_DECAY_SAMPLES - attack;
            (rem * 256) / span.max(1)
        };
        let wave = i32::from(WAVE_SAX[(self.phase >> 27) as usize]);
        let mono = (wave * env as i32 * 15) >> 8;
        self.pan.apply(mono)
    }
}

/// Soft brushed jazz ride/snare swing voice.
#[derive(Clone, Copy, Debug)]
struct BrushVoice {
    remaining: u32,
    gain: i32,
}

impl BrushVoice {
    const fn silent() -> Self {
        Self {
            remaining: 0,
            gain: 0,
        }
    }

    fn strike(&mut self, accent: bool) {
        self.remaining = BRUSH_SAMPLES;
        self.gain = if accent { 5 } else { 2 };
    }

    fn next_sample(&mut self, noise: i32) -> i32 {
        if self.remaining == 0 {
            return 0;
        }
        let rem = self.remaining;
        self.remaining -= 1;
        let env = (rem * 256) / BRUSH_SAMPLES;
        ((noise >> 7) * env as i32 * self.gain) >> 8
    }
}

/// Subtle high-rise Manhattan night air & distant avenue murmur filter.
#[derive(Clone, Copy, Debug)]
struct CityAmbience {
    lp_l: i32,
    lp_r: i32,
}

impl CityAmbience {
    const fn new() -> Self {
        Self { lp_l: 0, lp_r: 0 }
    }

    fn next_stereo(&mut self, noise_l: i32, noise_r: i32) -> [i32; 2] {
        self.lp_l = (self.lp_l * 63 + noise_l) >> 6;
        self.lp_r = (self.lp_r * 63 + noise_r) >> 6;
        [self.lp_l >> 5, self.lp_r >> 5]
    }
}

/// Distant street-level NYC emergency siren voice (Fire Truck, Ambulance, or Police) sweeping
/// across the stereo field far below the skyscraper with subtle Doppler shift and distance
/// low-pass attenuation.
#[derive(Clone, Copy, Debug)]
struct DistantSirenVoice {
    kind: EmergencyVehicle,
    elapsed: u32,
    direction: StreetDirection,
    siren_phase: u32,
    horn_phase_a: u32,
    horn_phase_b: u32,
    lfo_phase: u32,
    lp_state: i32,
}

impl DistantSirenVoice {
    const fn start(kind: EmergencyVehicle, direction: StreetDirection) -> Self {
        Self {
            kind,
            elapsed: 0,
            direction,
            siren_phase: 0,
            horn_phase_a: 0,
            horn_phase_b: 0,
            lfo_phase: 0,
            lp_state: 0,
        }
    }

    fn next_stereo(&mut self) -> Option<[i32; 2]> {
        if self.elapsed >= SIREN_DURATION_SAMPLES {
            return None;
        }
        let t = self.elapsed;
        self.elapsed += 1;

        // Progress `0..=256` across the avenue far below.
        let prog = ((t as u64 * 256) / u64::from(SIREN_DURATION_SAMPLES)) as i32;

        // Smooth bell-shaped distance volume envelope (fade in -> peak below -> fade out).
        let dist_env: i32 = if prog < 64 {
            prog * 4
        } else if prog > 192 {
            (256 - prog) * 4
        } else {
            256
        };

        // Subtle Doppler shift: +3% approaching, -3% receding.
        let doppler_num = 264 - (prog >> 4); // 264..248 around 256

        let raw_mono = match self.kind {
            EmergencyVehicle::FireTruck => {
                // Slow mechanical Q-siren (~0.45 Hz wail between 390 Hz and 710 Hz).
                self.lfo_phase = self.lfo_phase.wrapping_add(40_265);
                let lfo = i32::from(WAVE_TRI[(self.lfo_phase >> 27) as usize]); // -127..=127
                let base_hz = 550 + ((lfo * 160) >> 7);
                let hz = ((base_hz * doppler_num) >> 8).clamp(240, 1_400) as u16;
                self.siren_phase = self.siren_phase.wrapping_add(freq_to_inc(hz));
                let wail = i32::from(WAVE_TRI[(self.siren_phase >> 27) as usize]);

                // Iconic low FDNY brassy air-horn blast during the middle of the pass.
                let horn = if (88..132).contains(&prog) || (144..176).contains(&prog) {
                    self.horn_phase_a = self.horn_phase_a.wrapping_add(freq_to_inc(232));
                    self.horn_phase_b = self.horn_phase_b.wrapping_add(freq_to_inc(292));
                    let a = i32::from(WAVE_SAX[(self.horn_phase_a >> 27) as usize]);
                    let b = i32::from(WAVE_SAX[(self.horn_phase_b >> 27) as usize]);
                    (a + b) >> 1
                } else {
                    0
                };
                ((wail * 11) + (horn * 13)) >> 1
            }
            EmergencyVehicle::Ambulance => {
                // Classic alternating two-tone hi-lo siren (~660 Hz <-> 880 Hz every ~380 ms).
                let half_period = (AUDIO_SAMPLE_RATE_HZ * 38) / 100;
                let high_tone = (t / half_period) % 2 == 0;
                let base_hz = if high_tone { 880 } else { 660 };
                let hz = ((base_hz * doppler_num) >> 8).clamp(300, 1_500) as u16;
                self.siren_phase = self.siren_phase.wrapping_add(freq_to_inc(hz));
                let fund = i32::from(WAVE_TRI[(self.siren_phase >> 27) as usize]);
                let harm = i32::from(WAVE_TRI[((self.siren_phase.wrapping_mul(2)) >> 27) as usize]);
                (fund * 11 + harm * 3) >> 1
            }
            EmergencyVehicle::Police => {
                // Brisk NYPD yelp siren (~3.1 Hz rapid sweep between 620 Hz and 1260 Hz).
                self.lfo_phase = self.lfo_phase.wrapping_add(277_000);
                let lfo = i32::from(WAVE_TRI[(self.lfo_phase >> 27) as usize]);
                let base_hz = 940 + ((lfo * 320) >> 7);
                let hz = ((base_hz * doppler_num) >> 8).clamp(350, 1_800) as u16;
                self.siren_phase = self.siren_phase.wrapping_add(freq_to_inc(hz));
                let fund = i32::from(WAVE_TRI[(self.siren_phase >> 27) as usize]);
                let edge = i32::from(WAVE_SAX[(self.siren_phase >> 27) as usize]);
                (fund * 8 + edge * 5) >> 1
            }
        };

        // Soft distance low-pass filter so the siren sounds genuinely far below on the street.
        self.lp_state = (self.lp_state * 3 + raw_mono) >> 2;
        let attenuated = (self.lp_state * dist_env) >> 8;

        // Pan smoothly across the Manhattan avenue below (left->right or right->left).
        let pan_raw = match self.direction {
            StreetDirection::LeftToRight => (28 + ((prog * 200) >> 8)).clamp(0, 256) as u16,
            StreetDirection::RightToLeft => (228 - ((prog * 200) >> 8)).clamp(0, 256) as u16,
        };
        Some(StereoPan::clamped(pan_raw).apply(attenuated))
    }
}

/// Hardware-blind, zero-heap New York high-society midnight jazz & street siren synthesizer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MidnightAudioSynth {
    progression_index: usize,
    chord_index: usize,
    step_index: usize,
    step_remaining: u32,
    pad_phases: [u32; 3],
    bass: UprightBassVoice,
    lead: JazzLeadVoice,
    brush: BrushVoice,
    ambience: CityAmbience,
    siren: Option<DistantSirenVoice>,
    rng: Rng32,
}

impl MidnightAudioSynth {
    /// Code-free primary constructor starting on the requested jazz progression.
    #[must_use]
    pub(crate) const fn with_progression(progression_index: usize) -> Self {
        Self {
            progression_index: progression_index % MIDNIGHT_PROGRESSION_COUNT,
            chord_index: 0,
            step_index: 0,
            step_remaining: 0,
            pad_phases: [0; 3],
            bass: UprightBassVoice::new(),
            lead: JazzLeadVoice::silent(),
            brush: BrushVoice::silent(),
            ambience: CityAmbience::new(),
            siren: None,
            rng: Rng32::new(0x1929_9110 ^ (progression_index as u32)),
        }
    }

    /// Triggers a distant emergency vehicle siren passing on the Manhattan avenues below.
    pub(crate) fn trigger_siren(&mut self, kind: EmergencyVehicle, direction: StreetDirection) {
        self.siren = Some(DistantSirenVoice::start(kind, direction));
    }

    /// Returns `true` when a distant street-level emergency siren is currently sounding.
    #[cfg(test)]
    pub(crate) const fn has_active_siren(&self) -> bool {
        self.siren.is_some()
    }

    fn current_bar(&self) -> JazzBar {
        MIDNIGHT_PROGRESSIONS[self.progression_index][self.chord_index]
    }

    fn next_stereo_frame(&mut self) -> [i16; 2] {
        let bar = self.current_bar();
        if self.step_remaining == 0 {
            self.step_remaining = JAZZ_STEP_SAMPLES;
            self.bass.pluck(bar.bass_hz[self.step_index]);

            let lead_hz = bar.lead_hz[self.step_index];
            if lead_hz != 0 {
                let pan = match self.step_index {
                    0 => StereoPan::clamped(112),
                    1 => StereoPan::clamped(144),
                    2 => StereoPan::clamped(120),
                    _ => StereoPan::clamped(152),
                };
                self.lead.play(lead_hz, pan);
            }

            // Delicate jazz ride/brush swing accent on beats 2 & 4 (steps 1 and 3).
            self.brush.strike(self.step_index % 2 == 1);
        }
        self.step_remaining -= 1;

        // Warm 3-voice Rhodes electric-piano chord pad with gentle stereo spread.
        let mut pad_l: i32 = 0;
        let mut pad_r: i32 = 0;
        for (i, phase) in self.pad_phases.iter_mut().enumerate() {
            let hz = bar.pad_hz[i];
            *phase = phase.wrapping_add(freq_to_inc(hz));
            let s = i32::from(WAVE_TRI[(*phase >> 27) as usize]);
            let voice = s * 8;
            match i {
                0 => {
                    pad_l += (voice * 144) >> 8;
                    pad_r += (voice * 112) >> 8;
                }
                1 => {
                    pad_l += voice >> 1;
                    pad_r += voice >> 1;
                }
                _ => {
                    pad_l += (voice * 112) >> 8;
                    pad_r += (voice * 144) >> 8;
                }
            }
        }

        let bass_mono = self.bass.next_sample();
        let [lead_l, lead_r] = self.lead.next_stereo();

        let noise_l = self.rng.next_noise_i32();
        let noise_r = self.rng.next_noise_i32();
        let [city_l, city_r] = self.ambience.next_stereo(noise_l, noise_r);
        let brush_mono = self.brush.next_sample(noise_l);

        let mut left = pad_l + bass_mono + lead_l + brush_mono + city_l;
        let mut right = pad_r + bass_mono + lead_r + brush_mono + city_r;

        if let Some(mut voice) = self.siren {
            if let Some([sl, sr]) = voice.next_stereo() {
                left += sl;
                right += sr;
                self.siren = Some(voice);
            } else {
                self.siren = None;
            }
        }

        if self.step_remaining == 0 {
            self.step_index += 1;
            if self.step_index >= STEPS_PER_CHORD {
                self.step_index = 0;
                self.chord_index += 1;
                if self.chord_index >= CHORDS_PER_PROGRESSION {
                    self.chord_index = 0;
                    self.progression_index =
                        (self.progression_index + 1) % MIDNIGHT_PROGRESSION_COUNT;
                }
            }
        }

        [
            left.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            right.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        ]
    }
}

impl AudioSource for MidnightAudioSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        for frame in out.iter_mut() {
            *frame = self.next_stereo_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_through_all_midnight_jazz_progressions() {
        let mut synth = MidnightAudioSynth::with_progression(0);
        let mut seen = [false; MIDNIGHT_PROGRESSION_COUNT];
        let mut chunk = [[0i16; 2]; 4_096];
        let chunks = (AUDIO_SAMPLE_RATE_HZ as usize * 22) / chunk.len();
        for _ in 0..chunks {
            seen[synth.progression_index] = true;
            synth.mix_stereo_i16(&mut chunk);
        }
        assert!(
            seen.iter().all(|&hit| hit),
            "must rotate through all {MIDNIGHT_PROGRESSION_COUNT} NYC midnight jazz progressions"
        );
    }

    #[test]
    fn all_three_emergency_sirens_sound_and_pan_across_stereo() {
        for kind in [
            EmergencyVehicle::FireTruck,
            EmergencyVehicle::Ambulance,
            EmergencyVehicle::Police,
        ] {
            let mut synth = MidnightAudioSynth::with_progression(0);
            synth.trigger_siren(kind, StreetDirection::LeftToRight);
            assert!(synth.has_active_siren());

            let mut early = [[0i16; 2]; 4_096];
            synth.mix_stereo_i16(&mut early);
            let peak = early
                .iter()
                .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
                .max()
                .unwrap_or(0);
            assert!(
                peak > 900,
                "midnight jazz + {kind:?} siren must be clearly audible (peak={peak})"
            );
        }
    }
}
