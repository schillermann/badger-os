//! 3-layer SNES parallax backdrop, 16×16 course tile grid, bumped blocks, goal gate tape,
//! and golden moving lift platforms for Super Badger.

use badger_compositor::Color;

use crate::engine::SuperBadgerSession;
use crate::entity::MovingPlatform;
use crate::level::{StageTheme, Tile, LEVEL_COLS, LEVEL_ROWS, SURFACE_HEIGHT, TILE_SIZE};

use super::{BLACK, GOLD_DARK, GOLD_HI, GOLD_MID, WHITE};

/// 3-layer SNES parallax sky, clouds/crystals/castle pillars, and SMW spotted hills.
#[derive(Clone, Copy)]
pub(super) struct ParallaxBackdrop {
    theme: StageTheme,
    cam_x: i32,
    tick: u32,
}

impl ParallaxBackdrop {
    pub(super) const fn new(theme: StageTheme, cam_x: i32, tick: u32) -> Self {
        Self { theme, cam_x, tick }
    }

    pub(super) fn project_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        let sky = self
            .theme
            .sky_top
            .lerp(self.theme.sky_bottom, y, SURFACE_HEIGHT);
        out.fill(sky);

        let yi = y as i32;
        let far_scroll = self.cam_x / 5;
        let mid_scroll = self.cam_x / 3;
        let near_scroll = self.cam_x / 2;

        for (i, slot) in out.iter_mut().enumerate() {
            let sx = (x_start as i32) + (i as i32);

            if self.theme.is_castle {
                // Castle arched stone wall pillars & flickering torches in far layer.
                let px = (sx + far_scroll).rem_euclid(64);
                if (10..26).contains(&px) && (32..140).contains(&yi) {
                    let arch = yi < 44 && ((px - 18) * (px - 18) + (yi - 44) * (yi - 44) > 64);
                    if !arch {
                        *slot = if px == 10 || px == 25 {
                            self.theme.hill_far_spot
                        } else {
                            self.theme.hill_far
                        };
                    }
                }
                // Distant lava glow along the bottom.
                if yi > 136 {
                    *slot = slot.lerp(Color::rgb(0xC8, 0x38, 0x10), (yi - 136) as u32, 60);
                }
                continue;
            }

            // Far sky layer: fluffy SNES clouds (overworld/skyline) or glowing crystals (cavern).
            if self.theme.is_underground {
                let cx = (sx + far_scroll).rem_euclid(72);
                if yi < 54 {
                    let dist = (cx - 24).abs();
                    if dist * 2 + yi < 48 {
                        *slot = if dist < 3 {
                            self.theme.hill_near_spot
                        } else {
                            self.theme.hill_far
                        };
                    }
                }
            } else if (20..64).contains(&yi) {
                let cx = (sx + far_scroll + ((self.tick / 8) as i32)).rem_euclid(96);
                let cy = yi - 38;
                let in_cloud = (cx - 32) * (cx - 32) + cy * cy * 2 <= 180
                    || (cx - 46) * (cx - 46) + (cy + 3) * (cy + 3) * 2 <= 220
                    || (cx - 60) * (cx - 60) + cy * cy * 2 <= 160;
                if in_cloud {
                    *slot = if cy > 4 {
                        Color::rgb(0xD8, 0xEC, 0xFF)
                    } else {
                        WHITE
                    };
                }
            }

            // Mid layer: iconic tall rounded Super Mario World hills with oval spots!
            if yi >= 58 {
                let hx = (sx + mid_scroll).rem_euclid(112) - 56;
                let hill_top = 66 + (hx * hx) / 28;
                if yi >= hill_top {
                    let on_rim = yi <= hill_top + 1;
                    let spot1 = (hx + 16) * (hx + 16) + (yi - 102) * (yi - 102) / 2 <= 22;
                    let spot2 = (hx - 14) * (hx - 14) + (yi - 124) * (yi - 124) / 2 <= 28;
                    *slot = if on_rim {
                        BLACK
                    } else if spot1 || spot2 {
                        self.theme.hill_far_spot
                    } else {
                        self.theme.hill_far
                    };
                }
            }

            // Near layer: closer SMW rolling hills with oval highlights!
            if yi >= 96 {
                let nx = (sx + near_scroll + 40).rem_euclid(92) - 46;
                let hill_top = 104 + (nx * nx) / 22;
                if yi >= hill_top {
                    let on_rim = yi <= hill_top + 1;
                    let spot = (nx - 10) * (nx - 10) + (yi - 134) * (yi - 134) / 2 <= 20;
                    *slot = if on_rim {
                        BLACK
                    } else if spot {
                        self.theme.hill_near_spot
                    } else {
                        self.theme.hill_near
                    };
                }
            }
        }
    }
}

/// Course tile grid scanline view including goal gate tape and upward-bumped blocks.
#[derive(Clone, Copy)]
pub(super) struct CourseTiles<'a> {
    session: &'a SuperBadgerSession,
    theme: StageTheme,
    cam_x: i32,
    tick: u32,
}

impl<'a> CourseTiles<'a> {
    pub(super) const fn new(
        session: &'a SuperBadgerSession,
        theme: StageTheme,
        cam_x: i32,
        tick: u32,
    ) -> Self {
        Self {
            session,
            theme,
            cam_x,
            tick,
        }
    }

    pub(super) fn project_row(&self, x_start: u32, world_y: i32, out: &mut [Color]) {
        let tile_row = world_y.div_euclid(TILE_SIZE);
        let local_ty = world_y.rem_euclid(TILE_SIZE);
        let goal_col = i32::from(self.session.map().goal_col());
        let tape_y = self.session.goal_tape_y_px();
        let checkpoint_reached = self.session.checkpoint_reached();

        for (i, slot) in out.iter_mut().enumerate() {
            let sx = (x_start as i32) + (i as i32);
            let wx = sx + self.cam_x;
            let col = wx.div_euclid(TILE_SIZE);
            let lx = wx.rem_euclid(TILE_SIZE);

            // Check goal gate rising white tape between goal_col and goal_col + 1!
            if !self.theme.is_castle
                && (col == goal_col || col == goal_col + 1)
                && (world_y - tape_y).abs() <= 2
            {
                *slot = if world_y == tape_y { WHITE } else { GOLD_HI };
            }

            if (0..LEVEL_COLS as i32).contains(&col) && (0..LEVEL_ROWS as i32).contains(&tile_row) {
                // Account for upward block bump animation (up to 4px).
                let bump = self
                    .session
                    .map()
                    .bump_offset_px(col as usize, tile_row as usize);
                let tile = self.session.map().tile(col, tile_row);
                if tile != Tile::Empty {
                    let eff_ly = local_ty + bump;
                    if (0..TILE_SIZE).contains(&eff_ly) {
                        if let Some(c) =
                            CourseTile::new(tile, self.theme, self.tick, checkpoint_reached)
                                .sample(lx, eff_ly)
                        {
                            *slot = c;
                        }
                    }
                }
                // Check if the tile directly below is bumped upward into this row!
                if tile_row + 1 < LEVEL_ROWS as i32 {
                    let below_bump = self
                        .session
                        .map()
                        .bump_offset_px(col as usize, (tile_row + 1) as usize);
                    if below_bump > 0 && local_ty >= TILE_SIZE - below_bump {
                        let below_tile = self.session.map().tile(col, tile_row + 1);
                        let eff_ly = local_ty - (TILE_SIZE - below_bump);
                        if let Some(c) =
                            CourseTile::new(below_tile, self.theme, self.tick, checkpoint_reached)
                                .sample(lx, eff_ly)
                        {
                            *slot = c;
                        }
                    }
                }
            }
        }
    }
}

/// 16×16 SNES course tile pixel value object.
#[derive(Clone, Copy)]
struct CourseTile {
    tile: Tile,
    theme: StageTheme,
    tick: u32,
    checkpoint_reached: bool,
}

impl CourseTile {
    const fn new(tile: Tile, theme: StageTheme, tick: u32, checkpoint_reached: bool) -> Self {
        Self {
            tile,
            theme,
            tick,
            checkpoint_reached,
        }
    }

    fn sample(&self, lx: i32, ly: i32) -> Option<Color> {
        match self.tile {
            Tile::Empty => None,
            Tile::GroundTop => {
                if ly == 0 {
                    return Some(BLACK);
                }
                if ly == 1 {
                    return Some(self.theme.ground_top_hi);
                }
                if ly <= 4 || (ly == 5 && ((lx / 2) & 1) == 0) {
                    return Some(self.theme.ground_top);
                }
                if ly == 5 || (ly == 6 && ((lx / 2) & 1) == 0) {
                    return Some(BLACK);
                }
                // Speckled 16-bit soil.
                let speckle = ((lx * 3 + ly * 7) & 15) == 0;
                Some(if speckle {
                    self.theme.ground_shade
                } else {
                    self.theme.ground_fill
                })
            }
            Tile::GroundFill => {
                let is_border =
                    (ly == 7 && (lx & 7) != 0) || (lx == 0 && ly < 7) || (lx == 8 && ly > 7);
                if is_border || ((lx + ly * 3) & 15) == 1 {
                    Some(self.theme.ground_shade)
                } else {
                    Some(self.theme.ground_fill)
                }
            }
            Tile::Brick => {
                if lx == 0
                    || lx == 15
                    || ly == 0
                    || ly == 15
                    || ly == 7
                    || (ly < 7 && lx == 8)
                    || (ly > 7 && lx == 4)
                {
                    Some(self.theme.brick_dark)
                } else if ly == 1 || ly == 8 || lx == 1 {
                    Some(self.theme.brick_hi)
                } else {
                    Some(self.theme.brick_main)
                }
            }
            Tile::QuestionCoin | Tile::QuestionPower | Tile::QuestionStar | Tile::QuestionOneUp => {
                if lx == 0 || lx == 15 || ly == 0 || ly == 15 {
                    return Some(BLACK);
                }
                // 4 corner rivets.
                if (lx == 2 || lx == 13) && (ly == 2 || ly == 13) {
                    return Some(GOLD_DARK);
                }
                // Pulsing SNES gold shimmer.
                let pulse = ((self.tick / 6) % 4) as i32;
                let body = if pulse == 0 {
                    GOLD_HI
                } else if pulse == 2 {
                    GOLD_DARK.lerp(GOLD_MID, 2, 3)
                } else {
                    GOLD_MID
                };
                // Crisp "?" mark in the center.
                let q_lit = matches!(
                    (lx, ly),
                    (5..=10, 3)
                        | (4..=5, 4..=5)
                        | (10..=11, 4..=6)
                        | (8..=9, 7)
                        | (7..=8, 8..=9)
                        | (7..=8, 11..=12)
                );
                if q_lit {
                    Some(WHITE)
                } else if lx == 1 || ly == 1 {
                    Some(GOLD_HI)
                } else if lx == 14 || ly == 14 {
                    Some(GOLD_DARK)
                } else {
                    Some(body)
                }
            }
            Tile::UsedBlock => {
                if lx == 0 || lx == 15 || ly == 0 || ly == 15 {
                    Some(BLACK)
                } else if (lx == 2 || lx == 13) && (ly == 2 || ly == 13) {
                    Some(Color::rgb(0x42, 0x30, 0x24))
                } else if lx == 1 || ly == 1 {
                    Some(Color::rgb(0xA4, 0x80, 0x62))
                } else {
                    Some(Color::rgb(0x74, 0x56, 0x40))
                }
            }
            Tile::HardBlock => {
                if lx == 0 || lx == 15 || ly == 0 || ly == 15 {
                    Some(BLACK)
                } else if lx <= 2 || ly <= 2 {
                    Some(self.theme.brick_hi)
                } else if lx >= 13 || ly >= 13 {
                    Some(self.theme.brick_dark)
                } else {
                    Some(self.theme.brick_main)
                }
            }
            Tile::PipeTopL | Tile::PipeTopR | Tile::PipeBodyL | Tile::PipeBodyR => {
                let is_top = matches!(self.tile, Tile::PipeTopL | Tile::PipeTopR);
                let is_left = matches!(self.tile, Tile::PipeTopL | Tile::PipeBodyL);
                // Body is slightly narrower (1px inset on outer edge).
                if !is_top && ((is_left && lx == 0) || (!is_left && lx == 15)) {
                    return None;
                }
                if (is_top && (ly == 0 || ly == 15))
                    || (is_left && lx == if is_top { 0 } else { 1 })
                    || (!is_left && lx == if is_top { 15 } else { 14 })
                {
                    return Some(BLACK);
                }
                // Glossy emerald SNES vertical highlight!
                let pipe_x = if is_left { lx } else { lx + 16 };
                let col = if (5..=9).contains(&pipe_x) {
                    Color::rgb(0x98, 0xF8, 0x70)
                } else if (10..=12).contains(&pipe_x) || (3..=4).contains(&pipe_x) {
                    Color::rgb(0x38, 0xC8, 0x38)
                } else if pipe_x >= 23 {
                    Color::rgb(0x14, 0x64, 0x20)
                } else {
                    Color::rgb(0x20, 0x9C, 0x2C)
                };
                Some(col)
            }
            Tile::Coin => {
                // Animated 4-frame spinning golden coin!
                let frame = (self.tick / 5) % 4;
                let half_w = match frame {
                    0 => 4,
                    1 | 3 => 3,
                    _ => 1,
                };
                let dx = (lx - 8).abs();
                let dy = (ly - 8).abs();
                if dx > half_w || dy > 5 || (dx == half_w && dy == 5) {
                    return None;
                }
                if dx == half_w || dy == 5 {
                    Some(GOLD_DARK)
                } else if dx == 0 && dy <= 2 {
                    Some(GOLD_HI)
                } else {
                    Some(GOLD_MID)
                }
            }
            Tile::Bridge => {
                if ly >= 8 {
                    return None;
                }
                if ly == 0 || ly == 7 {
                    Some(BLACK)
                } else if ly == 1 {
                    Some(Color::rgb(0xF8, 0xC4, 0x68))
                } else if lx == 0 || lx == 8 {
                    Some(Color::rgb(0x78, 0x42, 0x18))
                } else {
                    Some(Color::rgb(0xC8, 0x7C, 0x30))
                }
            }
            Tile::LavaTop => {
                let wave = (((lx + (self.tick as i32)) / 4) & 1) * 2;
                if ly < wave {
                    None
                } else if ly <= wave + 2 {
                    Some(Color::rgb(0xFF, 0xF0, 0x48))
                } else if ly <= wave + 5 {
                    Some(Color::rgb(0xFF, 0x78, 0x18))
                } else {
                    Some(Color::rgb(0xD8, 0x24, 0x10))
                }
            }
            Tile::LavaFill => Some(if ((lx + ly + (self.tick as i32) / 3) & 7) == 0 {
                Color::rgb(0xFF, 0x78, 0x18)
            } else {
                Color::rgb(0xC8, 0x1E, 0x10)
            }),
            Tile::GoalPost => {
                if (6..=9).contains(&lx) {
                    Some(if lx == 6 || lx == 9 {
                        BLACK
                    } else if (ly / 4) & 1 == 0 {
                        WHITE
                    } else {
                        Color::rgb(0xC0, 0xCC, 0xDC)
                    })
                } else {
                    None
                }
            }
            Tile::GoalGateTop => {
                if (3..=12).contains(&lx) && (3..=12).contains(&ly) {
                    Some(if lx == 3 || lx == 12 || ly == 3 || ly == 12 {
                        BLACK
                    } else {
                        GOLD_HI
                    })
                } else {
                    None
                }
            }
            Tile::Axe => {
                // Gleaming golden castle axe!
                let blade = (2..=11).contains(&lx) && (2..=10).contains(&ly);
                let handle = (7..=9).contains(&lx) && (9..=15).contains(&ly);
                if blade {
                    Some(if ((self.tick / 4) & 1) == 0 {
                        GOLD_HI
                    } else {
                        GOLD_MID
                    })
                } else if handle {
                    Some(Color::rgb(0x98, 0x54, 0x20))
                } else {
                    None
                }
            }
            Tile::Checkpoint => {
                // Striped SMW midway gate post + ribbon (ribbon disappears once crossed!).
                if (6..=9).contains(&lx) {
                    Some(if lx == 6 || lx == 9 {
                        BLACK
                    } else if self.checkpoint_reached {
                        GOLD_HI
                    } else {
                        WHITE
                    })
                } else if !self.checkpoint_reached && (5..=8).contains(&ly) && lx > 9 {
                    Some(Color::rgb(0xFF, 0x48, 0x48))
                } else {
                    None
                }
            }
        }
    }
}

/// Golden moving lift platform scanline projection.
#[derive(Clone, Copy)]
pub(super) struct LiftPlatform {
    platform: MovingPlatform,
}

impl LiftPlatform {
    pub(super) const fn new(platform: MovingPlatform) -> Self {
        Self { platform }
    }

    pub(super) fn project_row(&self, cam_x: i32, x_start: u32, world_y: i32, out: &mut [Color]) {
        let ly = world_y - self.platform.y_px;
        if !(0..8).contains(&ly) {
            return;
        }
        let sx0 = self.platform.x_px - cam_x;
        let sx1 = sx0 + self.platform.width_px;
        let row_x0 = x_start as i32;
        let row_x1 = row_x0 + (out.len() as i32);
        let c0 = sx0.max(row_x0);
        let c1 = sx1.min(row_x1);
        for sx in c0..c1 {
            let lx = sx - sx0;
            let color = if ly == 0 || ly == 7 || lx == 0 || lx == self.platform.width_px - 1 {
                BLACK
            } else if ly == 1 {
                GOLD_HI
            } else if ly == 6 {
                GOLD_DARK
            } else {
                GOLD_MID
            };
            out[(sx - row_x0) as usize] = color;
        }
    }
}
