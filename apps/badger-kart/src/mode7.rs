//! Pure `#![no_std]`, zero-heap SNES Mode-7 scanline renderer with parallax horizon, perspective
//! 2D floor projection, depth-sorted billboard sprites, minimap, and 1P/2P/4P splitscreen.

use badger_compositor::Color;

use crate::entity::{
    racer_kart_colors, racer_outfit, Hazard, HazardKind, ItemKind, Kart, MAX_HAZARDS, MAX_PLAYERS,
    TOTAL_LAPS,
};
use crate::math::{angle_diff_i8, cos_q10_fine, sin_q10_fine, POS_SHIFT, TRIG_SHIFT};
use crate::track::{
    TileKind, TrackMap, TrackTheme, MAX_ITEM_BOXES, SURFACE_HEIGHT, SURFACE_WIDTH, WORLD_TEXELS,
};

/// Stable capability-gated [`badger_compositor::UiNode::MediaSurface`] ID (`"BKRT"`).
pub const BADGER_KART_SURFACE_ID: u32 = 0x424B_5254;

const DIVIDER_COLOR: Color = Color::rgb(18, 22, 36);
const MAX_VISIBLE_SPRITES: usize = 36;
/// Distance in world texels between the trailing Mode-7 camera and the player's kart.
///
/// Chosen so the player's world position projects to `bottom_y ≈ vp.h - 10 * scale` on the
/// Mode-7 perspective floor across 1P (`320×180`), 2P (`320×89`), and 4P (`159×89`) viewports.
const CAMERA_TRAIL_TEXELS: i32 = 26;
const CAMERA_HEIGHT_TEXELS: i32 = 24;
/// World-space kart billboard dimensions in texels (projects to 48×40 in 1P at `CAMERA_TRAIL_TEXELS`).
const KART_BASE_W: i32 = 12;
const KART_BASE_H: i32 = 10;
/// Distance in world texels behind a kart where its held item trails.
const HELD_ITEM_TRAIL_TEXELS: i32 = 4;
/// World-space billboard size in texels for a kart's trailing held item.
const HELD_ITEM_BASE_SIZE: i32 = 5;

/// Immutable snapshot of race state needed to render a scanline or pixel.
#[derive(Clone, Copy)]
pub struct RaceScene<'a> {
    track: &'a TrackMap,
    karts: &'a [Kart; MAX_PLAYERS],
    ranks: [u8; MAX_PLAYERS],
    hazards: &'a [Option<Hazard>; MAX_HAZARDS],
    item_box_cooldowns: &'a [u16; MAX_ITEM_BOXES],
    tick: u32,
    countdown_stage: u8,
    human_count: u8,
    lightning_flash: u8,
}

impl<'a> RaceScene<'a> {
    /// Code-free primary constructor.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        track: &'a TrackMap,
        karts: &'a [Kart; MAX_PLAYERS],
        ranks: [u8; MAX_PLAYERS],
        hazards: &'a [Option<Hazard>; MAX_HAZARDS],
        item_box_cooldowns: &'a [u16; MAX_ITEM_BOXES],
        tick: u32,
        countdown_stage: u8,
        human_count: u8,
    ) -> Self {
        Self {
            track,
            karts,
            ranks,
            hazards,
            item_box_cooldowns,
            tick,
            countdown_stage,
            human_count,
            lightning_flash: 0,
        }
    }

    #[must_use]
    pub const fn with_lightning_flash(mut self, ticks: u8) -> Self {
        self.lightning_flash = ticks;
        self
    }
}

#[derive(Clone, Copy)]
struct Viewport {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    kart_slot: usize,
}

/// Shared track silhouette minimap rendered once per scanline across 1P, 2P, and 3–4P layouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TrackMinimap {
    x0: u32,
    y0: u32,
    size: u32,
}

impl TrackMinimap {
    const OUTLINE_COLOR: Color = Color::rgb(16, 20, 32);
    const ROAD_COLOR: Color = Color::rgb(196, 204, 218);
    const START_COLOR: Color = Color::rgb(255, 255, 255);

    #[must_use]
    const fn for_human_count(human_count: u8) -> Self {
        match human_count {
            0 | 1 => {
                let size = 44;
                Self {
                    x0: SURFACE_WIDTH - size - 6,
                    y0: SURFACE_HEIGHT - size - 6,
                    size,
                }
            }
            2 => {
                let size = 44;
                Self {
                    x0: SURFACE_WIDTH - size - 6,
                    y0: (SURFACE_HEIGHT - size) / 2,
                    size,
                }
            }
            _ => {
                let size = 36;
                Self {
                    x0: (SURFACE_WIDTH - size) / 2,
                    y0: (SURFACE_HEIGHT - size) / 2,
                    size,
                }
            }
        }
    }

    fn draw_row(
        self,
        track: &TrackMap,
        karts: &[Kart; MAX_PLAYERS],
        x_start: u32,
        y: u32,
        dst: &mut [Color],
    ) {
        if y < self.y0 || y >= self.y0 + self.size {
            return;
        }
        let x_end = x_start.saturating_add(dst.len() as u32);
        let seg_s = x_start.max(self.x0);
        let seg_e = x_end.min(self.x0 + self.size);
        if seg_s >= seg_e {
            return;
        }

        let ly = (y - self.y0) as i32;
        let size = self.size as i32;
        let dots = core::array::from_fn(|i| MinimapDot::from_kart(i, &karts[i], size));

        for px in seg_s..seg_e {
            let lx = (px - self.x0) as i32;
            let slot = (px - x_start) as usize;
            if let Some(color) = self.pixel_color(track, &dots, lx, ly) {
                dst[slot] = color;
            }
        }
    }

    fn pixel_color(
        self,
        track: &TrackMap,
        dots: &[MinimapDot; MAX_PLAYERS],
        lx: i32,
        ly: i32,
    ) -> Option<Color> {
        let mut color = self.silhouette_color(track, lx, ly);
        for dot in dots.iter().filter(|d| !d.human) {
            if dot.covers_core(lx, ly) {
                color = Some(dot.color);
            }
        }
        for dot in dots.iter().filter(|d| d.human) {
            if dot.covers_outline(lx, ly) {
                color = Some(Self::OUTLINE_COLOR);
            }
        }
        for dot in dots.iter().rev().filter(|d| d.human) {
            if dot.covers_core(lx, ly) {
                color = Some(dot.color);
            }
        }
        color
    }

    fn silhouette_color(self, track: &TrackMap, lx: i32, ly: i32) -> Option<Color> {
        let tile = self.tile_at(track, lx, ly);
        if tile == TileKind::StartLine {
            Some(Self::START_COLOR)
        } else if tile.is_road() {
            Some(Self::ROAD_COLOR)
        } else if self.tile_at(track, lx - 1, ly).is_road()
            || self.tile_at(track, lx + 1, ly).is_road()
            || self.tile_at(track, lx, ly - 1).is_road()
            || self.tile_at(track, lx, ly + 1).is_road()
        {
            Some(Self::OUTLINE_COLOR)
        } else {
            None
        }
    }

    fn tile_at(self, track: &TrackMap, lx: i32, ly: i32) -> TileKind {
        let size = self.size as i32;
        if lx < 0 || ly < 0 || lx >= size || ly >= size {
            return TileKind::Offroad;
        }
        let wx = ((lx * 2 + 1) * WORLD_TEXELS) / (size * 2);
        let wy = ((ly * 2 + 1) * WORLD_TEXELS) / (size * 2);
        track.tile_at_texel(wx, wy)
    }
}

#[derive(Clone, Copy)]
struct MinimapDot {
    x: i32,
    y: i32,
    color: Color,
    human: bool,
}

impl MinimapDot {
    fn from_kart(slot: usize, kart: &Kart, map_size: i32) -> Self {
        Self {
            x: (kart.x_texel().clamp(0, WORLD_TEXELS - 1) * map_size) / WORLD_TEXELS,
            y: (kart.y_texel().clamp(0, WORLD_TEXELS - 1) * map_size) / WORLD_TEXELS,
            color: racer_outfit(slot).accent(),
            human: kart.controller().is_human(),
        }
    }

    const fn covers_outline(self, lx: i32, ly: i32) -> bool {
        let adx = (lx - self.x).abs();
        let ady = (ly - self.y).abs();
        self.human && adx <= 2 && ady <= 2 && (adx + ady) <= 3
    }

    const fn covers_core(self, lx: i32, ly: i32) -> bool {
        if self.human {
            (lx - self.x).abs() <= 1 && (ly - self.y).abs() <= 1
        } else {
            let dx = lx - self.x;
            let dy = ly - self.y;
            dx >= 0 && dx <= 1 && dy >= 0 && dy <= 1
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KartView {
    Rear,
    SideLeft,
    SideRight,
    Front,
}

impl KartView {
    /// Selects a perspective kart silhouette from signed angle difference `other - camera` (`-128..=127`).
    #[must_use]
    const fn from_relative_angle(rel: i32) -> Self {
        let abs = rel.abs();
        if abs <= 36 {
            Self::Rear
        } else if abs <= 96 {
            if rel > 0 {
                Self::SideRight
            } else {
                Self::SideLeft
            }
        } else {
            Self::Front
        }
    }
}

#[derive(Clone, Copy)]
enum SpriteKind {
    Kart(KartSprite),
    HeldItem(ItemKind),
    ItemBox,
    Banana,
    BadgerShell,
    RedShell,
    Prop(u8),
}

#[derive(Clone, Copy)]
struct ProjectedSprite {
    sx: i32,
    ground_y: i32,
    bottom_y: i32,
    half_w: i32,
    height: i32,
    depth: i32,
    kind: SpriteKind,
}

/// Immutable Mode-7 trailing camera serving as the single projection source of truth for
/// floor scanlines, the player's own kart, and all world billboard sprites.
#[derive(Clone, Copy)]
struct Mode7Camera {
    vp: Viewport,
    x_tex: i32,
    y_tex: i32,
    cos_a: i32,
    sin_a: i32,
    angle_u8: u8,
    horizon_y: u32,
    focal: i32,
}

impl Mode7Camera {
    fn trailing(vp: Viewport, kart: &Kart) -> Self {
        let horizon_y = (vp.h * 36) / 100;
        let focal = (vp.h as i32 * 58) / 100;
        let cam_angle_q8 = kart.angle_q8();
        let cos_a = cos_q10_fine(cam_angle_q8);
        let sin_a = sin_q10_fine(cam_angle_q8);
        let x_tex = kart.x_texel() - ((cos_a * CAMERA_TRAIL_TEXELS) >> TRIG_SHIFT);
        let y_tex = kart.y_texel() - ((sin_a * CAMERA_TRAIL_TEXELS) >> TRIG_SHIFT);
        Self {
            vp,
            x_tex,
            y_tex,
            cos_a,
            sin_a,
            angle_u8: kart.angle_u8(),
            horizon_y,
            focal,
        }
    }

    fn render_background_row(
        &self,
        track: &TrackMap,
        theme: &TrackTheme,
        local_x0: u32,
        local_y: u32,
        dst: &mut [Color],
    ) {
        if local_y < self.horizon_y {
            render_sky_row(
                self.vp.w,
                self.horizon_y,
                local_x0,
                local_y,
                self.angle_u8,
                theme,
                dst,
            );
            return;
        }
        let dy = (local_y - self.horizon_y) as i32 + 2;
        let dist = ((CAMERA_HEIGHT_TEXELS * self.focal) / dy).max(4);
        let half_span = (dist * (self.vp.w as i32) * 58) / ((self.vp.h as i32) * 100).max(1);

        let cx_q12 = (self.x_tex << 12) + ((self.cos_a * dist) << 2);
        let cy_q12 = (self.y_tex << 12) + ((self.sin_a * dist) << 2);
        let rx_q12 = (-self.sin_a * half_span) << 2;
        let ry_q12 = (self.cos_a * half_span) << 2;

        let span_w = (self.vp.w as i32).max(1);
        let du = (rx_q12 * 2) / span_w;
        let dv = (ry_q12 * 2) / span_w;
        let mut u = (cx_q12 - rx_q12) + du * (local_x0 as i32);
        let mut v = (cy_q12 - ry_q12) + dv * (local_x0 as i32);

        let haze = dy <= 5;
        for slot in dst.iter_mut() {
            let c = track.sample_texel(u >> 12, v >> 12, theme);
            *slot = if haze {
                blend_color(c, theme.sky_horizon, 96)
            } else {
                c
            };
            u += du;
            v += dv;
        }
    }

    fn project(
        &self,
        wx: i32,
        wy: i32,
        base_w: i32,
        base_h: i32,
        lift_z: u8,
        kind: SpriteKind,
    ) -> Option<ProjectedSprite> {
        let dx = wx - self.x_tex;
        let dy = wy - self.y_tex;
        let forward = (dx * self.cos_a + dy * self.sin_a) >> TRIG_SHIFT;
        let lateral = (-dx * self.sin_a + dy * self.cos_a) >> TRIG_SHIFT;
        self.project_camera_space(forward, lateral, base_w, base_h, lift_z, kind)
    }

    fn project_camera_space(
        &self,
        forward: i32,
        lateral: i32,
        base_w: i32,
        base_h: i32,
        lift_z: u8,
        kind: SpriteKind,
    ) -> Option<ProjectedSprite> {
        if !(10..=420).contains(&forward) {
            return None;
        }
        let half_span =
            ((forward * (self.vp.w as i32) * 58) / ((self.vp.h as i32) * 100).max(1)).max(1);
        let sx = (self.vp.w as i32 / 2) + (lateral * (self.vp.w as i32 / 2)) / half_span;
        let height = ((base_h * self.focal) / forward).clamp(3, (self.vp.h as i32) / 2);
        let half_w = ((base_w * self.focal) / (forward * 2)).clamp(2, (self.vp.w as i32) / 3);
        if sx + half_w < 0 || sx - half_w >= self.vp.w as i32 {
            return None;
        }
        let ground_dy = (CAMERA_HEIGHT_TEXELS * self.focal) / forward;
        let ground_y = (self.horizon_y as i32) + ground_dy - 1;
        let lift = (i32::from(lift_z) * height) / 18;
        let bottom_y = ground_y - lift;
        Some(ProjectedSprite {
            sx,
            ground_y,
            bottom_y,
            half_w,
            height,
            depth: forward,
            kind,
        })
    }
}

impl<'a> RaceScene<'a> {
    /// Renders one horizontal scanline span starting at `(x_start, y)` into `out`.
    ///
    /// Performs Mode-7 perspective setup **once per viewport per scanline**, keeping the inner
    /// pixel loop to pure fixed-point additions (`u += du; v += dv`).
    pub fn sample_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        if y >= SURFACE_HEIGHT || out.is_empty() {
            out.fill(DIVIDER_COLOR);
            return;
        }
        out.fill(DIVIDER_COLOR);

        let (viewports, vp_count) = self.viewports();
        let theme = self.track.theme();

        for vp in &viewports[..vp_count] {
            if y < vp.y || y >= vp.y + vp.h {
                continue;
            }
            let row_end = x_start.saturating_add(out.len() as u32);
            let seg_start = x_start.max(vp.x);
            let seg_end = row_end.min(vp.x + vp.w);
            if seg_start >= seg_end {
                continue;
            }
            let out_offset = (seg_start - x_start) as usize;
            let seg_len = (seg_end - seg_start) as usize;
            let local_x0 = seg_start - vp.x;
            let local_y = y - vp.y;
            self.render_viewport_row(
                *vp,
                &theme,
                local_x0,
                local_y,
                &mut out[out_offset..out_offset + seg_len],
            );
        }

        // Global shared track minimap overlay (1P bottom-right, 2P right-middle, 3–4P centered).
        TrackMinimap::for_human_count(self.human_count).draw_row(
            self.track, self.karts, x_start, y, out,
        );
    }

    /// Samples a single pixel at `(x, y)` (delegates to a 1-pixel scanline call).
    #[must_use]
    pub fn sample_pixel(&self, x: u32, y: u32) -> Color {
        let mut px = [DIVIDER_COLOR; 1];
        self.sample_row(x, y, &mut px);
        px[0]
    }

    fn viewports(&self) -> ([Viewport; 4], usize) {
        let dummy = Viewport {
            x: 0,
            y: 0,
            w: SURFACE_WIDTH,
            h: SURFACE_HEIGHT,
            kart_slot: 0,
        };
        let mut list = [dummy; 4];
        match self.human_count {
            0 | 1 => {
                list[0] = Viewport {
                    x: 0,
                    y: 0,
                    w: SURFACE_WIDTH,
                    h: SURFACE_HEIGHT,
                    kart_slot: 0,
                };
                (list, 1)
            }
            2 => {
                let half_h = (SURFACE_HEIGHT - 2) / 2;
                list[0] = Viewport {
                    x: 0,
                    y: 0,
                    w: SURFACE_WIDTH,
                    h: half_h,
                    kart_slot: 0,
                };
                list[1] = Viewport {
                    x: 0,
                    y: half_h + 2,
                    w: SURFACE_WIDTH,
                    h: SURFACE_HEIGHT - (half_h + 2),
                    kart_slot: 1,
                };
                (list, 2)
            }
            _ => {
                let half_w = (SURFACE_WIDTH - 2) / 2;
                let half_h = (SURFACE_HEIGHT - 2) / 2;
                let right_w = SURFACE_WIDTH - (half_w + 2);
                let bottom_h = SURFACE_HEIGHT - (half_h + 2);
                list[0] = Viewport {
                    x: 0,
                    y: 0,
                    w: half_w,
                    h: half_h,
                    kart_slot: 0,
                };
                list[1] = Viewport {
                    x: half_w + 2,
                    y: 0,
                    w: right_w,
                    h: half_h,
                    kart_slot: 1,
                };
                list[2] = Viewport {
                    x: 0,
                    y: half_h + 2,
                    w: half_w,
                    h: bottom_h,
                    kart_slot: 2,
                };
                list[3] = Viewport {
                    x: half_w + 2,
                    y: half_h + 2,
                    w: right_w,
                    h: bottom_h,
                    kart_slot: 3,
                };
                (list, 4)
            }
        }
    }

    fn render_viewport_row(
        &self,
        vp: Viewport,
        theme: &TrackTheme,
        local_x0: u32,
        local_y: u32,
        dst: &mut [Color],
    ) {
        let kart = &self.karts[vp.kart_slot];
        let cam = Mode7Camera::trailing(vp, kart);

        // 1. Sky + parallax horizon OR Mode-7 perspective ground scanline.
        cam.render_background_row(self.track, theme, local_x0, local_y, dst);

        // Brief electric flash when Lightning strikes.
        if self.lightning_flash > 0 && (self.lightning_flash & 1) == 1 {
            let flash = Color::rgb(236, 244, 255);
            for px in dst.iter_mut() {
                *px = blend_color(*px, flash, 128);
            }
        }

        // 2. Depth-sorted billboard sprites (ALL karts including player, item boxes, hazards, props).
        let (sprites, sprite_count) = self.collect_projected_sprites(cam);
        draw_billboard_sprites_row(
            &sprites[..sprite_count],
            local_x0,
            local_y,
            theme,
            self.tick,
            dst,
        );

        // 3. Crisp per-viewport micro-HUD (rank, lap, start traffic light, wrong-way marshal).
        self.draw_viewport_hud_row(vp, kart, local_x0, local_y, dst);
    }

    fn collect_projected_sprites(
        &self,
        cam: Mode7Camera,
    ) -> ([ProjectedSprite; MAX_VISIBLE_SPRITES], usize) {
        let placeholder = ProjectedSprite {
            sx: 0,
            ground_y: 0,
            bottom_y: 0,
            half_w: 0,
            height: 0,
            depth: 0,
            kind: SpriteKind::ItemBox,
        };
        let mut list = [placeholder; MAX_VISIBLE_SPRITES];
        let mut count = 0usize;

        let mut push = |spr: Option<ProjectedSprite>| {
            if let Some(s) = spr {
                if count < MAX_VISIBLE_SPRITES {
                    list[count] = s;
                    count += 1;
                }
            }
        };

        // All karts (including the viewport's own player kart) and their trailing held items
        // projected through the same camera.
        let bob = ((self.tick / 6) & 1) as u8;
        for (slot, k) in self.karts.iter().enumerate() {
            let is_player = slot == cam.vp.kart_slot;
            let sprite = KartSprite::for_camera(k, is_player, cam.angle_u8, self.tick);
            let (base_w, base_h) = if k.is_shrunk() {
                ((KART_BASE_W * 2) / 3, (KART_BASE_H * 2) / 3)
            } else {
                (KART_BASE_W, KART_BASE_H)
            };
            let mut player_sx = None;
            if let Some(mut spr) = cam.project(
                k.x_texel(),
                k.y_texel(),
                base_w,
                base_h,
                k.hop_z(),
                SpriteKind::Kart(sprite),
            ) {
                if is_player && k.drifting() != 0 {
                    spr.sx += i32::from(k.drifting()) * (spr.half_w / 4).max(2);
                }
                if is_player {
                    player_sx = Some(spr.sx);
                }
                push(Some(spr));
            }

            let held = k.held_item();
            if held != ItemKind::None {
                let lift_z = 3 + bob + (k.hop_z() / 2);
                let item_size = if k.is_shrunk() {
                    (HELD_ITEM_BASE_SIZE * 2) / 3
                } else {
                    HELD_ITEM_BASE_SIZE
                };
                let item_spr = if is_player {
                    cam.project_camera_space(
                        CAMERA_TRAIL_TEXELS - HELD_ITEM_TRAIL_TEXELS,
                        0,
                        item_size,
                        item_size,
                        lift_z,
                        SpriteKind::HeldItem(held),
                    )
                    .map(|mut s| {
                        if let Some(px) = player_sx {
                            s.sx = px;
                        }
                        s
                    })
                } else {
                    let k_cos = cos_q10_fine(k.angle_q8());
                    let k_sin = sin_q10_fine(k.angle_q8());
                    let item_x = (k.x_q8()
                        - ((k_cos * HELD_ITEM_TRAIL_TEXELS) >> (TRIG_SHIFT - POS_SHIFT))
                        + 128)
                        >> POS_SHIFT;
                    let item_y = (k.y_q8()
                        - ((k_sin * HELD_ITEM_TRAIL_TEXELS) >> (TRIG_SHIFT - POS_SHIFT))
                        + 128)
                        >> POS_SHIFT;
                    cam.project(
                        item_x,
                        item_y,
                        item_size,
                        item_size,
                        lift_z,
                        SpriteKind::HeldItem(held),
                    )
                };
                push(item_spr);
            }
        }

        // Active item boxes.
        for (idx, spawn) in self.track.item_boxes().iter().enumerate() {
            if self.item_box_cooldowns[idx] == 0 {
                push(cam.project(spawn.x, spawn.y, 10, 10, 0, SpriteKind::ItemBox));
            }
        }

        // Active hazards (bananas & shells).
        for hazard in self.hazards.iter().flatten() {
            let kind = match hazard.kind() {
                HazardKind::Banana => SpriteKind::Banana,
                HazardKind::BadgerShell => SpriteKind::BadgerShell,
                HazardKind::RedShell => SpriteKind::RedShell,
            };
            push(cam.project(hazard.x_texel(), hazard.y_texel(), 8, 8, 0, kind));
        }

        // Trackside scenery props.
        for prop in self.track.props() {
            push(cam.project(prop.x, prop.y, 20, 26, 0, SpriteKind::Prop(prop.variant)));
        }

        // Insertion sort back-to-front (largest depth drawn first).
        for i in 1..count {
            let cur = list[i];
            let mut j = i;
            while j > 0 && list[j - 1].depth < cur.depth {
                list[j] = list[j - 1];
                j -= 1;
            }
            list[j] = cur;
        }

        (list, count)
    }

    fn draw_viewport_hud_row(
        &self,
        vp: Viewport,
        kart: &Kart,
        local_x0: u32,
        local_y: u32,
        dst: &mut [Color],
    ) {
        // Rank & lap pill: e.g. "1 L1/3". Right-column viewports in 2×2 splitscreen (vp.x > 0)
        // dock the pill top-right so the centered minimap never overlaps P4's HUD.
        let rank = self.ranks[usize::from(kart.slot())];
        let rank_color = match rank {
            1 => Color::rgb(255, 214, 48),
            2 => Color::rgb(210, 220, 236),
            3 => Color::rgb(228, 136, 62),
            _ => Color::rgb(178, 146, 212),
        };
        let pill_w = 48u32;
        let pill_x = if vp.x > 0 {
            vp.w.saturating_sub(pill_w + 4)
        } else {
            4
        };
        if (4..14).contains(&local_y) {
            draw_hud_pill_row(local_x0, local_y, pill_x, 4, pill_w, 10, dst);
            draw_digit_row(local_x0, local_y, pill_x + 3, 6, rank, rank_color, dst);
            // Tiny 'L' + lap number.
            draw_lap_badge_row(
                local_x0,
                local_y,
                pill_x + 16,
                6,
                kart.lap(),
                TOTAL_LAPS,
                dst,
            );
        }

        // Center countdown traffic light bar (3 - 2 - 1 - GO!).
        if self.countdown_stage > 0 && self.countdown_stage <= 4 {
            let bar_w = 46u32;
            let bar_h = 16u32;
            let cx0 = vp.w.saturating_sub(bar_w) / 2;
            let cy0 = (vp.h * 22) / 100;
            if local_y >= cy0 && local_y < cy0 + bar_h {
                let ly = local_y - cy0;
                for lx in 0..bar_w {
                    let px = cx0 + lx;
                    if px < local_x0 || px >= local_x0 + dst.len() as u32 {
                        continue;
                    }
                    let out_i = (px - local_x0) as usize;
                    if lx == 0 || ly == 0 || lx + 1 == bar_w || ly + 1 == bar_h {
                        dst[out_i] = Color::rgb(232, 236, 244);
                    } else {
                        let mut c = Color::rgb(22, 24, 34);
                        for lamp in 0..3u32 {
                            let lamp_cx = 10 + lamp * 13;
                            let lamp_cy = 8u32;
                            let dx = lx as i32 - lamp_cx as i32;
                            let dy = ly as i32 - lamp_cy as i32;
                            if dx * dx + dy * dy <= 20 {
                                c = if self.countdown_stage == 4 {
                                    Color::rgb(48, 242, 92)
                                } else if lamp < u32::from(self.countdown_stage) {
                                    Color::rgb(248, 48, 48)
                                } else {
                                    Color::rgb(64, 36, 36)
                                };
                            }
                        }
                        dst[out_i] = c;
                    }
                }
            }
        } else if self.countdown_stage == 0 && kart.is_wrong_way() {
            draw_wrong_way_marshal_row(vp, self.tick, local_x0, local_y, dst);
        }
    }
}

fn render_sky_row(
    vp_w: u32,
    horizon_y: u32,
    local_x0: u32,
    local_y: u32,
    cam_angle: u8,
    theme: &TrackTheme,
    dst: &mut [Color],
) {
    let t = ((local_y * 255) / horizon_y.max(1)) as u8;
    let sky = blend_color(theme.sky_top, theme.sky_horizon, t);
    let scroll_far = (u32::from(cam_angle) * 2) % 256;
    let scroll_near = (u32::from(cam_angle) * 4) % 256;

    for (i, slot) in dst.iter_mut().enumerate() {
        let lx = local_x0 + i as u32;
        let mut c = sky;

        // Starlight twinkling stars in upper sky.
        if theme.night_stars && local_y < (horizon_y * 7) / 10 {
            let sx = (lx + scroll_far) & 31;
            let sy = local_y & 15;
            if ((sx * 7 + sy * 13) & 63) == 3 {
                c = Color::rgb(248, 246, 200);
            }
        }

        // Far parallax mountain ridge.
        let fx = ((lx * 256) / vp_w.max(1) + scroll_far) & 63;
        let far_h = (horizon_y / 4) + (32 - (fx as i32 - 32).abs()) as u32 / 3;
        if local_y + far_h >= horizon_y {
            c = theme.hill_far;
        }

        // Near parallax hills.
        let nx = ((lx * 256) / vp_w.max(1) + scroll_near) & 31;
        let near_h = (horizon_y / 7) + (16 - (nx as i32 - 16).abs()) as u32 / 3;
        if local_y + near_h >= horizon_y {
            c = theme.hill_near;
        }

        *slot = c;
    }
}

fn draw_billboard_sprites_row(
    sprites: &[ProjectedSprite],
    local_x0: u32,
    local_y: u32,
    theme: &TrackTheme,
    tick: u32,
    dst: &mut [Color],
) {
    let row_y = local_y as i32;
    let row_x0 = local_x0 as i32;
    let row_x1 = row_x0 + (dst.len() as i32);

    for spr in sprites {
        // Ground shadow beneath karts and hovering held items (stays grounded at `ground_y`).
        let shadow_spec = match spr.kind {
            SpriteKind::Kart(_) if row_y >= spr.ground_y - 2 && row_y <= spr.ground_y + 1 => {
                Some(((spr.half_w / 8).max(1), 140u8))
            }
            SpriteKind::HeldItem(_) if row_y >= spr.ground_y - 1 && row_y <= spr.ground_y => {
                Some(((spr.half_w / 3).max(1), 110u8))
            }
            _ => None,
        };
        if let Some((inset, alpha)) = shadow_spec {
            let sx0 = (spr.sx - spr.half_w + inset).max(row_x0);
            let sx1 = (spr.sx + spr.half_w - inset).min(row_x1);
            for px in sx0..sx1 {
                let i = (px - row_x0) as usize;
                dst[i] = blend_color(dst[i], Color::rgb(12, 14, 22), alpha);
            }
        }

        let top_y = spr.bottom_y - spr.height;
        if row_y < top_y || row_y >= spr.bottom_y {
            continue;
        }
        let x_min = (spr.sx - spr.half_w).max(row_x0);
        let x_max = (spr.sx + spr.half_w).min(row_x1);
        if x_min >= x_max {
            continue;
        }
        let w_full = (spr.half_w * 2).max(1);
        let h_full = spr.height.max(1);
        let v_norm = ((row_y - top_y) * 16) / h_full;
        let left_x = spr.sx - spr.half_w;
        for sx_px in x_min..x_max {
            let u_norm = ((sx_px - left_x) * 16) / w_full;
            if let Some(c) = sample_billboard_pixel(spr.kind, u_norm, v_norm, theme, tick) {
                dst[(sx_px - row_x0) as usize] = c;
            }
        }
    }
}

fn sample_billboard_pixel(
    kind: SpriteKind,
    u: i32,
    v: i32,
    theme: &TrackTheme,
    tick: u32,
) -> Option<Color> {
    match kind {
        SpriteKind::Kart(sprite) => sprite.pixel(u, v),
        SpriteKind::HeldItem(item) => HeldItemSprite::new(item).pixel(u, v),
        SpriteKind::ItemBox => {
            if !(2..=13).contains(&u) || !(2..=13).contains(&v) {
                return None;
            }
            let border = u == 2 || u == 13 || v == 2 || v == 13;
            if border {
                return Some(Color::rgb(255, 232, 86));
            }
            // Question mark silhouette inside rainbow shimmering box.
            let qmark = ((5..=10).contains(&u) && v == 4)
                || (u == 10 && (4..=7).contains(&v))
                || ((7..=10).contains(&u) && v == 8)
                || (u == 7 && (8..=9).contains(&v))
                || (u == 7 && v == 11);
            if qmark {
                Some(Color::rgb(255, 255, 255))
            } else {
                let phase = ((u + v + (tick as i32 / 2)) & 3) as u8;
                Some(match phase {
                    0 => Color::rgb(248, 72, 178),
                    1 => Color::rgb(52, 212, 255),
                    2 => Color::rgb(255, 196, 44),
                    _ => Color::rgb(82, 236, 118),
                })
            }
        }
        SpriteKind::Banana => {
            if !(4..=11).contains(&u) || !(4..=14).contains(&v) {
                return None;
            }
            if v >= 11 && (4..=11).contains(&u) {
                Some(Color::rgb(250, 224, 34))
            } else if (6..=9).contains(&u) && (6..=11).contains(&v) {
                Some(Color::rgb(255, 238, 68))
            } else if (7..=8).contains(&u) && v == 5 {
                Some(Color::rgb(112, 74, 30))
            } else {
                None
            }
        }
        SpriteKind::BadgerShell => shell_billboard_pixel(
            u,
            v,
            Color::rgb(142, 248, 128),
            Color::rgb(242, 232, 186),
            Color::rgb(32, 176, 56),
        ),
        SpriteKind::RedShell => shell_billboard_pixel(
            u,
            v,
            Color::rgb(255, 148, 136),
            Color::rgb(248, 240, 212),
            Color::rgb(228, 36, 42),
        ),
        SpriteKind::Prop(variant) => {
            if variant == 2 && theme.night_stars {
                // Neon pylon for Starlight Raceway.
                if (6..=9).contains(&u) && (2..=15).contains(&v) {
                    return Some(if v < 6 {
                        theme.prop_primary
                    } else {
                        theme.prop_trunk
                    });
                }
                return None;
            }
            // Classic pine tree / cactus silhouette.
            if v >= 11 && (6..=9).contains(&u) {
                Some(theme.prop_trunk)
            } else if v < 12 {
                let half = (v / 2 + 1).min(6);
                if (8 - half..=8 + half).contains(&u) {
                    Some(if u < 8 {
                        theme.prop_primary
                    } else {
                        Color::rgb(
                            theme.prop_primary.red().saturating_sub(18),
                            theme.prop_primary.green().saturating_sub(18),
                            theme.prop_primary.blue().saturating_sub(18),
                        )
                    })
                } else {
                    None
                }
            } else {
                None
            }
        }
    }
}

/// Immutable procedural kart sprite view supporting rear, side, and front silhouettes.
#[derive(Clone, Copy)]
struct KartSprite {
    body: Color,
    trim: Color,
    drifting: i8,
    drift_charge: u8,
    boost: bool,
    star: bool,
    ghost: bool,
    spin: u8,
    steer_tilt: i8,
    view: KartView,
    tick: u32,
}

impl KartSprite {
    fn for_camera(kart: &Kart, is_player: bool, cam_angle_u8: u8, tick: u32) -> Self {
        let (body, trim) = racer_kart_colors(usize::from(kart.slot()));
        let view = if is_player {
            KartView::Rear
        } else {
            KartView::from_relative_angle(angle_diff_i8(kart.angle_u8(), cam_angle_u8))
        };
        Self {
            body,
            trim,
            drifting: kart.drifting(),
            drift_charge: kart.drift_charge(),
            boost: kart.boost_ticks() > 0,
            star: kart.is_starred(),
            ghost: kart.is_ghost(),
            spin: kart.spin_ticks(),
            steer_tilt: if is_player { kart.steer_visual() } else { 0 },
            view,
            tick,
        }
    }

    fn pixel(&self, u: i32, v: i32) -> Option<Color> {
        let u = if v < 8 {
            u - i32::from(self.steer_tilt)
        } else {
            u
        };
        if !(0..16).contains(&u) || !(0..16).contains(&v) {
            return None;
        }
        if self.ghost && ((u + v + (self.tick as i32)) & 1) == 0 {
            return None;
        }
        let u = if self.spin > 0 && ((self.spin / 3) & 1) == 1 {
            15 - u
        } else {
            u
        };

        if self.drifting != 0
            && self.drift_charge > 4
            && v >= 12
            && (u <= 2 || u >= 13)
            && ((self.tick + u as u32) & 1) == 0
        {
            return Some(if self.drift_charge >= 36 {
                Color::rgb(255, 118, 22)
            } else if self.drift_charge >= 18 {
                Color::rgb(64, 212, 255)
            } else {
                Color::rgb(255, 246, 168)
            });
        }

        let base = match self.view {
            KartView::Rear => self.pixel_rear(u, v),
            KartView::SideRight => self.pixel_side(u, v),
            KartView::SideLeft => self.pixel_side(15 - u, v),
            KartView::Front => self.pixel_front(u, v),
        }?;

        if self.star {
            let phase = ((self.tick as i32 + u + v) & 3) as u8;
            let rainbow = match phase {
                0 => Color::rgb(255, 72, 112),
                1 => Color::rgb(255, 224, 52),
                2 => Color::rgb(64, 238, 124),
                _ => Color::rgb(72, 196, 255),
            };
            Some(blend_color(base, rainbow, 150))
        } else if self.ghost {
            Some(blend_color(base, Color::rgb(208, 236, 255), 145))
        } else {
            Some(base)
        }
    }

    fn tire_color(&self, phase: i32) -> Color {
        if ((phase + (self.tick as i32)) & 1) == 0 {
            Color::rgb(26, 28, 34)
        } else {
            Color::rgb(52, 56, 66)
        }
    }

    fn pixel_rear(&self, u: i32, v: i32) -> Option<Color> {
        if (10..=14).contains(&v) && ((1..=3).contains(&u) || (12..=14).contains(&u)) {
            return Some(self.tire_color(v));
        }
        if self.boost && (11..=14).contains(&v) && (6..=9).contains(&u) {
            return Some(if ((self.tick + v as u32) & 1) == 0 {
                Color::rgb(255, 236, 72)
            } else {
                Color::rgb(255, 92, 24)
            });
        }
        if (8..=13).contains(&v) && (3..=12).contains(&u) {
            if v >= 12 {
                return Some(Color::rgb(42, 46, 56));
            }
            if v == 9 && (5..=10).contains(&u) {
                return Some(self.trim);
            }
            return Some(self.body);
        }
        if (2..=7).contains(&v) && (5..=10).contains(&u) {
            if v == 2 && (u == 5 || u == 10) {
                return Some(Color::rgb(32, 34, 42));
            }
            if v == 3 || v == 4 {
                return Some(if (7..=8).contains(&u) {
                    Color::rgb(246, 248, 252)
                } else {
                    self.body
                });
            }
            return Some(if u == 6 || u == 9 {
                Color::rgb(28, 30, 36)
            } else {
                Color::rgb(240, 242, 246)
            });
        }
        None
    }

    /// Side profile facing screen-right (mirrored for `SideLeft`).
    fn pixel_side(&self, u: i32, v: i32) -> Option<Color> {
        // Rear wheel (left) and front wheel (right).
        if (11..=14).contains(&v) && ((2..=5).contains(&u) || (10..=13).contains(&u)) {
            let rim = (v == 12 || v == 13) && (u == 3 || u == 4 || u == 11 || u == 12);
            return Some(if rim {
                Color::rgb(212, 218, 228)
            } else {
                self.tire_color(u + v)
            });
        }
        if self.boost && (10..=12).contains(&v) && (0..=2).contains(&u) {
            return Some(if ((self.tick + u as u32) & 1) == 0 {
                Color::rgb(255, 236, 72)
            } else {
                Color::rgb(255, 92, 24)
            });
        }
        // Low wedge body extending from rear spoiler (u=2) to front nose (u=14).
        if (9..=12).contains(&v) && (2..=14).contains(&u) {
            if v == 9 && u >= 12 {
                return None;
            }
            if v == 10 && (4..=12).contains(&u) {
                return Some(self.trim);
            }
            return Some(self.body);
        }
        // Seat back + badger helmet in profile facing right.
        if (3..=8).contains(&v) && (5..=10).contains(&u) {
            if v == 3 && (u == 5 || u == 7) {
                return Some(Color::rgb(32, 34, 42));
            }
            if (5..=6).contains(&v) && (9..=10).contains(&u) {
                return Some(Color::rgb(26, 30, 42));
            }
            if v <= 5 {
                return Some(self.body);
            }
            return Some(if u == 7 {
                Color::rgb(28, 30, 36)
            } else {
                Color::rgb(240, 242, 246)
            });
        }
        None
    }

    /// Head-on front view (when a rival spins out or faces the camera).
    fn pixel_front(&self, u: i32, v: i32) -> Option<Color> {
        if (10..=14).contains(&v) && ((1..=3).contains(&u) || (12..=14).contains(&u)) {
            return Some(self.tire_color(v));
        }
        if (8..=13).contains(&v) && (3..=12).contains(&u) {
            if v == 12 || v == 13 {
                return Some(Color::rgb(212, 218, 228));
            }
            if v == 10 && (6..=9).contains(&u) {
                return Some(self.trim);
            }
            return Some(self.body);
        }
        // Driver helmet + dark visor facing forward.
        if (2..=7).contains(&v) && (5..=10).contains(&u) {
            if v == 2 && (u == 5 || u == 10) {
                return Some(Color::rgb(32, 34, 42));
            }
            if (4..=5).contains(&v) && (6..=9).contains(&u) {
                return Some(Color::rgb(24, 30, 44));
            }
            return Some(if v <= 3 {
                self.body
            } else {
                Color::rgb(240, 242, 246)
            });
        }
        None
    }
}

const TURBO_BERRY_ICON: [&[u8; 16]; 16] = [
    b"................",
    b".......gg.......",
    b"....ggLggLgg....",
    b"...oLLLLLLLLo...",
    b"..ooGLLggLLGoo..",
    b"..oRRHHRRRRRRo..",
    b".oRRHWRRRYRRRRo.",
    b".oRRHHRRRRRRDDo.",
    b".oRRRRYRRRRYRDo.",
    b"..oRRRRRRRRRDo..",
    b"..oRRYRRRRYRDo..",
    b"...oRRRRRRRDo...",
    b"....oRRYRRDo....",
    b".....oRRRDo.....",
    b"......oooo......",
    b"................",
];

const BANANA_ICON: [&[u8; 16]; 16] = [
    b"................",
    b"...........bb...",
    b"..........bBBb..",
    b"..........oYYo..",
    b".........oYHYo..",
    b".........oYHYGo.",
    b"........oYHYGGo.",
    b".......oYHYGGo..",
    b"......oYHYGGo...",
    b"....ooYHYGGo....",
    b"..ooYYHYGGo.....",
    b".bBYYYYGGo......",
    b".bBYYGGoo.......",
    b"..oooo..........",
    b"................",
    b"................",
];

const BADGER_SHELL_ICON: [&[u8; 16]; 16] = [
    b"................",
    b"................",
    b".....oooooo.....",
    b"...ooGLLLLGoo...",
    b"..oGLLGddGLLGo..",
    b".oGLGGdGGdGGDGo.",
    b".oGGddGGGGddGGo.",
    b"oGGdGGLLLLGGdGGo",
    b"oGGdGGGGGGGGdGGo",
    b"oGDGGGGGGGGGGDGo",
    b".oWWWWWWWWWWWWo.",
    b"..oWCCCCCCCCWo..",
    b"...ooCCCCCCoo...",
    b".....oooooo.....",
    b"................",
    b"................",
];

const SUPER_STAR_ICON: [&[u8; 16]; 16] = [
    b"................",
    b".......oo.......",
    b"......oYYo......",
    b"......oHYo......",
    b".....oYHHYo.....",
    b".ooooYHHHHYoooo.",
    b"oYYYYYeYYeYYYYYo",
    b".oYYYYeYYeYYYYo.",
    b"..ooYYYYYYYYoo..",
    b"...oYYYYYYYYo...",
    b"...oYYYYYYYYo...",
    b"..oYYYooooYYYo..",
    b"..oYYo....oYYo..",
    b"..ooo......ooo..",
    b"................",
    b"................",
];

const LIGHTNING_ICON: [&[u8; 16]; 16] = [
    b"................",
    b".......oooooo...",
    b"......oYYYYYo...",
    b".....oYWWYYo....",
    b"....oYWWYYo.....",
    b"...oYWWYYo......",
    b"..oYWWYYYYoooo..",
    b"..oYYYYWWYYYYo..",
    b"...ooooYWWYYo...",
    b"......oYWWYo....",
    b".....oYWWYo.....",
    b"....oYWWYo......",
    b"...oYWWYo.......",
    b"...oYYo.........",
    b"...ooo..........",
    b"................",
];

const FEATHER_ICON: [&[u8; 16]; 16] = [
    b"................",
    b".........ooooo..",
    b".......ooWYYYo..",
    b"......oWWYYYYo..",
    b".....oWWYYWYYo..",
    b"....oWWYYWWYo...",
    b"...oWWYYWWYo....",
    b"...oWYYWWYo.....",
    b"..oWYYWWYo......",
    b"..oYYWWYo.......",
    b"..oYWWYo........",
    b"..oQYYo.........",
    b"..oQoo..........",
    b".oQo............",
    b".oo.............",
    b"................",
];

const GHOST_ICON: [&[u8; 16]; 16] = [
    b"................",
    b".....oooooo.....",
    b"...ooWWWWWWoo...",
    b"..oWWWWWCCWWWo..",
    b".oWWWWWWWWCCWWo.",
    b".oWWeeWWeeWCWWo.",
    b".oWWeeWWeeWCWWo.",
    b".oWWWWWWWWWCWWo.",
    b".oWWoeeeeoWCWWo.",
    b".oWWWooooWWCWWo.",
    b".oWWWWWWWWCCWWo.",
    b"..oWWWWWWCCWWo..",
    b"..oWWooWWooWWo..",
    b"...oo..oo..oo...",
    b"................",
    b"................",
];

/// Immutable 16×16 pixel-art billboard sprite for a kart's trailing held item.
#[derive(Clone, Copy)]
struct HeldItemSprite {
    item: ItemKind,
}

impl HeldItemSprite {
    const fn new(item: ItemKind) -> Self {
        Self { item }
    }

    fn pixel(&self, u: i32, v: i32) -> Option<Color> {
        if !(0..16).contains(&u) || !(0..16).contains(&v) {
            return None;
        }
        let ix = u as usize;
        let iy = v as usize;
        match self.item {
            ItemKind::None => None,
            ItemKind::TurboBerry => match TURBO_BERRY_ICON[iy][ix] {
                b'o' => Some(Color::rgb(36, 12, 18)),
                b'g' => Some(Color::rgb(24, 132, 44)),
                b'G' => Some(Color::rgb(46, 178, 62)),
                b'L' => Some(Color::rgb(96, 232, 92)),
                b'R' => Some(Color::rgb(232, 34, 48)),
                b'D' => Some(Color::rgb(164, 18, 34)),
                b'H' => Some(Color::rgb(255, 138, 132)),
                b'W' => Some(Color::rgb(255, 252, 250)),
                b'Y' => Some(Color::rgb(255, 224, 96)),
                _ => None,
            },
            ItemKind::Banana => match BANANA_ICON[iy][ix] {
                b'o' => Some(Color::rgb(96, 62, 12)),
                b'b' => Some(Color::rgb(78, 48, 18)),
                b'B' => Some(Color::rgb(138, 88, 34)),
                b'H' => Some(Color::rgb(255, 250, 152)),
                b'Y' => Some(Color::rgb(255, 224, 38)),
                b'G' => Some(Color::rgb(224, 168, 18)),
                _ => None,
            },
            ItemKind::BadgerShell => match BADGER_SHELL_ICON[iy][ix] {
                b'o' => Some(Color::rgb(12, 42, 18)),
                b'd' => Some(Color::rgb(16, 98, 32)),
                b'D' => Some(Color::rgb(22, 134, 42)),
                b'G' => Some(Color::rgb(38, 192, 64)),
                b'L' => Some(Color::rgb(138, 246, 118)),
                b'W' => Some(Color::rgb(246, 248, 250)),
                b'C' => Some(Color::rgb(226, 208, 152)),
                _ => None,
            },
            ItemKind::RedShell => match BADGER_SHELL_ICON[iy][ix] {
                b'o' => Some(Color::rgb(58, 12, 16)),
                b'd' => Some(Color::rgb(126, 18, 24)),
                b'D' => Some(Color::rgb(176, 24, 32)),
                b'G' => Some(Color::rgb(232, 42, 48)),
                b'L' => Some(Color::rgb(255, 142, 132)),
                b'W' => Some(Color::rgb(248, 248, 252)),
                b'C' => Some(Color::rgb(238, 222, 174)),
                _ => None,
            },
            ItemKind::SuperStar => match SUPER_STAR_ICON[iy][ix] {
                b'o' => Some(Color::rgb(112, 68, 12)),
                b'Y' => Some(Color::rgb(255, 212, 36)),
                b'H' => Some(Color::rgb(255, 248, 176)),
                b'e' => Some(Color::rgb(24, 24, 32)),
                _ => None,
            },
            ItemKind::Lightning => match LIGHTNING_ICON[iy][ix] {
                b'o' => Some(Color::rgb(82, 58, 12)),
                b'Y' => Some(Color::rgb(255, 216, 36)),
                b'W' => Some(Color::rgb(248, 252, 255)),
                _ => None,
            },
            ItemKind::Feather => match FEATHER_ICON[iy][ix] {
                b'o' => Some(Color::rgb(78, 52, 22)),
                b'Y' => Some(Color::rgb(255, 198, 64)),
                b'W' => Some(Color::rgb(248, 246, 236)),
                b'Q' => Some(Color::rgb(196, 142, 72)),
                _ => None,
            },
            ItemKind::Ghost => match GHOST_ICON[iy][ix] {
                b'o' => Some(Color::rgb(46, 54, 78)),
                b'W' => Some(Color::rgb(244, 248, 255)),
                b'C' => Some(Color::rgb(176, 206, 242)),
                b'e' => Some(Color::rgb(24, 26, 40)),
                _ => None,
            },
        }
    }
}

fn draw_hud_pill_row(
    local_x0: u32,
    local_y: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    dst: &mut [Color],
) {
    if local_y < y || local_y >= y + h {
        return;
    }
    let seg_s = local_x0.max(x);
    let seg_e = (local_x0 + dst.len() as u32).min(x + w);
    for px in seg_s..seg_e {
        let i = (px - local_x0) as usize;
        dst[i] = blend_color(dst[i], Color::rgb(12, 16, 28), 185);
    }
}

fn draw_digit_row(
    local_x0: u32,
    local_y: u32,
    x: u32,
    y: u32,
    digit: u8,
    color: Color,
    dst: &mut [Color],
) {
    const DIGITS: [[u8; 5]; 5] = [
        [0b111, 0b101, 0b101, 0b101, 0b111], // 0
        [0b010, 0b110, 0b010, 0b010, 0b111], // 1
        [0b111, 0b001, 0b111, 0b100, 0b111], // 2
        [0b111, 0b001, 0b111, 0b001, 0b111], // 3
        [0b101, 0b101, 0b111, 0b001, 0b001], // 4
    ];
    if local_y < y || local_y >= y + 5 {
        return;
    }
    let row_bits = DIGITS[usize::from(digit.min(4))][(local_y - y) as usize];
    for col in 0..3u32 {
        if ((row_bits >> (2 - col)) & 1) != 0 {
            let px = x + col;
            if px >= local_x0 && px < local_x0 + dst.len() as u32 {
                dst[(px - local_x0) as usize] = color;
            }
        }
    }
}

fn draw_lap_badge_row(
    local_x0: u32,
    local_y: u32,
    x: u32,
    y: u32,
    lap: u8,
    total: u8,
    dst: &mut [Color],
) {
    if local_y < y || local_y >= y + 5 {
        return;
    }
    // Tiny 'L' glyph.
    const L_GLYPH: [u8; 5] = [0b100, 0b100, 0b100, 0b100, 0b111];
    const SLASH: [u8; 5] = [0b001, 0b001, 0b010, 0b100, 0b100];
    let row = (local_y - y) as usize;
    let white = Color::rgb(240, 244, 252);
    for col in 0..3u32 {
        if ((L_GLYPH[row] >> (2 - col)) & 1) != 0 {
            let px = x + col;
            if px >= local_x0 && px < local_x0 + dst.len() as u32 {
                dst[(px - local_x0) as usize] = Color::rgb(168, 198, 244);
            }
        }
        if ((SLASH[row] >> (2 - col)) & 1) != 0 {
            let px = x + 9 + col;
            if px >= local_x0 && px < local_x0 + dst.len() as u32 {
                dst[(px - local_x0) as usize] = Color::rgb(148, 168, 204);
            }
        }
    }
    draw_digit_row(local_x0, local_y, x + 5, y, lap, white, dst);
    draw_digit_row(local_x0, local_y, x + 13, y, total, white, dst);
}

/// Animated pixel-art race marshal (`24×20`) waving a red-and-white warning flag when a racer
/// drives against the circuit direction.
#[derive(Clone, Copy)]
struct WrongWayMarshalSprite {
    frame: usize,
}

impl WrongWayMarshalSprite {
    const WIDTH: u32 = 24;
    const HEIGHT: u32 = 20;

    /// 3-frame waving animation played in a smooth ping-pong cycle (`0 -> 1 -> 0 -> 2`).
    const FRAMES: [&'static [&'static [u8; 24]; 20]; 3] = [
        // Frame 0: Flag waved high and right.
        &[
            b".............KKKKKKKK...",
            b"............KPRRWWWRK...",
            b"....KKKK....KPRRWWWRRK..",
            b"...KRRRRK...KPWWRRRWWK..",
            b"..KRRWWWWK..KPWRRRWWK...",
            b"...KSSSSK...KPWKKKKK....",
            b"...KSKSKK...KP..........",
            b"...KSSSSK..KPK..........",
            b"....KKKK..KSP...........",
            b"...KYYYYKKYK............",
            b"..KSYYYYYYK.............",
            b"..KKYOYYOK..............",
            b"...KYYYYK...............",
            b"...KKKKKK...............",
            b"...KBBKBBK..............",
            b"...KBBKBBK..............",
            b"...KBBKBBK..............",
            b"...KBBKBBK..............",
            b"..KKBKKBKK..............",
            b"..KKKKKKKK..............",
        ],
        // Frame 1: Flag raised upright mid-wave.
        &[
            b"...........KKKKKKKK.....",
            b"..........KPRRWWRRKK....",
            b"....KKKK..KPRRWWRRRWK...",
            b"...KRRRRK.KPWWRRWWWRK...",
            b"..KRRWWWWKKPWRRWWKKKK...",
            b"...KSSSSK.KPKKKKK.......",
            b"...KSKSKK.KP............",
            b"...KSSSSK.KP............",
            b"....KKKK..KSK...........",
            b"...KYYYYKKYK............",
            b"..KSYYYYYYK.............",
            b"..KKYOYYOK..............",
            b"...KYYYYK...............",
            b"...KKKKKK...............",
            b"...KBBKBBK..............",
            b"...KBBKBBK..............",
            b"...KBBKBBK..............",
            b"...KBBKBBK..............",
            b"..KKBKKBKK..............",
            b"..KKKKKKKK..............",
        ],
        // Frame 2: Flag swept out and lower-right.
        &[
            b"........................",
            b"........................",
            b"....KKKK.......KKKKKK...",
            b"...KRRRRK.....KPRRWWRK..",
            b"..KRRWWWWK...KPRRWWRRWK.",
            b"...KSSSSK...KPWWRRWWWRK.",
            b"...KSKSKK..KPWRRWWKKKK..",
            b"...KSSSSK..KPKKKKK......",
            b"....KKKK..KP............",
            b"...KYYYYKKPK............",
            b"..KSYYYYYYSK............",
            b"..KKYOYYOKK.............",
            b"...KYYYYK...............",
            b"...KKKKKK...............",
            b"...KBBKBBK..............",
            b"...KBBKBBK..............",
            b"...KBBKBBK..............",
            b"...KBBKBBK..............",
            b"..KKBKKBKK..............",
            b"..KKKKKKKK..............",
        ],
    ];

    #[must_use]
    const fn for_tick(tick: u32) -> Self {
        let frame = match (tick / 5) & 3 {
            0 => 1,
            1 => 0,
            2 => 2,
            _ => 0,
        };
        Self { frame }
    }

    #[must_use]
    const fn pixel(self, u: usize, v: usize) -> Option<Color> {
        if u >= Self::WIDTH as usize || v >= Self::HEIGHT as usize {
            return None;
        }
        match Self::FRAMES[self.frame][v][u] {
            b'K' => Some(Color::rgb(20, 22, 30)),
            b'R' => Some(Color::rgb(236, 40, 46)),
            b'W' => Some(Color::rgb(248, 248, 252)),
            b'S' => Some(Color::rgb(248, 204, 158)),
            b'Y' => Some(Color::rgb(252, 206, 36)),
            b'O' => Some(Color::rgb(232, 134, 24)),
            b'B' => Some(Color::rgb(46, 102, 214)),
            b'P' => Some(Color::rgb(214, 186, 128)),
            _ => None,
        }
    }
}

fn draw_wrong_way_marshal_row(
    vp: Viewport,
    tick: u32,
    local_x0: u32,
    local_y: u32,
    dst: &mut [Color],
) {
    let scale = if vp.h >= 120 { 2u32 } else { 1u32 };
    let spr_w = WrongWayMarshalSprite::WIDTH * scale;
    let spr_h = WrongWayMarshalSprite::HEIGHT * scale;
    let x0 = vp.w.saturating_sub(spr_w) / 2;
    let bob = if ((tick / 8) & 1) == 0 { 0 } else { scale };
    let y0 = (vp.h * 8) / 100 + bob;
    if local_y < y0 || local_y >= y0 + spr_h {
        return;
    }
    let v = ((local_y - y0) / scale) as usize;
    let sprite = WrongWayMarshalSprite::for_tick(tick);
    let x_end = local_x0 + dst.len() as u32;
    let seg_s = local_x0.max(x0);
    let seg_e = x_end.min(x0 + spr_w);
    if seg_s >= seg_e {
        return;
    }
    for px in seg_s..seg_e {
        let u = ((px - x0) / scale) as usize;
        if let Some(c) = sprite.pixel(u, v) {
            dst[(px - local_x0) as usize] = c;
        }
    }
}

#[inline]
const fn shell_billboard_pixel(
    u: i32,
    v: i32,
    highlight: Color,
    rim: Color,
    body: Color,
) -> Option<Color> {
    let dx = u - 8;
    let dy = v - 9;
    if dx * dx + dy * dy > 28 {
        return None;
    }
    if dy < -1 && dx.abs() <= 2 {
        Some(highlight)
    } else if dy >= 3 {
        Some(rim)
    } else {
        Some(body)
    }
}

#[inline]
const fn blend_color(a: Color, b: Color, alpha: u8) -> Color {
    let inv = 255u16 - alpha as u16;
    let al = alpha as u16;
    Color::rgb(
        ((a.red() as u16 * inv + b.red() as u16 * al) >> 8) as u8,
        ((a.green() as u16 * inv + b.green() as u16 * al) >> 8) as u8,
        ((a.blue() as u16 * inv + b.blue() as u16 * al) >> 8) as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_item_sprite_renders_distinct_silhouettes_and_empty_slot() {
        let render = |item| {
            let spr = HeldItemSprite::new(item);
            let mut out = [None; 256];
            for y in 0..16i32 {
                for x in 0..16i32 {
                    out[(y * 16 + x) as usize] = spr.pixel(x, y);
                }
            }
            out
        };

        let empty = render(ItemKind::None);
        let all_items = [
            ItemKind::TurboBerry,
            ItemKind::Banana,
            ItemKind::BadgerShell,
            ItemKind::RedShell,
            ItemKind::SuperStar,
            ItemKind::Lightning,
            ItemKind::Feather,
            ItemKind::Ghost,
        ];
        let rendered: [[Option<Color>; 256]; 8] = all_items.map(render);

        assert!(empty.iter().all(Option::is_none));
        for (idx, icon) in rendered.iter().enumerate() {
            assert!(
                icon.iter().filter(|c| c.is_some()).count() >= 50,
                "item {:?} must render a visible silhouette",
                all_items[idx]
            );
            for other in (idx + 1)..rendered.len() {
                assert_ne!(
                    *icon, rendered[other],
                    "items {:?} and {:?} must render distinct icons",
                    all_items[idx], all_items[other]
                );
            }
        }
    }

    #[test]
    fn held_item_trails_behind_kart_in_all_viewports_without_top_right_hud_box() {
        use crate::entity::ControllerKind;
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let base_karts = [
            Kart::on_grid(0, ControllerKind::Keyboard, &track, 0),
            Kart::on_grid(1, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(2, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(3, ControllerKind::Cpu, &track, 0),
        ];
        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];

        let empty_scene =
            RaceScene::new(&track, &base_karts, [1, 2, 3, 4], &hazards, &cds, 0, 0, 1);
        let vp_1p = Viewport {
            x: 0,
            y: 0,
            w: SURFACE_WIDTH,
            h: SURFACE_HEIGHT,
            kart_slot: 0,
        };
        let (empty_sprites, empty_count) =
            empty_scene.collect_projected_sprites(Mode7Camera::trailing(vp_1p, &base_karts[0]));
        assert!(
            !empty_sprites[..empty_count]
                .iter()
                .any(|s| matches!(s.kind, SpriteKind::HeldItem(_))),
            "no held item sprite should be emitted when karts hold nothing"
        );

        let mut empty_top_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        empty_scene.sample_row(0, 4, &mut empty_top_row);

        let mut karts = base_karts;
        karts[0].collect_item(ItemKind::TurboBerry);
        karts[1].collect_item(ItemKind::Banana);
        let held_scene = RaceScene::new(&track, &karts, [1, 2, 3, 4], &hazards, &cds, 0, 0, 1);

        // Top-right corner must remain clean sky/background (no HUD item box).
        let mut held_top_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        held_scene.sample_row(0, 4, &mut held_top_row);
        assert_eq!(
            &empty_top_row[SURFACE_WIDTH as usize - 28..],
            &held_top_row[SURFACE_WIDTH as usize - 28..],
            "top-right corner must not draw a held item HUD box"
        );

        // Across 1P (320x180), 2P (320x89), and 4P (159x89), the player's held item must project
        // closer to the camera than the player's kart and fit cleanly within the viewport.
        let (p0_body, _) = racer_kart_colors(0);
        for (w, h) in [
            (SURFACE_WIDTH, SURFACE_HEIGHT),
            (SURFACE_WIDTH, 89),
            (159, 89),
        ] {
            let vp = Viewport {
                x: 0,
                y: 0,
                w,
                h,
                kart_slot: 0,
            };
            let cam = Mode7Camera::trailing(vp, &karts[0]);
            let (sprites, count) = held_scene.collect_projected_sprites(cam);
            let player = sprites[..count]
                .iter()
                .find(|s| matches!(s.kind, SpriteKind::Kart(k) if k.body == p0_body))
                .expect("player kart must be projected");
            let held = sprites[..count]
                .iter()
                .find(|s| matches!(s.kind, SpriteKind::HeldItem(ItemKind::TurboBerry)))
                .expect("player held item must be projected behind kart");

            assert!(
                held.depth < player.depth,
                "held item must trail behind player kart (closer to camera)"
            );
            assert_eq!(held.sx, player.sx);
            assert!(
                held.bottom_y < h as i32,
                "held item must stay inside viewport"
            );
            assert!(held.bottom_y - held.height >= 0);
        }

        // Held item pixels (Turbo Berry red) must appear directly behind the player kart.
        let berry_red = Color::rgb(232, 34, 48);
        let mut found_berry = false;
        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        for y in 150..176u32 {
            held_scene.sample_row(0, y, &mut row);
            if row[148..172].contains(&berry_red) {
                found_berry = true;
                break;
            }
        }
        assert!(
            found_berry,
            "held item sprite must be visible behind the player's kart"
        );
    }

    #[test]
    fn rival_side_by_side_matches_player_kart_scale_and_baseline() {
        use crate::entity::ControllerKind;
        use crate::math::POS_SHIFT;
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let mut karts = [
            Kart::on_grid(0, ControllerKind::Keyboard, &track, 0),
            Kart::on_grid(1, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(2, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(3, ControllerKind::Cpu, &track, 0),
        ];
        // Place rival 1 exactly side-by-side with player 0 (same forward, 16 texels lateral).
        let ang = karts[0].angle_q8();
        let cos_a = cos_q10_fine(ang);
        let sin_a = sin_q10_fine(ang);
        let dx_lat = (-sin_a * 16) >> TRIG_SHIFT;
        let dy_lat = (cos_a * 16) >> TRIG_SHIFT;
        let target_x = karts[0].x_texel() + dx_lat;
        let target_y = karts[0].y_texel() + dy_lat;
        karts[1].apply_bump(
            (target_x - karts[1].x_texel()) << POS_SHIFT,
            (target_y - karts[1].y_texel()) << POS_SHIFT,
        );

        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];
        let scene = RaceScene::new(&track, &karts, [1, 2, 3, 4], &hazards, &cds, 0, 0, 1);

        let vp = Viewport {
            x: 0,
            y: 0,
            w: SURFACE_WIDTH,
            h: SURFACE_HEIGHT,
            kart_slot: 0,
        };
        let cam = Mode7Camera::trailing(vp, &karts[0]);
        let (sprites, count) = scene.collect_projected_sprites(cam);

        let (p0_body, _) = racer_kart_colors(0);
        let (p1_body, _) = racer_kart_colors(1);
        let player = sprites[..count]
            .iter()
            .find(|s| matches!(s.kind, SpriteKind::Kart(k) if k.body == p0_body))
            .expect("player kart must be projected through Mode7Camera");
        let rival = sprites[..count]
            .iter()
            .find(|s| matches!(s.kind, SpriteKind::Kart(k) if k.body == p1_body))
            .expect("side-by-side rival kart must be projected");

        // Player and side-by-side rival share the exact same camera projection.
        assert_eq!(rival.height, player.height);
        assert_eq!(rival.half_w, player.half_w);
        assert_eq!(rival.bottom_y, player.bottom_y);
        assert_eq!(rival.ground_y, player.ground_y);
    }

    #[test]
    fn kart_view_angles_select_and_render_distinct_silhouettes() {
        assert_eq!(KartView::from_relative_angle(0), KartView::Rear);
        assert_eq!(KartView::from_relative_angle(64), KartView::SideRight);
        assert_eq!(KartView::from_relative_angle(-64), KartView::SideLeft);
        assert_eq!(KartView::from_relative_angle(120), KartView::Front);

        let render = |view| {
            let (body, trim) = racer_kart_colors(1);
            let spr = KartSprite {
                body,
                trim,
                drifting: 0,
                drift_charge: 0,
                boost: false,
                star: false,
                ghost: false,
                spin: 0,
                steer_tilt: 0,
                view,
                tick: 0,
            };
            let mut buf = [None; 256];
            for v in 0..16 {
                for u in 0..16 {
                    buf[(v * 16 + u) as usize] = spr.pixel(u, v);
                }
            }
            buf
        };

        let rear = render(KartView::Rear);
        let side_r = render(KartView::SideRight);
        let side_l = render(KartView::SideLeft);
        let front = render(KartView::Front);

        assert_ne!(rear, side_r);
        assert_ne!(side_r, side_l);
        assert_ne!(rear, front);
    }

    #[test]
    fn rival_behind_player_is_sorted_in_front_of_player_kart() {
        use crate::entity::ControllerKind;
        use crate::math::POS_SHIFT;
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let mut karts = [
            Kart::on_grid(0, ControllerKind::Keyboard, &track, 0),
            Kart::on_grid(1, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(2, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(3, ControllerKind::Cpu, &track, 0),
        ];
        // Move rival 1 to 6 texels directly behind player 0 (between camera and player).
        let ang = karts[0].angle_q8();
        let cos_a = cos_q10_fine(ang);
        let sin_a = sin_q10_fine(ang);
        let back_x = karts[0].x_texel() - ((cos_a * 6) >> TRIG_SHIFT);
        let back_y = karts[0].y_texel() - ((sin_a * 6) >> TRIG_SHIFT);
        karts[1].apply_bump(
            (back_x - karts[1].x_texel()) << POS_SHIFT,
            (back_y - karts[1].y_texel()) << POS_SHIFT,
        );

        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];
        let scene = RaceScene::new(&track, &karts, [1, 2, 3, 4], &hazards, &cds, 0, 0, 1);

        // At row y=150 (lower center where both karts overlap), rival 1 (blue) is closer to
        // camera than player 0 (red), so rival 1's body color must occlude player 0's body.
        let (p0_body, _) = racer_kart_colors(0);
        let (p1_body, _) = racer_kart_colors(1);
        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        scene.sample_row(0, 150, &mut row);
        let center_slice = &row[145..175];
        assert!(
            center_slice.contains(&p1_body),
            "closer rival kart behind player must be visible in front of player"
        );
        assert!(
            !center_slice.contains(&p0_body),
            "player kart must not be drawn on top of a closer rival kart behind it"
        );
    }

    #[test]
    fn wrong_way_marshal_sprite_animates_flag_across_ticks() {
        let render = |tick| {
            let spr = WrongWayMarshalSprite::for_tick(tick);
            let mut buf = [None; 24 * 20];
            for v in 0..20 {
                for u in 0..24 {
                    buf[v * 24 + u] = spr.pixel(u, v);
                }
            }
            buf
        };

        let f0 = render(0);
        let f1 = render(5);
        let f2 = render(10);

        for frame in [&f0, &f1, &f2] {
            let opaque = frame.iter().filter(|c| c.is_some()).count();
            assert!(opaque >= 120, "marshal sprite must be clearly visible");
            assert!(
                frame.contains(&Some(Color::rgb(236, 40, 46))),
                "marshal must wear cap and hold red warning flag"
            );
            assert!(
                frame.contains(&Some(Color::rgb(252, 206, 36))),
                "marshal must wear high-vis yellow vest"
            );
        }
        assert_ne!(f0, f1, "flag wave frame 0 and 1 must differ");
        assert_ne!(f1, f2, "flag wave frame 1 and 2 must differ");
        assert_ne!(f0, f2, "flag wave frame 0 and 2 must differ");
    }

    #[test]
    fn wrong_way_marshal_renders_only_in_wrong_way_player_viewport() {
        use crate::entity::{ControllerKind, KartInput, RaceClass, RacePace};
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let mut karts = [
            Kart::on_grid(0, ControllerKind::Gamepad(0), &track, 0),
            Kart::on_grid(1, ControllerKind::Gamepad(1), &track, 0),
            Kart::on_grid(2, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(3, ControllerKind::Cpu, &track, 0),
        ];
        let mut finish_order = 1u8;
        let reverse = KartInput::new(0, false, true, false, false);
        let forward = KartInput::new(0, true, false, false, false);
        for _ in 0..20 {
            karts[0].step(
                reverse,
                &track,
                RaceClass::Cc100,
                RacePace::STANDARD,
                &mut finish_order,
            );
            karts[1].step(
                forward,
                &track,
                RaceClass::Cc100,
                RacePace::STANDARD,
                &mut finish_order,
            );
        }
        assert!(karts[0].is_wrong_way());
        assert!(!karts[1].is_wrong_way());

        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];
        let scene = RaceScene::new(&track, &karts, [1, 2, 3, 4], &hazards, &cds, 5, 0, 2);

        let vest_yellow = Color::rgb(252, 206, 36);
        let flag_red = Color::rgb(236, 40, 46);
        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        let mut p1_has_vest = false;
        let mut p1_has_flag = false;
        for y in 6..32u32 {
            scene.sample_row(0, y, &mut row);
            if row[140..180].contains(&vest_yellow) {
                p1_has_vest = true;
            }
            if row[140..180].contains(&flag_red) {
                p1_has_flag = true;
            }
        }
        assert!(
            p1_has_vest && p1_has_flag,
            "wrong-way marshal with flag must appear in P1 viewport"
        );

        // P2 viewport starts at y = 91; its upper sky must not show the wrong-way marshal.
        for y in 97..123u32 {
            scene.sample_row(0, y, &mut row);
            assert!(
                !row[140..180].contains(&vest_yellow),
                "forward-driving P2 must not see wrong-way marshal"
            );
        }
    }

    #[test]
    fn shared_minimap_renders_in_1p_2p_and_4p_with_expected_placement() {
        use crate::entity::ControllerKind;
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];

        let r1 = TrackMinimap::for_human_count(1);
        assert_eq!(
            r1,
            TrackMinimap {
                x0: 270,
                y0: 130,
                size: 44
            }
        );
        let r2 = TrackMinimap::for_human_count(2);
        assert_eq!(
            r2,
            TrackMinimap {
                x0: 270,
                y0: 68,
                size: 44
            }
        );
        let r4 = TrackMinimap::for_human_count(4);
        assert_eq!(
            r4,
            TrackMinimap {
                x0: 142,
                y0: 72,
                size: 36
            }
        );

        for (human_count, rect) in [(1u8, r1), (2u8, r2), (4u8, r4)] {
            let karts = [
                Kart::on_grid(0, ControllerKind::Gamepad(0), &track, 0),
                Kart::on_grid(
                    1,
                    if human_count >= 2 {
                        ControllerKind::Gamepad(1)
                    } else {
                        ControllerKind::Cpu
                    },
                    &track,
                    0,
                ),
                Kart::on_grid(
                    2,
                    if human_count >= 3 {
                        ControllerKind::Gamepad(2)
                    } else {
                        ControllerKind::Cpu
                    },
                    &track,
                    0,
                ),
                Kart::on_grid(
                    3,
                    if human_count >= 4 {
                        ControllerKind::Gamepad(3)
                    } else {
                        ControllerKind::Cpu
                    },
                    &track,
                    0,
                ),
            ];
            let scene = RaceScene::new(
                &track,
                &karts,
                [1, 2, 3, 4],
                &hazards,
                &cds,
                0,
                0,
                human_count,
            );

            let mut road_px = 0usize;
            let mut outline_px = 0usize;
            let mut p0_px = 0usize;
            let p0_accent = racer_outfit(0).accent();
            let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
            for y in rect.y0..rect.y0 + rect.size {
                scene.sample_row(0, y, &mut row);
                for &c in &row[rect.x0 as usize..(rect.x0 + rect.size) as usize] {
                    if c == TrackMinimap::ROAD_COLOR {
                        road_px += 1;
                    } else if c == TrackMinimap::OUTLINE_COLOR {
                        outline_px += 1;
                    } else if c == p0_accent {
                        p0_px += 1;
                    }
                }
            }
            assert!(
                road_px >= 100,
                "{human_count}P minimap must render track silhouette road pixels (got {road_px})"
            );
            assert!(
                outline_px >= 60,
                "{human_count}P minimap must render dark track outline pixels (got {outline_px})"
            );
            assert!(
                p0_px >= 5,
                "{human_count}P minimap must render P1 marker (got {p0_px})"
            );
        }
    }

    #[test]
    fn four_player_hud_pills_mirror_right_column_away_from_centered_minimap() {
        use crate::entity::ControllerKind;
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let karts = [
            Kart::on_grid(0, ControllerKind::Gamepad(0), &track, 0),
            Kart::on_grid(1, ControllerKind::Gamepad(1), &track, 0),
            Kart::on_grid(2, ControllerKind::Gamepad(2), &track, 0),
            Kart::on_grid(3, ControllerKind::Gamepad(3), &track, 0),
        ];
        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];
        let scene = RaceScene::new(&track, &karts, [1, 2, 3, 4], &hazards, &cds, 0, 0, 4);

        // P4 viewport starts at (161, 91), w=159. Its HUD pill (w=48) is mirrored to top-right:
        // local_x = 159 - 52 = 107 -> global x = 268..316, rank digit at y = 97..102.
        let p4_rank_color = Color::rgb(178, 146, 212);
        let mut found_right = false;
        let mut found_left = false;
        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        for y in 97..102u32 {
            scene.sample_row(0, y, &mut row);
            if row[268..316].contains(&p4_rank_color) {
                found_right = true;
            }
            if row[165..213].contains(&p4_rank_color) {
                found_left = true;
            }
        }
        assert!(
            found_right && !found_left,
            "P4 rank/lap pill must dock to the top-right corner in 4P splitscreen"
        );
        // Meanwhile the centered minimap is at x = 142..178, completely separate from x = 268..316.
        let r4 = TrackMinimap::for_human_count(4);
        assert!(r4.x0 + r4.size < 268);
    }
}
