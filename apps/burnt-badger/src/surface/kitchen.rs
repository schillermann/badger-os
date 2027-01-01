//! Live 2.5D kitchen view, top HUD strip, and dish order ticket cards
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_compositor::Color;

use crate::engine::{BurntBadgerSession, PROGRESS_FIRE, PROGRESS_WARN};
use crate::levels::{TileKind, GRID_H, GRID_W, HUD_H, TILE_PX};
use crate::model::{CarryItem, OrderTicket, MAX_ORDERS, MAX_PLAYERS};
use crate::sprites::{
    sample_chop_vfx, sample_curse_fx, sample_fire_fx, sample_hud_ingredient,
    sample_interact_highlight, sample_item, sample_kitchen_chef, sample_kitchen_tile_25d,
    sample_station_progress, sample_stove_steam, sample_wash_vfx, StoveState, TilePixel,
    PLAYER_RING_COLORS, TEXT_GOLD, TEXT_GREEN, TEXT_RED, TEXT_WHITE,
};

use super::{PixelNumber, PixelText, BG_DARK, BG_PANEL, BORDER_DIM, BORDER_GOLD, TEXT_MUTED};

/// Live kitchen screen combining the top 40px HUD strip with the 20×10 2.5D tile playfield.
#[derive(Clone, Copy)]
pub(super) struct KitchenView<'a> {
    session: &'a BurntBadgerSession,
}

impl<'a> KitchenView<'a> {
    pub(super) const fn new(session: &'a BurntBadgerSession) -> Self {
        Self { session }
    }

    pub(super) fn sample(&self, px: i32, py: i32) -> Color {
        if py < HUD_H as i32 {
            return KitchenHud::new(self.session).sample(px, py);
        }

        let level = self.session.current_level();
        let kx = px;
        let ky = py - HUD_H as i32;
        let tp = TilePixel {
            tx: (kx / TILE_PX as i32).clamp(0, GRID_W as i32 - 1),
            ty: (ky / TILE_PX as i32).clamp(0, GRID_H as i32 - 1),
            lx: kx % TILE_PX as i32,
            ly: ky % TILE_PX as i32,
        };
        let tick = self.session.tick_count();
        let kind = level.tile_at(tp.tx, tp.ty);
        let tile_elevated = !kind.is_walkable();
        let tile_front_y = tp.ty * TILE_PX as i32 + 12;

        // Collect & Y-sort only active chefs (descending py) for 2.5D overlap.
        let chefs = self.session.chefs();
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
        let prog = self.session.tile_progress(tp.tx as usize, tp.ty as usize);
        let item = self.session.tile_item(tp.tx as usize, tp.ty as usize);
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
}

/// Top 40px kitchen HUD strip containing order tickets, score, combo, and shift clock.
#[derive(Clone, Copy)]
struct KitchenHud<'a> {
    session: &'a BurntBadgerSession,
}

impl<'a> KitchenHud<'a> {
    const fn new(session: &'a BurntBadgerSession) -> Self {
        Self { session }
    }

    fn sample(&self, px: i32, py: i32) -> Color {
        if py == HUD_H as i32 - 1 {
            let (flash_t, pos) = self.session.feedback_flash();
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
                if let Some(ticket) = self.session.orders()[i] {
                    return OrderTicketView::new(ticket).sample(px - ox, py - oy);
                }
                return Color::rgb(0x1C, 0x20, 0x2E);
            }
        }

        // Right 84px: Score, Combo, and Shift Clock
        if px >= 238 {
            if let Some(c) = PixelText::new("PTS", 242, 5, TEXT_MUTED).sample(px, py) {
                return c;
            }
            if let Some(c) =
                PixelNumber::new(self.session.score(), 266, 5, TEXT_GOLD).sample(px, py)
            {
                return c;
            }
            if self.session.combo() > 1 {
                if let Some(c) = PixelText::new("X", 242, 16, TEXT_GREEN).sample(px, py) {
                    return c;
                }
                if let Some(c) = PixelNumber::new(self.session.combo() as u16, 249, 16, TEXT_GREEN)
                    .sample(px, py)
                {
                    return c;
                }
            }
            // Shift timer MM:SS
            let secs = self.session.shift_seconds_left();
            let mins = secs / 60;
            let rem = secs % 60;
            let timer_col = if secs <= 25 && (self.session.tick_count() / 6) % 2 == 0 {
                TEXT_RED
            } else {
                TEXT_WHITE
            };
            if let Some(c) = PixelNumber::new(mins, 266, 24, timer_col).sample(px, py) {
                return c;
            }
            if let Some(c) = PixelText::new(":", 274, 24, timer_col).sample(px, py) {
                return c;
            }
            if let Some(c) = PixelNumber::new(rem, 281, 24, timer_col).sample_two_digits(px, py) {
                return c;
            }
        }

        BG_PANEL
    }
}

/// 56×34 order ticket card with dish banner, ingredient icons, and patience gauge.
#[derive(Clone, Copy)]
struct OrderTicketView {
    ticket: OrderTicket,
}

impl OrderTicketView {
    const fn new(ticket: OrderTicket) -> Self {
        Self { ticket }
    }

    fn sample(self, lx: i32, ly: i32) -> Color {
        if lx == 0 || lx == 55 || ly == 0 || ly == 33 {
            return BORDER_DIM;
        }
        // Colored top bar (y = 1..8)
        if ly < 8 {
            return self.ticket.dish.accent();
        }
        // Patience bar at bottom (y = 28..32)
        if ly >= 28 {
            let pct = self.ticket.patience_percent() as i32;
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
        if let Some(c) =
            PixelText::new(self.ticket.dish.short_label(), 6, 10, BG_DARK).sample(lx, ly)
        {
            return c;
        }
        // Miniature 9x9 outlined ingredient icons (y = 18..27)
        for (idx, &ing) in self.ticket.dish.ingredients().iter().enumerate() {
            let dx = 5 + idx as i32 * 11;
            if let Some(c) = sample_hud_ingredient(ing, lx - dx, ly - 18) {
                return c;
            }
        }
        Color::rgb(0xF4, 0xF0, 0xE2)
    }
}
