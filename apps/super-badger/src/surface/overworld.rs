//! 16-bit SNES Super Mario World-style Badger Land Overworld Map value objects:
//! multi-biome island terrain, dotted paths, course nodes, miniature castle, and map hero.

use badger_compositor::Color;

use crate::engine::SuperBadgerSession;
use crate::world_map::{MapNode, MAP_EDGES, MAP_NODES, MAP_NODE_COUNT};

use super::hero_sprite::BadgerPalette;
use super::hud_text::{FixedText, ShadowText};
use super::{BLACK, GOLD_HI, GOLD_MID, WHITE};

/// Full-screen Badger Land Overworld Map view over a [`SuperBadgerSession`].
#[derive(Clone, Copy)]
pub(super) struct OverworldMap<'a> {
    session: &'a SuperBadgerSession,
}

impl<'a> OverworldMap<'a> {
    pub(super) const fn new(session: &'a SuperBadgerSession) -> Self {
        Self { session }
    }

    pub(super) fn project_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        // Top SMW Overworld Header (y = 0..18).
        if y < 18 {
            self.project_header_row(x_start, y, out);
            return;
        }

        // Bottom Selected Stage Banner (y = 160..180).
        if y >= 160 {
            self.project_footer_row(x_start, y, out);
            return;
        }

        let tick = self.session.tick_count();
        let wm = self.session.world_map();
        let yi = y as i32;

        // 1. Shimmering SNES turquoise ocean + multi-biome Badger Land island continent!
        let (cur_x, cur_y) = wm.cursor_pos();
        let bob = if wm.is_walking() {
            (((tick / 3) & 1) as i32) * 2
        } else {
            ((tick / 12) & 1) as i32
        };
        let pulse = ((tick / 8) & 1) == 0;
        let terrain = OverworldTerrain::new(tick);

        for (i, slot) in out.iter_mut().enumerate() {
            let xi = (x_start as i32) + (i as i32);
            let mut c = terrain.sample(xi, yi);

            // 2. Dotted stepping-stone paths connecting nodes (showing branches & merges!).
            for edge in MAP_EDGES {
                let a = MAP_NODES[edge.from as usize];
                let b = MAP_NODES[edge.to as usize];
                let unlocked = wm.is_edge_unlocked(edge.from as usize, edge.to as usize);
                if let Some(pc) = MapEdgePath::between(a, b, unlocked).sample(xi, yi) {
                    c = pc;
                }
            }

            // 3. Stage nodes (pulsing red/gold unlocked, blue/gold cleared, or miniature Castle!).
            for (idx, node) in MAP_NODES.iter().enumerate() {
                let nx = i32::from(node.x);
                let ny = i32::from(node.y);
                if (xi - nx).abs() > 12 || (yi - ny).abs() > 12 {
                    continue;
                }
                let unlocked = wm.is_unlocked(idx);
                let cleared = wm.is_cleared(idx);
                if node.stage.is_final_castle() {
                    if let Some(cc) =
                        MapCastleNode::new(unlocked, cleared, pulse).sample(xi - nx, yi - ny)
                    {
                        c = cc;
                    }
                } else if let Some(nc) =
                    MapStageNode::new(unlocked, cleared, pulse).sample(xi - nx, yi - ny)
                {
                    c = nc;
                }
            }

            // 4. Miniature Super Badger hero standing / walking on the Overworld Map!
            let bx = xi - cur_x;
            let by = yi - (cur_y - 10 - bob);
            if let Some(hc) = MapBadgerSprite.sample(bx, by) {
                c = hc;
            }

            *slot = c;
        }
    }

    fn project_header_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        let wm = self.session.world_map();
        out.fill(Color::rgb(0x10, 0x18, 0x34));

        let mut lives_text = FixedText::<6>::spaces();
        lives_text.put_str(0, "X");
        lives_text.put_u32_padded(1, u32::from(self.session.lives()), 2);
        let lives_str = lives_text.as_str("X03");

        let mut clear_text = FixedText::<12>::spaces();
        clear_text.put_str(0, "CLEARED ");
        clear_text.put_u32_padded(8, wm.cleared_count(), 1);
        clear_text.put_str(9, "/");
        clear_text.put_u32_padded(10, MAP_NODE_COUNT as u32, 1);
        let clear_str = clear_text.as_str("CLEARED 0/8");

        let mut score_text = FixedText::<6>::zeros();
        score_text.put_u32_padded(0, self.session.score().min(999_999), 6);
        let score_str = score_text.as_str("000000");

        let title_label = ShadowText::new(8, 5, "BADGER LAND", GOLD_HI);
        let lives_label = ShadowText::new(96, 5, lives_str, Color::rgb(0xFF, 0x64, 0x58));
        let clear_label = ShadowText::new(146, 5, clear_str, Color::rgb(0x78, 0xF0, 0x98));
        let score_label = ShadowText::new(276, 5, score_str, WHITE);

        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            if y == 17 {
                *slot = GOLD_MID;
                continue;
            }
            if let Some(c) = title_label.sample(x, y) {
                *slot = c;
            } else if let Some(c) = lives_label.sample(x, y) {
                *slot = c;
            } else if let Some(c) = clear_label.sample(x, y) {
                *slot = c;
            } else if let Some(c) = score_label.sample(x, y) {
                *slot = c;
            }
        }
    }

    fn project_footer_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        out.fill(Color::rgb(0x10, 0x18, 0x34));
        let stage = self.session.world_map().current_stage();
        let mut label_text = FixedText::<24>::spaces();
        let code = stage.world_code();
        label_text.put_str(0, code);
        label_text.put_str(code.len(), " ");
        label_text.put_str(code.len() + 1, stage.title());
        let label = label_text.as_trimmed("1-1 BADGER ISLAND");

        let stage_label = ShadowText::new(10, 167, label, GOLD_HI);
        let hint_label = ShadowText::new(
            188,
            167,
            "D-PAD:MOVE  B3:PLAY",
            Color::rgb(0xC8, 0xE8, 0xFF),
        );

        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            if y == 160 {
                *slot = GOLD_MID;
                continue;
            }
            if let Some(c) = stage_label.sample(x, y) {
                *slot = c;
            } else if let Some(c) = hint_label.sample(x, y) {
                *slot = c;
            }
        }
    }
}

/// Multi-biome Badger Land island continent surrounded by sandy coastline and turquoise waves.
#[derive(Clone, Copy)]
struct OverworldTerrain {
    tick: u32,
}

impl OverworldTerrain {
    const fn new(tick: u32) -> Self {
        Self { tick }
    }

    fn sample(&self, x: i32, y: i32) -> Color {
        // Organic Badger Land island shape built from overlapping landmass ellipses.
        let in_west = (x - 52) * (x - 52) * 2 + (y - 94) * (y - 94) * 3 <= 44 * 44 * 2;
        let in_north = (x - 134) * (x - 134) + (y - 58) * (y - 58) * 3 <= 76 * 76;
        let in_south = (x - 134) * (x - 134) + (y - 126) * (y - 126) * 3 <= 76 * 76;
        let in_mid = (x - 210) * (x - 210) * 2 + (y - 92) * (y - 92) * 2 <= 54 * 54 * 2;
        let in_ne = (x - 256) * (x - 256) * 2 + (y - 56) * (y - 56) * 3 <= 36 * 36 * 2;
        let in_se = (x - 278) * (x - 278) * 2 + (y - 114) * (y - 114) * 3 <= 34 * 34 * 2;

        let on_land = in_west || in_north || in_south || in_mid || in_ne || in_se;
        if !on_land {
            // Sandy coastline foam border (check 3px radius).
            let near_west = (x - 52) * (x - 52) * 2 + (y - 94) * (y - 94) * 3 <= 48 * 48 * 2;
            let near_north = (x - 134) * (x - 134) + (y - 58) * (y - 58) * 3 <= 80 * 80;
            let near_south = (x - 134) * (x - 134) + (y - 126) * (y - 126) * 3 <= 80 * 80;
            let near_mid = (x - 210) * (x - 210) * 2 + (y - 92) * (y - 92) * 2 <= 58 * 58 * 2;
            let near_ne = (x - 256) * (x - 256) * 2 + (y - 56) * (y - 56) * 3 <= 40 * 40 * 2;
            let near_se = (x - 278) * (x - 278) * 2 + (y - 114) * (y - 114) * 3 <= 38 * 38 * 2;
            if near_west || near_north || near_south || near_mid || near_ne || near_se {
                return Color::rgb(0xF8, 0xDC, 0x88); // Warm SNES beach sand!
            }

            // Animated turquoise ocean waves!
            let wave_x = (x + (self.tick as i32) / 3).rem_euclid(24);
            let wave_y = y.rem_euclid(14);
            if wave_y == 4 && (4..=9).contains(&wave_x) {
                return Color::rgb(0x88, 0xE8, 0xFF);
            }
            return Color::rgb(0x20, 0x88, 0xDC).lerp(
                Color::rgb(0x18, 0x6C, 0xC4),
                (y - 18).max(0) as u32,
                142,
            );
        }

        // Biome coloring across the island!
        if in_se && x > 246 && y > 82 {
            // Volcanic obsidian castle peninsula with subtle lava cracks!
            let crack = ((x * 3 + y * 5) & 31) == 0;
            return if crack {
                Color::rgb(0xF8, 0x58, 0x18)
            } else {
                Color::rgb(0x3C, 0x2C, 0x38)
            };
        }
        if in_ne && x > 234 && y < 78 {
            // Twilight Starlight Ridge highland!
            let star = ((x * 7 + y * 11) & 63) == 0;
            return if star {
                GOLD_HI
            } else {
                Color::rgb(0x34, 0x54, 0x9C)
            };
        }
        if in_south && y > 106 && x > 74 && x < 194 {
            // Crystal Cavern rocky indigo foothills!
            let crystal = ((x * 5 + y * 3) & 31) == 2;
            return if crystal {
                Color::rgb(0x98, 0xC8, 0xFF)
            } else {
                Color::rgb(0x3C, 0x54, 0x8C)
            };
        }
        if in_north && y < 72 && x > 76 && x < 192 {
            // Bright highland meadows & cloud-tops!
            let hill_dot = ((x / 10 + y / 10) & 3) == 0 && (x % 10) < 3 && (y % 10) < 3;
            return if hill_dot {
                Color::rgb(0x78, 0xEC, 0x74)
            } else {
                Color::rgb(0x44, 0xC4, 0x54)
            };
        }

        // Lush emerald SMW meadow with tiny decorative trees/tufts!
        let tuft = ((x * 3 + y * 7) & 31) == 0;
        if tuft {
            Color::rgb(0x20, 0x84, 0x38)
        } else {
            Color::rgb(0x34, 0xB4, 0x48)
        }
    }
}

/// Dotted stepping-stone route segment connecting two Overworld Map nodes.
#[derive(Clone, Copy)]
struct MapEdgePath {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    unlocked: bool,
}

impl MapEdgePath {
    const fn between(from: MapNode, to: MapNode, unlocked: bool) -> Self {
        Self {
            x0: from.x as i32,
            y0: from.y as i32,
            x1: to.x as i32,
            y1: to.y as i32,
            unlocked,
        }
    }

    fn sample(&self, x: i32, y: i32) -> Option<Color> {
        // Quick bounding box rejection.
        let min_x = self.x0.min(self.x1) - 3;
        let max_x = self.x0.max(self.x1) + 3;
        let min_y = self.y0.min(self.y1) - 3;
        let max_y = self.y0.max(self.y1) + 3;
        if x < min_x || x > max_x || y < min_y || y > max_y {
            return None;
        }
        // 6 evenly spaced stepping-stone dots along the segment (skipping endpoints).
        for step in 1..=5 {
            let px = self.x0 + ((self.x1 - self.x0) * step) / 6;
            let py = self.y0 + ((self.y1 - self.y0) * step) / 6;
            let dx = x - px;
            let dy = y - py;
            let d2 = dx * dx + dy * dy;
            if self.unlocked {
                if d2 <= 2 {
                    return Some(GOLD_HI);
                }
                if d2 <= 5 {
                    return Some(BLACK);
                }
            } else if d2 <= 2 {
                return Some(Color::rgb(0x64, 0x6C, 0x78));
            }
        }
        None
    }
}

/// Circular SMW course dot on the Overworld Map (locked grey, active red/gold, or cleared blue/gold).
#[derive(Clone, Copy)]
struct MapStageNode {
    unlocked: bool,
    cleared: bool,
    pulse: bool,
}

impl MapStageNode {
    const fn new(unlocked: bool, cleared: bool, pulse: bool) -> Self {
        Self {
            unlocked,
            cleared,
            pulse,
        }
    }

    fn sample(&self, dx: i32, dy: i32) -> Option<Color> {
        let d2 = dx * dx + dy * dy;
        if d2 > 36 {
            return None;
        }
        if d2 >= 25 {
            return Some(BLACK);
        }
        if !self.unlocked {
            return Some(Color::rgb(0x52, 0x5A, 0x68));
        }
        if self.cleared {
            // Gleaming blue/gold cleared SMW course dot!
            if d2 <= 4 {
                Some(GOLD_HI)
            } else {
                Some(Color::rgb(0x38, 0xA8, 0xFF))
            }
        } else {
            // Pulsing crimson-gold active course dot!
            if d2 <= 4 {
                Some(if self.pulse { GOLD_HI } else { WHITE })
            } else {
                Some(Color::rgb(0xE8, 0x2C, 0x28))
            }
        }
    }
}

/// Miniature King Spike Keep castle landmark on the Overworld Map.
#[derive(Clone, Copy)]
struct MapCastleNode {
    unlocked: bool,
    cleared: bool,
    pulse: bool,
}

impl MapCastleNode {
    const fn new(unlocked: bool, cleared: bool, pulse: bool) -> Self {
        Self {
            unlocked,
            cleared,
            pulse,
        }
    }

    fn sample(&self, dx: i32, dy: i32) -> Option<Color> {
        if dx.abs() > 9 || !(-10..=6).contains(&dy) {
            return None;
        }
        // Flag on top when cleared!
        if self.cleared && dy <= -6 && (0..=5).contains(&dx) {
            return Some(if dx == 0 { WHITE } else { GOLD_HI });
        }
        // Crenellations along top of castle.
        if (-7..=-5).contains(&dy) && dx.abs() <= 7 {
            if ((dx + 8) & 3) < 2 {
                return Some(if self.unlocked {
                    Color::rgb(0xB8, 0xC0, 0xCE)
                } else {
                    Color::rgb(0x58, 0x5E, 0x6A)
                });
            }
            return None;
        }
        // Castle body + arched glowing gate!
        if (-4..=6).contains(&dy) && dx.abs() <= 7 {
            if dx.abs() == 7 || dy == 6 {
                return Some(BLACK);
            }
            if dx.abs() <= 2 && dy >= 1 {
                return Some(if self.cleared {
                    Color::rgb(0x28, 0x2C, 0x38)
                } else if self.pulse {
                    Color::rgb(0xFF, 0x78, 0x20)
                } else {
                    Color::rgb(0xD8, 0x28, 0x18)
                });
            }
            return Some(if self.unlocked {
                Color::rgb(0x88, 0x90, 0xA0)
            } else {
                Color::rgb(0x48, 0x4E, 0x5A)
            });
        }
        None
    }
}

/// 14×14 front-facing pixel-art Super Badger standing on the Badger Land Overworld Map.
#[derive(Clone, Copy)]
struct MapBadgerSprite;

impl MapBadgerSprite {
    // Rounded white-tipped black ears, twin vertical black eye-stripes on white face,
    // black button nose, red hero scarf, and blue overalls with gold buttons.
    const PIXELS: [&[u8; 14]; 14] = [
        b".KKK......KKK.",
        b"KWWK.KKKK.KWWK",
        b"KDDKKWWWWKKDDK",
        b".KGDDWWWWDDGK.",
        b".KWDDWWWWDDWK.",
        b".KWDEWWWWEDWK.",
        b"..KDDWNNWDDK..",
        b"..KKWWWWWWKK..",
        b"...KCCCCCCK...",
        b"..KCOYOOYOCK..",
        b"..KDKOOOOKDK..",
        b"...KKOOOOKK...",
        b"...KDDKKDDK...",
        b"...KKK..KKK...",
    ];

    fn sample(&self, dx: i32, dy: i32) -> Option<Color> {
        let lx = dx + 7;
        let ly = dy + 8;
        if !(0..14).contains(&lx) || !(0..14).contains(&ly) {
            return None;
        }
        let ch = Self::PIXELS[ly as usize][lx as usize];
        BadgerPalette::classic().sample(ch)
    }
}
