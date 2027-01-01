//! Power-up, enemy, fireball, and particle sprite value objects for Super Badger.

use badger_compositor::Color;

use crate::entity::{
    Enemy, EnemyState, Facing, Fireball, Particle, ParticleKind, PowerUp, PowerUpKind,
};
use crate::level::EnemySpawnKind;

use super::{BLACK, GOLD_HI, GOLD_MID, WHITE};

/// 14×14 power-up pixel artwork (used both in-world and inside the HUD Reserve Item Box).
#[derive(Clone, Copy)]
pub(super) struct PowerUpArt {
    kind: PowerUpKind,
    tick: u32,
}

impl PowerUpArt {
    pub(super) const fn new(kind: PowerUpKind, tick: u32) -> Self {
        Self { kind, tick }
    }

    pub(super) fn sample(&self, lx: i32, ly: i32) -> Option<Color> {
        if !(0..14).contains(&lx) || !(0..14).contains(&ly) {
            return None;
        }
        match self.kind {
            PowerUpKind::Mushroom | PowerUpKind::OneUp => {
                let cap_col = if self.kind == PowerUpKind::OneUp {
                    Color::rgb(0x28, 0xC8, 0x40)
                } else {
                    Color::rgb(0xE8, 0x24, 0x24)
                };
                // Rounded mushroom cap (ly 0..8)
                if ly < 8 {
                    let dx = (lx - 7).abs();
                    if dx + (7 - ly) / 2 > 7 {
                        return None;
                    }
                    if ly == 0 || dx >= 6 {
                        return Some(BLACK);
                    }
                    // Classic white spots on cap!
                    let spot = ((lx - 4).abs() <= 1 && (ly - 3).abs() <= 1)
                        || ((lx - 10).abs() <= 1 && (ly - 4).abs() <= 1);
                    return Some(if spot { WHITE } else { cap_col });
                }
                // Creamy stem with two cute SNES eyes!
                if (3..=10).contains(&lx) {
                    if lx == 3 || lx == 10 || ly == 13 {
                        return Some(BLACK);
                    }
                    if (lx == 5 || lx == 8) && (9..=11).contains(&ly) {
                        return Some(BLACK);
                    }
                    return Some(Color::rgb(0xFF, 0xEC, 0xC0));
                }
                None
            }
            PowerUpKind::FireFlower => {
                // Pulsing fiery petals + green stem/leaves.
                if ly < 8 {
                    let dx = (lx - 7).abs();
                    let dy = (ly - 4).abs();
                    if dx * dx + dy * dy * 2 > 36 {
                        return None;
                    }
                    let inner = dx * dx + dy * dy * 2 <= 10;
                    if inner {
                        return Some(if (lx == 6 || lx == 8) && ly == 4 {
                            BLACK
                        } else {
                            WHITE
                        });
                    }
                    return Some(if ((self.tick / 3) & 1) == 0 {
                        Color::rgb(0xFF, 0x58, 0x18)
                    } else {
                        GOLD_HI
                    });
                }
                if (6..=7).contains(&lx) || (ly >= 10 && (3..=10).contains(&lx)) {
                    Some(Color::rgb(0x28, 0xC8, 0x40))
                } else {
                    None
                }
            }
            PowerUpKind::SuperStar => {
                let dx = (lx - 7).abs();
                let dy = (ly - 7).abs();
                let in_star = dx + dy <= 6 || (dx <= 2 && dy <= 6) || (dy <= 2 && dx <= 6);
                if !in_star {
                    return None;
                }
                if (lx == 5 || lx == 9) && (5..=7).contains(&ly) {
                    return Some(BLACK);
                }
                Some(if ((self.tick / 2) & 1) == 0 {
                    GOLD_HI
                } else {
                    Color::rgb(0xFF, 0xA8, 0x20)
                })
            }
        }
    }
}

/// Active world power-up sprite projected onto a scanline.
#[derive(Clone, Copy)]
pub(super) struct PowerUpSprite {
    item: PowerUp,
    tick: u32,
}

impl PowerUpSprite {
    pub(super) const fn new(item: PowerUp, tick: u32) -> Self {
        Self { item, tick }
    }

    pub(super) fn project_row(&self, cam_x: i32, x_start: u32, world_y: i32, out: &mut [Color]) {
        let ly = world_y - self.item.y_px();
        if !(0..14).contains(&ly) {
            return;
        }
        let sx0 = self.item.x_px() - cam_x;
        let row_x0 = x_start as i32;
        let row_x1 = row_x0 + (out.len() as i32);
        let c0 = sx0.max(row_x0);
        let c1 = (sx0 + 14).min(row_x1);
        let art = PowerUpArt::new(self.item.kind, self.tick);
        for sx in c0..c1 {
            if let Some(c) = art.sample(sx - sx0, ly) {
                out[(sx - row_x0) as usize] = c;
            }
        }
    }
}

/// Animated enemy sprite (Goomba, Green/Red Koopa, Piranha, Spiny, King Spike) on a scanline.
#[derive(Clone, Copy)]
pub(super) struct EnemySprite {
    enemy: Enemy,
    tick: u32,
}

impl EnemySprite {
    pub(super) const fn new(enemy: Enemy, tick: u32) -> Self {
        Self { enemy, tick }
    }

    pub(super) fn project_row(&self, cam_x: i32, x_start: u32, world_y: i32, out: &mut [Color]) {
        let h = self.enemy.height_px();
        let w = self.enemy.width_px();
        let mut ly = world_y - self.enemy.y_px();
        if !(0..h).contains(&ly) {
            return;
        }
        if matches!(self.enemy.state, EnemyState::Flipped { .. }) {
            ly = h - 1 - ly;
        }
        if matches!(self.enemy.state, EnemyState::Squished { .. }) && ly < h / 2 {
            return;
        }

        let sx0 = self.enemy.x_px() - cam_x;
        let row_x0 = x_start as i32;
        let row_x1 = row_x0 + (out.len() as i32);
        let c0 = sx0.max(row_x0);
        let c1 = (sx0 + w).min(row_x1);

        for sx in c0..c1 {
            let raw_lx = sx - sx0;
            let lx = if self.enemy.facing == Facing::Right {
                w - 1 - raw_lx
            } else {
                raw_lx
            };
            if let Some(c) = self.sample(lx, ly) {
                out[(sx - row_x0) as usize] = c;
            }
        }
    }

    fn sample(&self, lx: i32, ly: i32) -> Option<Color> {
        let step = ((self.tick / 6) & 1) as i32;
        match self.enemy.kind {
            EnemySpawnKind::Goomba => {
                // Plump chestnut mushroom-beetle with angry eyes and waddling boots.
                if ly < 9 {
                    let dx = (lx - 7).abs();
                    if dx + (8 - ly) / 2 > 7 {
                        return None;
                    }
                    if (lx == 4 || lx == 9) && (4..=6).contains(&ly) {
                        return Some(WHITE);
                    }
                    if (lx == 5 || lx == 8) && (5..=6).contains(&ly) {
                        return Some(BLACK);
                    }
                    return Some(if ly <= 1 || dx >= 6 {
                        Color::rgb(0x68, 0x32, 0x10)
                    } else {
                        Color::rgb(0xB8, 0x5C, 0x20)
                    });
                }
                // Feet
                let left_foot = (2 + step..=5 + step).contains(&lx);
                let right_foot = (8 - step..=11 - step).contains(&lx);
                if ly >= 11 && (left_foot || right_foot) {
                    Some(BLACK)
                } else if (4..=9).contains(&lx) && ly < 12 {
                    Some(Color::rgb(0xF8, 0xD8, 0xA4))
                } else {
                    None
                }
            }
            EnemySpawnKind::GreenKoopa | EnemySpawnKind::RedKoopa => {
                let shell_col = if self.enemy.kind == EnemySpawnKind::RedKoopa {
                    Color::rgb(0xE8, 0x28, 0x28)
                } else {
                    Color::rgb(0x28, 0xC0, 0x3C)
                };
                let shell_hi = if self.enemy.kind == EnemySpawnKind::RedKoopa {
                    Color::rgb(0xFF, 0x80, 0x68)
                } else {
                    Color::rgb(0x88, 0xF4, 0x70)
                };
                if matches!(
                    self.enemy.state,
                    EnemyState::ShellIdle { .. } | EnemyState::ShellSlide
                ) {
                    // Compact glossy Koopa Shell!
                    let dx = (lx - 7).abs();
                    if ly < 2 || dx + (13 - ly).max(0) / 3 > 7 {
                        return None;
                    }
                    if ly == 2 || ly == 13 || dx >= 6 {
                        return Some(BLACK);
                    }
                    if ly >= 11 {
                        return Some(WHITE);
                    }
                    return Some(if ((lx + ly) & 3) == 0 {
                        shell_hi
                    } else {
                        shell_col
                    });
                }
                // Standing Koopa (14×18): head on left, shell on back, yellow boots!
                if ly < 7 && lx < 7 {
                    if (lx == 2 || lx == 3) && (2..=3).contains(&ly) {
                        return Some(WHITE);
                    }
                    if lx == 2 && ly == 3 {
                        return Some(BLACK);
                    }
                    return Some(Color::rgb(0xFF, 0xD4, 0x48));
                }
                if (4..=13).contains(&lx) && (5..=14).contains(&ly) {
                    if lx == 4 || lx == 13 || ly == 5 || ly == 14 {
                        return Some(BLACK);
                    }
                    return Some(if ly <= 7 { shell_hi } else { shell_col });
                }
                if ly >= 15
                    && ((3 + step..=6 + step).contains(&lx) || (8 - step..=11 - step).contains(&lx))
                {
                    return Some(Color::rgb(0xFF, 0x98, 0x20));
                }
                None
            }
            EnemySpawnKind::Piranha => {
                if ly < 9 {
                    let dx = (lx - 7).abs();
                    if dx > 6 {
                        return None;
                    }
                    if ly <= 2 && (lx == 5 || lx == 8) {
                        return Some(WHITE); // Teeth!
                    }
                    if (lx == 4 && ly == 5) || (lx == 10 && ly == 4) {
                        return Some(WHITE); // Polka spots!
                    }
                    return Some(Color::rgb(0xE8, 0x20, 0x28));
                }
                if (5..=8).contains(&lx) {
                    Some(Color::rgb(0x28, 0xB8, 0x38))
                } else {
                    None
                }
            }
            EnemySpawnKind::Spiny => {
                // Spiky crimson beetle!
                if ly < 4 {
                    if lx == 3 || lx == 7 || lx == 11 {
                        return Some(WHITE);
                    }
                    return None;
                }
                if ly < 11 {
                    let dx = (lx - 7).abs();
                    if dx > 6 {
                        return None;
                    }
                    if lx == 3 && ly == 8 {
                        return Some(WHITE);
                    }
                    return Some(Color::rgb(0xDC, 0x20, 0x20));
                }
                if (2..=5).contains(&lx) || (8..=11).contains(&lx) {
                    Some(Color::rgb(0xFF, 0xC8, 0x40))
                } else {
                    None
                }
            }
            EnemySpawnKind::BossSpike => {
                // King Spike (24×24): golden crown, armored spiked shell, glowing red eyes!
                if ly < 5 {
                    // Golden crown!
                    if (4..=12).contains(&lx) && (ly >= 2 || lx == 4 || lx == 8 || lx == 12) {
                        return Some(GOLD_HI);
                    }
                    return None;
                }
                if (2..=12).contains(&lx) && (5..=14).contains(&ly) {
                    if (lx == 4 || lx == 5) && (8..=9).contains(&ly) {
                        return Some(Color::rgb(0xFF, 0x28, 0x28)); // Glowing eyes!
                    }
                    return Some(Color::rgb(0x38, 0xA8, 0x38));
                }
                if (10..=22).contains(&lx) && (6..=20).contains(&ly) {
                    if lx >= 20 && (ly == 8 || ly == 13 || ly == 18) {
                        return Some(WHITE); // Back spikes!
                    }
                    return Some(if lx == 10 || ly == 6 || ly == 20 {
                        BLACK
                    } else {
                        Color::rgb(0x20, 0x78, 0x28)
                    });
                }
                if ly >= 20 && ((4..=9).contains(&lx) || (13..=18).contains(&lx)) {
                    return Some(Color::rgb(0xF8, 0xC4, 0x48));
                }
                None
            }
        }
    }
}

/// Glowing friendly or boss fireball projectile projected onto a scanline.
#[derive(Clone, Copy)]
pub(super) struct FireballSprite {
    fireball: Fireball,
    tick: u32,
}

impl FireballSprite {
    pub(super) const fn new(fireball: Fireball, tick: u32) -> Self {
        Self { fireball, tick }
    }

    pub(super) fn project_row(&self, cam_x: i32, x_start: u32, world_y: i32, out: &mut [Color]) {
        let size = if self.fireball.friendly { 6 } else { 8 };
        let ly = world_y - self.fireball.y_px();
        if !(0..size).contains(&ly) {
            return;
        }
        let sx0 = self.fireball.x_px() - cam_x;
        let row_x0 = x_start as i32;
        let row_x1 = row_x0 + (out.len() as i32);
        let c0 = sx0.max(row_x0);
        let c1 = (sx0 + size).min(row_x1);
        let r = size / 2;
        for sx in c0..c1 {
            let dx = (sx - sx0) - r;
            let dy = ly - r;
            let d2 = dx * dx + dy * dy;
            if d2 <= r * r {
                out[(sx - row_x0) as usize] = if d2 <= 2 {
                    WHITE
                } else if ((self.tick + (sx as u32)) & 1) == 0 {
                    GOLD_HI
                } else {
                    Color::rgb(0xFF, 0x48, 0x10)
                };
            }
        }
    }
}

/// Ephemeral coin-pop, brick-shard, puff, or sparkle particle projected onto a scanline.
#[derive(Clone, Copy)]
pub(super) struct ParticleSprite {
    particle: Particle,
    tick: u32,
}

impl ParticleSprite {
    pub(super) const fn new(particle: Particle, tick: u32) -> Self {
        Self { particle, tick }
    }

    pub(super) fn project_row(&self, cam_x: i32, x_start: u32, world_y: i32, out: &mut [Color]) {
        let ly = world_y - self.particle.y_px();
        if !(0..8).contains(&ly) {
            return;
        }
        let sx0 = self.particle.x_px() - cam_x;
        let row_x0 = x_start as i32;
        let row_x1 = row_x0 + (out.len() as i32);
        let c0 = sx0.max(row_x0);
        let c1 = (sx0 + 8).min(row_x1);
        let color = match self.particle.kind {
            ParticleKind::CoinPop => {
                if (self.tick & 1) == 0 {
                    GOLD_HI
                } else {
                    GOLD_MID
                }
            }
            ParticleKind::BrickShard => Color::rgb(0xD8, 0x70, 0x30),
            ParticleKind::Puff => WHITE,
            ParticleKind::Sparkle => GOLD_HI,
        };
        for sx in c0..c1 {
            let lx = sx - sx0;
            let lit = match self.particle.kind {
                ParticleKind::CoinPop => (2..=5).contains(&lx) && (1..=6).contains(&ly),
                ParticleKind::BrickShard => (1..=5).contains(&lx) && (1..=5).contains(&ly),
                ParticleKind::Puff | ParticleKind::Sparkle => (lx - 4).abs() + (ly - 4).abs() <= 3,
            };
            if lit {
                out[(sx - row_x0) as usize] = color;
            }
        }
    }
}
