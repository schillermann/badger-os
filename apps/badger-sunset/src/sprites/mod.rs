//! Projected Super-Scaler 3D billboards, roadside props, vehicles, and 3×5 bitmap HUD text
//! for **Badger Sunset** (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

mod props;
mod vehicles;

use badger_compositor::Color;

use crate::engine::{BadgerSunsetSession, MAX_PLAYERS};
use crate::math::Q8_ONE;
use crate::stage::{CarKind, PropKind, DRAW_DISTANCE_M, MAX_PROPS, MAX_TRAFFIC};
use crate::surface::{HALF_W, Z_PROJ_NUM};

use self::props::RoadsideProp;
pub(crate) use self::vehicles::PlayerRoadster;
use self::vehicles::{RivalRoadster, TrafficCarSprite};

/// Maximum combined projected billboards (props + traffic + rival players) evaluated on a single scanline.
const MAX_SCANLINE_OBJS: usize = MAX_PROPS + MAX_TRAFFIC + MAX_PLAYERS;

#[derive(Clone, Copy)]
enum BillboardKind {
    Prop(PropKind),
    Car(CarKind),
    RivalRoadster,
}

/// Depth-projected billboard touching the active scanline.
#[derive(Clone, Copy)]
pub(crate) struct ProjectedBillboard {
    kind: BillboardKind,
    sx: i32,
    sy: i32,
    scale_q8: i32,
    half_w_px: i32,
    variant: u8,
    rel_z_q8: i32,
}

impl ProjectedBillboard {
    const EMPTY: Self = Self {
        kind: BillboardKind::Prop(PropKind::Empty),
        sx: 0,
        sy: 0,
        scale_q8: 0,
        half_w_px: 0,
        variant: 0,
        rel_z_q8: 0,
    };

    fn sample(self, px: i32, py: i32, tick: u32) -> Option<Color> {
        if (px - self.sx).abs() > self.half_w_px {
            return None;
        }
        let dx = px - self.sx;
        let dy = py - self.sy;
        match self.kind {
            BillboardKind::Prop(pk) => {
                RoadsideProp::new(pk, self.scale_q8, self.half_w_px, self.variant, tick)
                    .sample(dx, dy)
            }
            BillboardKind::Car(ck) => {
                TrafficCarSprite::new(ck, self.scale_q8, self.half_w_px, self.variant)
                    .sample(dx, dy)
            }
            BillboardKind::RivalRoadster => {
                RivalRoadster::new(self.scale_q8, self.half_w_px, self.variant as usize)
                    .sample(dx, dy)
            }
        }
    }
}

/// Immutable projection parameters shared across billboards on a single scanline.
#[derive(Clone, Copy)]
struct ScanlineCamera {
    player_slot: usize,
    player_z: i32,
    player_x: i32,
    py: i32,
    horizon_y: i32,
    cur_curve: i32,
}

/// Depth-sorted stack-allocated list of projected billboards intersecting a single scanline.
pub(crate) struct ScanlineBillboards {
    items: [ProjectedBillboard; MAX_SCANLINE_OBJS],
    count: usize,
}

impl ScanlineBillboards {
    /// Projects all roadside props, NPC traffic, and rival human convertibles touching `py`
    /// and sorts them back-to-front by distance.
    pub(crate) fn project(
        session: &BadgerSunsetSession,
        player_slot: usize,
        py: i32,
        horizon_y: i32,
        cur_curve: i32,
    ) -> Self {
        let mut board = Self {
            items: [ProjectedBillboard::EMPTY; MAX_SCANLINE_OBJS],
            count: 0,
        };
        let driver = session.driver(player_slot);
        let cam = ScanlineCamera {
            player_slot,
            player_z: driver.z_q8(),
            player_x: driver.x_q8(),
            py,
            horizon_y,
            cur_curve,
        };

        board.push_props(session, cam);
        board.push_traffic(session, cam);
        board.push_rivals(session, cam);
        board.sort_back_to_front();
        board
    }

    /// Composites every active billboard back-to-front onto `color` at virtual pixel `(px, py)`.
    pub(crate) fn composite_at(&self, px: i32, py: i32, tick: u32, mut color: Color) -> Color {
        for item in self.items.iter().take(self.count) {
            if let Some(c) = item.sample(px, py, tick) {
                color = c;
            }
        }
        color
    }

    fn push(&mut self, item: ProjectedBillboard) {
        if self.count < MAX_SCANLINE_OBJS {
            self.items[self.count] = item;
            self.count += 1;
        }
    }

    fn push_props(&mut self, session: &BadgerSunsetSession, cam: ScanlineCamera) {
        for prop in session.props() {
            if !prop.is_active() {
                continue;
            }
            let rel_z = prop.z_q8 - cam.player_z;
            if !(3 * Q8_ONE..=DRAW_DISTANCE_M * Q8_ONE).contains(&rel_z) {
                continue;
            }
            let dy = Z_PROJ_NUM / rel_z;
            if dy < 2 {
                continue;
            }
            let sy = cam.horizon_y + dy;
            let scale_q8 = ((dy * Q8_ONE) / 46).clamp(16, 900);
            let h_px = RoadsideProp::height_px(prop.kind, scale_q8);
            if cam.py < sy - h_px - 2 || cam.py > sy + 4 {
                continue;
            }
            let z_m = rel_z >> 8;
            let curve_shift = (cam.cur_curve * z_m * z_m) >> 13;
            let sx = HALF_W + (((i32::from(prop.x_q8) - cam.player_x) * dy) / 256) + curve_shift;
            let half_w_px = RoadsideProp::half_width_px(prop.kind, scale_q8, dy);
            self.push(ProjectedBillboard {
                kind: BillboardKind::Prop(prop.kind),
                sx,
                sy,
                scale_q8,
                half_w_px,
                variant: prop.variant,
                rel_z_q8: rel_z,
            });
        }
    }

    fn push_traffic(&mut self, session: &BadgerSunsetSession, cam: ScanlineCamera) {
        for car in session.traffic() {
            if !car.is_active() {
                continue;
            }
            let rel_z = car.z_q8 - cam.player_z;
            if !(3 * Q8_ONE..=DRAW_DISTANCE_M * Q8_ONE).contains(&rel_z) {
                continue;
            }
            let dy = Z_PROJ_NUM / rel_z;
            if dy < 2 {
                continue;
            }
            let sy = cam.horizon_y + dy;
            let scale_q8 = ((dy * Q8_ONE) / 46).clamp(18, 860);
            let h_px = TrafficCarSprite::height_px(car.kind, scale_q8);
            if cam.py < sy - h_px - 2 || cam.py > sy + 3 {
                continue;
            }
            let z_m = rel_z >> 8;
            let curve_shift = (cam.cur_curve * z_m * z_m) >> 13;
            let sx = HALF_W + (((i32::from(car.x_q8) - cam.player_x) * dy) / 256) + curve_shift;
            let half_w_px = TrafficCarSprite::half_width_px(car.kind, scale_q8);
            self.push(ProjectedBillboard {
                kind: BillboardKind::Car(car.kind),
                sx,
                sy,
                scale_q8,
                half_w_px,
                variant: car.color_idx,
                rel_z_q8: rel_z,
            });
        }
    }

    fn push_rivals(&mut self, session: &BadgerSunsetSession, cam: ScanlineCamera) {
        let active_count = usize::from(session.human_player_count().clamp(1, MAX_PLAYERS as u8));
        for rival_slot in 0..active_count {
            if rival_slot == cam.player_slot {
                continue;
            }
            let rival = session.driver(rival_slot);
            let rel_z = rival.z_q8() - cam.player_z;
            if !(3 * Q8_ONE..=DRAW_DISTANCE_M * Q8_ONE).contains(&rel_z) {
                continue;
            }
            let dy = Z_PROJ_NUM / rel_z;
            if dy < 2 {
                continue;
            }
            let sy = cam.horizon_y + dy;
            let scale_q8 = ((dy * Q8_ONE) / 46).clamp(18, 860);
            let h_px = RivalRoadster::height_px(scale_q8);
            if cam.py < sy - h_px - 2 || cam.py > sy + 3 {
                continue;
            }
            let z_m = rel_z >> 8;
            let curve_shift = (cam.cur_curve * z_m * z_m) >> 13;
            let sx = HALF_W + (((rival.x_q8() - cam.player_x) * dy) / 256) + curve_shift;
            let half_w_px = RivalRoadster::half_width_px(scale_q8);
            self.push(ProjectedBillboard {
                kind: BillboardKind::RivalRoadster,
                sx,
                sy,
                scale_q8,
                half_w_px,
                variant: rival_slot as u8,
                rel_z_q8: rel_z,
            });
        }
    }

    fn sort_back_to_front(&mut self) {
        for i in 1..self.count {
            let key = self.items[i];
            let mut j = i;
            while j > 0 && self.items[j - 1].rel_z_q8 < key.rel_z_q8 {
                self.items[j] = self.items[j - 1];
                j -= 1;
            }
            self.items[j] = key;
        }
    }
}

/// Compact 3×5 bitmap string (`4 px` horizontal stride per glyph) for splitscreen badges.
#[derive(Clone, Copy)]
pub(crate) struct MiniText<'a> {
    text: &'a [u8],
}

impl<'a> MiniText<'a> {
    /// Code-free primary constructor wrapping an ASCII byte slice.
    pub(crate) const fn new(text: &'a [u8]) -> Self {
        Self { text }
    }

    /// Samples the glyph bitmap at relative coordinates `(rx, ry)`.
    pub(crate) fn sample(&self, rx: u32, ry: u32) -> Option<bool> {
        if ry >= 5 {
            return None;
        }
        let char_idx = (rx / 4) as usize;
        let cx = rx % 4;
        if char_idx >= self.text.len() || cx >= 3 {
            return Some(false);
        }
        let rows = Self::glyph_3x5(self.text[char_idx]);
        let bit = (rows[ry as usize] >> (2 - cx)) & 1;
        Some(bit != 0)
    }

    const fn glyph_3x5(ch: u8) -> [u8; 5] {
        match ch {
            b'0' => [0b111, 0b101, 0b101, 0b101, 0b111],
            b'1' => [0b010, 0b110, 0b010, 0b010, 0b111],
            b'2' => [0b111, 0b001, 0b111, 0b100, 0b111],
            b'3' => [0b111, 0b001, 0b111, 0b001, 0b111],
            b'4' => [0b101, 0b101, 0b111, 0b001, 0b001],
            b'5' => [0b111, 0b100, 0b111, 0b001, 0b111],
            b'6' => [0b111, 0b100, 0b111, 0b101, 0b111],
            b'7' => [0b111, 0b001, 0b010, 0b010, 0b010],
            b'8' => [0b111, 0b101, 0b111, 0b101, 0b111],
            b'9' => [0b111, 0b101, 0b111, 0b001, 0b111],
            b'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
            b'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
            b'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
            b'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
            b'L' => [0b100, 0b100, 0b100, 0b100, 0b111],
            b'N' => [0b111, 0b101, 0b101, 0b101, 0b101],
            b'O' => [0b111, 0b101, 0b101, 0b101, 0b111],
            b'P' => [0b111, 0b101, 0b111, 0b100, 0b100],
            b'R' => [0b111, 0b101, 0b110, 0b101, 0b101],
            b'S' => [0b111, 0b100, 0b111, 0b001, 0b111],
            b'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
            b'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
            _ => [0, 0, 0, 0, 0],
        }
    }
}
