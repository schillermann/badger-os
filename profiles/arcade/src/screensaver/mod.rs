//! Zero-heap, `#![no_std]` Badger Arcade idle screensaver subsystem: tracks the 5-minute
//! inactivity timeout and orchestrates deterministic retro pixel-art scenes with live stereo audio.

mod bollywood;
mod canvas;
mod circus;
mod disco;
mod dj;
mod dsp;
mod highrise;
mod kirmes;
mod miami;
mod midnight;
mod particles;
mod rhine;
mod subway;
mod tokyo;
mod ukulele;

use badger_abi::AudioSource;
use badger_compositor::{Drawable, Framebuffer};

use bollywood::BollywoodScene;
use canvas::PixelCanvas;
use circus::CircusScene;
use disco::DiscoScene;
use dj::DjScene;
use highrise::HighriseScene;
use kirmes::KirmesScene;
use miami::MiamiScene;
use midnight::MidnightScene;
use particles::Rng32;
use rhine::RhineScene;
use subway::SubwayScene;
use tokyo::TokyoScene;
use ukulele::UkuleleScene;

/// Uniform narrow contract implemented by every Badger Arcade screensaver theme.
trait ScreensaverScene {
    /// Current animation frame counter (increments at 20 FPS).
    fn frame(&self) -> u32;

    /// Advances the scene simulation by one frame (`50 ms`).
    fn step(&mut self);

    /// Mixes stereo `48 kHz` PCM audio into `out`.
    fn mix_audio(&mut self, out: &mut [[i16; 2]]);

    /// Renders this scene directly onto `canvas` (*Tell, don't ask* — no external `*Renderer`).
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>);
}

/// Selectable Badger Arcade idle screensaver mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreensaverKind {
    /// Rotates automatically in shuffled random order across all themes every
    /// [`SCREENSAVER_ALTERNATE_FRAMES`] frames (3 minutes) and across consecutive activations,
    /// without repeating a theme within a full round or back-to-back across rounds.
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
    /// Underground U-Bahn station where commuters party and dance on the platform around a pulsing
    /// boombox until the yellow train arrives, board through sliding doors, and are dispatched by
    /// a uniformed railway attendant holding up the departure paddle before the next crew arrives.
    Subway,
    /// Big-city night high-rise apartment tower (*Hochhaus*) where residents repeatedly step out
    /// onto projecting balconies to dance and go back inside while multiple windows glow with
    /// lively indoor house parties, backed by upbeat stereo city-pop & nu-disco audio.
    Highrise,
    /// Festive Bollywood palace dance in front of an illuminated Mughal marble palace with
    /// twilight golden sky, swaying marigold garlands, reflecting pool with floating diyas,
    /// synchronized dance troupe & lead couple, Badger cameo, and dhol/sitar stereo music.
    Bollywood,
    /// Wooden pier on the Rhine (*Steg am Rhein*) where a festive party boat repeatedly docks,
    /// lowers its gangway, and celebrates on the sun deck while the sky smoothly cycles through
    /// day, sunset, starry night, and dawn with party-boat & river audio.
    Rhine,
}

impl ScreensaverKind {
    /// All available Badger Arcade screensaver modes in menu cycle order.
    pub const ALL: [Self; 13] = [
        Self::Auto,
        Self::Disco,
        Self::Miami,
        Self::Dj,
        Self::Midnight,
        Self::Ukulele,
        Self::Tokyo,
        Self::Circus,
        Self::Kirmes,
        Self::Subway,
        Self::Highrise,
        Self::Bollywood,
        Self::Rhine,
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
            Self::Subway => "SUBWAY",
            Self::Highrise => "HIGHRISE",
            Self::Bollywood => "BOLLYWOOD",
            Self::Rhine => "RHINE",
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
            Self::Subway => 9usize,
            Self::Highrise => 10usize,
            Self::Bollywood => 11usize,
            Self::Rhine => 12usize,
        };
        let len = Self::ALL.len();
        let next = if delta < 0 {
            (idx + len - 1) % len
        } else {
            (idx + 1) % len
        };
        Self::ALL[next]
    }

    const fn theme(self) -> Option<ScreensaverTheme> {
        match self {
            Self::Auto => None,
            Self::Disco => Some(ScreensaverTheme::Disco),
            Self::Miami => Some(ScreensaverTheme::Miami),
            Self::Dj => Some(ScreensaverTheme::Dj),
            Self::Midnight => Some(ScreensaverTheme::Midnight),
            Self::Ukulele => Some(ScreensaverTheme::Ukulele),
            Self::Tokyo => Some(ScreensaverTheme::Tokyo),
            Self::Circus => Some(ScreensaverTheme::Circus),
            Self::Kirmes => Some(ScreensaverTheme::Kirmes),
            Self::Subway => Some(ScreensaverTheme::Subway),
            Self::Highrise => Some(ScreensaverTheme::Highrise),
            Self::Bollywood => Some(ScreensaverTheme::Bollywood),
            Self::Rhine => Some(ScreensaverTheme::Rhine),
        }
    }
}

/// Inactivity duration (5 minutes = `300_000 ms`) before Badger Arcade enters the screensaver.
pub const SCREENSAVER_IDLE_MS: u64 = 5 * 60 * 1_000;

/// Animation frame period (`50 ms` = 20 FPS) while the screensaver is active.
pub const SCREENSAVER_FRAME_MS: u64 = 50;

/// Number of animation frames (`3_600` frames = 3 minutes at 20 FPS) before [`ScreensaverKind::Auto`]
/// switches automatically across the rotating themes.
pub const SCREENSAVER_ALTERNATE_FRAMES: u32 = 3 * 60 * 20;

/// Result of advancing [`ArcadeScreensaver::tick`].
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
    Subway,
    Highrise,
    Bollywood,
    Rhine,
}

impl ScreensaverTheme {
    const ALL: [Self; 12] = [
        Self::Disco,
        Self::Miami,
        Self::Dj,
        Self::Midnight,
        Self::Ukulele,
        Self::Tokyo,
        Self::Circus,
        Self::Kirmes,
        Self::Subway,
        Self::Highrise,
        Self::Bollywood,
        Self::Rhine,
    ];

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
            Self::Subway => ScreensaverKind::Subway,
            Self::Highrise => ScreensaverKind::Highrise,
            Self::Bollywood => ScreensaverKind::Bollywood,
            Self::Rhine => ScreensaverKind::Rhine,
        }
    }

    fn start(self, seed_ms: u64) -> ActiveScene {
        match self {
            Self::Disco => ActiveScene::Disco(DiscoScene::seeded(seed_ms)),
            Self::Miami => ActiveScene::Miami(MiamiScene::seeded(seed_ms)),
            Self::Dj => ActiveScene::Dj(DjScene::seeded(seed_ms)),
            Self::Midnight => ActiveScene::Midnight(MidnightScene::seeded(seed_ms)),
            Self::Ukulele => ActiveScene::Ukulele(UkuleleScene::seeded(seed_ms)),
            Self::Tokyo => ActiveScene::Tokyo(TokyoScene::seeded(seed_ms)),
            Self::Circus => ActiveScene::Circus(CircusScene::seeded(seed_ms)),
            Self::Kirmes => ActiveScene::Kirmes(KirmesScene::seeded(seed_ms)),
            Self::Subway => ActiveScene::Subway(SubwayScene::seeded(seed_ms)),
            Self::Highrise => ActiveScene::Highrise(HighriseScene::seeded(seed_ms)),
            Self::Bollywood => ActiveScene::Bollywood(BollywoodScene::seeded(seed_ms)),
            Self::Rhine => ActiveScene::Rhine(RhineScene::seeded(seed_ms)),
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

/// Stack-resident active scene container (zero-heap composition root delegating to [`ScreensaverScene`]).
#[derive(Clone, Copy, Debug)]
#[allow(clippy::large_enum_variant)]
enum ActiveScene {
    Disco(DiscoScene),
    Miami(MiamiScene),
    Dj(DjScene),
    Midnight(MidnightScene),
    Ukulele(UkuleleScene),
    Tokyo(TokyoScene),
    Circus(CircusScene),
    Kirmes(KirmesScene),
    Subway(SubwayScene),
    Highrise(HighriseScene),
    Bollywood(BollywoodScene),
    Rhine(RhineScene),
}

macro_rules! dispatch_scene {
    ($self:expr, $s:ident => $body:expr) => {
        match $self {
            ActiveScene::Disco($s) => $body,
            ActiveScene::Miami($s) => $body,
            ActiveScene::Dj($s) => $body,
            ActiveScene::Midnight($s) => $body,
            ActiveScene::Ukulele($s) => $body,
            ActiveScene::Tokyo($s) => $body,
            ActiveScene::Circus($s) => $body,
            ActiveScene::Kirmes($s) => $body,
            ActiveScene::Subway($s) => $body,
            ActiveScene::Highrise($s) => $body,
            ActiveScene::Bollywood($s) => $body,
            ActiveScene::Rhine($s) => $body,
        }
    };
}

impl ActiveScene {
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
            Self::Subway(_) => ScreensaverTheme::Subway,
            Self::Highrise(_) => ScreensaverTheme::Highrise,
            Self::Bollywood(_) => ScreensaverTheme::Bollywood,
            Self::Rhine(_) => ScreensaverTheme::Rhine,
        }
    }

    fn frame(&self) -> u32 {
        dispatch_scene!(self, s => s.frame())
    }

    fn step(&mut self) {
        dispatch_scene!(self, s => s.step());
    }

    fn mix_audio(&mut self, out: &mut [[i16; 2]]) {
        dispatch_scene!(self, s => s.mix_audio(out));
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        dispatch_scene!(self, s => s.draw(canvas));
    }
}

/// Zero-heap shuffle-bag for [`ScreensaverKind::Auto`]: deals every concrete [`ScreensaverTheme`]
/// once per round in Fisher-Yates shuffled order and avoids back-to-back repeats across rounds.
#[derive(Clone, Copy, Debug)]
enum ThemeDeck {
    Unshuffled,
    Shuffled {
        order: [ScreensaverTheme; ScreensaverTheme::ALL.len()],
        cursor: usize,
        rng: Rng32,
    },
}

impl ThemeDeck {
    fn shuffle(order: &mut [ScreensaverTheme], rng: &mut Rng32) {
        for i in (1..order.len()).rev() {
            let j = (rng.next_u32() as usize) % (i + 1);
            order.swap(i, j);
        }
    }

    fn draw(&mut self, seed_ms: u64) -> ScreensaverTheme {
        match self {
            Self::Unshuffled => {
                let mut rng = Rng32::seeded(seed_ms);
                let mut order = ScreensaverTheme::ALL;
                Self::shuffle(&mut order, &mut rng);
                let pick = order[0];
                *self = Self::Shuffled {
                    order,
                    cursor: 1,
                    rng,
                };
                pick
            }
            Self::Shuffled { order, cursor, rng } => {
                if *cursor >= order.len() {
                    let prev = order[order.len() - 1];
                    rng.mix(seed_ms);
                    Self::shuffle(order, rng);
                    if order[0] == prev {
                        let swap_idx = 1 + (rng.next_u32() as usize) % (order.len() - 1);
                        order.swap(0, swap_idx);
                    }
                    *cursor = 0;
                }
                let pick = order[*cursor];
                *cursor += 1;
                pick
            }
        }
    }
}

/// Hardware-blind, zero-heap Badger Arcade idle screensaver managing inactivity timing,
/// theme selection ([`ScreensaverKind`]), automatic random rotation, frame pacing, stereo audio,
/// and fullscreen rendering ([`Drawable`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ArcadeScreensaver {
    kind: ScreensaverKind,
    deck: ThemeDeck,
    mode: Mode,
    scene: ActiveScene,
}

impl ArcadeScreensaver {
    /// Code-free primary constructor starting idle with [`ScreensaverKind::Auto`] selected.
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            kind: ScreensaverKind::Auto,
            deck: ThemeDeck::Unshuffled,
            mode: Mode::Idle { since_ms: None },
            scene: ActiveScene::Disco(DiscoScene::new()),
        }
    }

    /// Currently selected [`ScreensaverKind`].
    #[must_use]
    pub(crate) const fn kind(&self) -> ScreensaverKind {
        self.kind
    }

    /// Concrete scene currently running, or `None` when idle.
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

    /// Records real user input so the 5-minute inactivity timer restarts on the next tick.
    pub(crate) fn note_activity(&mut self) {
        if matches!(self.mode, Mode::Idle { .. }) {
            self.mode = Mode::Idle { since_ms: None };
        }
    }

    /// Manually starts the currently selected screensaver immediately, anchoring frame pacing
    /// on the next `tick(now_ms)`.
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
        let theme = self.kind.theme().unwrap_or_else(|| self.deck.draw(seed_ms));
        self.mode = Mode::Active {
            last_frame_ms: anchor_ms,
            scene_frames: 0,
        };
        self.scene = theme.start(seed_ms);
    }

    fn step_active(&mut self, now_ms: u64, scene_frames: u32) {
        let next_frames = scene_frames.saturating_add(1);
        if self.kind == ScreensaverKind::Auto && next_frames >= SCREENSAVER_ALTERNATE_FRAMES {
            let next_theme = self.deck.draw(now_ms);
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
        self.scene.mix_audio(out);
    }
}

impl Drawable for ArcadeScreensaver {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let mut canvas = PixelCanvas::new(fb);
        self.scene.draw(&mut canvas);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rockets_ascend_explode_and_trigger_audible_bang() {
        let mut saver = ArcadeScreensaver::new();
        saver.set_kind(ScreensaverKind::Disco);
        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);

        let mut saw_ascending = false;
        let mut saw_exploding = false;
        let mut saw_bang = false;
        let mut now = SCREENSAVER_IDLE_MS;

        for _ in 0..70 {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
            if let ActiveScene::Disco(disco) = &saver.scene {
                if disco.has_ascending_rocket() {
                    saw_ascending = true;
                }
                if disco.has_exploding_rocket() {
                    saw_exploding = true;
                }
                if disco.has_active_bang() {
                    saw_bang = true;
                }
            }
        }

        assert!(saw_ascending);
        assert!(saw_exploding);
        assert!(saw_bang);
    }

    #[test]
    fn selecting_each_kind_activates_its_scene_on_idle_timeout() {
        for &kind in &ScreensaverKind::ALL[1..] {
            let mut saver = ArcadeScreensaver::new();
            saver.set_kind(kind);
            assert_eq!(saver.kind(), kind);
            assert_eq!(saver.active_scene_kind(), None);
            assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
            assert_eq!(saver.tick(SCREENSAVER_IDLE_MS), ScreensaverTick::Activated);
            assert_eq!(saver.active_scene_kind(), Some(kind));
        }
    }

    fn collect_round(
        saver: &mut ArcadeScreensaver,
        now: &mut u64,
    ) -> [ScreensaverKind; ScreensaverTheme::ALL.len()] {
        let mut round = [ScreensaverKind::Auto; ScreensaverTheme::ALL.len()];
        round[0] = saver.active_scene_kind().expect("active scene");
        for slot in round.iter_mut().skip(1) {
            for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
                *now += SCREENSAVER_FRAME_MS;
                assert_eq!(saver.tick(*now), ScreensaverTick::FrameAdvanced);
            }
            *slot = saver.active_scene_kind().expect("active scene");
        }
        round
    }

    #[test]
    fn auto_mode_rotates_randomly_across_all_themes_without_repeats_and_across_activations() {
        let sequential: [ScreensaverKind; ScreensaverTheme::ALL.len()] =
            core::array::from_fn(|i| ScreensaverTheme::ALL[i].as_kind());

        let mut saver = ArcadeScreensaver::new();
        assert_eq!(saver.kind(), ScreensaverKind::Auto);
        assert_eq!(saver.active_scene_kind(), None);

        assert_eq!(saver.tick(0), ScreensaverTick::Inactive);
        let mut now = SCREENSAVER_IDLE_MS;
        assert_eq!(saver.tick(now), ScreensaverTick::Activated);

        let round_one = collect_round(&mut saver, &mut now);
        for expected_kind in sequential {
            assert_eq!(
                round_one.iter().filter(|&&k| k == expected_kind).count(),
                1,
                "theme {expected_kind:?} must appear once per round"
            );
        }
        assert_ne!(round_one, sequential);

        // Transitioning into round two must never repeat the last theme back-to-back.
        for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
            now += SCREENSAVER_FRAME_MS;
            assert_eq!(saver.tick(now), ScreensaverTick::FrameAdvanced);
        }
        let round_two_first = saver.active_scene_kind().expect("active scene");
        assert_ne!(round_two_first, round_one[round_one.len() - 1]);

        // Dismissing returns None and reactivating in Auto mode advances to another theme.
        saver.dismiss();
        assert_eq!(saver.active_scene_kind(), None);
        saver.activate_now();
        assert_ne!(saver.active_scene_kind(), Some(round_two_first));
    }

    #[test]
    fn auto_mode_shuffle_order_varies_with_activation_timestamp() {
        let mut first = ArcadeScreensaver::new();
        assert_eq!(first.tick(0), ScreensaverTick::Inactive);
        let mut t1 = SCREENSAVER_IDLE_MS;
        assert_eq!(first.tick(t1), ScreensaverTick::Activated);

        let mut second = ArcadeScreensaver::new();
        assert_eq!(second.tick(12_345), ScreensaverTick::Inactive);
        let mut t2 = 12_345 + SCREENSAVER_IDLE_MS;
        assert_eq!(second.tick(t2), ScreensaverTick::Activated);

        assert_ne!(
            collect_round(&mut first, &mut t1),
            collect_round(&mut second, &mut t2)
        );
    }
}
