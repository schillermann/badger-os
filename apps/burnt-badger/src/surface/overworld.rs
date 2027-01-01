//! Overworld campaign island map, cobblestone roads, level nodes, and animated Badger Foodtruck
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_compositor::Color;

use crate::engine::BurntBadgerSession;
use crate::levels::{LevelDef, LEVELS};
use crate::model::{Ingredient, LEVEL_COUNT};
use crate::sprites::{BADGER_DARK, TEXT_GOLD, TEXT_GREEN, TEXT_RED, TEXT_WHITE};

use super::{
    PixelNumber, PixelText, StarBadge, BG_DARK, BG_PANEL, BORDER_DIM, BORDER_GOLD, TEXT_MUTED,
};

/// Overworld campaign map screen with banner, level info card, nodes, roads, and Foodtruck.
#[derive(Clone, Copy)]
pub(super) struct OverworldMap<'a> {
    session: &'a BurntBadgerSession,
}

impl<'a> OverworldMap<'a> {
    pub(super) const fn new(session: &'a BurntBadgerSession) -> Self {
        Self { session }
    }

    pub(super) fn sample(&self, px: i32, py: i32) -> Color {
        if py < 24 {
            return self.sample_top_banner(px, py);
        }
        if py >= 164 {
            return self.sample_bottom_card(px, py);
        }

        // Foreground: Animated Badger Foodtruck at (truck_x, truck_y)
        let (tx, ty) = self.session.truck_pos();
        if let Some(c) =
            FoodtruckSprite::new(self.session.tick_count()).sample(px - (tx - 10), py - (ty - 14))
        {
            return c;
        }

        // Level nodes (0..8)
        for (idx, def) in LEVELS.iter().enumerate() {
            let node = LevelNode::new(
                idx,
                def,
                idx == self.session.selected_level(),
                self.session.is_level_unlocked(idx),
                self.session.progress().stars_for(idx),
                self.session.tick_count(),
            );
            if let Some(c) = node.sample(px, py) {
                return c;
            }
        }

        // Cobblestone road connecting sequential level nodes
        for i in 0..(LEVEL_COUNT - 1) {
            let a = &LEVELS[i];
            let b = &LEVELS[i + 1];
            if let Some(c) = RoadSegment::new(a.map_x, a.map_y, b.map_x, b.map_y).sample(px, py) {
                return c;
            }
        }

        // Scenic 4-biome island background
        OverworldTerrain.sample(px, py)
    }

    fn sample_top_banner(&self, px: i32, py: i32) -> Color {
        if py == 23 {
            return BORDER_GOLD;
        }
        if let Some(c) = PixelText::new("BURNT BADGER - MAP", 8, 8, TEXT_GOLD).sample(px, py) {
            return c;
        }
        // Total stars counter on right
        if let Some(c) = PixelText::new("STARS:", 220, 8, TEXT_MUTED).sample(px, py) {
            return c;
        }
        let total = self.session.progress().total_stars();
        if let Some(c) = PixelNumber::new(total as u16, 260, 8, TEXT_GOLD).sample(px, py) {
            return c;
        }
        if let Some(c) = PixelText::new("/24", 278, 8, TEXT_MUTED).sample(px, py) {
            return c;
        }
        BG_PANEL
    }

    fn sample_bottom_card(&self, px: i32, py: i32) -> Color {
        if py == 164 {
            return BORDER_GOLD;
        }
        let def = self.session.current_level();
        let unlocked = self
            .session
            .is_level_unlocked(self.session.selected_level());
        let earned = self
            .session
            .progress()
            .stars_for(self.session.selected_level());
        let best = self
            .session
            .progress()
            .best_score_for(self.session.selected_level());

        if let Some(c) = PixelText::new(def.code, 8, 170, TEXT_GOLD).sample(px, py) {
            return c;
        }
        if let Some(c) = PixelText::new(def.name, 32, 170, TEXT_WHITE).sample(px, py) {
            return c;
        }
        if let Some(c) = PixelText::new(def.subtitle, 8, 181, TEXT_MUTED).sample(px, py) {
            return c;
        }

        // Right side: Best score + prompt
        if let Some(c) = PixelText::new("BEST:", 212, 170, TEXT_MUTED).sample(px, py) {
            return c;
        }
        if let Some(c) = PixelNumber::new(best, 246, 170, TEXT_WHITE).sample(px, py) {
            return c;
        }
        // Earned stars mini-row
        for s in 0..3 {
            let sx = 176 + s * 10;
            if let Some(c) = StarBadge::new((s as u8) < earned).sample_mini(px - sx, py - 170) {
                return c;
            }
        }

        let hint = if unlocked {
            "B1:COOK!  B2:CHEFS"
        } else {
            "LOCKED - EARN MORE STARS"
        };
        let hint_col = if unlocked { TEXT_GREEN } else { TEXT_RED };
        if let Some(c) = PixelText::new(hint, 176, 184, hint_col).sample(px, py) {
            return c;
        }
        BG_PANEL
    }
}

/// Interactive campaign level node with pulsing selection halo and 3 star pips.
#[derive(Clone, Copy)]
struct LevelNode {
    idx: usize,
    def: &'static LevelDef,
    selected: bool,
    unlocked: bool,
    earned: u8,
    tick: u32,
}

impl LevelNode {
    const fn new(
        idx: usize,
        def: &'static LevelDef,
        selected: bool,
        unlocked: bool,
        earned: u8,
        tick: u32,
    ) -> Self {
        Self {
            idx,
            def,
            selected,
            unlocked,
            earned,
            tick,
        }
    }

    fn sample(self, px: i32, py: i32) -> Option<Color> {
        let dx = px - self.def.map_x;
        let dy = py - self.def.map_y;
        let dist2 = dx * dx + dy * dy;

        // Pulsing selection halo
        if self.selected && (81..=144).contains(&dist2) {
            let pulse = (self.tick / 6) % 2 == 0;
            return Some(if pulse { TEXT_GOLD } else { TEXT_WHITE });
        }
        // Node disc (radius 9)
        if dist2 <= 81 {
            if dist2 >= 56 {
                return Some(if self.unlocked {
                    TEXT_WHITE
                } else {
                    BORDER_DIM
                });
            }
            let num_ch = [b'1' + self.idx as u8];
            if let Ok(s) = core::str::from_utf8(&num_ch) {
                if let Some(c) = PixelText::new(s, self.def.map_x - 2, self.def.map_y - 3, BG_DARK)
                    .sample(px, py)
                {
                    return Some(c);
                }
            }
            return Some(if !self.unlocked {
                Color::rgb(0x4C, 0x52, 0x62)
            } else if self.earned == 3 {
                TEXT_GOLD
            } else if self.earned > 0 {
                TEXT_GREEN
            } else {
                Color::rgb(0x44, 0xB8, 0xF4)
            });
        }
        // 3 tiny star pips below node
        for s in 0..3 {
            let sx = self.def.map_x - 8 + s * 6;
            let sy = self.def.map_y + 11;
            if (px - sx).abs() <= 2 && (py - sy).abs() <= 2 {
                return Some(if (s as u8) < self.earned {
                    TEXT_GOLD
                } else {
                    Color::rgb(0x2A, 0x30, 0x42)
                });
            }
        }
        None
    }
}

/// Animated 20×14 drivable Badger Foodtruck sprite with roof burger sign.
#[derive(Clone, Copy)]
struct FoodtruckSprite {
    tick: u32,
}

impl FoodtruckSprite {
    const fn new(tick: u32) -> Self {
        Self { tick }
    }

    fn sample(self, lx: i32, ly: i32) -> Option<Color> {
        if !(0..20).contains(&lx) || !(0..14).contains(&ly) {
            return None;
        }
        let bounce = ((self.tick / 4) & 1) as i32;
        let y = ly + bounce;
        // Roof burger sign
        if (6..14).contains(&lx) && (0..3).contains(&y) {
            return Some(if y == 1 {
                Color::rgb(0x78, 0x3E, 0x20)
            } else {
                Ingredient::Bun.color()
            });
        }
        // Van body (y = 3..11)
        if (2..18).contains(&lx) && (3..11).contains(&y) {
            // Windshield
            if (13..17).contains(&lx) && (4..8).contains(&y) {
                return Some(Color::rgb(0x88, 0xDC, 0xFF));
            }
            // Serving window hatch
            if (4..11).contains(&lx) && (5..8).contains(&y) {
                return Some(Color::rgb(0xFF, 0xEC, 0xA8));
            }
            // Striped body
            return Some(if y >= 8 {
                Color::rgb(0xE2, 0x36, 0x36)
            } else {
                Color::rgb(0xF6, 0xF0, 0xDC)
            });
        }
        // Wheels (y = 10..13)
        if (10..13).contains(&ly) && ((4..8).contains(&lx) || (12..16).contains(&lx)) {
            return Some(BADGER_DARK);
        }
        None
    }
}

/// Cobblestone road segment connecting two sequential overworld level nodes.
#[derive(Clone, Copy)]
struct RoadSegment {
    ax: i32,
    ay: i32,
    bx: i32,
    by: i32,
}

impl RoadSegment {
    const fn new(ax: i32, ay: i32, bx: i32, by: i32) -> Self {
        Self { ax, ay, bx, by }
    }

    fn dist_sq(self, px: i32, py: i32) -> i32 {
        let abx = self.bx - self.ax;
        let aby = self.by - self.ay;
        let apx = px - self.ax;
        let apy = py - self.ay;
        let ab_len2 = abx * abx + aby * aby;
        if ab_len2 == 0 {
            return apx * apx + apy * apy;
        }
        let t = ((apx * abx + apy * aby) * 256 / ab_len2).clamp(0, 256);
        let cx = self.ax + (abx * t) / 256;
        let cy = self.ay + (aby * t) / 256;
        let dx = px - cx;
        let dy = py - cy;
        dx * dx + dy * dy
    }

    fn sample(self, px: i32, py: i32) -> Option<Color> {
        if self.dist_sq(px, py) <= 16 {
            Some(if (px + py) % 6 == 0 {
                Color::rgb(0xB8, 0x9C, 0x70)
            } else {
                Color::rgb(0xD8, 0xC2, 0x94)
            })
        } else {
            None
        }
    }
}

/// Scenic 4-biome overworld island terrain (Meadow, Harbor, Volcano, Glacier, Ocean border).
#[derive(Clone, Copy)]
struct OverworldTerrain;

impl OverworldTerrain {
    fn sample(self, px: i32, py: i32) -> Color {
        // Ocean border
        if !(10..310).contains(&px) || !(30..160).contains(&py) {
            return if ((px + py) / 8) % 2 == 0 {
                Color::rgb(0x22, 0x6A, 0xA8)
            } else {
                Color::rgb(0x1E, 0x5E, 0x98)
            };
        }
        // Glacier peak (top-right)
        if px > 250 && py < 76 {
            return Color::rgb(0xD8, 0xEC, 0xF8);
        }
        // Volcano region (mid-right)
        if px > 246 && py >= 76 {
            return if ((px * 3 + py) % 19) == 0 {
                Color::rgb(0xFF, 0x6A, 0x22)
            } else {
                Color::rgb(0x5A, 0x42, 0x44)
            };
        }
        // Harbor bay (center)
        if (148..246).contains(&px) {
            return if py > 136 {
                Color::rgb(0x2A, 0x7C, 0xB8)
            } else {
                Color::rgb(0x88, 0xB8, 0x76)
            };
        }
        // Sunny Meadow (left)
        if ((px / 12) + (py / 12)) % 2 == 0 {
            Color::rgb(0x56, 0xA8, 0x4E)
        } else {
            Color::rgb(0x4C, 0x9A, 0x44)
        }
    }
}
