//! Zero-heap, `#![no_std]` Badger Arcade idle screensaver simulation: tracks the 5-minute
//! inactivity timeout and drives deterministic retro New Year's Eve disco & fireworks, the
//! Miami Sunset Convertible coastal cruise, or the Rooftop Festival DJ Party with rotating
//! party songs.

use badger_abi::AudioSource;

use crate::circus_screensaver::CircusScene;
use crate::dj_screensaver::DjScene;
use crate::kirmes_screensaver::KirmesScene;
use crate::miami_screensaver::MiamiScene;
use crate::midnight_screensaver::MidnightScene;
use crate::screensaver_audio::{DiscoAudioSynth, StereoPan, DISCO_TRACK_COUNT};
use crate::tokyo_screensaver::TokyoScene;
use crate::ukulele_screensaver::UkuleleScene;

/// Selectable Badger Arcade idle screensaver mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreensaverKind {
    /// Rotates automatically across Disco, Miami, Dj, Midnight, Ukulele, Tokyo, Circus, and Kirmes
    /// every [`SCREENSAVER_ALTERNATE_FRAMES`] frames (3 minutes) and across consecutive activations.
    #[default]
    Auto,
    /// Retro 70s/80s disco dancers, spinning mirror ball, and New Year's Eve fireworks.
    Disco,
    /// Miami sunset convertible cruising along Ocean Drive with wind-blown hair, relaxing
    /// chillwave & ocean audio, and lively coastal background action.
    Miami,
    /// Open-air rooftop festival DJ spinning rotating party songs in front of a dancing crowd
    /// with LED spectrum wall, sweeping lasers, CO2 cryo jets, and confetti bursts.
    Dj,
    /// New York high-society midnight party on a 3D skyscraper rooftop with Art-Deco skyline,
    /// retro lounge jazz, and occasional distant fire truck, ambulance, and police sirens below.
    Midnight,
    /// Cheerful plump man in a floral aloha shirt strumming a Hawaiian ukulele on a golden
    /// tropical sunset beach with pastel rainbow, swaying palms, and floating musical notes.
    Ukulele,
    /// Rainy midnight Tokyo neon alleyway with a cozy steaming ramen yatai stall, swaying red
    /// lanterns, elevated Shinkansen viaduct, Lo-Fi Rhodes & rain audio, and cat/badger cameos.
    Tokyo,
    /// Classic red-and-ivory big-top circus with oval sawdust ring (Manege), rotating live acts,
    /// enthusiastic cheering grandstand spectators, calliope march music, and confetti bursts.
    Circus,
    /// German night Kirmes (funfair / Volksfest) with rotating illuminated Ferris wheel, striped
    /// dome carousel, freefall tower, midway stalls, fairground street-organ music, and Badger cameo.
    Kirmes,
}

impl ScreensaverKind {
    /// All available Badger Arcade screensaver modes in menu cycle order.
    pub const ALL: [Self; 9] = [
        Self::Auto,
        Self::Disco,
        Self::Miami,
        Self::Dj,
        Self::Midnight,
        Self::Ukulele,
        Self::Tokyo,
        Self::Circus,
        Self::Kirmes,
    ];

    /// Compact uppercase English mode name shown inside the `Select` menu modal.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "AUTO",
            Self::Disco => "DISCO",
            Self::Miami => "MIAMI",
            Self::Dj => "DJ",
            Self::Midnight => "MIDNIGHT",
            Self::Ukulele => "UKULELE",
            Self::Tokyo => "TOKYO",
            Self::Circus => "CIRCUS",
            Self::Kirmes => "KIRMES",
        }
    }

    /// Returns the next or previous mode in [`Self::ALL`] wrapping cleanly at both ends.
    #[must_use]
    pub const fn cycle(self, delta: i8) -> Self {
        let idx = match self {
            Self::Auto => 0usize,
            Self::Disco => 1usize,
            Self::Miami => 2usize,
            Self::Dj => 3usize,
            Self::Midnight => 4usize,
            Self::Ukulele => 5usize,
            Self::Tokyo => 6usize,
            Self::Circus => 7usize,
            Self::Kirmes => 8usize,
        };
        let len = Self::ALL.len();
        let next = if delta < 0 {
            (idx + len - 1) % len
        } else {
            (idx + 1) % len
        };
        Self::ALL[next]
    }
}

/// Inactivity duration (5 minutes = `300_000 ms`) before Badger Arcade enters the screensaver.
pub const SCREENSAVER_IDLE_MS: u64 = 5 * 60 * 1_000;

/// Animation frame period (`50 ms` = 20 FPS) while the screensaver is active.
pub const SCREENSAVER_FRAME_MS: u64 = 50;

/// Number of animation frames (`3_600` frames = 3 minutes at 20 FPS) before [`ScreensaverKind::Auto`]
/// switches automatically across Disco, Miami, and Dj.
pub const SCREENSAVER_ALTERNATE_FRAMES: u32 = 3 * 60 * 20;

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
    fn step(&mut self, slot: usize, rng: &mut Rng32) -> Option<(StereoPan, u8)> {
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
                    *self = Self::Exploding(Explosion {
                        cx,
                        cy,
                        age: 0,
                        max_age: rng.range_u32(26, 36) as u16,
                        radius_scale: rng.range_u32(190, 275) as u16,
                        palette: r.palette,
                        style: r.style,
                    });
                    Some((StereoPan::from_virtual_x(cx), r.palette))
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

/// Tiny deterministic xorshift32 PRNG shared across screensaver simulations and audio synths.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rng32(u32);

impl Rng32 {
    const INITIAL_SEED: u32 = 0x2026_1231;

    pub(crate) const fn new(seed: u32) -> Self {
        Self(if seed == 0 { Self::INITIAL_SEED } else { seed })
    }

    pub(crate) fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    #[inline]
    pub(crate) fn next_noise_i32(&mut self) -> i32 {
        (self.next_u32() as i16) as i32
    }

    pub(crate) fn range_u32(&mut self, min: u32, max_inclusive: u32) -> u32 {
        let span = max_inclusive.saturating_sub(min).saturating_add(1);
        min + (self.next_u32() % span)
    }

    fn range_i32(&mut self, min: i32, max_inclusive: i32) -> i32 {
        let span = max_inclusive.saturating_sub(min).unsigned_abs() + 1;
        min + (self.next_u32() % span) as i32
    }
}

/// Concrete playable screensaver theme (never `Auto`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScreensaverTheme {
    Disco,
    Miami,
    Dj,
    Midnight,
    Ukulele,
    Tokyo,
    Circus,
    Kirmes,
}

impl ScreensaverTheme {
    const fn next(self) -> Self {
        match self {
            Self::Disco => Self::Miami,
            Self::Miami => Self::Dj,
            Self::Dj => Self::Midnight,
            Self::Midnight => Self::Ukulele,
            Self::Ukulele => Self::Tokyo,
            Self::Tokyo => Self::Circus,
            Self::Circus => Self::Kirmes,
            Self::Kirmes => Self::Disco,
        }
    }

    const fn as_kind(self) -> ScreensaverKind {
        match self {
            Self::Disco => ScreensaverKind::Disco,
            Self::Miami => ScreensaverKind::Miami,
            Self::Dj => ScreensaverKind::Dj,
            Self::Midnight => ScreensaverKind::Midnight,
            Self::Ukulele => ScreensaverKind::Ukulele,
            Self::Tokyo => ScreensaverKind::Tokyo,
            Self::Circus => ScreensaverKind::Circus,
            Self::Kirmes => ScreensaverKind::Kirmes,
        }
    }

    fn start(self, seed_ms: u64) -> ActiveScreensaverScene {
        match self {
            Self::Disco => ActiveScreensaverScene::Disco(DiscoScene::seeded(seed_ms)),
            Self::Miami => ActiveScreensaverScene::Miami(MiamiScene::seeded(seed_ms)),
            Self::Dj => ActiveScreensaverScene::Dj(DjScene::seeded(seed_ms)),
            Self::Midnight => ActiveScreensaverScene::Midnight(MidnightScene::seeded(seed_ms)),
            Self::Ukulele => ActiveScreensaverScene::Ukulele(UkuleleScene::seeded(seed_ms)),
            Self::Tokyo => ActiveScreensaverScene::Tokyo(TokyoScene::seeded(seed_ms)),
            Self::Circus => ActiveScreensaverScene::Circus(CircusScene::seeded(seed_ms)),
            Self::Kirmes => ActiveScreensaverScene::Kirmes(KirmesScene::seeded(seed_ms)),
        }
    }
}

/// Two-state idle/active lifecycle avoiding detached frame counters and cross-field booleans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Idle {
        since_ms: Option<u64>,
    },
    Active {
        last_frame_ms: Option<u64>,
        scene_frames: u32,
    },
}

/// Hardware-blind, zero-heap retro disco & New Year's Eve fireworks scene state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DiscoScene {
    frame: u32,
    rng: Rng32,
    rockets: [RocketPhase; MAX_ROCKETS],
    audio: DiscoAudioSynth,
}

impl DiscoScene {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            frame: 0,
            rng: Rng32::new(Rng32::INITIAL_SEED),
            rockets: Self::initial_rockets(),
            audio: DiscoAudioSynth::new(),
        }
    }

    #[must_use]
    fn seeded(seed_ms: u64) -> Self {
        let mut scene = Self {
            frame: 0,
            rng: Rng32::new(Rng32::INITIAL_SEED ^ (seed_ms as u32)),
            rockets: Self::initial_rockets(),
            audio: DiscoAudioSynth::with_track(((seed_ms / 1_000) as usize) % DISCO_TRACK_COUNT),
        };
        // Immediately launch slot 0 so the first rendered frame already has a rising rocket.
        scene.step_rockets();
        scene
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

    #[must_use]
    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }

    #[must_use]
    pub(crate) const fn rockets(&self) -> &[RocketPhase; MAX_ROCKETS] {
        &self.rockets
    }

    fn step(&mut self) {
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

/// Active simulation scene inside [`ArcadeScreensaver`].
#[derive(Clone, Copy, Debug)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum ActiveScreensaverScene {
    Disco(DiscoScene),
    Miami(MiamiScene),
    Dj(DjScene),
    Midnight(MidnightScene),
    Ukulele(UkuleleScene),
    Tokyo(TokyoScene),
    Circus(CircusScene),
    Kirmes(KirmesScene),
}

impl ActiveScreensaverScene {
    const fn theme(&self) -> ScreensaverTheme {
        match self {
            Self::Disco(_) => ScreensaverTheme::Disco,
            Self::Miami(_) => ScreensaverTheme::Miami,
            Self::Dj(_) => ScreensaverTheme::Dj,
            Self::Midnight(_) => ScreensaverTheme::Midnight,
            Self::Ukulele(_) => ScreensaverTheme::Ukulele,
            Self::Tokyo(_) => ScreensaverTheme::Tokyo,
            Self::Circus(_) => ScreensaverTheme::Circus,
            Self::Kirmes(_) => ScreensaverTheme::Kirmes,
        }
    }

    const fn frame(&self) -> u32 {
        match self {
            Self::Disco(disco) => disco.frame(),
            Self::Miami(miami) => miami.frame(),
            Self::Dj(dj) => dj.frame(),
            Self::Midnight(midnight) => midnight.frame(),
            Self::Ukulele(ukulele) => ukulele.frame(),
            Self::Tokyo(tokyo) => tokyo.frame(),
            Self::Circus(circus) => circus.frame(),
            Self::Kirmes(kirmes) => kirmes.frame(),
        }
    }

    fn step(&mut self) {
        match self {
            Self::Disco(disco) => disco.step(),
            Self::Miami(miami) => miami.step(),
            Self::Dj(dj) => dj.step(),
            Self::Midnight(midnight) => midnight.step(),
            Self::Ukulele(ukulele) => ukulele.step(),
            Self::Tokyo(tokyo) => tokyo.step(),
            Self::Circus(circus) => circus.step(),
            Self::Kirmes(kirmes) => kirmes.step(),
        }
    }
}

/// Hardware-blind, zero-heap Badger Arcade idle screensaver controller managing inactivity timing,
/// theme selection ([`ScreensaverKind`]), automatic alternation, frame pacing, and stereo audio.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ArcadeScreensaver {
    kind: ScreensaverKind,
    next_auto_theme: ScreensaverTheme,
    mode: Mode,
    scene: ActiveScreensaverScene,
}

impl ArcadeScreensaver {
    /// Code-free primary constructor starting idle with [`ScreensaverKind::Auto`] selected
    /// (starts on Disco first and alternates automatically with Miami).
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            kind: ScreensaverKind::Auto,
            next_auto_theme: ScreensaverTheme::Disco,
            mode: Mode::Idle { since_ms: None },
            scene: ActiveScreensaverScene::Disco(DiscoScene::new()),
        }
    }

    /// Currently selected [`ScreensaverKind`] (`Auto`, `Disco`, `Miami`, or `Dj`).
    #[must_use]
    pub(crate) const fn kind(&self) -> ScreensaverKind {
        self.kind
    }

    /// Concrete scene currently running (`Some(Disco)`, `Some(Miami)`, or `Some(Dj)`), or `None`
    /// when idle.
    #[must_use]
    pub(crate) const fn active_scene_kind(&self) -> Option<ScreensaverKind> {
        if self.is_active() {
            Some(self.scene.theme().as_kind())
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(crate) fn set_kind(&mut self, kind: ScreensaverKind) {
        self.kind = kind;
    }

    /// Cycles [`ScreensaverKind`] forward (`delta >= 0`) or backward (`delta < 0`).
    pub(crate) fn cycle_kind(&mut self, delta: i8) {
        self.kind = self.kind.cycle(delta);
    }

    /// Returns `true` when the screensaver is currently displayed.
    #[must_use]
    pub(crate) const fn is_active(&self) -> bool {
        matches!(self.mode, Mode::Active { .. })
    }

    /// Read-only access to the active screensaver scene for rendering.
    #[must_use]
    pub(crate) const fn scene(&self) -> &ActiveScreensaverScene {
        &self.scene
    }

    /// Records real user input so the 5-minute inactivity timer restarts on the next tick.
    pub(crate) fn note_activity(&mut self) {
        if matches!(self.mode, Mode::Idle { .. }) {
            self.mode = Mode::Idle { since_ms: None };
        }
    }

    /// Manually starts the currently selected screensaver immediately (e.g. from the Badger
    /// Arcade `SCREENSAVER` menu action), anchoring frame pacing on the next `tick(now_ms)`.
    pub(crate) fn activate_now(&mut self) {
        let seed_ms = match self.mode {
            Mode::Idle { since_ms } => since_ms.unwrap_or(0),
            Mode::Active { last_frame_ms, .. } => last_frame_ms.unwrap_or(0),
        }
        .wrapping_add(u64::from(self.scene.frame()));
        self.activate(seed_ms, None);
    }

    /// Dismisses the screensaver if active and resets the inactivity timer.
    pub(crate) fn dismiss(&mut self) {
        self.mode = Mode::Idle { since_ms: None };
    }

    /// Advances idle tracking and, when active, steps the active screensaver simulation at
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
                scene_frames,
            } => {
                self.step_active(now_ms, scene_frames);
                ScreensaverTick::FrameAdvanced
            }
            Mode::Active {
                last_frame_ms: Some(prev),
                scene_frames,
            } if now_ms.saturating_sub(prev) >= SCREENSAVER_FRAME_MS => {
                self.step_active(now_ms, scene_frames);
                ScreensaverTick::FrameAdvanced
            }
            Mode::Active { .. } => ScreensaverTick::ActiveWaiting,
        }
    }

    fn activate(&mut self, seed_ms: u64, anchor_ms: Option<u64>) {
        let theme = match self.kind {
            ScreensaverKind::Auto => {
                let pick = self.next_auto_theme;
                self.next_auto_theme = pick.next();
                pick
            }
            ScreensaverKind::Disco => ScreensaverTheme::Disco,
            ScreensaverKind::Miami => ScreensaverTheme::Miami,
            ScreensaverKind::Dj => ScreensaverTheme::Dj,
            ScreensaverKind::Midnight => ScreensaverTheme::Midnight,
            ScreensaverKind::Ukulele => ScreensaverTheme::Ukulele,
            ScreensaverKind::Circus => ScreensaverTheme::Circus,
            ScreensaverKind::Tokyo => ScreensaverTheme::Tokyo,
            ScreensaverKind::Kirmes => ScreensaverTheme::Kirmes,
        };
        self.mode = Mode::Active {
            last_frame_ms: anchor_ms,
            scene_frames: 0,
        };
        self.scene = theme.start(seed_ms);
    }

    fn step_active(&mut self, now_ms: u64, scene_frames: u32) {
        let next_frames = scene_frames.saturating_add(1);
        if self.kind == ScreensaverKind::Auto && next_frames >= SCREENSAVER_ALTERNATE_FRAMES {
            let next_theme = self.scene.theme().next();
            self.next_auto_theme = next_theme.next();
            self.mode = Mode::Active {
                last_frame_ms: Some(now_ms),
                scene_frames: 0,
            };
            self.scene = next_theme.start(now_ms);
            return;
        }
        self.mode = Mode::Active {
            last_frame_ms: Some(now_ms),
            scene_frames: next_frames,
        };
        self.scene.step();
    }
}

impl AudioSource for ArcadeScreensaver {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if !self.is_active() {
            out.fill([0, 0]);
            return;
        }
        match &mut self.scene {
            ActiveScreensaverScene::Disco(disco) => disco.audio.mix_stereo_i16(out),
            ActiveScreensaverScene::Miami(miami) => miami.mix_stereo_i16(out),
            ActiveScreensaverScene::Dj(dj) => dj.mix_stereo_i16(out),
            ActiveScreensaverScene::Midnight(midnight) => midnight.mix_stereo_i16(out),
            ActiveScreensaverScene::Ukulele(ukulele) => ukulele.mix_stereo_i16(out),
            ActiveScreensaverScene::Circus(circus) => circus.mix_stereo_i16(out),
            ActiveScreensaverScene::Tokyo(tokyo) => tokyo.mix_stereo_i16(out),
            ActiveScreensaverScene::Kirmes(kirmes) => kirmes.mix_stereo_i16(out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rockets_ascend_explode_and_trigger_audible_bang() {
        let mut saver = ArcadeScreensaver::new();
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);

        let mut saw_ascending = false;
        let mut saw_exploding = false;
        let mut saw_bang = false;
        let mut now = SCREENSAVER_IDLE_MS;

        for _ in 0..70 {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
            if let ActiveScreensaverScene::Disco(disco) = saver.scene() {
                for phase in disco.rockets() {
                    match phase {
                        RocketPhase::Ascending(_) => saw_ascending = true,
                        RocketPhase::Exploding(_) => saw_exploding = true,
                        RocketPhase::Dormant(_) => {}
                    }
                }
                if disco.audio.has_active_bang() {
                    saw_bang = true;
                }
            }
        }

        assert!(saw_ascending);
        assert!(saw_exploding);
        assert!(saw_bang);
    }

    #[test]
    fn selecting_miami_kind_activates_miami_scene_on_idle_timeout() {
        let mut saver = ArcadeScreensaver::new();
        saver.set_kind(ScreensaverKind::Miami);
        assert_eq!(saver.kind(), ScreensaverKind::Miami);
        assert_eq!(saver.active_scene_kind(), None);
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Miami));
    }

    #[test]
    fn selecting_dj_kind_activates_dj_scene_on_idle_timeout() {
        let mut saver = ArcadeScreensaver::new();
        saver.set_kind(ScreensaverKind::Dj);
        assert_eq!(saver.kind(), ScreensaverKind::Dj);
        assert_eq!(saver.active_scene_kind(), None);
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Dj));
    }

    #[test]
    fn selecting_midnight_kind_activates_midnight_scene_on_idle_timeout() {
        let mut saver = ArcadeScreensaver::new();
        saver.set_kind(ScreensaverKind::Midnight);
        assert_eq!(saver.kind(), ScreensaverKind::Midnight);
        assert_eq!(saver.active_scene_kind(), None);
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Midnight));
    }

    #[test]
    fn selecting_ukulele_kind_activates_ukulele_scene_on_idle_timeout() {
        let mut saver = ArcadeScreensaver::new();
        saver.set_kind(ScreensaverKind::Ukulele);
        assert_eq!(saver.kind(), ScreensaverKind::Ukulele);
        assert_eq!(saver.active_scene_kind(), None);
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Ukulele));
    }

    #[test]
    fn selecting_tokyo_kind_activates_tokyo_scene_on_idle_timeout() {
        let mut saver = ArcadeScreensaver::new();
        saver.set_kind(ScreensaverKind::Tokyo);
        assert_eq!(saver.kind(), ScreensaverKind::Tokyo);
        assert_eq!(saver.active_scene_kind(), None);
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Tokyo));
    }

    #[test]
    fn selecting_circus_kind_activates_circus_scene_on_idle_timeout() {
        let mut saver = ArcadeScreensaver::new();
        saver.set_kind(ScreensaverKind::Circus);
        assert_eq!(saver.kind(), ScreensaverKind::Circus);
        assert_eq!(saver.active_scene_kind(), None);
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Circus));
    }

    #[test]
    fn selecting_kirmes_kind_activates_kirmes_scene_on_idle_timeout() {
        let mut saver = ArcadeScreensaver::new();
        saver.set_kind(ScreensaverKind::Kirmes);
        assert_eq!(saver.kind(), ScreensaverKind::Kirmes);
        assert_eq!(saver.active_scene_kind(), None);
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Kirmes));
    }

    #[test]
    fn auto_mode_rotates_across_all_themes_while_running_and_across_activations() {
        let mut saver = ArcadeScreensaver::new();
        assert_eq!(saver.kind(), ScreensaverKind::Auto);
        assert_eq!(saver.active_scene_kind(), None);

        // First activation starts on Disco, then rotates Miami -> Dj -> Midnight -> Ukulele -> Tokyo -> Circus -> Disco.
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        let mut now = SCREENSAVER_IDLE_MS;
        assert_eq!(saver.tick(now), ScreensaverTick::Activated);
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Disco));

        for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
        }
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Miami));

        for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
        }
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Dj));

        for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
        }
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Midnight));

        for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
        }
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Ukulele));

        for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
        }
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Tokyo));

        for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
        }
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Circus));

        for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
        }
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Kirmes));

        for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
        }
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Disco));

        // Dismissing returns None and reactivating in Auto mode advances to the next scene (Miami).
        saver.dismiss();
        assert_eq!(saver.active_scene_kind(), None);
        saver.activate_now();
        assert_eq!(saver.active_scene_kind(), Some(ScreensaverKind::Miami));
    }
}
