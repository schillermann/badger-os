//! Shared deterministic RNG and reusable particle value objects for Badger Arcade screensavers.

use badger_compositor::{Color, Framebuffer};

use super::canvas::{scale_color, PixelCanvas};

/// Deterministic xorshift32 PRNG for zero-heap screensaver animations and procedural noise.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rng32(u32);

impl Rng32 {
    pub(super) const INITIAL_SEED: u32 = 0x2026_1231;

    pub(super) const fn new(seed: u32) -> Self {
        Self(if seed == 0 { Self::INITIAL_SEED } else { seed })
    }

    pub(super) fn seeded(seed_ms: u64) -> Self {
        let mut rng = Self::new(Self::INITIAL_SEED);
        rng.mix(seed_ms);
        rng
    }

    pub(super) fn mix(&mut self, entropy: u64) {
        let mixed = self.0 ^ (entropy as u32) ^ ((entropy >> 32) as u32);
        self.0 = if mixed == 0 {
            Self::INITIAL_SEED
        } else {
            mixed
        };
        let _ = self.next_u32();
    }

    pub(super) fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    #[inline]
    pub(super) fn next_noise_i32(&mut self) -> i32 {
        (self.next_u32() as i16) as i32
    }

    pub(super) fn range_u32(&mut self, min: u32, max_inclusive: u32) -> u32 {
        let span = max_inclusive.saturating_sub(min).saturating_add(1);
        min + (self.next_u32() % span)
    }

    pub(super) fn range_i32(&mut self, min: i32, max_inclusive: i32) -> i32 {
        let span = max_inclusive.saturating_sub(min).unsigned_abs() + 1;
        min + (self.next_u32() % span) as i32
    }
}

/// Spawn geometry and lifetime profile for a [`RisingPuff`] emitter (e.g. ramen steam or grill smoke).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PuffProfile {
    jitter_span: u32,
    jitter_half: i32,
    min_age: u16,
    age_span: u32,
}

impl PuffProfile {
    pub(super) const fn new(jitter_span: u32, min_age: u16, age_span: u32) -> Self {
        Self {
            jitter_span,
            jitter_half: (jitter_span / 2) as i32,
            min_age,
            age_span,
        }
    }
}

/// One rising wispy steam or smoke puff drifting gently upward and dissipating.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RisingPuff {
    x: i32,
    y: i32,
    age: u16,
    max_age: u16,
    drift_phase: u8,
}

impl RisingPuff {
    pub(super) fn spawn(
        origin_x: i32,
        origin_y: i32,
        profile: PuffProfile,
        rng: &mut Rng32,
    ) -> Self {
        let jitter = (rng.next_u32() % profile.jitter_span.max(1)) as i32 - profile.jitter_half;
        Self {
            x: origin_x + jitter,
            y: origin_y,
            age: 0,
            max_age: profile.min_age + (rng.next_u32() % profile.age_span.max(1)) as u16,
            drift_phase: (rng.next_u32() & 0x0F) as u8,
        }
    }

    /// Spawns a puff pre-aged by `pre_age_steps` so plumes are already rising gracefully on frame 0.
    pub(super) fn spawn_staggered(
        origin_x: i32,
        origin_y: i32,
        profile: PuffProfile,
        pre_age_steps: u16,
        rng: &mut Rng32,
    ) -> Self {
        let mut puff = Self::spawn(origin_x, origin_y, profile, rng);
        let pre_age = pre_age_steps % puff.max_age.max(1);
        puff.age = pre_age;
        puff.y -= (pre_age as i32) / 2;
        puff
    }

    pub(super) fn step(
        &mut self,
        origin_x: i32,
        origin_y: i32,
        profile: PuffProfile,
        rng: &mut Rng32,
    ) {
        self.age += 1;
        if self.age >= self.max_age {
            *self = Self::spawn(origin_x, origin_y, profile, rng);
            return;
        }
        if self.age % 2 == 0 {
            self.y -= 1;
        }
        if self.age % 5 == 0 {
            let sway = ((self.age as u8).wrapping_add(self.drift_phase) / 4) & 3;
            match sway {
                0 => self.x += 1,
                2 => self.x -= 1,
                _ => {}
            }
        }
    }

    /// Remaining brightness fraction (`0..=255`) as the puff rises and dissipates.
    #[must_use]
    fn alpha(self) -> u16 {
        let rem = self.max_age.saturating_sub(self.age);
        ((rem * 255) / self.max_age.max(1)).min(255)
    }

    /// Draws this puff directly onto `canvas` tinted by its remaining lifetime plus optional `boost`.
    pub(super) fn draw<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        base_color: Color,
        alpha_boost: u16,
    ) {
        let alpha = self.alpha().saturating_add(alpha_boost).min(255);
        let col = scale_color(base_color, alpha);
        canvas.rect(self.x, self.y, 3, 2, col);
        if alpha > 120 {
            canvas.px(self.x + 1, self.y - 1, col);
        }
    }
}
