//! Zero-allocation procedural [`MediaSurfaceSource`] renderer and declarative [`GameHud`]
//! publisher for **Burnt Badger** (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::LanguageTag;
use badger_compositor::{
    Color, GameHud, GlyphMap, HudOverlay, HudText, MediaSurfaceSource, PunctuationGlyphs,
    UppercaseAsciiGlyphs,
};

use crate::engine::{BurntBadgerSession, PROGRESS_FIRE, PROGRESS_WARN};
use crate::levels::{
    TileKind, GRID_H, GRID_W, HUD_H, LEVELS, SURFACE_HEIGHT, SURFACE_WIDTH, TILE_PX,
};
use crate::model::{
    CarryItem, ChefCharacter, GamePhase, Ingredient, LEVEL_COUNT, MAX_ORDERS, MAX_PLAYERS,
};
use crate::sprites::{
    sample_chop_vfx, sample_curse_fx, sample_fire_fx, sample_hud_ingredient,
    sample_interact_highlight, sample_item, sample_kitchen_chef, sample_kitchen_tile_25d,
    sample_station_progress, sample_stove_steam, sample_wash_vfx, StoveState, TilePixel,
    BADGER_DARK, BADGER_LIGHT, BADGER_NOSE, PLAYER_RING_COLORS, TEXT_GOLD, TEXT_GREEN, TEXT_RED,
    TEXT_WHITE,
};

/// Stable [`MediaSurfaceSource`] surface identifier for Burnt Badger (`"BURN"`).
pub const BURNT_BADGER_SURFACE_ID: u32 = 0x4255_524E;

// Core palette constants.
const BG_DARK: Color = Color::rgb(0x16, 0x1A, 0x26);
const BG_PANEL: Color = Color::rgb(0x22, 0x28, 0x3A);
const BG_CARD: Color = Color::rgb(0x2B, 0x33, 0x48);
const BORDER_DIM: Color = Color::rgb(0x46, 0x52, 0x70);
const BORDER_READY: Color = Color::rgb(0x36, 0xDC, 0x74);
const BORDER_GOLD: Color = Color::rgb(0xFF, 0xCC, 0x32);
const TEXT_MUTED: Color = Color::rgb(0x9C, 0xAC, 0xC8);

impl MediaSurfaceSource for BurntBadgerSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != BURNT_BADGER_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return BG_DARK;
        }
        let px = x as i32;
        let py = y as i32;

        match self.phase() {
            GamePhase::CharacterSelect => self.sample_character_select(px, py),
            GamePhase::WorldMap => self.sample_world_map(px, py),
            GamePhase::Kitchen => self.sample_kitchen(px, py),
            GamePhase::Paused => {
                if let Some(c) = sample_pause_modal(px, py) {
                    c
                } else {
                    dim_color(self.sample_kitchen(px, py))
                }
            }
            GamePhase::RoundSummary => self.sample_round_summary(px, py),
        }
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BURNT_BADGER_SURFACE_ID {
            return None;
        }
        let hud = GameHud::empty();
        if self.phase() == GamePhase::Paused {
            let title = match self.language() {
                LanguageTag::DE => "PAUSE",
                _ => "PAUSED",
            };
            return Some(hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(title),
                accent: TEXT_GOLD,
            }));
        }
        Some(hud)
    }
}

impl BurntBadgerSession {
    // -----------------------------------------------------------------------
    // 1. CHARACTER SELECT SCREEN (1-4 Players)
    // -----------------------------------------------------------------------
    fn sample_character_select(&self, px: i32, py: i32) -> Color {
        // Header bar (y = 0..28)
        if py < 28 {
            if py == 27 {
                return BORDER_GOLD;
            }
            if let Some(c) = sample_text("BURNT BADGER", 12, 6, px, py, TEXT_GOLD) {
                return c;
            }
            if let Some(c) = sample_text("CHOOSE YOUR CHEF", 104, 16, px, py, TEXT_WHITE) {
                return c;
            }
            return BG_PANEL;
        }

        // Footer bar (y = 180..200)
        if py >= 180 {
            if py == 180 {
                return BORDER_DIM;
            }
            if let Some(c) = sample_text(
                "D-PAD:CHEF  B1:JOIN/READY  B2:BACK",
                12,
                187,
                px,
                py,
                TEXT_MUTED,
            ) {
                return c;
            }
            return BG_PANEL;
        }

        // 4 Player cards: width 74, gap 4, margin 6 -> x = 6 + slot * 78, y = 36..172
        for slot_idx in 0..MAX_PLAYERS {
            let cx = 6 + slot_idx as i32 * 78;
            let cy = 36;
            let cw = 74;
            let ch = 136;
            if px >= cx && px < cx + cw && py >= cy && py < cy + ch {
                return self.sample_player_card(slot_idx, px - cx, py - cy, cw, ch);
            }
        }

        // Subtle warm bistro tile pattern background
        if ((px / 16) + (py / 16)) % 2 == 0 {
            Color::rgb(0x18, 0x1D, 0x2B)
        } else {
            BG_DARK
        }
    }

    fn sample_player_card(&self, slot_idx: usize, lx: i32, ly: i32, cw: i32, ch: i32) -> Color {
        let slot = self.slots()[slot_idx];
        let ring = PLAYER_RING_COLORS[slot_idx];
        let border = if slot.ready {
            BORDER_READY
        } else if slot.joined {
            ring
        } else {
            BORDER_DIM
        };

        // Card border (2px)
        if lx < 2 || lx >= cw - 2 || ly < 2 || ly >= ch - 2 {
            return border;
        }

        // Top player badge strip (y = 2..18)
        if ly < 18 {
            let tag = match slot_idx {
                0 => "P1",
                1 => "P2",
                2 => "P3",
                _ => "P4",
            };
            if let Some(c) = sample_text(tag, 31, 7, lx, ly, BG_DARK) {
                return c;
            }
            return if slot.joined { ring } else { BORDER_DIM };
        }

        if !slot.joined {
            if let Some(c) = sample_text("PRESS B1", 13, 62, lx, ly, TEXT_MUTED) {
                return c;
            }
            if let Some(c) = sample_text("TO JOIN", 16, 76, lx, ly, TEXT_MUTED) {
                return c;
            }
            return Color::rgb(0x1E, 0x24, 0x34);
        }

        // Portrait frame (x = 13..61, y = 24..72 -> 48x48, scale 3 of 16x16 badger chef)
        if (13..61).contains(&lx) && (24..72).contains(&ly) {
            if let Some(c) = sample_chef_portrait(slot.character, lx - 13, ly - 24, 3) {
                return c;
            }
            return Color::rgb(0x1A, 0x20, 0x30);
        }

        // Arrows `<` and `>` next to portrait when not locked
        if !slot.ready {
            if let Some(c) = sample_text("<", 4, 44, lx, ly, TEXT_GOLD) {
                return c;
            }
            if let Some(c) = sample_text(">", 64, 44, lx, ly, TEXT_GOLD) {
                return c;
            }
        }

        // Character name & title
        let name = slot.character.name();
        let name_x = (cw - (name.len() as i32 * 6)) / 2;
        if let Some(c) = sample_text(name, name_x, 78, lx, ly, TEXT_WHITE) {
            return c;
        }
        let title = slot.character.title();
        let title_x = ((cw - (title.len() as i32 * 6)) / 2).max(4);
        if let Some(c) = sample_text(title, title_x, 90, lx, ly, TEXT_MUTED) {
            return c;
        }

        // Ready badge (y = 108..128)
        if (8..66).contains(&lx) && (108..128).contains(&ly) {
            let (bg, label) = if slot.ready {
                (Color::rgb(0x22, 0x9C, 0x4E), "READY!")
            } else {
                (Color::rgb(0x36, 0x4A, 0x6E), "B1:OK")
            };
            let tx = (cw - (label.len() as i32 * 6)) / 2;
            if let Some(c) = sample_text(label, tx, 115, lx, ly, TEXT_WHITE) {
                return c;
            }
            return bg;
        }

        BG_CARD
    }

    // -----------------------------------------------------------------------
    // 2. OVERWORLD LEVEL MAP SCREEN
    // -----------------------------------------------------------------------
    fn sample_world_map(&self, px: i32, py: i32) -> Color {
        // Top banner (y = 0..24)
        if py < 24 {
            if py == 23 {
                return BORDER_GOLD;
            }
            if let Some(c) = sample_text("BURNT BADGER - MAP", 8, 8, px, py, TEXT_GOLD) {
                return c;
            }
            // Total stars counter on right
            if let Some(c) = sample_text("STARS:", 220, 8, px, py, TEXT_MUTED) {
                return c;
            }
            let total = self.progress().total_stars();
            if let Some(c) = sample_u16(total as u16, 260, 8, px, py, TEXT_GOLD) {
                return c;
            }
            if let Some(c) = sample_text("/24", 278, 8, px, py, TEXT_MUTED) {
                return c;
            }
            return BG_PANEL;
        }

        // Bottom level info card (y = 164..200)
        if py >= 164 {
            if py == 164 {
                return BORDER_GOLD;
            }
            let def = self.current_level();
            let unlocked = self.is_level_unlocked(self.selected_level());
            let earned = self.progress().stars_for(self.selected_level());
            let best = self.progress().best_score_for(self.selected_level());

            if let Some(c) = sample_text(def.code, 8, 170, px, py, TEXT_GOLD) {
                return c;
            }
            if let Some(c) = sample_text(def.name, 32, 170, px, py, TEXT_WHITE) {
                return c;
            }
            if let Some(c) = sample_text(def.subtitle, 8, 181, px, py, TEXT_MUTED) {
                return c;
            }

            // Right side: Best score + prompt
            if let Some(c) = sample_text("BEST:", 212, 170, px, py, TEXT_MUTED) {
                return c;
            }
            if let Some(c) = sample_u16(best, 246, 170, px, py, TEXT_WHITE) {
                return c;
            }
            // Earned stars mini-row
            for s in 0..3 {
                let sx = 176 + s * 10;
                if let Some(c) = sample_mini_star(px - sx, py - 170, (s as u8) < earned) {
                    return c;
                }
            }

            let hint = if unlocked {
                "B1:COOK!  B2:CHEFS"
            } else {
                "LOCKED - EARN MORE STARS"
            };
            let hint_col = if unlocked { TEXT_GREEN } else { TEXT_RED };
            if let Some(c) = sample_text(hint, 176, 184, px, py, hint_col) {
                return c;
            }
            return BG_PANEL;
        }

        // Foreground: Animated Badger Foodtruck at (truck_x, truck_y)
        let (tx, ty) = self.truck_pos();
        if let Some(c) = sample_foodtruck(px - (tx - 10), py - (ty - 14), self.tick_count()) {
            return c;
        }

        // Level nodes (0..8)
        for (idx, def) in LEVELS.iter().enumerate() {
            let dx = px - def.map_x;
            let dy = py - def.map_y;
            let dist2 = dx * dx + dy * dy;
            let selected = idx == self.selected_level();
            let unlocked = self.is_level_unlocked(idx);
            let earned = self.progress().stars_for(idx);

            // Pulsing selection halo
            if selected && (81..=144).contains(&dist2) {
                let pulse = (self.tick_count() / 6) % 2 == 0;
                return if pulse { TEXT_GOLD } else { TEXT_WHITE };
            }
            // Node disc (radius 9)
            if dist2 <= 81 {
                if dist2 >= 56 {
                    return if unlocked { TEXT_WHITE } else { BORDER_DIM };
                }
                let num_ch = [b'1' + idx as u8];
                if let Ok(s) = core::str::from_utf8(&num_ch) {
                    if let Some(c) = sample_text(s, def.map_x - 2, def.map_y - 3, px, py, BG_DARK) {
                        return c;
                    }
                }
                return if !unlocked {
                    Color::rgb(0x4C, 0x52, 0x62)
                } else if earned == 3 {
                    TEXT_GOLD
                } else if earned > 0 {
                    TEXT_GREEN
                } else {
                    Color::rgb(0x44, 0xB8, 0xF4)
                };
            }
            // 3 tiny star pips below node
            for s in 0..3 {
                let sx = def.map_x - 8 + s * 6;
                let sy = def.map_y + 11;
                if (px - sx).abs() <= 2 && (py - sy).abs() <= 2 {
                    return if (s as u8) < earned {
                        TEXT_GOLD
                    } else {
                        Color::rgb(0x2A, 0x30, 0x42)
                    };
                }
            }
        }

        // Cobblestone road connecting sequential level nodes
        for i in 0..(LEVEL_COUNT - 1) {
            let a = &LEVELS[i];
            let b = &LEVELS[i + 1];
            if dist_to_segment_sq(px, py, a.map_x, a.map_y, b.map_x, b.map_y) <= 16 {
                return if (px + py) % 6 == 0 {
                    Color::rgb(0xB8, 0x9C, 0x70)
                } else {
                    Color::rgb(0xD8, 0xC2, 0x94)
                };
            }
        }

        // Scenic 4-biome island background
        sample_overworld_terrain(px, py)
    }

    // -----------------------------------------------------------------------
    // 3. LIVE KITCHEN SCREEN (Top 40px HUD + 20x10 2.5D Tile Kitchen)
    // -----------------------------------------------------------------------
    fn sample_kitchen(&self, px: i32, py: i32) -> Color {
        if py < HUD_H as i32 {
            return self.sample_kitchen_hud(px, py);
        }

        let level = self.current_level();
        let kx = px;
        let ky = py - HUD_H as i32;
        let tp = TilePixel {
            tx: (kx / TILE_PX as i32).clamp(0, GRID_W as i32 - 1),
            ty: (ky / TILE_PX as i32).clamp(0, GRID_H as i32 - 1),
            lx: kx % TILE_PX as i32,
            ly: ky % TILE_PX as i32,
        };
        let tick = self.tick_count();
        let kind = level.tile_at(tp.tx, tp.ty);
        let tile_elevated = !kind.is_walkable();
        let tile_front_y = tp.ty * TILE_PX as i32 + 12;

        // Collect & Y-sort only active chefs (descending py) for 2.5D overlap.
        let chefs = self.chefs();
        let mut order = [0usize; MAX_PLAYERS];
        let mut active_count = 0usize;
        for (i, chef) in chefs.iter().enumerate() {
            if chef.active {
                order[active_count] = i;
                active_count += 1;
            }
        }
        for a in 1..active_count {
            let key = order[a];
            let key_y = chefs[key].px_y();
            let mut b = a;
            while b > 0 && chefs[order[b - 1]].px_y() < key_y {
                order[b] = order[b - 1];
                b -= 1;
            }
            order[b] = key;
        }

        // 0. Rising comic swear symbols above cursing chefs (always topmost & legible)
        for &i in &order[..active_count] {
            if let Some(c) = sample_curse_fx(chefs[i], kx, ky, tick) {
                return c;
            }
        }

        // 1. Chefs (with 2.5D counter occlusion for feet/body while keeping held items clear)
        //    plus extinguisher foam spray.
        for &i in &order[..active_count] {
            let chef = chefs[i];
            if chef.spraying {
                let (dx, dy) = chef.facing.delta();
                let fx = chef.px_x() + dx * 12;
                let fy = chef.px_y() + dy * 12;
                if (kx - fx).abs() <= 7 && (ky - fy).abs() <= 7 {
                    let hash = (kx * 13 + ky * 7 + tick as i32 * 5) & 7;
                    if hash < 4 {
                        return Color::rgb(0xEA, 0xF8, 0xFF);
                    }
                }
            }

            let body_occluded = tile_elevated && (chef.px_y() + 6) < tile_front_y;
            if let Some(c) = sample_kitchen_chef(chef, i, kx, ky, tick, body_occluded) {
                return c;
            }
        }

        // 2. Station progress bar, flames, steam, chopping & washing VFX
        let prog = self.tile_progress(tp.tx as usize, tp.ty as usize);
        let item = self.tile_item(tp.tx as usize, tp.ty as usize);
        if prog >= PROGRESS_FIRE {
            if let Some(c) = sample_fire_fx(tp.lx, tp.ly, tick) {
                return c;
            }
        } else if prog > 0 {
            if let Some(c) = sample_station_progress(tp.lx, tp.ly, prog, tick) {
                return c;
            }
            if kind == TileKind::Stove {
                if let Some(c) = sample_stove_steam(tp.lx, tp.ly, tick, prog >= PROGRESS_WARN) {
                    return c;
                }
            }
        }

        // Active chopping / washing VFX when a chef is working on this tile
        for &i in &order[..active_count] {
            let chef = chefs[i];
            if chef.work_ticks > 0 && chef.interact_tile() == (tp.tx, tp.ty) {
                if kind == TileKind::CuttingBoard {
                    if let CarryItem::Raw(ing) = item {
                        if let Some(c) = sample_chop_vfx(tp.lx, tp.ly, tick, ing.color()) {
                            return c;
                        }
                    }
                } else if kind == TileKind::Sink && item == CarryItem::DirtyPlate {
                    if let Some(c) = sample_wash_vfx(tp.lx, tp.ly, tick) {
                        return c;
                    }
                }
            }
        }

        // 3. Pulsing interact-tile highlight frame on the targeted station
        if tile_elevated && kind != TileKind::Wall {
            for &i in &order[..active_count] {
                if chefs[i].interact_tile() == (tp.tx, tp.ty) {
                    if let Some(c) =
                        sample_interact_highlight(tp.lx, tp.ly, PLAYER_RING_COLORS[i], tick)
                    {
                        return c;
                    }
                }
            }
        }

        // 4. Loose item resting on the 3D top surface (`ly = 1..11`)
        if item != CarryItem::None {
            if let Some(c) = sample_item(item, tp.lx - 3, tp.ly - 1) {
                return c;
            }
        }

        // 5. 2.5D tile art with vertical front faces & automatic cast shadows on floors
        let stove = if kind != TileKind::Stove {
            StoveState::Idle
        } else if prog >= PROGRESS_WARN {
            StoveState::Hot
        } else if prog > 0 || item != CarryItem::None {
            StoveState::Active
        } else {
            StoveState::Idle
        };
        sample_kitchen_tile_25d(level, tp, tick, stove)
    }

    fn sample_kitchen_hud(&self, px: i32, py: i32) -> Color {
        if py == HUD_H as i32 - 1 {
            let (flash_t, pos) = self.feedback_flash();
            if flash_t > 0 {
                return if pos { TEXT_GREEN } else { TEXT_RED };
            }
            return BORDER_GOLD;
        }

        // Left 236px: up to 4 Order Tickets (each 56x34, x = 4 + i*58, y = 3..37)
        for i in 0..MAX_ORDERS {
            let ox = 4 + i as i32 * 58;
            let oy = 3;
            if px >= ox && px < ox + 56 && py >= oy && py < oy + 34 {
                if let Some(ticket) = self.orders()[i] {
                    return sample_order_ticket(ticket, px - ox, py - oy);
                }
                return Color::rgb(0x1C, 0x20, 0x2E);
            }
        }

        // Right 84px: Score, Combo, and Shift Clock
        if px >= 238 {
            if let Some(c) = sample_text("PTS", 242, 5, px, py, TEXT_MUTED) {
                return c;
            }
            if let Some(c) = sample_u16(self.score(), 266, 5, px, py, TEXT_GOLD) {
                return c;
            }
            if self.combo() > 1 {
                if let Some(c) = sample_text("X", 242, 16, px, py, TEXT_GREEN) {
                    return c;
                }
                if let Some(c) = sample_u16(self.combo() as u16, 249, 16, px, py, TEXT_GREEN) {
                    return c;
                }
            }
            // Shift timer MM:SS
            let secs = self.shift_seconds_left();
            let mins = secs / 60;
            let rem = secs % 60;
            let timer_col = if secs <= 25 && (self.tick_count() / 6) % 2 == 0 {
                TEXT_RED
            } else {
                TEXT_WHITE
            };
            if let Some(c) = sample_u16(mins, 266, 24, px, py, timer_col) {
                return c;
            }
            if let Some(c) = sample_text(":", 274, 24, px, py, timer_col) {
                return c;
            }
            if let Some(c) = sample_u16_two_digits(rem, 281, 24, px, py, timer_col) {
                return c;
            }
        }

        BG_PANEL
    }

    // -----------------------------------------------------------------------
    // 4. ROUND SUMMARY SCREEN
    // -----------------------------------------------------------------------
    fn sample_round_summary(&self, px: i32, py: i32) -> Color {
        // Centered modal card (x = 40..280, y = 20..180)
        if !(40..280).contains(&px) || !(20..180).contains(&py) {
            return BG_DARK;
        }
        let lx = px - 40;
        let ly = py - 20;
        if !(2..238).contains(&lx) || !(2..158).contains(&ly) {
            return BORDER_GOLD;
        }

        let def = self.current_level();
        let stars = self.last_earned_stars();

        if let Some(c) = sample_text("SHIFT COMPLETE!", 74, 10, lx, ly, TEXT_GOLD) {
            return c;
        }
        let name_x = (240 - (def.name.len() as i32 * 6)) / 2;
        if let Some(c) = sample_text(def.name, name_x, 22, lx, ly, TEXT_WHITE) {
            return c;
        }

        // 3 Large stars (y = 36..64)
        for s in 0..3 {
            let sx = 64 + s * 44;
            if let Some(c) = sample_large_star(lx - sx, ly - 38, (s as u8) < stars) {
                return c;
            }
        }

        // Stats
        if let Some(c) = sample_text("SCORE:", 44, 76, lx, ly, TEXT_MUTED) {
            return c;
        }
        if let Some(c) = sample_u16(self.score(), 144, 76, lx, ly, TEXT_GOLD) {
            return c;
        }
        if let Some(c) = sample_text("SERVED:", 44, 88, lx, ly, TEXT_MUTED) {
            return c;
        }
        if let Some(c) = sample_u16(self.orders_served() as u16, 144, 88, lx, ly, TEXT_GREEN) {
            return c;
        }
        if let Some(c) = sample_text("FAILED:", 44, 100, lx, ly, TEXT_MUTED) {
            return c;
        }
        if let Some(c) = sample_u16(self.orders_failed() as u16, 144, 100, lx, ly, TEXT_RED) {
            return c;
        }
        if let Some(c) = sample_text("TOTAL STARS:", 44, 112, lx, ly, TEXT_MUTED) {
            return c;
        }
        if let Some(c) = sample_u16(
            self.progress().total_stars() as u16,
            144,
            112,
            lx,
            ly,
            TEXT_GOLD,
        ) {
            return c;
        }

        // Buttons: WORLD MAP (left) vs RETRY (right)
        let retry = self.summary_retry_selected();
        if (24..114).contains(&lx) && (130..150).contains(&ly) {
            let bg = if !retry {
                Color::rgb(0x22, 0x9C, 0x4E)
            } else {
                Color::rgb(0x36, 0x42, 0x5C)
            };
            if let Some(c) = sample_text("WORLD MAP", 42, 137, lx, ly, TEXT_WHITE) {
                return c;
            }
            return bg;
        }
        if (126..216).contains(&lx) && (130..150).contains(&ly) {
            let bg = if retry {
                Color::rgb(0xD8, 0x6A, 0x22)
            } else {
                Color::rgb(0x36, 0x42, 0x5C)
            };
            if let Some(c) = sample_text("RETRY", 156, 137, lx, ly, TEXT_WHITE) {
                return c;
            }
            return bg;
        }

        BG_PANEL
    }
}

// ===========================================================================
// Helper Sprite & Tile Samplers
// ===========================================================================

fn sample_pause_modal(px: i32, py: i32) -> Option<Color> {
    if !(80..240).contains(&px) || !(72..128).contains(&py) {
        return None;
    }
    let lx = px - 80;
    let ly = py - 72;
    if !(2..158).contains(&lx) || !(2..54).contains(&ly) {
        return Some(BORDER_GOLD);
    }
    if let Some(c) = sample_text("PAUSED", 62, 14, lx, ly, TEXT_GOLD) {
        return Some(c);
    }
    if let Some(c) = sample_text("B1:RESUME  B2:MAP", 28, 32, lx, ly, TEXT_WHITE) {
        return Some(c);
    }
    Some(BG_PANEL)
}

fn sample_order_ticket(ticket: crate::model::OrderTicket, lx: i32, ly: i32) -> Color {
    if lx == 0 || lx == 55 || ly == 0 || ly == 33 {
        return BORDER_DIM;
    }
    // Colored top bar (y = 1..8)
    if ly < 8 {
        return ticket.dish.accent();
    }
    // Patience bar at bottom (y = 28..32)
    if ly >= 28 {
        let pct = ticket.patience_percent() as i32;
        let fill = (pct * 52) / 100;
        let bar_col = if pct > 50 {
            TEXT_GREEN
        } else if pct > 25 {
            TEXT_GOLD
        } else {
            TEXT_RED
        };
        return if lx - 2 < fill { bar_col } else { BG_DARK };
    }
    // Dish short label (y = 10..17)
    if let Some(c) = sample_text(ticket.dish.short_label(), 6, 10, lx, ly, BG_DARK) {
        return c;
    }
    // Miniature 9x9 outlined ingredient icons (y = 18..27)
    for (idx, &ing) in ticket.dish.ingredients().iter().enumerate() {
        let dx = 5 + idx as i32 * 11;
        if let Some(c) = sample_hud_ingredient(ing, lx - dx, ly - 18) {
            return c;
        }
    }
    Color::rgb(0xF4, 0xF0, 0xE2)
}

fn sample_chef_portrait(character: ChefCharacter, dx: i32, dy: i32, scale: i32) -> Option<Color> {
    let u = dx / scale;
    let v = dy / scale;
    if !(0..16).contains(&u) || !(0..16).contains(&v) {
        return None;
    }
    let pal = character.palette();
    // Tall fluffy chef toque (v = 1..5)
    if (1..=5).contains(&v) && (4..=11).contains(&u) {
        if v == 1 && (u == 4 || u == 11) {
            return None;
        }
        return Some(if v == 5 { pal.accent } else { pal.hat });
    }
    // Badger ears (v = 5..6)
    if (5..=6).contains(&v) && (u == 3 || u == 12) {
        return Some(BADGER_DARK);
    }
    // Badger face (v = 6..11, u = 3..12)
    if (6..=11).contains(&v) && (3..=12).contains(&u) {
        if v == 8 && (u == 5 || u == 10) {
            return Some(TEXT_GOLD); // bright eyes
        }
        if v == 10 && (u == 7 || u == 8) {
            return Some(BADGER_NOSE);
        }
        if (u == 5 || u == 6 || u == 9 || u == 10) && v <= 9 {
            return Some(BADGER_DARK);
        }
        return Some(BADGER_LIGHT);
    }
    // Apron shoulders (v = 12..15, u = 2..13)
    if (12..=15).contains(&v) && (2..=13).contains(&u) {
        if v == 12 && (6..=9).contains(&u) {
            return Some(pal.accent);
        }
        return Some(pal.apron);
    }
    None
}

fn sample_foodtruck(lx: i32, ly: i32, tick: u32) -> Option<Color> {
    if !(0..20).contains(&lx) || !(0..14).contains(&ly) {
        return None;
    }
    let bounce = ((tick / 4) & 1) as i32;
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

fn sample_overworld_terrain(px: i32, py: i32) -> Color {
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

fn sample_mini_star(dx: i32, dy: i32, lit: bool) -> Option<Color> {
    if !(0..7).contains(&dx) || !(0..7).contains(&dy) {
        return None;
    }
    let mask = [0b00100, 0b00100, 0b11111, 0b01110, 0b01010];
    if (1..=5).contains(&dy)
        && (1..=5).contains(&dx)
        && ((mask[(dy - 1) as usize] >> (5 - dx)) & 1) != 0
    {
        return Some(if lit { TEXT_GOLD } else { BORDER_DIM });
    }
    None
}

fn sample_large_star(dx: i32, dy: i32, lit: bool) -> Option<Color> {
    if !(0..24).contains(&dx) || !(0..24).contains(&dy) {
        return None;
    }
    let u = dx / 4;
    let v = dy / 4;
    let mask = [0b001100, 0b001100, 0b111111, 0b011110, 0b011110, 0b110011];
    if (0..6).contains(&u) && (0..6).contains(&v) && ((mask[v as usize] >> (5 - u)) & 1) != 0 {
        return Some(if lit {
            TEXT_GOLD
        } else {
            Color::rgb(0x38, 0x42, 0x58)
        });
    }
    None
}

fn sample_text(text: &str, x0: i32, y0: i32, px: i32, py: i32, color: Color) -> Option<Color> {
    let rel_x = px - x0;
    let rel_y = py - y0;
    if rel_x < 0 || !(0..7).contains(&rel_y) {
        return None;
    }
    let idx = (rel_x / 6) as usize;
    let gx = (rel_x % 6) as u32;
    if gx >= 5 {
        return None;
    }
    let ch = text.as_bytes().get(idx).copied()? as char;
    let glyph = PunctuationGlyphs::new(UppercaseAsciiGlyphs::new()).glyph(ch)?;
    if glyph.is_lit(gx, rel_y as u32) {
        Some(color)
    } else {
        None
    }
}

fn sample_u16(val: u16, x0: i32, y0: i32, px: i32, py: i32, color: Color) -> Option<Color> {
    let mut buf = [b'0'; 5];
    let mut n = val;
    let mut len = 0usize;
    if n == 0 {
        len = 1;
    } else {
        let mut tmp = [0u8; 5];
        while n > 0 && len < 5 {
            tmp[len] = b'0' + (n % 10) as u8;
            n /= 10;
            len += 1;
        }
        for i in 0..len {
            buf[i] = tmp[len - 1 - i];
        }
    }
    let s = core::str::from_utf8(&buf[..len]).ok()?;
    sample_text(s, x0, y0, px, py, color)
}

fn sample_u16_two_digits(
    val: u16,
    x0: i32,
    y0: i32,
    px: i32,
    py: i32,
    color: Color,
) -> Option<Color> {
    let v = val % 100;
    let buf = [b'0' + (v / 10) as u8, b'0' + (v % 10) as u8];
    let s = core::str::from_utf8(&buf).ok()?;
    sample_text(s, x0, y0, px, py, color)
}

fn dist_to_segment_sq(px: i32, py: i32, ax: i32, ay: i32, bx: i32, by: i32) -> i32 {
    let abx = bx - ax;
    let aby = by - ay;
    let apx = px - ax;
    let apy = py - ay;
    let ab_len2 = abx * abx + aby * aby;
    if ab_len2 == 0 {
        return apx * apx + apy * apy;
    }
    let t = ((apx * abx + apy * aby) * 256 / ab_len2).clamp(0, 256);
    let cx = ax + (abx * t) / 256;
    let cy = ay + (aby * t) / 256;
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy
}

const fn dim_color(c: Color) -> Color {
    Color::rgb(c.red() / 3, c.green() / 3, c.blue() / 3)
}
