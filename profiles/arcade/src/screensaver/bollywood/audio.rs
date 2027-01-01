//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Bollywood palace dance stereo
//! synthesizer (`48 kHz` stereo PCM) for the Badger Arcade Bollywood Dance screensaver:
//! - Three rotating festive Indian Bollywood & Punjabi Bhangra dance grooves in authentic ragas
//!   (Raga Bhairav/Hijaz, Punjabi Bhairavi Bhangra Chaal, and Raga Charukeshi) on 32-step
//!   16th-note syncopated talas (Kaherwa & Bhangra Chaal)
//! - Expressive Indian instrumentation: shimmering 4-string Tanpura (`Pa–Sa'–Sa'–Sa`) drone,
//!   booming Dhol *dagga* + upward-bending Tabla *bayan* (*ge/dhi*), tonic-tuned Tabla *dayan*
//!   (*na/tin*), crisp Dhol *tilli*, multi-partial brass Ghungroo ankle bells, bowed Filmi
//!   string swells, and *meend*/*gamak*-ornamented Shehnai, Tumbi, and Sitar lead voices
//! - Stereo-panned one-shot FX via [`StereoPan`] for choreography flourishes, marigold petal
//!   showers, and Badger mascot dance cameos.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use super::super::dsp::{freq_to_inc, KickVoice, StereoPan, StereoSample, WaveTable};
use super::super::particles::Rng32;

/// Number of distinct Bollywood & Bhangra dance tracks rotating automatically.
pub(super) const BOLLYWOOD_TRACK_COUNT: usize = 3;

/// Number of 16th-note steps per groove loop (`32` steps = 2 bars of 4/4 for syncopated talas).
const PATTERN_STEPS: usize = 32;

/// Pattern repetitions before transitioning to the next Bollywood track (`4` = 8 bars).
const REPEATS_PER_TRACK: u8 = 4;

/// Deep Dhol *dagga* bass head duration (`125 ms` at `48 kHz`).
const DHOL_DAGGA_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 125) / 1000;

/// Upward-bending Tabla *bayan* (*ge/dhi*) duration (`145 ms` at `48 kHz`).
const BAYAN_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 145) / 1000;

/// Duration of the characteristic upward pitch scoop on the Tabla *bayan* (`48 ms`).
const BAYAN_SCOOP_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 48) / 1000;

/// *Meend* (Indian pitch slide) glide duration (`48 ms` at `48 kHz`).
const MEEND_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 48) / 1000;

/// Sitar lead ring duration (`340 ms`).
const SITAR_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 340) / 1000;

/// Shehnai singing reed duration (`360 ms`).
const SHEHNAI_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 360) / 1000;

/// Twangy Punjabi Tumbi pluck duration (`175 ms`).
const TUMBI_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 175) / 1000;

/// Lush bowed Filmi string accent swell duration (`400 ms`).
const FILMI_ACCENT_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 400) / 1000;

/// Tabla *dayan*, Dhol *tilli*, Ghungroo, and handclap duration (`82 ms`).
const PERC_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 82) / 1000;

/// One-shot Bollywood festival FX duration (`360 ms`).
const FX_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 360) / 1000;

/// Tanpura 4-string sympathetic pluck cycle per string (`720 ms` at `48 kHz`).
const TANPURA_PLUCK_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 720) / 1000;

/// 32-entry buzzing *jawari* harmonic wavetable evoking a plucked Indian Sitar.
const WAVE_SITAR: [i16; 32] = [
    0, 87, 124, 114, 100, 100, 96, 77, 54, 43, 33, 18, 11, 32, 61, 53, 0, -53, -61, -32, -11, -18,
    -33, -43, -54, -77, -96, -100, -100, -114, -124, -87,
];

/// 32-entry nasal double-reed wavetable evoking a festive Indian wedding Shehnai.
const WAVE_SHEHNAI: [i16; 32] = [
    0, 65, 110, 124, 112, 81, 40, -1, -27, -26, -2, 22, 21, -4, -28, -27, 0, 27, 28, 4, -21, -22,
    2, 26, 27, 1, -40, -81, -112, -124, -110, -65,
];

/// 32-entry crisp twangy single-string wavetable evoking a Punjabi Bhangra Tumbi.
const WAVE_TUMBI: [i16; 32] = [
    0, 88, 124, 107, 75, 53, 38, 23, 19, 27, 30, 14, -5, -2, 18, 23, 0, -23, -18, 2, 5, -14, -30,
    -27, -19, -23, -38, -53, -75, -107, -124, -88,
];

/// 32-entry shimmering harmonic wavetable evoking a resonant Indian Tanpura drone.
const WAVE_TANPURA: [i16; 32] = [
    0, 82, 124, 122, 104, 99, 109, 111, 89, 55, 32, 33, 47, 55, 47, 26, 0, -26, -47, -55, -47, -33,
    -32, -55, -89, -111, -109, -99, -104, -122, -124, -82,
];

/// 32-entry lush bowed Bollywood filmi violin ensemble wavetable.
const WAVE_FILMI_STRING: [i16; 32] = [
    0, 57, 101, 123, 124, 110, 92, 76, 67, 62, 58, 50, 38, 25, 13, 5, 0, -5, -13, -25, -38, -50,
    -58, -62, -67, -76, -92, -110, -124, -123, -101, -57,
];

const SITAR_TABLE: WaveTable = WaveTable::new(&WAVE_SITAR);
const SHEHNAI_TABLE: WaveTable = WaveTable::new(&WAVE_SHEHNAI);
const TUMBI_TABLE: WaveTable = WaveTable::new(&WAVE_TUMBI);
const TANPURA_TABLE: WaveTable = WaveTable::new(&WAVE_TANPURA);
const FILMI_STRING_TABLE: WaveTable = WaveTable::new(&WAVE_FILMI_STRING);

/// Featured Indian lead instrument timbre for a Bollywood / Bhangra groove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeadTimbre {
    /// Festive reedy nasal Indian wedding Shehnai with expressive *meend* & vibrato.
    Shehnai,
    /// Percussive, twangy single-string Punjabi Bhangra Tumbi.
    Tumbi,
    /// Bright buzzing *jawari* Sitar with sympathetic harmonic shimmer & *meend*.
    Sitar,
}

impl LeadTimbre {
    const fn duration(self) -> u32 {
        match self {
            Self::Shehnai => SHEHNAI_DECAY_SAMPLES,
            Self::Tumbi => TUMBI_DECAY_SAMPLES,
            Self::Sitar => SITAR_DECAY_SAMPLES,
        }
    }
}

/// Low-register Indian drum articulation per 16th-note step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DholHit {
    None,
    /// Deep booming Dhol *dagga* bass head (*dha/dhoom*).
    Dagga,
    /// Expressive upward-pitch-bending Tabla *bayan* (*ge/dhi*).
    BayanGe,
}

/// High-register Indian percussion accent per 16th-note step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IndianPerc {
    None,
    /// Tonic-tuned Tabla *dayan* (*na/tin*) with crisp finger-slap transient.
    TablaNa,
    /// Crisp bamboo-stick Dhol *tilli* high-head snap.
    DholTilli,
    /// Multi-partial brass Ghungroo ankle-bell shimmer.
    Ghungroo,
    /// Festive Bollywood *taali* handclap.
    Taali,
}

impl IndianPerc {
    const fn gain(self) -> i32 {
        match self {
            Self::None => 0,
            Self::TablaNa => 13,
            Self::DholTilli => 12,
            Self::Ghungroo => 10,
            Self::Taali => 11,
        }
    }
}

/// One 16th-note step in a Bollywood / Bhangra tala groove.
#[derive(Clone, Copy)]
struct DanceStep {
    lead_hz: u16,
    meend_from_hz: u16,
    accent_hz: u16,
    dhol: DholHit,
    perc: IndianPerc,
}

impl DanceStep {
    const fn new(
        lead_hz: u16,
        meend_from_hz: u16,
        accent_hz: u16,
        dhol: DholHit,
        perc: IndianPerc,
    ) -> Self {
        Self {
            lead_hz,
            meend_from_hz,
            accent_hz,
            dhol,
            perc,
        }
    }
}

/// Rotating Indian Bollywood / Bhangra dance track.
struct DanceTrack {
    step_samples: u32,
    timbre: LeadTimbre,
    /// Tanpura root `Sa` frequency in Hz (e.g., `147` = D3, `131` = C3).
    sa_hz: u16,
    /// Tanpura fifth `Pa` frequency in Hz (e.g., `220` = A3, `196` = G3).
    pa_hz: u16,
    /// Tabla *dayan* tuning (`Sa` one octave up, e.g., `294` = D4, `262` = C4).
    dayan_hz: u16,
    steps: [DanceStep; PATTERN_STEPS],
}

/// Three unmistakably Indian Bollywood & Bhangra dance grooves:
/// 0. Palace Shehnai Celebration (Raga Bhairav / Hijaz in D: `D Eb F# G A Bb C# D`, Kaherwa taal, ~124 BPM)
/// 1. Punjabi Bhangra Chaal (Raga Bhairavi folk in D: `D Eb F G A Bb C D`, Tumbi + Dhol Chaal, ~128 BPM)
/// 2. Filmi Sitar Raas (Raga Charukeshi in C: `C D E F G Ab Bb C`, Sitar + Tabla + Filmi Strings, ~120 BPM)
const BOLLYWOOD_TRACKS: [DanceTrack; BOLLYWOOD_TRACK_COUNT] = [
    // 0. Palace Shehnai Celebration (~124 BPM -> 121 ms per 16th-note step)
    //    Raga Bhairav / Hijaz in D: D5(587) Eb5(622) F#5(740) G5(784) A5(880) Bb5(932)
    DanceTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 121) / 1000,
        timbre: LeadTimbre::Shehnai,
        sa_hz: 147,    // D3
        pa_hz: 220,    // A3
        dayan_hz: 294, // D4
        steps: [
            // Bar 1: D5 . Eb5 F#5(meend) | G5 . F#5 Eb5 | F#5 . Eb5 D5(meend) | . . D5 Eb5
            DanceStep::new(587, 554, 294, DholHit::Dagga, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(622, 0, 0, DholHit::None, IndianPerc::None),
            DanceStep::new(740, 622, 0, DholHit::BayanGe, IndianPerc::DholTilli),
            DanceStep::new(784, 740, 0, DholHit::None, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(740, 784, 0, DholHit::BayanGe, IndianPerc::None),
            DanceStep::new(622, 0, 0, DholHit::None, IndianPerc::DholTilli),
            DanceStep::new(740, 622, 370, DholHit::Dagga, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(622, 740, 0, DholHit::None, IndianPerc::None),
            DanceStep::new(587, 622, 0, DholHit::BayanGe, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 294, DholHit::None, IndianPerc::Taali),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(587, 0, 0, DholHit::BayanGe, IndianPerc::TablaNa),
            DanceStep::new(622, 0, 0, DholHit::None, IndianPerc::DholTilli),
            // Bar 2: F#5 . G5 A5 | Bb5(meend) . A5 G5 | F#5 G5 F#5 Eb5 | D5(meend) . [dhol fill]
            DanceStep::new(740, 622, 294, DholHit::Dagga, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(784, 0, 0, DholHit::None, IndianPerc::None),
            DanceStep::new(880, 784, 0, DholHit::BayanGe, IndianPerc::DholTilli),
            DanceStep::new(932, 880, 440, DholHit::None, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(880, 932, 0, DholHit::BayanGe, IndianPerc::None),
            DanceStep::new(784, 0, 0, DholHit::None, IndianPerc::DholTilli),
            DanceStep::new(740, 784, 311, DholHit::Dagga, IndianPerc::TablaNa),
            DanceStep::new(784, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(740, 0, 0, DholHit::None, IndianPerc::DholTilli),
            DanceStep::new(622, 740, 0, DholHit::BayanGe, IndianPerc::TablaNa),
            DanceStep::new(587, 622, 294, DholHit::Dagga, IndianPerc::Taali),
            DanceStep::new(0, 0, 0, DholHit::BayanGe, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 0, DholHit::Dagga, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::BayanGe, IndianPerc::Ghungroo),
        ],
    },
    // 1. Punjabi Bhangra Chaal (~128 BPM -> 117 ms per 16th-note step)
    //    Iconic Dhol Chaal ("Dha . . Ge | Na . Ge . | Dha . . Ge | Na . Ti Ta") + twangy Tumbi
    //    Raga Bhairavi / Punjabi folk in D: C5(523) D5(587) Eb5(622) F5(698) G5(784)
    DanceTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 117) / 1000,
        timbre: LeadTimbre::Tumbi,
        sa_hz: 147,    // D3
        pa_hz: 220,    // A3
        dayan_hz: 294, // D4
        steps: [
            // Bar 1: D5 . . Eb5 | D5 . C5 . | D5 . . F5 | Eb5 . D5 .
            DanceStep::new(587, 0, 294, DholHit::Dagga, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::None),
            DanceStep::new(622, 587, 0, DholHit::BayanGe, IndianPerc::TablaNa),
            DanceStep::new(587, 0, 0, DholHit::None, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(523, 0, 0, DholHit::BayanGe, IndianPerc::None),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::TablaNa),
            DanceStep::new(587, 523, 294, DholHit::Dagga, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::None),
            DanceStep::new(698, 622, 0, DholHit::BayanGe, IndianPerc::TablaNa),
            DanceStep::new(622, 0, 0, DholHit::None, IndianPerc::Taali),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(587, 622, 0, DholHit::BayanGe, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::TablaNa),
            // Bar 2: F5 . . G5 | F5 . Eb5 . | D5 . Eb5 C5 | D5 . [bhangra roll]
            DanceStep::new(698, 587, 349, DholHit::Dagga, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::None),
            DanceStep::new(784, 698, 0, DholHit::BayanGe, IndianPerc::TablaNa),
            DanceStep::new(698, 0, 0, DholHit::None, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(622, 698, 0, DholHit::BayanGe, IndianPerc::None),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::TablaNa),
            DanceStep::new(587, 622, 294, DholHit::Dagga, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(622, 0, 0, DholHit::None, IndianPerc::DholTilli),
            DanceStep::new(523, 587, 0, DholHit::BayanGe, IndianPerc::TablaNa),
            DanceStep::new(587, 523, 294, DholHit::Dagga, IndianPerc::Taali),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::DholTilli),
            DanceStep::new(587, 0, 0, DholHit::Dagga, IndianPerc::TablaNa),
            DanceStep::new(622, 0, 0, DholHit::BayanGe, IndianPerc::Ghungroo),
        ],
    },
    // 2. Filmi Sitar Raas (~120 BPM -> 125 ms per 16th-note step)
    //    Raga Charukeshi in C: C5(523) D5(587) E5(659) F5(698) G5(784) Ab5(831) Bb5(932)
    DanceTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 125) / 1000,
        timbre: LeadTimbre::Sitar,
        sa_hz: 131,    // C3
        pa_hz: 196,    // G3
        dayan_hz: 262, // C4
        steps: [
            // Bar 1: G5 . . E5 | F5 . G5 Ab5(meend) | G5 . F5 E5 | . D5 E5 F5
            DanceStep::new(784, 659, 262, DholHit::Dagga, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::None),
            DanceStep::new(659, 0, 0, DholHit::BayanGe, IndianPerc::DholTilli),
            DanceStep::new(698, 659, 0, DholHit::None, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(784, 0, 0, DholHit::BayanGe, IndianPerc::None),
            DanceStep::new(831, 784, 0, DholHit::None, IndianPerc::DholTilli),
            DanceStep::new(784, 831, 392, DholHit::Dagga, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(698, 0, 0, DholHit::None, IndianPerc::None),
            DanceStep::new(659, 698, 0, DholHit::BayanGe, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Taali),
            DanceStep::new(587, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(659, 587, 0, DholHit::BayanGe, IndianPerc::TablaNa),
            DanceStep::new(698, 0, 0, DholHit::None, IndianPerc::DholTilli),
            // Bar 2: G5 . Ab5 Bb5 | Ab5(meend) . G5 F5 | E5 F5 E5 D5 | C5(meend) . [tabla fill]
            DanceStep::new(784, 698, 262, DholHit::Dagga, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(831, 784, 0, DholHit::None, IndianPerc::None),
            DanceStep::new(932, 831, 0, DholHit::BayanGe, IndianPerc::DholTilli),
            DanceStep::new(831, 932, 415, DholHit::None, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(784, 831, 0, DholHit::BayanGe, IndianPerc::None),
            DanceStep::new(698, 0, 0, DholHit::None, IndianPerc::DholTilli),
            DanceStep::new(659, 698, 330, DholHit::Dagga, IndianPerc::TablaNa),
            DanceStep::new(698, 0, 0, DholHit::None, IndianPerc::Ghungroo),
            DanceStep::new(659, 0, 0, DholHit::None, IndianPerc::DholTilli),
            DanceStep::new(587, 659, 0, DholHit::BayanGe, IndianPerc::TablaNa),
            DanceStep::new(523, 587, 262, DholHit::Dagga, IndianPerc::Taali),
            DanceStep::new(0, 0, 0, DholHit::BayanGe, IndianPerc::TablaNa),
            DanceStep::new(0, 0, 0, DholHit::Dagga, IndianPerc::DholTilli),
            DanceStep::new(0, 0, 0, DholHit::BayanGe, IndianPerc::Ghungroo),
        ],
    },
];

/// One-shot stereo sound effect triggered by Bollywood choreography & festival events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BollywoodFxKind {
    /// Sparkling ghungroo ankle-bell cascade & Bhairav sitar *taan* on choreography transitions.
    GhungrooFlourish,
    /// Cheerful ascending Bhairav sitar/shehnai fanfare when the festive Badger mascot joins.
    BadgerCameo,
    /// Warm shimmering high-register santoor & bell cascade when marigold petals shower.
    PetalShower,
}

/// Active one-shot stereo Bollywood festival FX voice.
#[derive(Clone, Copy, Debug)]
struct BollywoodFxVoice {
    kind: BollywoodFxKind,
    elapsed: u32,
    phase: u32,
    bell_a_phase: u32,
    bell_b_phase: u32,
    pan: StereoPan,
}

impl BollywoodFxVoice {
    const fn start(kind: BollywoodFxKind, pan: StereoPan) -> Self {
        Self {
            kind,
            elapsed: 0,
            phase: 0,
            bell_a_phase: 0,
            bell_b_phase: 0,
            pan,
        }
    }

    fn next_stereo(&mut self, noise: i32) -> Option<[i32; 2]> {
        if self.elapsed >= FX_SAMPLES {
            return None;
        }
        let t = self.elapsed;
        self.elapsed += 1;
        let rem = FX_SAMPLES - t;
        let env = ((rem * 256) / FX_SAMPLES) as i32;

        let mono = match self.kind {
            BollywoodFxKind::GhungrooFlourish => {
                // Fast ascending Bhairav sitar taan (D5 -> Eb5 -> F#5 -> G5 -> A5 -> D6) + bells.
                let sixth = FX_SAMPLES / 6;
                let hz = if t < sixth {
                    587
                } else if t < sixth * 2 {
                    622
                } else if t < sixth * 3 {
                    740
                } else if t < sixth * 4 {
                    784
                } else if t < sixth * 5 {
                    880
                } else {
                    1_175
                };
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                self.bell_a_phase = self.bell_a_phase.wrapping_add(freq_to_inc(3_180));
                self.bell_b_phase = self.bell_b_phase.wrapping_add(freq_to_inc(4_490));
                let sitar = (SITAR_TABLE.sample(self.phase) * env * 9) >> 8;
                let bells = (((WaveTable::TRI.sample(self.bell_a_phase)
                    + WaveTable::TRI.sample(self.bell_b_phase))
                    * 2
                    + (noise >> 8))
                    * env)
                    >> 8;
                sitar + bells
            }
            BollywoodFxKind::BadgerCameo => {
                // Playful 4-note Bhairav Shehnai fanfare (D5 -> F#5 -> G5 -> A5).
                let quarter = FX_SAMPLES / 4;
                let hz = if t < quarter {
                    587
                } else if t < quarter * 2 {
                    740
                } else if t < quarter * 3 {
                    784
                } else {
                    880
                };
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                (SHEHNAI_TABLE.sample(self.phase) * env * 10) >> 8
            }
            BollywoodFxKind::PetalShower => {
                // Shimmering high-register santoor chime in Bhairav (A5 -> Bb5 -> D6).
                let third = FX_SAMPLES / 3;
                let hz = if t < third {
                    880
                } else if t < third * 2 {
                    932
                } else {
                    1_175
                };
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                self.bell_a_phase = self.bell_a_phase.wrapping_add(freq_to_inc(3_620));
                let chime = (SITAR_TABLE.sample(self.phase) * env * 7) >> 8;
                let sparkle =
                    ((WaveTable::TRI.sample(self.bell_a_phase) * 2 + (noise >> 9)) * env) >> 8;
                chime + sparkle
            }
        };

        Some(self.pan.apply(mono))
    }
}

/// Shimmering 4-string Indian Tanpura (`Pa - Sa' - Sa' - Sa`) continuous harmonic drone.
#[derive(Clone, Copy, Debug)]
struct TanpuraDrone {
    sa_phase: u32,
    sa_detune_phase: u32,
    pa_phase: u32,
    pluck_phase: u32,
    pluck_elapsed: u32,
    pluck_string: u8,
}

impl TanpuraDrone {
    const fn new() -> Self {
        Self {
            sa_phase: 0,
            sa_detune_phase: 0,
            pa_phase: 0,
            pluck_phase: 0,
            pluck_elapsed: 0,
            pluck_string: 0,
        }
    }

    fn next_stereo(&mut self, sa_hz: u16, pa_hz: u16) -> [i32; 2] {
        self.sa_phase = self.sa_phase.wrapping_add(freq_to_inc(sa_hz));
        self.sa_detune_phase = self
            .sa_detune_phase
            .wrapping_add(freq_to_inc(sa_hz.saturating_add(1)));
        self.pa_phase = self.pa_phase.wrapping_add(freq_to_inc(pa_hz));

        // Gentle cyclical 4-string Tanpura roll: Pa -> Sa' -> Sa' -> Sa.
        let pluck_hz = match self.pluck_string {
            0 => pa_hz,
            1 | 2 => sa_hz.saturating_mul(2),
            _ => sa_hz,
        };
        self.pluck_phase = self.pluck_phase.wrapping_add(freq_to_inc(pluck_hz));
        let rem = TANPURA_PLUCK_SAMPLES - self.pluck_elapsed;
        let pluck_env = ((rem * 256) / TANPURA_PLUCK_SAMPLES) as i32;
        self.pluck_elapsed += 1;
        if self.pluck_elapsed >= TANPURA_PLUCK_SAMPLES {
            self.pluck_elapsed = 0;
            self.pluck_string = (self.pluck_string + 1) & 3;
        }

        let sa_body = TANPURA_TABLE.sample(self.sa_phase) * 3;
        let sa_shimmer = TANPURA_TABLE.sample(self.sa_detune_phase) * 2;
        let pa_body = TANPURA_TABLE.sample(self.pa_phase) * 2;
        let pluck = (TANPURA_TABLE.sample(self.pluck_phase) * pluck_env * 3) >> 8;

        let left = sa_body + sa_shimmer + (pa_body >> 1) + pluck;
        let right = (sa_body >> 1) + sa_shimmer + pa_body + pluck;
        [left, right]
    }
}

/// Low-register Indian percussion voice combining Dhol *dagga* boom and Tabla *bayan* upward scoop.
#[derive(Clone, Copy, Debug)]
struct DholBayanVoice {
    dagga: KickVoice,
    bayan_phase: u32,
    bayan_elapsed: u32,
}

impl DholBayanVoice {
    const fn new() -> Self {
        Self {
            dagga: KickVoice::new(DHOL_DAGGA_SAMPLES, 56, 86),
            bayan_phase: 0,
            bayan_elapsed: BAYAN_SAMPLES,
        }
    }

    fn trigger(&mut self, hit: DholHit) {
        match hit {
            DholHit::None => {}
            DholHit::Dagga => self.dagga.trigger(),
            DholHit::BayanGe => {
                self.bayan_elapsed = 0;
                self.bayan_phase = 0;
            }
        }
    }

    fn next_sample(&mut self) -> i32 {
        let dagga_out = self.dagga.next_sample(24);
        let bayan_out = if self.bayan_elapsed < BAYAN_SAMPLES {
            let t = self.bayan_elapsed;
            self.bayan_elapsed += 1;
            // Iconic Indian Tabla bayan upward pitch scoop: 86 Hz -> 152 Hz over 48 ms, then 134 Hz.
            let hz = if t < BAYAN_SCOOP_SAMPLES {
                86 + ((66 * t) / BAYAN_SCOOP_SAMPLES) as u16
            } else {
                let tail = t - BAYAN_SCOOP_SAMPLES;
                let tail_len = BAYAN_SAMPLES - BAYAN_SCOOP_SAMPLES;
                152 - ((18 * tail) / tail_len.max(1)) as u16
            };
            self.bayan_phase = self.bayan_phase.wrapping_add(freq_to_inc(hz));
            let rem = BAYAN_SAMPLES - t;
            let env = ((rem * 256) / BAYAN_SAMPLES) as i32;
            let wave = WaveTable::TRI.sample(self.bayan_phase);
            (wave * env * 20) >> 8
        } else {
            0
        };
        dagga_out + bayan_out
    }
}

/// Expressive Indian lead voice supporting Shehnai, Tumbi, and Sitar with *meend* & *gamak*.
#[derive(Clone, Copy, Debug)]
struct IndianLeadVoice {
    phase: u32,
    symp_phase: u32,
    lfo_phase: u32,
    elapsed: u32,
    target_hz: u16,
    meend_from_hz: u16,
    timbre: LeadTimbre,
    pan: StereoPan,
}

impl IndianLeadVoice {
    const fn silent() -> Self {
        Self {
            phase: 0,
            symp_phase: 0,
            lfo_phase: 0,
            elapsed: SITAR_DECAY_SAMPLES,
            target_hz: 587,
            meend_from_hz: 0,
            timbre: LeadTimbre::Shehnai,
            pan: StereoPan::clamped(128),
        }
    }

    fn trigger(&mut self, hz: u16, meend_from_hz: u16, timbre: LeadTimbre, pan: StereoPan) {
        self.target_hz = hz;
        self.meend_from_hz = meend_from_hz;
        self.timbre = timbre;
        self.elapsed = 0;
        self.lfo_phase = 0;
        self.pan = pan;
    }

    fn next_stereo(&mut self) -> [i32; 2] {
        let duration = self.timbre.duration();
        if self.elapsed >= duration || self.target_hz == 0 {
            return [0, 0];
        }
        let t = self.elapsed;
        self.elapsed += 1;

        // Smooth Indian *meend* (pitch slide) into the target note over the first 48 ms.
        let base_hz = if self.meend_from_hz != 0 && t < MEEND_SAMPLES {
            let start = i32::from(self.meend_from_hz);
            let end = i32::from(self.target_hz);
            (start + (((end - start) * (t as i32)) / (MEEND_SAMPLES as i32))) as u16
        } else {
            self.target_hz
        };

        // Smooth ~6 Hz *gamak*/vibrato LFO (absent on percussive Tumbi).
        self.lfo_phase = self.lfo_phase.wrapping_add(freq_to_inc(6));
        let vib_hz = match self.timbre {
            LeadTimbre::Shehnai if t > 1_800 => (WaveTable::TRI.sample(self.lfo_phase) * 5) >> 7,
            LeadTimbre::Sitar if t > 2_000 => (WaveTable::TRI.sample(self.lfo_phase) * 4) >> 7,
            LeadTimbre::Tumbi if t < 720 => {
                // Crisp upward string-tension twang on the initial 15 ms pluck.
                ((720 - t) / 90) as i32
            }
            _ => 0,
        };
        let eff_hz = (i32::from(base_hz) + vib_hz).max(40) as u16;
        self.phase = self.phase.wrapping_add(freq_to_inc(eff_hz));

        let rem = duration - t;
        let lin_env = ((rem * 256) / duration) as i32;

        let mono = match self.timbre {
            LeadTimbre::Shehnai => {
                // Expressive ~22 ms reed swell attack + singing double-reed formant body.
                let attack = if t < 1_056 {
                    ((t * 256) / 1_056) as i32
                } else {
                    256
                };
                let env = (lin_env * attack) >> 8;
                let wave =
                    (SHEHNAI_TABLE.sample(self.phase) * 3 + WaveTable::TRI.sample(self.phase)) >> 2;
                (wave * env * 14) >> 8
            }
            LeadTimbre::Tumbi => {
                // Snappy exponential-like decay for crisp Punjabi Bhangra Tumbi bounce.
                let env = (lin_env * lin_env) >> 8;
                let wave = TUMBI_TABLE.sample(self.phase);
                (wave * env * 17) >> 8
            }
            LeadTimbre::Sitar => {
                // Buzzing *jawari* sitar pluck + faint sympathetic octave shimmer.
                self.symp_phase = self
                    .symp_phase
                    .wrapping_add(freq_to_inc(eff_hz.saturating_mul(2)));
                let env = (lin_env * (128 + (lin_env >> 1))) >> 8;
                let main = SITAR_TABLE.sample(self.phase) * 3;
                let symp = SITAR_TABLE.sample(self.symp_phase);
                (((main + symp) >> 2) * env * 15) >> 8
            }
        };

        self.pan.apply(mono)
    }
}

/// Lush octave-doubled Bollywood Filmi string swell triggered on key raga accents.
#[derive(Clone, Copy, Debug)]
struct FilmiAccentVoice {
    low_phase: u32,
    high_phase: u32,
    elapsed: u32,
    hz: u16,
}

impl FilmiAccentVoice {
    const fn silent() -> Self {
        Self {
            low_phase: 0,
            high_phase: 0,
            elapsed: FILMI_ACCENT_SAMPLES,
            hz: 294,
        }
    }

    fn trigger(&mut self, hz: u16) {
        if hz == 0 {
            return;
        }
        self.hz = hz;
        self.elapsed = 0;
    }

    fn next_stereo(&mut self) -> [i32; 2] {
        if self.elapsed >= FILMI_ACCENT_SAMPLES || self.hz == 0 {
            return [0, 0];
        }
        let t = self.elapsed;
        self.elapsed += 1;

        self.low_phase = self.low_phase.wrapping_add(freq_to_inc(self.hz));
        self.high_phase = self
            .high_phase
            .wrapping_add(freq_to_inc(self.hz.saturating_mul(2).saturating_add(1)));

        // Smooth ~35 ms bowed attack + warm decay.
        let attack = if t < 1_680 {
            ((t * 256) / 1_680) as i32
        } else {
            256
        };
        let rem = FILMI_ACCENT_SAMPLES - t;
        let decay = ((rem * 256) / FILMI_ACCENT_SAMPLES) as i32;
        let env = (attack * decay) >> 8;

        let low = (FILMI_STRING_TABLE.sample(self.low_phase) * env * 7) >> 8;
        let high = (FILMI_STRING_TABLE.sample(self.high_phase) * env * 5) >> 8;
        [low + (high >> 1), (low >> 1) + high]
    }
}

/// Tonic-tuned Tabla *dayan*, Dhol *tilli*, multi-partial brass Ghungroo, and *taali* handclap.
#[derive(Clone, Copy, Debug)]
struct IndianPercVoice {
    remaining: u32,
    kind: IndianPerc,
    dayan_hz: u16,
    phase_a: u32,
    phase_b: u32,
    phase_c: u32,
}

impl IndianPercVoice {
    const fn silent() -> Self {
        Self {
            remaining: 0,
            kind: IndianPerc::None,
            dayan_hz: 294,
            phase_a: 0,
            phase_b: 0,
            phase_c: 0,
        }
    }

    fn trigger(&mut self, kind: IndianPerc, dayan_hz: u16) {
        if kind == IndianPerc::None {
            return;
        }
        self.remaining = PERC_SAMPLES;
        self.kind = kind;
        self.dayan_hz = dayan_hz;
        self.phase_a = 0;
        self.phase_b = 0;
        self.phase_c = 0;
    }

    fn next_sample(&mut self, noise: i32) -> i32 {
        if self.remaining == 0 {
            return 0;
        }
        let elapsed = PERC_SAMPLES - self.remaining;
        let rem = self.remaining;
        self.remaining -= 1;
        let lin_env = ((rem * 256) / PERC_SAMPLES) as i32;
        let gain = self.kind.gain();

        let (raw, env) = match self.kind {
            IndianPerc::None => (0, 0),
            IndianPerc::TablaNa => {
                // Tonic-tuned Tabla *dayan* fundamental + bright 2nd harmonic + crisp finger slap.
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(self.dayan_hz));
                self.phase_b = self
                    .phase_b
                    .wrapping_add(freq_to_inc(self.dayan_hz.saturating_mul(2)));
                let body = (WaveTable::TRI.sample(self.phase_a) * 3
                    + WaveTable::TRI.sample(self.phase_b))
                    >> 2;
                let slap = if elapsed < 360 { noise >> 7 } else { 0 };
                (body + slap, lin_env)
            }
            IndianPerc::DholTilli => {
                // Crisp bamboo-stick crack on the high dhol head.
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(680));
                let snap = (WaveTable::TRI.sample(self.phase_a) >> 1) + (noise >> 6);
                let fast_env = (lin_env * lin_env) >> 8;
                (snap, fast_env)
            }
            IndianPerc::Ghungroo => {
                // Multi-partial brass ankle-bell cluster (3180 Hz + 4490 Hz + 5870 Hz).
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(3_180));
                self.phase_b = self.phase_b.wrapping_add(freq_to_inc(4_490));
                self.phase_c = self.phase_c.wrapping_add(freq_to_inc(5_870));
                let bells = (WaveTable::TRI.sample(self.phase_a)
                    + WaveTable::TRI.sample(self.phase_b)
                    + WaveTable::TRI.sample(self.phase_c))
                    / 3;
                (bells + (noise >> 8), lin_env)
            }
            IndianPerc::Taali => {
                // Festive Bollywood double-burst handclap transient.
                let burst = if elapsed < 480 || (720..1_440).contains(&elapsed) {
                    noise >> 6
                } else {
                    noise >> 8
                };
                let fast_env = (lin_env * lin_env) >> 8;
                (burst, fast_env)
            }
        };

        (raw * env * gain) >> 8
    }
}

/// Hardware-blind, zero-heap Bollywood Palace Dance stereo audio synthesizer.
#[derive(Clone, Copy, Debug)]
pub(super) struct BollywoodAudioSynth {
    track_index: usize,
    repeat_count: u8,
    step_index: usize,
    step_remaining: u32,
    tanpura: TanpuraDrone,
    dhol_bayan: DholBayanVoice,
    lead: IndianLeadVoice,
    filmi_accent: FilmiAccentVoice,
    perc: IndianPercVoice,
    fx: Option<BollywoodFxVoice>,
    rng: Rng32,
}

impl BollywoodAudioSynth {
    /// Code-free primary constructor starting on the requested Bollywood dance track.
    #[must_use]
    pub(super) const fn with_track(track_index: usize) -> Self {
        Self {
            track_index: track_index % BOLLYWOOD_TRACK_COUNT,
            repeat_count: 0,
            step_index: 0,
            step_remaining: 0,
            tanpura: TanpuraDrone::new(),
            dhol_bayan: DholBayanVoice::new(),
            lead: IndianLeadVoice::silent(),
            filmi_accent: FilmiAccentVoice::silent(),
            perc: IndianPercVoice::silent(),
            fx: None,
            rng: Rng32::new(0xB011_900D ^ (track_index as u32)),
        }
    }

    /// Triggers a stereo-panned Bollywood choreography or festival one-shot effect.
    pub(super) fn trigger_fx(&mut self, kind: BollywoodFxKind, pan: StereoPan) {
        self.fx = Some(BollywoodFxVoice::start(kind, pan));
    }

    fn current_track(&self) -> &'static DanceTrack {
        &BOLLYWOOD_TRACKS[self.track_index]
    }

    fn next_stereo_frame(&mut self) -> [i16; 2] {
        let track = self.current_track();
        let step = track.steps[self.step_index];

        if self.step_remaining == 0 {
            self.step_remaining = track.step_samples;
            self.dhol_bayan.trigger(step.dhol);
            if step.lead_hz != 0 {
                let pan = StereoPan::clamped(match self.step_index & 3 {
                    0 => 110,
                    1 => 146,
                    2 => 118,
                    _ => 138,
                });
                self.lead
                    .trigger(step.lead_hz, step.meend_from_hz, track.timbre, pan);
            }
            self.filmi_accent.trigger(step.accent_hz);
            self.perc.trigger(step.perc, track.dayan_hz);
        }
        self.step_remaining -= 1;

        let [tanpura_l, tanpura_r] = self.tanpura.next_stereo(track.sa_hz, track.pa_hz);
        let [filmi_l, filmi_r] = self.filmi_accent.next_stereo();
        let dhol_mono = self.dhol_bayan.next_sample();
        let [lead_l, lead_r] = self.lead.next_stereo();

        let noise_l = self.rng.next_noise_i32();
        let noise_r = self.rng.next_noise_i32();
        let perc_mono = self.perc.next_sample(noise_l);

        let mut left = tanpura_l + filmi_l + dhol_mono + lead_l + perc_mono;
        let mut right = tanpura_r + filmi_r + dhol_mono + lead_r + perc_mono;

        if let Some(mut fx) = self.fx {
            if let Some([fl, fr]) = fx.next_stereo(noise_r) {
                left += fl;
                right += fr;
                self.fx = Some(fx);
            } else {
                self.fx = None;
            }
        }

        if self.step_remaining == 0 {
            self.step_index += 1;
            if self.step_index >= PATTERN_STEPS {
                self.step_index = 0;
                self.repeat_count += 1;
                if self.repeat_count >= REPEATS_PER_TRACK {
                    self.repeat_count = 0;
                    self.track_index = (self.track_index + 1) % BOLLYWOOD_TRACK_COUNT;
                }
            }
        }

        StereoSample::new(left, right).clamp_i16()
    }
}

impl AudioSource for BollywoodAudioSynth {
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
    fn rotates_through_all_bollywood_tracks_and_emits_audible_stereo_fx() {
        let mut synth = BollywoodAudioSynth::with_track(0);
        let mut seen = [false; BOLLYWOOD_TRACK_COUNT];
        let mut chunk = [[0i16; 2]; 4_096];
        let chunks = (AUDIO_SAMPLE_RATE_HZ as usize * 52) / chunk.len();

        for i in 0..chunks {
            if i == 1 {
                synth.trigger_fx(
                    BollywoodFxKind::GhungrooFlourish,
                    StereoPan::from_virtual_x(160),
                );
            } else if i == 4 {
                synth.trigger_fx(BollywoodFxKind::BadgerCameo, StereoPan::from_virtual_x(272));
            } else if i == 7 {
                synth.trigger_fx(BollywoodFxKind::PetalShower, StereoPan::clamped(128));
            }
            seen[synth.track_index] = true;
            synth.mix_stereo_i16(&mut chunk);
        }

        assert!(
            seen.iter().all(|&hit| hit),
            "must rotate through all {BOLLYWOOD_TRACK_COUNT} Bollywood dance tracks"
        );

        let peak = chunk
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(
            peak > 1_200,
            "Bollywood palace dance synth must be clearly audible (peak={peak})"
        );
    }

    #[test]
    fn every_bollywood_track_is_balanced_stereo_and_non_clipping() {
        for track in 0..BOLLYWOOD_TRACK_COUNT {
            let mut synth = BollywoodAudioSynth::with_track(track);
            let mut chunk = [[0i16; 2]; 4_096];
            let mut peak = 0u16;
            let mut stereo_diff = 0u64;

            // Render ~4 seconds (one full 32-step 2-bar groove loop) per track.
            for _ in 0..48 {
                synth.mix_stereo_i16(&mut chunk);
                for &[l, r] in &chunk {
                    peak = peak.max(l.unsigned_abs().max(r.unsigned_abs()));
                    stereo_diff += u64::from(l.abs_diff(r));
                }
            }

            assert!(
                peak > 2_500 && peak < 30_000,
                "track {track} must be clearly audible without clipping (peak={peak})"
            );
            assert!(
                stereo_diff > 100_000,
                "track {track} must have audible stereo imaging (diff={stereo_diff})"
            );
        }
    }
}
