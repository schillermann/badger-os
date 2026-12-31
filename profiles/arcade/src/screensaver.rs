//! Zero-heap, `#![no_std]` Badger Arcade idle screensaver simulation: tracks the 5-minute
//! inactivity timeout and drives deterministic retro New Year's Eve firework rockets, disco beat
//! timing, and audio.

use badger_abi::AudioSource;

use crate::screensaver_audio::{DiscoAudioSynth, DISCO_TRACK_COUNT};

/// Inactivity duration (5 minutes = `300_000 ms`) before Badger Arcade enters the screensaver.
pub const SCREENSAVER_IDLE_MS: u64 = 5 * 60 * 1_000;

/// Animation frame period (`50 ms` = 20 FPS) while the disco & fireworks screensaver is active.
pub const SCREENSAVER_FRAME_MS: u64 = 50;

/// Logical 16:9 retro pixel-art width of the screensaver scene.
pub(crate) const VIRTUAL_WIDTH: u32 = 320;

/// Logical 16:9 retro pixel-art height of the screensaver scene.
pub(crate) const VIRTUAL_HEIGHT: u32 = 180;

/// Fixed-point shift (`1 << FP_SHIFT == 256` subpixels per virtual pixel).
pub(crate) const FP_SHIFT: i32 = 8;

/// Fixed number of concurrent New Year's Eve firework rocket slots (zero-heap).
const MAX_ROCKETS: usize = 6;

/// Number of distinct festive firework color palettes.
const FIREWORK_PALETTE_COUNT: u8 = 8;

/// Result of advancing [`DiscoScreensaver::tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScreensaverTick {
    /// Screensaver is inactive (user has been active within [`SCREENSAVER_IDLE_MS`]).
    Inactive,
    /// Inactivity reached [`SCREENSAVER_IDLE_MS`] on this tick; screensaver just activated.
    Activated,
    /// Screensaver is active and advanced one animation frame.
    FrameAdvanced,
    /// Screensaver is active, waiting for the next [`SCREENSAVER_FRAME_MS`] interval.
    ActiveWaiting,
}

/// Visual explosion pattern for a firework burst.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BurstStyle {
    /// Classic radial chrysanthemum ring.
    Chrysanthemum,
    /// Concentric dual-color peony burst.
    DoubleRing,
    /// Glittering multi-color New Year's Eve rainbow burst.
    Rainbow,
}

/// Rising New Year's Eve firework rocket with 8.8 fixed-point kinematics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AscendingRocket {
    pub(crate) x_fp: i32,
    pub(crate) y_fp: i32,
    pub(crate) vx_fp: i32,
    pub(crate) vy_fp: i32,
    target_y_fp: i32,
    pub(crate) palette: u8,
    style: BurstStyle,
}

/// Active multi-color firework explosion state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Explosion {
    pub(crate) cx: i32,
    pub(crate) cy: i32,
    pub(crate) age: u16,
    pub(crate) max_age: u16,
    pub(crate) radius_scale: u16,
    pub(crate) palette: u8,
    pub(crate) style: BurstStyle,
}

/// Lifecycle phase of one firework rocket slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RocketPhase {
    /// Waiting `u16` frames before launching the next rocket.
    Dormant(u16),
    /// Flying upward into the black night sky with a glowing spark tail.
    Ascending(AscendingRocket),
    /// Exploding outward into colorful sparks with gentle gravity droop.
    Exploding(Explosion),
}

impl RocketPhase {
    /// Advances this rocket by one frame; returns `Some((stereo_pan, palette))` on the exact frame
    /// the rocket explodes so the audio synth can fire its bang voice.
    fn step(&mut self, slot: usize, rng: &mut Rng32) -> Option<(u16, u8)> {
        match *self {
            Self::Dormant(0) => {
                *self = Self::spawn(slot, rng);
                None
            }
            Self::Dormant(wait) => {
                *self = Self::Dormant(wait - 1);
                None
            }
            Self::Ascending(mut r) => {
                let max_x = ((VIRTUAL_WIDTH - 18) as i32) << FP_SHIFT;
                r.x_fp = (r.x_fp + r.vx_fp).clamp(18 << FP_SHIFT, max_x);
                r.y_fp += r.vy_fp;
                r.vy_fp += 12; // Gentle upward deceleration
                if r.y_fp <= r.target_y_fp || r.vy_fp >= -96 {
                    let cx = (r.x_fp >> FP_SHIFT).clamp(0, VIRTUAL_WIDTH as i32);
                    let cy = (r.y_fp >> FP_SHIFT).max(18);
                    let pan = ((cx * 256) / (VIRTUAL_WIDTH as i32)) as u16;
                    *self = Self::Exploding(Explosion {
                        cx,
                        cy,
                        age: 0,
                        max_age: rng.range_u32(26, 36) as u16,
                        radius_scale: rng.range_u32(190, 275) as u16,
                        palette: r.palette,
                        style: r.style,
                    });
                    Some((pan, r.palette))
                } else {
                    *self = Self::Ascending(r);
                    None
                }
            }
            Self::Exploding(mut e) => {
                if e.age + 1 >= e.max_age {
                    *self = Self::Dormant(rng.range_u32(6, 22) as u16);
                } else {
                    e.age += 1;
                    *self = Self::Exploding(e);
                }
                None
            }
        }
    }

    fn spawn(slot: usize, rng: &mut Rng32) -> Self {
        let zone_w = (VIRTUAL_WIDTH - 48) / (MAX_ROCKETS as u32);
        let zone_start = 24 + (slot as u32) * zone_w;
        let x_px = rng.range_u32(zone_start, zone_start + zone_w.saturating_sub(4));
        let style = match rng.next_u32() % 5 {
            0 | 1 => BurstStyle::Chrysanthemum,
            2 | 3 => BurstStyle::DoubleRing,
            _ => BurstStyle::Rainbow,
        };
        Self::Ascending(AscendingRocket {
            x_fp: (x_px as i32) << FP_SHIFT,
            y_fp: 144 << FP_SHIFT,
            vx_fp: rng.range_i32(-120, 120),
            vy_fp: rng.range_i32(-980, -780),
            target_y_fp: (rng.range_u32(22, 68) as i32) << FP_SHIFT,
            palette: (rng.next_u32() as u8) % FIREWORK_PALETTE_COUNT,
            style,
        })
    }
}

/// Tiny deterministic xorshift32 PRNG for zero-heap rocket variety.
#[derive(Clone, Copy, Debug)]
struct Rng32(u32);

impl Rng32 {
    const INITIAL_SEED: u32 = 0x2026_1231;

    const fn new(seed: u32) -> Self {
        Self(if seed == 0 { Self::INITIAL_SEED } else { seed })
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    fn range_u32(&mut self, min: u32, max_inclusive: u32) -> u32 {
        let span = max_inclusive.saturating_sub(min).saturating_add(1);
        min + (self.next_u32() % span)
    }

    fn range_i32(&mut self, min: i32, max_inclusive: i32) -> i32 {
        let span = max_inclusive.saturating_sub(min).unsigned_abs() + 1;
        min + (self.next_u32() % span) as i32
    }
}

/// Two-state idle/active lifecycle avoiding redundant cross-field booleans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Idle { since_ms: Option<u64> },
    Active { last_frame_ms: Option<u64> },
}

/// Hardware-blind, zero-heap Badger Arcade disco & New Year's Eve fireworks screensaver.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DiscoScreensaver {
    mode: Mode,
    frame: u32,
    rng: Rng32,
    rockets: [RocketPhase; MAX_ROCKETS],
    audio: DiscoAudioSynth,
}

impl DiscoScreensaver {
    /// Code-free primary constructor starting idle with deterministic staggered rocket timers.
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            mode: Mode::Idle { since_ms: None },
            frame: 0,
            rng: Rng32::new(Rng32::INITIAL_SEED),
            rockets: Self::initial_rockets(),
            audio: DiscoAudioSynth::new(),
        }
    }

    const fn initial_rockets() -> [RocketPhase; MAX_ROCKETS] {
        [
            RocketPhase::Dormant(0),
            RocketPhase::Dormant(7),
            RocketPhase::Dormant(15),
            RocketPhase::Dormant(24),
            RocketPhase::Dormant(33),
            RocketPhase::Dormant(43),
        ]
    }

    /// Returns `true` when the screensaver is currently displayed.
    #[must_use]
    pub(crate) const fn is_active(&self) -> bool {
        matches!(self.mode, Mode::Active { .. })
    }

    /// Current animation frame counter while active (increments every [`SCREENSAVER_FRAME_MS`]).
    #[must_use]
    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }

    /// Read-only slice of all firework rocket slots for rendering.
    #[must_use]
    pub(crate) const fn rockets(&self) -> &[RocketPhase; MAX_ROCKETS] {
        &self.rockets
    }

    /// Records real user input so the 5-minute inactivity timer restarts on the next tick.
    pub(crate) fn note_activity(&mut self) {
        if matches!(self.mode, Mode::Idle { .. }) {
            self.mode = Mode::Idle { since_ms: None };
        }
    }

    /// Manually starts the screensaver immediately (e.g. from the Badger Arcade `SCREENSAVER`
    /// menu action), anchoring frame pacing on the next `tick(now_ms)`.
    pub(crate) fn activate_now(&mut self) {
        let seed_ms = match self.mode {
            Mode::Idle { since_ms } => since_ms.unwrap_or(0),
            Mode::Active { last_frame_ms } => last_frame_ms.unwrap_or(0),
        }
        .wrapping_add(u64::from(self.frame));
        self.activate(seed_ms, None);
    }

    /// Dismisses the screensaver if active and resets the inactivity timer.
    pub(crate) fn dismiss(&mut self) {
        if self.is_active() {
            self.audio.reset(0);
        }
        self.mode = Mode::Idle { since_ms: None };
    }

    /// Advances idle tracking and, when active, steps the disco & fireworks simulation at
    /// monotonic timestamp `now_ms`.
    pub(crate) fn tick(&mut self, now_ms: u64) -> ScreensaverTick {
        match self.mode {
            Mode::Idle { since_ms: None } => {
                self.mode = Mode::Idle {
                    since_ms: Some(now_ms),
                };
                ScreensaverTick::Inactive
            }
            Mode::Idle {
                since_ms: Some(since),
            } if now_ms.saturating_sub(since) >= SCREENSAVER_IDLE_MS => {
                self.activate(now_ms, Some(now_ms));
                ScreensaverTick::Activated
            }
            Mode::Idle { .. } => ScreensaverTick::Inactive,
            Mode::Active {
                last_frame_ms: None,
            } => {
                self.mode = Mode::Active {
                    last_frame_ms: Some(now_ms),
                };
                self.step_simulation();
                ScreensaverTick::FrameAdvanced
            }
            Mode::Active {
                last_frame_ms: Some(prev),
            } if now_ms.saturating_sub(prev) >= SCREENSAVER_FRAME_MS => {
                self.mode = Mode::Active {
                    last_frame_ms: Some(now_ms),
                };
                self.step_simulation();
                ScreensaverTick::FrameAdvanced
            }
            Mode::Active { .. } => ScreensaverTick::ActiveWaiting,
        }
    }

    fn activate(&mut self, seed_ms: u64, anchor_ms: Option<u64>) {
        self.mode = Mode::Active {
            last_frame_ms: anchor_ms,
        };
        self.frame = 0;
        self.rng = Rng32::new(Rng32::INITIAL_SEED ^ (seed_ms as u32));
        self.rockets = Self::initial_rockets();
        self.audio
            .reset(((seed_ms / 1_000) as usize) % DISCO_TRACK_COUNT);
        // Immediately launch slot 0 so the first rendered frame already has a rising rocket.
        self.step_rockets();
    }

    fn step_simulation(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        self.step_rockets();
    }

    fn step_rockets(&mut self) {
        for (slot, rocket) in self.rockets.iter_mut().enumerate() {
            if let Some((pan, palette)) = rocket.step(slot, &mut self.rng) {
                self.audio.trigger_firework_bang(pan, palette);
            }
        }
    }
}

impl AudioSource for DiscoScreensaver {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.is_active() {
            self.audio.mix_stereo_i16(out);
        } else {
            out.fill([0, 0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rockets_ascend_explode_and_trigger_audible_bang() {
        let mut saver = DiscoScreensaver::new();
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);

        let mut saw_ascending = false;
        let mut saw_exploding = false;
        let mut saw_bang = false;
        let mut now = SCREENSAVER_IDLE_MS;

        for _ in 0..70 {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
            for phase in saver.rockets() {
                match phase {
                    RocketPhase::Ascending(_) => saw_ascending = true,
                    RocketPhase::Exploding(_) => saw_exploding = true,
                    RocketPhase::Dormant(_) => {}
                }
            }
            if saver.audio.has_active_bang() {
                saw_bang = true;
            }
        }

        assert!(saw_ascending);
        assert!(saw_exploding);
        assert!(saw_bang);
    }
}
