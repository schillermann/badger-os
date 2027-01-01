//! Zero-allocation procedural [`MediaSurfaceSource`] neon-vector surface and declarative
//! [`GameHud`] publisher for [`AstroBadgerSession`] (`#![no_std]`, `#![forbid(unsafe_code)]`,
//! zero-heap, zero-float).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GameHud, HudOverlay, HudText, MediaSurfaceSource};

use crate::engine::{AstroBadgerSession, GamePhase};
use crate::entity::{Asteroid, AsteroidSize, Bullet, BulletOwner, Ship, Spark, SparkKind, Ufo};
use crate::math::{
    cos_fp, sin_fp, torus_delta_px, FP_ONE, FP_SHIFT, SURFACE_HEIGHT, SURFACE_WIDTH,
};

/// Stable [`MediaSurfaceSource`] surface identifier for Astro Badger (`"ASTR"`).
pub const ASTRO_BADGER_SURFACE_ID: u32 = 0x4153_5452;

const BG_OUTER: Color = Color::rgb(0x04, 0x07, 0x12);
const ACCENT_CYAN: Color = Color::rgb(0x28, 0xE8, 0xFF);
const GAME_OVER_RED: Color = Color::rgb(0xFF, 0x40, 0x48);

// Ship palettes
const P1_OUTLINE: Color = Color::rgb(0x38, 0xF0, 0xFF);
const P1_FILL: Color = Color::rgb(0x0D, 0x36, 0x52);
const P1_SHIELD: Color = Color::rgb(0x1C, 0x8C, 0xB8);
const P2_OUTLINE: Color = Color::rgb(0xFF, 0xB8, 0x20);
const P2_FILL: Color = Color::rgb(0x4E, 0x26, 0x08);
const P2_SHIELD: Color = Color::rgb(0xB8, 0x7A, 0x18);
const COCKPIT_WHITE: Color = Color::rgb(0xF0, 0xFC, 0xFF);

// Thruster flame colors
const FLAME_CORE: Color = Color::rgb(0xFF, 0xF6, 0xC8);
const FLAME_OUTER: Color = Color::rgb(0xFF, 0x6C, 0x1A);

// Bullet colors
const BULLET_CORE: Color = Color::rgb(0xF8, 0xFF, 0xFF);
const BULLET_P1_HALO: Color = Color::rgb(0x24, 0xD8, 0xFF);
const BULLET_P2_HALO: Color = Color::rgb(0xFF, 0xB4, 0x1E);
const BULLET_UFO_HALO: Color = Color::rgb(0xFF, 0x30, 0x4C);

// Asteroid palettes
const AST_LARGE_RIM_A: Color = Color::rgb(0x64, 0xCC, 0xFF);
const AST_LARGE_RIM_B: Color = Color::rgb(0xB4, 0x6C, 0xFF);
const AST_MED_RIM: Color = Color::rgb(0xF0, 0x58, 0xD8);
const AST_SMALL_RIM: Color = Color::rgb(0x48, 0xFF, 0xBC);
const AST_INNER_EDGE: Color = Color::rgb(0x20, 0x2A, 0x52);
const AST_FILL: Color = Color::rgb(0x10, 0x16, 0x2C);

// UFO saucer colors
const UFO_DOME_RIM: Color = Color::rgb(0x4C, 0xFF, 0xB4);
const UFO_DOME_FILL: Color = Color::rgb(0x12, 0x42, 0x36);
const UFO_HULL_RIM: Color = Color::rgb(0xFF, 0x4C, 0xCC);
const UFO_HULL_FILL: Color = Color::rgb(0x3E, 0x12, 0x38);
const UFO_LIGHT: Color = Color::rgb(0xFF, 0xEA, 0x58);

// Spark colors
const SPARK_CYAN: Color = Color::rgb(0x48, 0xF4, 0xFF);
const SPARK_CYAN_DIM: Color = Color::rgb(0x18, 0x7A, 0x9C);
const SPARK_MAGENTA: Color = Color::rgb(0xFF, 0x68, 0xE4);
const SPARK_MAGENTA_DIM: Color = Color::rgb(0x88, 0x24, 0x78);
const SPARK_GOLD: Color = Color::rgb(0xFF, 0xD4, 0x44);
const SPARK_GOLD_DIM: Color = Color::rgb(0x9C, 0x58, 0x14);

impl MediaSurfaceSource for AstroBadgerSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != ASTRO_BADGER_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return BG_OUTER;
        }

        let px = x as i32;
        let py = y as i32;
        let tick = self.tick_counter();

        // 1. Bullets (highest visual priority — tiny & bright)
        for bullet in self.bullets() {
            if let Some(c) = BulletSprite::new(bullet).sample(px, py) {
                return c;
            }
        }

        // 2. Player ships (P1 cyan, P2 gold/orange)
        for (idx, ship) in self.ships().iter().enumerate() {
            if let Some(c) = ShipSprite::new(ship, idx == 1, tick).sample(px, py) {
                return c;
            }
        }

        // 3. Hostile UFO saucer
        if let Some(c) = UfoSprite::new(self.ufo(), tick).sample(px, py) {
            return c;
        }

        // 4. Explosion & hyperspace sparks
        for spark in self.sparks() {
            if let Some(c) = SparkSprite::new(spark).sample(px, py) {
                return c;
            }
        }

        // 5. Faceted neon asteroids
        for asteroid in self.asteroids() {
            if let Some(c) = AsteroidSprite::new(asteroid).sample(px, py) {
                return c;
            }
        }

        // 6. Deep space twinkling starfield backdrop
        Starfield::new(tick).sample(x, y)
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != ASTRO_BADGER_SURFACE_ID {
            return None;
        }
        let hud = GameHud::empty().with_sidebar(self.hud_sidebar());
        let banner = SessionBanner::new(self.phase(), self.language() == LanguageTag::DE);
        Some(match banner.overlay() {
            Some(overlay) => hud.with_overlay(overlay),
            None => hud,
        })
    }
}

/// Glowing projectile bolt with a bright core and owner-colored halo.
struct BulletSprite<'a> {
    bullet: &'a Bullet,
}

impl<'a> BulletSprite<'a> {
    const fn new(bullet: &'a Bullet) -> Self {
        Self { bullet }
    }

    fn sample(&self, px: i32, py: i32) -> Option<Color> {
        if !self.bullet.is_active() {
            return None;
        }
        let dx = torus_delta_px(px, self.bullet.x_px(), SURFACE_WIDTH as i32);
        let dy = torus_delta_px(py, self.bullet.y_px(), SURFACE_HEIGHT as i32);
        if dx.abs() <= 2 && dy.abs() <= 2 {
            let d2 = dx * dx + dy * dy;
            if d2 <= 1 {
                return Some(BULLET_CORE);
            }
            if d2 <= 4 {
                return Some(match self.bullet.owner() {
                    BulletOwner::Player1 => BULLET_P1_HALO,
                    BulletOwner::Player2 => BULLET_P2_HALO,
                    BulletOwner::Ufo => BULLET_UFO_HALO,
                });
            }
        }
        None
    }
}

/// Delta-wing neon space fighter with optional invulnerability shield and thruster flame.
struct ShipSprite<'a> {
    ship: &'a Ship,
    is_p2: bool,
    tick: u32,
}

impl<'a> ShipSprite<'a> {
    const fn new(ship: &'a Ship, is_p2: bool, tick: u32) -> Self {
        Self { ship, is_p2, tick }
    }

    fn sample(&self, px: i32, py: i32) -> Option<Color> {
        if !self.ship.is_alive() {
            return None;
        }

        let dx = torus_delta_px(px, self.ship.x_px(), SURFACE_WIDTH as i32);
        let dy = torus_delta_px(py, self.ship.y_px(), SURFACE_HEIGHT as i32);
        if dx.abs() > 14 || dy.abs() > 14 {
            return None;
        }

        let (outline, fill, shield) = if self.is_p2 {
            (P2_OUTLINE, P2_FILL, P2_SHIELD)
        } else {
            (P1_OUTLINE, P1_FILL, P1_SHIELD)
        };

        // Subtle energy shield ring while spawn-invulnerable.
        if self.ship.is_invulnerable() {
            let d2 = dx * dx + dy * dy;
            if (110..=144).contains(&d2) && ((dx + dy + (self.tick as i32 / 2)) & 1) == 0 {
                return Some(shield);
            }
            // Blink ship hull every 4 ticks during invulnerability.
            if (self.tick / 4) & 1 == 1 {
                return None;
            }
        }

        // Rotate (dx, dy) into ship-local coordinates in Q8:
        // fwd = dot((dx, dy), (sin, -cos)), right = dot((dx, dy), (cos, sin)).
        let s = sin_fp(self.ship.angle());
        let c = cos_fp(self.ship.angle());
        let fwd = dx * s - dy * c;
        let right = (dx * c + dy * s).abs();

        // Swept delta-wing hull: nose at fwd = +9, wings at fwd = -6, |right| <= 7, rear notch at fwd = -3.
        let nose_edge = 2 * right + fwd - 10 * FP_ONE;
        if nose_edge <= 0 && fwd >= -6 * FP_ONE {
            let notch_edge = (-3 * FP_ONE - fwd) * 2 - right;
            if fwd >= -3 * FP_ONE || notch_edge <= 0 {
                // Crisp neon outline along hull edges
                if nose_edge >= -FP_ONE * 2
                    || (fwd < -5 * FP_ONE)
                    || (fwd < -2 * FP_ONE && notch_edge >= -FP_ONE * 2)
                {
                    return Some(outline);
                }
                // Bright cockpit canopy near nose
                if (FP_ONE..=4 * FP_ONE).contains(&fwd) && right <= FP_ONE {
                    return Some(COCKPIT_WHITE);
                }
                return Some(fill);
            }
        }

        // Flickering thruster flame behind tail notch.
        if self.ship.is_thrusting() && fwd < -3 * FP_ONE {
            let flicker = if (self.tick & 2) == 0 { 11 } else { 8 };
            let tip = -flicker * FP_ONE;
            if fwd >= tip {
                let flame_w = (fwd - tip) / 2;
                if right <= flame_w {
                    return Some(if right * 2 <= flame_w && fwd >= tip + 2 * FP_ONE {
                        FLAME_CORE
                    } else {
                        FLAME_OUTER
                    });
                }
            }
        }

        None
    }
}

/// Hostile neon UFO saucer with glass dome and animated chasing perimeter lights.
struct UfoSprite<'a> {
    ufo: &'a Ufo,
    tick: u32,
}

impl<'a> UfoSprite<'a> {
    const fn new(ufo: &'a Ufo, tick: u32) -> Self {
        Self { ufo, tick }
    }

    fn sample(&self, px: i32, py: i32) -> Option<Color> {
        if !self.ufo.is_active() {
            return None;
        }
        let dx = px - self.ufo.x_px();
        let dy = py - self.ufo.y_px();
        if dx.abs() > 11 || !(-5..=4).contains(&dy) {
            return None;
        }
        let adx = dx.abs();

        // Top dome
        if (-5..=-2).contains(&dy) {
            let half_w = 5 + dy; // dy=-5 -> 0, dy=-4 -> 1..4
            let dome_w = if dy == -5 { 2 } else { half_w + 2 };
            if adx <= dome_w {
                return Some(if dy == -5 || adx == dome_w {
                    UFO_DOME_RIM
                } else {
                    UFO_DOME_FILL
                });
            }
            return None;
        }

        // Wide saucer hull
        if (-1..=2).contains(&dy) {
            let hull_w = 11 - dy.abs() * 2;
            if adx <= hull_w {
                if dy == 0 && ((dx + (self.tick as i32 / 3)).rem_euclid(4) == 0) && adx < hull_w - 1
                {
                    return Some(UFO_LIGHT);
                }
                return Some(if adx >= hull_w - 1 || dy == -1 {
                    UFO_HULL_RIM
                } else {
                    UFO_HULL_FILL
                });
            }
            return None;
        }

        // Bottom rim
        let bot_w = 8 - (dy - 2) * 2;
        if adx <= bot_w {
            return Some(if dy == 4 || adx == bot_w {
                UFO_HULL_RIM
            } else {
                UFO_HULL_FILL
            });
        }

        None
    }
}

/// Short-lived explosion or hyperspace particle spark.
struct SparkSprite<'a> {
    spark: &'a Spark,
}

impl<'a> SparkSprite<'a> {
    const fn new(spark: &'a Spark) -> Self {
        Self { spark }
    }

    fn sample(&self, px: i32, py: i32) -> Option<Color> {
        if !self.spark.is_active() {
            return None;
        }
        let dx = torus_delta_px(px, self.spark.x_px(), SURFACE_WIDTH as i32);
        let dy = torus_delta_px(py, self.spark.y_px(), SURFACE_HEIGHT as i32);
        if dx == 0 && dy == 0 {
            return Some(if self.spark.ttl() > 12 {
                BULLET_CORE
            } else {
                match self.spark.kind() {
                    SparkKind::Cyan => SPARK_CYAN,
                    SparkKind::Magenta => SPARK_MAGENTA,
                    SparkKind::Gold => SPARK_GOLD,
                }
            });
        }
        if self.spark.ttl() > 6 && dx.abs() + dy.abs() == 1 {
            return Some(match self.spark.kind() {
                SparkKind::Cyan => SPARK_CYAN_DIM,
                SparkKind::Magenta => SPARK_MAGENTA_DIM,
                SparkKind::Gold => SPARK_GOLD_DIM,
            });
        }
        None
    }
}

/// Rotating 8-faceted neon asteroid polygon defined by asymmetric half-planes.
struct AsteroidSprite<'a> {
    asteroid: &'a Asteroid,
}

impl<'a> AsteroidSprite<'a> {
    const fn new(asteroid: &'a Asteroid) -> Self {
        Self { asteroid }
    }

    fn sample(&self, px: i32, py: i32) -> Option<Color> {
        if !self.asteroid.is_active() {
            return None;
        }
        let r = self.asteroid.radius_px();
        let dx = torus_delta_px(px, self.asteroid.x_px(), SURFACE_WIDTH as i32);
        let dy = torus_delta_px(py, self.asteroid.y_px(), SURFACE_HEIGHT as i32);
        if dx.abs() > r + 1 || dy.abs() > r + 1 {
            return None;
        }

        // Rotate into asteroid-local Q8 coordinates.
        let s = sin_fp(self.asteroid.angle());
        let c = cos_fp(self.asteroid.angle());
        let lx = dx * c + dy * s;
        let ly = -dx * s + dy * c;

        let r_fp = r << FP_SHIFT;
        let seed = self.asteroid.shape_seed();

        // 8 faceted half-planes with per-asteroid asymmetric radius jitter.
        let d0 = lx;
        let d1 = -lx;
        let d2 = ly;
        let d3 = -ly;
        let d4 = ((lx + ly) * 181) >> FP_SHIFT;
        let d5 = ((lx - ly) * 181) >> FP_SHIFT;
        let d6 = ((-lx + ly) * 181) >> FP_SHIFT;
        let d7 = ((-lx - ly) * 181) >> FP_SHIFT;

        let mut max_margin = i32::MIN;
        let ds = [d0, d1, d2, d3, d4, d5, d6, d7];
        let mut i = 0usize;
        while i < 8 {
            let jitter_bits = i32::from((seed.rotate_left(i as u32)) & 3);
            let lim = r_fp - ((r_fp * jitter_bits) >> 4);
            let margin = ds[i] - lim;
            if margin > max_margin {
                max_margin = margin;
            }
            i += 1;
        }

        if max_margin > 0 {
            return None;
        }

        if max_margin >= -(FP_ONE * 3 / 2) {
            let rim = match self.asteroid.size() {
                AsteroidSize::Large => {
                    if (seed & 1) == 0 {
                        AST_LARGE_RIM_A
                    } else {
                        AST_LARGE_RIM_B
                    }
                }
                AsteroidSize::Medium => AST_MED_RIM,
                AsteroidSize::Small => AST_SMALL_RIM,
            };
            Some(rim)
        } else if max_margin >= -(FP_ONE * 3) {
            Some(AST_INNER_EDGE)
        } else {
            Some(AST_FILL)
        }
    }
}

/// Deterministic deep-space starfield with subtle navy gradient and twinkling stars.
struct Starfield {
    tick: u32,
}

impl Starfield {
    const fn new(tick: u32) -> Self {
        Self { tick }
    }

    fn sample(&self, x: u32, y: u32) -> Color {
        // O(1) deterministic star hash per 16x16 space tile.
        let cx = x >> 4;
        let cy = y >> 4;
        let h = cx
            .wrapping_mul(374_761_393)
            .wrapping_add(cy.wrapping_mul(668_265_263))
            ^ (cx.wrapping_mul(17));
        let h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);

        // ~45% of tiles contain a star at a pseudo-random local offset.
        if (h & 7) < 3 {
            let sx = (h >> 4) & 15;
            let sy = (h >> 8) & 15;
            if (x & 15) == sx && (y & 15) == sy {
                let phase = ((self.tick >> 3).wrapping_add(h >> 12)) & 7;
                let bright = phase == 0 || phase == 1;
                return match (h >> 16) & 3 {
                    0 => {
                        if bright {
                            Color::rgb(0xC8, 0xE4, 0xFF)
                        } else {
                            Color::rgb(0x48, 0x62, 0x8A)
                        }
                    }
                    1 => {
                        if bright {
                            Color::rgb(0xFF, 0xE8, 0xB8)
                        } else {
                            Color::rgb(0x5E, 0x54, 0x46)
                        }
                    }
                    _ => {
                        if bright {
                            Color::rgb(0x88, 0xD8, 0xF0)
                        } else {
                            Color::rgb(0x34, 0x4A, 0x68)
                        }
                    }
                };
            }
        }

        // Subtle deep-space vertical navy gradient.
        let band = (y >> 5) as u8;
        Color::rgb(0x04, 0x06 + band / 2, 0x10 + band)
    }
}

/// Localized status banner overlay for paused and game-over phases.
struct SessionBanner {
    phase: GamePhase,
    is_de: bool,
}

impl SessionBanner {
    const fn new(phase: GamePhase, is_de: bool) -> Self {
        Self { phase, is_de }
    }

    fn overlay(&self) -> Option<HudOverlay> {
        match self.phase {
            GamePhase::Paused => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if self.is_de { "PAUSE" } else { "PAUSED" }),
                accent: ACCENT_CYAN,
            }),
            GamePhase::GameOver => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy("GAME OVER"),
                accent: GAME_OVER_RED,
            }),
            GamePhase::Playing => None,
        }
    }
}
