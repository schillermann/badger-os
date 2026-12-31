//! Pure `#![no_std]`, zero-heap SNES Mode-7 scanline renderer with parallax horizon, perspective
//! 2D floor projection, depth-sorted billboard sprites, minimap, and 1P/2P/4P splitscreen.

use badger_compositor::Color;

use crate::entity::{
    racer_outfit, Hazard, HazardKind, ItemKind, Kart, KartVariant, LapStatus, RacerCharacter,
    MAX_HAZARDS, MAX_RACERS, TOTAL_LAPS,
};
use crate::math::{angle_diff_i8, cos_q10_fine, sin_q10_fine, POS_SHIFT, TRIG_SHIFT};
use crate::track::{
    FinishGantry, TileKind, TrackId, TrackMap, TrackTheme, MAX_ITEM_BOXES, SURFACE_HEIGHT,
    SURFACE_WIDTH, WORLD_TEXELS,
};

/// Stable capability-gated [`badger_compositor::UiNode::MediaSurface`] ID (`"BKRT"`).
pub const BADGER_KART_SURFACE_ID: u32 = 0x424B_5254;

const DIVIDER_COLOR: Color = Color::rgb(18, 22, 36);
const MAX_VISIBLE_SPRITES: usize = 56;
/// Distance in world texels between the trailing Mode-7 camera and the player's kart.
///
/// Chosen together with `CAMERA_HEIGHT_TEXELS` so the player's world position projects to
/// `bottom_y ≈ vp.h - 10 * scale` while keeping road hazards directly ahead visible over the
/// player's nose across 1P (`320×180`), 2P (`320×89`), and 4P (`159×89`) viewports.
const CAMERA_TRAIL_TEXELS: i32 = 28;
const CAMERA_HEIGHT_TEXELS: i32 = 26;
/// World-space kart billboard dimensions in texels (projects to ~44×37 in 1P at `CAMERA_TRAIL_TEXELS`).
const KART_BASE_W: i32 = 12;
const KART_BASE_H: i32 = 10;
/// Distance in world texels behind a kart where its held item trails.
const HELD_ITEM_TRAIL_TEXELS: i32 = 4;
/// World-space billboard size in texels for a kart's trailing held item.
const HELD_ITEM_BASE_SIZE: i32 = 5;
/// World-space height in texels of the start/finish overhead gantry and banner clearance.
const GANTRY_TOTAL_H: i32 = 44;
const GANTRY_BAR_BOT_H: i32 = 30;
/// World-space billboard dimensions in texels for a trackside cheering spectator cluster.
const SPECTATOR_BASE_W: i32 = 24;
const SPECTATOR_BASE_H: i32 = 18;

/// Immutable snapshot of race state needed to render a scanline or pixel.
#[derive(Clone, Copy)]
pub struct RaceScene<'a> {
    track: &'a TrackMap,
    karts: &'a [Kart; MAX_RACERS],
    ranks: [u8; MAX_RACERS],
    hazards: &'a [Option<Hazard>; MAX_HAZARDS],
    item_box_cooldowns: &'a [u16; MAX_ITEM_BOXES],
    tick: u32,
    countdown_stage: u8,
    human_count: u8,
    lightning_flash: u8,
    celebration_ticks: u8,
    new_record_ticks: u8,
    finish_countdown_secs: Option<u8>,
    sprite_cache: Option<&'a FrameSpriteCache>,
}

impl<'a> RaceScene<'a> {
    /// Code-free primary constructor.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        track: &'a TrackMap,
        karts: &'a [Kart; MAX_RACERS],
        ranks: [u8; MAX_RACERS],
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
            celebration_ticks: 0,
            new_record_ticks: 0,
            finish_countdown_secs: None,
            sprite_cache: None,
        }
    }

    #[must_use]
    pub const fn with_lightning_flash(mut self, ticks: u8) -> Self {
        self.lightning_flash = ticks;
        self
    }

    #[must_use]
    pub const fn with_celebration(mut self, ticks: u8) -> Self {
        self.celebration_ticks = ticks;
        self
    }

    #[must_use]
    pub const fn with_new_record(mut self, ticks: u8) -> Self {
        self.new_record_ticks = ticks;
        self
    }

    #[must_use]
    pub const fn with_finish_countdown(mut self, secs: Option<u8>) -> Self {
        self.finish_countdown_secs = secs;
        self
    }

    #[must_use]
    pub const fn with_sprite_cache(mut self, cache: &'a FrameSpriteCache) -> Self {
        self.sprite_cache = Some(cache);
        self
    }

    /// Precomputes depth-sorted projected sprites once per active viewport for the entire frame.
    #[must_use]
    pub fn build_sprite_cache(&self) -> FrameSpriteCache {
        let mut cache = FrameSpriteCache::empty();
        let (viewports, vp_count) = self.viewports();
        for (idx, vp) in viewports[..vp_count].iter().enumerate() {
            let cam = Mode7Camera::trailing(*vp, &self.karts[vp.kart_slot]);
            cache.viewports[idx] = self.collect_projected_sprites(cam);
        }
        cache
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
        karts: &[Kart; MAX_RACERS],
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
        dots: &[MinimapDot; MAX_RACERS],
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

/// Screen-space perspective projection of the overhead start/finish gantry arch.
#[derive(Clone, Copy)]
struct ProjectedGantry {
    sx0: i32,
    sx1: i32,
    top_y0: i32,
    top_y1: i32,
    bar_bot_y0: i32,
    bar_bot_y1: i32,
    ground_y0: i32,
    ground_y1: i32,
    u0_q8: i32,
    u1_q8: i32,
}

#[derive(Clone, Copy)]
enum SpriteKind {
    Kart(u8),
    HeldItem(ItemKind),
    ItemBox,
    Banana,
    BadgerShell,
    RedShell,
    Prop(u8),
    Spectators(u8),
    FinishGantry,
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

impl ProjectedSprite {
    const PLACEHOLDER: Self = Self {
        sx: 0,
        ground_y: 0,
        bottom_y: 0,
        half_w: 0,
        height: 0,
        depth: 0,
        kind: SpriteKind::ItemBox,
    };
}

/// Depth-sorted projected sprites + optional finish gantry for one viewport.
#[derive(Clone, Copy)]
struct ViewportSprites {
    sprites: [ProjectedSprite; MAX_VISIBLE_SPRITES],
    count: usize,
    gantry: Option<ProjectedGantry>,
}

impl ViewportSprites {
    const fn empty() -> Self {
        Self {
            sprites: [ProjectedSprite::PLACEHOLDER; MAX_VISIBLE_SPRITES],
            count: 0,
            gantry: None,
        }
    }

    fn as_slice(&self) -> &[ProjectedSprite] {
        &self.sprites[..self.count]
    }
}

/// Precomputed per-viewport depth-sorted billboard sprites for one simulation frame.
///
/// Built once per tick via [`RaceScene::build_sprite_cache`] so scanline rendering on
/// constrained targets (e.g. Raspberry Pi Zero ARMv6) skips repeating 180× per-frame
/// projections and depth sorts.
#[derive(Clone, Copy)]
pub struct FrameSpriteCache {
    viewports: [ViewportSprites; 4],
}

impl FrameSpriteCache {
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            viewports: [ViewportSprites::empty(); 4],
        }
    }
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

    fn project_gantry(&self, gantry: FinishGantry) -> Option<(ProjectedSprite, ProjectedGantry)> {
        const NEAR_CLIP: i32 = 10;
        const FAR_CLIP: i32 = 420;

        let dlx = gantry.left_x - self.x_tex;
        let dly = gantry.left_y - self.y_tex;
        let mut f0 = (dlx * self.cos_a + dly * self.sin_a) >> TRIG_SHIFT;
        let mut l0 = (-dlx * self.sin_a + dly * self.cos_a) >> TRIG_SHIFT;
        let mut u0 = 0i32;

        let drx = gantry.right_x - self.x_tex;
        let dry = gantry.right_y - self.y_tex;
        let mut f1 = (drx * self.cos_a + dry * self.sin_a) >> TRIG_SHIFT;
        let mut l1 = (-drx * self.sin_a + dry * self.cos_a) >> TRIG_SHIFT;
        let mut u1 = 256i32;

        if (f0 < NEAR_CLIP && f1 < NEAR_CLIP) || (f0 > FAR_CLIP && f1 > FAR_CLIP) {
            return None;
        }
        if f0 < NEAR_CLIP {
            let denom = (f1 - f0).max(1);
            let t = NEAR_CLIP - f0;
            l0 += ((l1 - l0) * t) / denom;
            u0 += ((u1 - u0) * t) / denom;
            f0 = NEAR_CLIP;
        } else if f1 < NEAR_CLIP {
            let denom = (f0 - f1).max(1);
            let t = NEAR_CLIP - f1;
            l1 += ((l0 - l1) * t) / denom;
            u1 += ((u0 - u1) * t) / denom;
            f1 = NEAR_CLIP;
        }

        let project_post = |fwd: i32, lat: i32| -> (i32, i32, i32, i32) {
            let half_span =
                ((fwd * (self.vp.w as i32) * 58) / ((self.vp.h as i32) * 100).max(1)).max(1);
            let sx = (self.vp.w as i32 / 2) + (lat * (self.vp.w as i32 / 2)) / half_span;
            let ground_y = (self.horizon_y as i32) + (CAMERA_HEIGHT_TEXELS * self.focal) / fwd - 1;
            let bar_bot_y = ground_y - (GANTRY_BAR_BOT_H * self.focal) / fwd;
            let top_y = ground_y - (GANTRY_TOTAL_H * self.focal) / fwd;
            (sx, top_y, bar_bot_y, ground_y)
        };

        let (mut sx0, mut top_y0, mut bar_bot_y0, mut ground_y0) = project_post(f0, l0);
        let (mut sx1, mut top_y1, mut bar_bot_y1, mut ground_y1) = project_post(f1, l1);
        if sx0 > sx1 {
            core::mem::swap(&mut sx0, &mut sx1);
            core::mem::swap(&mut top_y0, &mut top_y1);
            core::mem::swap(&mut bar_bot_y0, &mut bar_bot_y1);
            core::mem::swap(&mut ground_y0, &mut ground_y1);
            core::mem::swap(&mut u0, &mut u1);
        }
        if sx1 <= sx0 || sx1 < 0 || sx0 >= self.vp.w as i32 {
            return None;
        }

        let depth = (f0 + f1) / 2;
        let max_gnd = ground_y0.max(ground_y1);
        let span = ProjectedGantry {
            sx0,
            sx1,
            top_y0,
            top_y1,
            bar_bot_y0,
            bar_bot_y1,
            ground_y0,
            ground_y1,
            u0_q8: u0,
            u1_q8: u1,
        };
        let sprite = ProjectedSprite {
            sx: (sx0 + sx1) / 2,
            ground_y: max_gnd,
            bottom_y: max_gnd,
            half_w: (sx1 - sx0) / 2,
            height: 0,
            depth,
            kind: SpriteKind::FinishGantry,
        };
        Some((sprite, span))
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

        for (vp_idx, vp) in viewports[..vp_count].iter().enumerate() {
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
                vp_idx,
                *vp,
                &theme,
                local_x0,
                local_y,
                &mut out[out_offset..out_offset + seg_len],
            );
        }

        // Global shared track minimap overlay (1P bottom-right, 2P right-middle, 3–4P centered).
        TrackMinimap::for_human_count(self.human_count)
            .draw_row(self.track, self.karts, x_start, y, out);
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
        vp_idx: usize,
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

        // 2. Depth-sorted billboard sprites (uses precomputed per-frame cache when available).
        let uncached;
        let projected = if let Some(cache) = self.sprite_cache {
            &cache.viewports[vp_idx]
        } else {
            uncached = self.collect_projected_sprites(cam);
            &uncached
        };
        self.draw_billboard_sprites_row(projected, cam, local_x0, local_y, theme, dst);

        // 3. SNES-style edge speedlines while boosting or starred.
        if kart.boost_ticks() > 0 || kart.is_starred() {
            draw_boost_speedlines_row(vp, cam.horizon_y, self.tick, local_x0, local_y, dst);
        }

        // 4. Celebratory confetti shower on lap completion / race finish.
        if self.celebration_ticks > 0 {
            draw_confetti_row(vp, self.tick, local_x0, local_y, dst);
        }

        // 5. Crisp per-viewport micro-HUD (rank, lap, record badge, traffic light, marshal).
        self.draw_viewport_hud_row(vp, kart, local_x0, local_y, dst);
    }

    fn collect_projected_sprites(&self, cam: Mode7Camera) -> ViewportSprites {
        let mut out = ViewportSprites::empty();

        let mut push = |spr: Option<ProjectedSprite>| {
            if let Some(s) = spr {
                if out.count < MAX_VISIBLE_SPRITES {
                    out.sprites[out.count] = s;
                    out.count += 1;
                }
            }
        };

        // All karts (including the viewport's own player kart) and their trailing held items
        // projected through the same camera.
        let bob = ((self.tick / 6) & 1) as u8;
        for (slot, k) in self.karts.iter().enumerate() {
            let is_player = slot == cam.vp.kart_slot;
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
                SpriteKind::Kart(slot as u8),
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

        // Active hazards (bananas & shells, including drop-arcs and post-hit flings).
        for hazard in self.hazards.iter().flatten() {
            let (size, kind) = match hazard.kind() {
                HazardKind::Banana => (10, SpriteKind::Banana),
                HazardKind::BadgerShell => (9, SpriteKind::BadgerShell),
                HazardKind::RedShell => (9, SpriteKind::RedShell),
            };
            push(cam.project(
                hazard.x_texel(),
                hazard.y_texel(),
                size,
                size,
                hazard.z_lift(),
                kind,
            ));
        }

        // Start/finish overhead gantry arch.
        if let Some((spr, span)) = cam.project_gantry(self.track.finish_gantry()) {
            out.gantry = Some(span);
            push(Some(spr));
        }

        // Cheering spectator clusters flanking the start/finish straight.
        for stand in self.track.spectators() {
            push(cam.project(
                stand.x,
                stand.y,
                SPECTATOR_BASE_W,
                SPECTATOR_BASE_H,
                0,
                SpriteKind::Spectators(stand.variant),
            ));
        }

        // Trackside scenery props.
        for prop in self.track.props() {
            push(cam.project(prop.x, prop.y, 20, 26, 0, SpriteKind::Prop(prop.variant)));
        }

        // Insertion sort back-to-front (largest depth drawn first).
        for i in 1..out.count {
            let cur = out.sprites[i];
            let mut j = i;
            while j > 0 && out.sprites[j - 1].depth < cur.depth {
                out.sprites[j] = out.sprites[j - 1];
                j -= 1;
            }
            out.sprites[j] = cur;
        }

        out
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
            match kart.lap_status() {
                LapStatus::Racing { lap } => {
                    draw_lap_badge_row(local_x0, local_y, pill_x + 16, 6, lap, TOTAL_LAPS, dst);
                }
                LapStatus::Finished { .. } => {
                    draw_finish_badge_row(local_x0, local_y, pill_x + 18, 6, dst);
                }
            }
        }

        // Sub-pill badge below rank/lap: finish countdown for racers still on track, otherwise
        // brief "REC!" gold badge for P1 on a new best lap record (never overlapping).
        if (16..24).contains(&local_y) {
            if let Some(secs) = self.finish_countdown_secs.filter(|_| !kart.finished()) {
                draw_finish_countdown_row(local_x0, local_y, pill_x, 16, secs, dst);
            } else if self.new_record_ticks > 0 && vp.kart_slot == 0 && ((self.tick / 6) & 1) == 0 {
                draw_record_badge_row(local_x0, local_y, pill_x, 16, dst);
            }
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
    fn draw_billboard_sprites_row(
        &self,
        projected: &ViewportSprites,
        cam: Mode7Camera,
        local_x0: u32,
        local_y: u32,
        theme: &TrackTheme,
        dst: &mut [Color],
    ) {
        let row_y = local_y as i32;
        let row_x0 = local_x0 as i32;
        let row_x1 = row_x0 + (dst.len() as i32);
        let track_id = self.track.id();
        let celebrating = self.celebration_ticks > 0;

        for spr in projected.as_slice() {
            if matches!(spr.kind, SpriteKind::FinishGantry) {
                if let Some(gantry) = projected.gantry {
                    draw_finish_gantry_row(
                        gantry,
                        row_x0,
                        row_x1,
                        row_y,
                        track_id,
                        theme,
                        self.countdown_stage,
                        self.tick,
                        dst,
                    );
                }
                continue;
            }

            // Ground shadow beneath karts, hovering held items, and track hazards (`ground_y`).
            let shadow_spec = match spr.kind {
                SpriteKind::Kart(_) if row_y >= spr.ground_y - 2 && row_y <= spr.ground_y + 1 => {
                    Some(((spr.half_w / 8).max(1), 140u8))
                }
                SpriteKind::HeldItem(_) if row_y >= spr.ground_y - 1 && row_y <= spr.ground_y => {
                    Some(((spr.half_w / 3).max(1), 110u8))
                }
                SpriteKind::Banana | SpriteKind::BadgerShell | SpriteKind::RedShell
                    if row_y >= spr.ground_y - 1 && row_y <= spr.ground_y + 1 =>
                {
                    Some(((spr.half_w / 5).max(1), 145u8))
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
            match spr.kind {
                SpriteKind::Kart(slot) => {
                    let slot_idx = usize::from(slot) % MAX_RACERS;
                    let is_player = slot_idx == cam.vp.kart_slot;
                    let sprite = KartSprite::for_camera(
                        &self.karts[slot_idx],
                        is_player,
                        cam.angle_u8,
                        self.tick,
                    );
                    for sx_px in x_min..x_max {
                        let u_norm = ((sx_px - left_x) * 16) / w_full;
                        if let Some(c) = sprite.pixel(u_norm, v_norm) {
                            dst[(sx_px - row_x0) as usize] = c;
                        }
                    }
                }
                SpriteKind::Spectators(variant) => {
                    let crowd = SpectatorCrowdSprite::for_track_variant(
                        track_id,
                        variant,
                        self.tick,
                        celebrating,
                    );
                    for sx_px in x_min..x_max {
                        let u_norm = ((sx_px - left_x) * 24) / w_full;
                        if let Some(c) = crowd.pixel(u_norm, v_norm, theme) {
                            dst[(sx_px - row_x0) as usize] = c;
                        }
                    }
                }
                other => {
                    for sx_px in x_min..x_max {
                        let u_norm = ((sx_px - left_x) * 16) / w_full;
                        if let Some(c) =
                            sample_billboard_pixel(other, u_norm, v_norm, theme, self.tick)
                        {
                            dst[(sx_px - row_x0) as usize] = c;
                        }
                    }
                }
            }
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

fn sample_billboard_pixel(
    kind: SpriteKind,
    u: i32,
    v: i32,
    theme: &TrackTheme,
    tick: u32,
) -> Option<Color> {
    match kind {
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
        SpriteKind::Banana => banana_peel_pixel(u, v),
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
        SpriteKind::Kart(_) | SpriteKind::Spectators(_) | SpriteKind::FinishGantry => None,
    }
}

/// Immutable procedural kart sprite view supporting rear, side, and front silhouettes.
#[derive(Clone, Copy)]
struct KartSprite {
    body: Color,
    trim: Color,
    character: RacerCharacter,
    variant: KartVariant,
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
        let loadout = kart.loadout();
        let (body, trim) = loadout.kart().colors();
        let view = if is_player {
            KartView::Rear
        } else {
            KartView::from_relative_angle(angle_diff_i8(kart.angle_u8(), cam_angle_u8))
        };
        Self {
            body,
            trim,
            character: loadout.character(),
            variant: loadout.kart(),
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

        if self.drifting != 0 && v >= 11 && (u <= 2 || u >= 13) {
            if self.drift_charge > 4 && v >= 12 && ((self.tick + u as u32) & 1) == 0 {
                return Some(if self.drift_charge >= 36 {
                    Color::rgb(255, 118, 22)
                } else if self.drift_charge >= 18 {
                    Color::rgb(64, 212, 255)
                } else {
                    Color::rgb(255, 246, 168)
                });
            }
            // Puffing tire drift smoke beside and behind the rear wheels.
            let puff = ((u + v + (self.tick as i32 / 2)) & 3) == 0;
            if puff && (u == 0 || u == 15 || v >= 14) {
                return Some(if ((u + self.tick as i32) & 1) == 0 {
                    Color::rgb(224, 230, 238)
                } else {
                    Color::rgb(176, 184, 198)
                });
            }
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
        let (suit, char_accent, fur_dark, fur_light) = self.character.palette();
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
        // Variant-specific rear silhouette details.
        if self.variant == KartVariant::AeroBolt && v == 7 && (3..=12).contains(&u) {
            return Some(if u == 3 || u == 12 {
                self.body
            } else {
                self.trim
            });
        }
        if self.variant == KartVariant::TrailBuggy && (4..=7).contains(&v) && (u == 4 || u == 11) {
            return Some(Color::rgb(142, 154, 170));
        }
        if self.variant == KartVariant::IronBadger && (6..=8).contains(&v) && (u == 3 || u == 12) {
            return Some(Color::rgb(212, 218, 228));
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
                return Some(fur_dark);
            }
            if v == 3 || v == 4 {
                return Some(if (7..=8).contains(&u) {
                    if self.character == RacerCharacter::Tank {
                        char_accent
                    } else {
                        fur_light
                    }
                } else {
                    suit
                });
            }
            if v == 7 && self.character == RacerCharacter::Bramble {
                return Some(char_accent);
            }
            return Some(if u == 6 || u == 9 {
                fur_dark
            } else {
                fur_light
            });
        }
        None
    }

    /// Side profile facing screen-right (mirrored for `SideLeft`).
    fn pixel_side(&self, u: i32, v: i32) -> Option<Color> {
        let (suit, char_accent, fur_dark, fur_light) = self.character.palette();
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
        if self.variant == KartVariant::AeroBolt && (7..=8).contains(&v) && (1..=3).contains(&u) {
            return Some(if v == 7 { self.trim } else { self.body });
        }
        if self.variant == KartVariant::TrailBuggy && v == 4 && (5..=10).contains(&u) {
            return Some(Color::rgb(142, 154, 170));
        }
        // Low wedge body extending from rear spoiler (u=2) to front nose (u=14).
        if (9..=12).contains(&v) && (2..=14).contains(&u) {
            if v == 9 && u >= 12 && self.variant != KartVariant::IronBadger {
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
                return Some(fur_dark);
            }
            if (5..=6).contains(&v) && (9..=10).contains(&u) {
                return Some(if self.character == RacerCharacter::Frost {
                    char_accent
                } else {
                    Color::rgb(26, 30, 42)
                });
            }
            if v <= 5 {
                return Some(suit);
            }
            return Some(if u == 7 { fur_dark } else { fur_light });
        }
        None
    }

    /// Head-on front view (when a rival spins out or faces the camera).
    fn pixel_front(&self, u: i32, v: i32) -> Option<Color> {
        let (suit, char_accent, fur_dark, fur_light) = self.character.palette();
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
        // Driver helmet + visor facing forward.
        if (2..=7).contains(&v) && (5..=10).contains(&u) {
            if v == 2 && (u == 5 || u == 10) {
                return Some(fur_dark);
            }
            if (4..=5).contains(&v) && (6..=9).contains(&u) {
                return Some(if self.character == RacerCharacter::Frost {
                    char_accent
                } else {
                    Color::rgb(24, 30, 44)
                });
            }
            return Some(if v <= 3 { suit } else { fur_light });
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
    const DIGITS: [[u8; 5]; 10] = [
        [0b111, 0b101, 0b101, 0b101, 0b111], // 0
        [0b010, 0b110, 0b010, 0b010, 0b111], // 1
        [0b111, 0b001, 0b111, 0b100, 0b111], // 2
        [0b111, 0b001, 0b111, 0b001, 0b111], // 3
        [0b101, 0b101, 0b111, 0b001, 0b001], // 4
        [0b111, 0b100, 0b111, 0b001, 0b111], // 5
        [0b111, 0b100, 0b111, 0b101, 0b111], // 6
        [0b111, 0b001, 0b001, 0b010, 0b010], // 7
        [0b111, 0b101, 0b111, 0b101, 0b111], // 8
        [0b111, 0b101, 0b111, 0b001, 0b111], // 9
    ];
    if local_y < y || local_y >= y + 5 {
        return;
    }
    let row_bits = DIGITS[usize::from(digit.min(9))][(local_y - y) as usize];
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

fn draw_finish_badge_row(local_x0: u32, local_y: u32, x: u32, y: u32, dst: &mut [Color]) {
    const GLYPHS: [[u8; 5]; 3] = [
        [0b111, 0b100, 0b110, 0b100, 0b100], // F
        [0b111, 0b010, 0b010, 0b010, 0b111], // I
        [0b101, 0b111, 0b111, 0b101, 0b101], // N
    ];
    if local_y < y || local_y >= y + 5 {
        return;
    }
    let row = (local_y - y) as usize;
    let gold = Color::rgb(255, 224, 68);
    let x_end = local_x0 + dst.len() as u32;
    for (g_idx, glyph) in GLYPHS.iter().enumerate() {
        let gx = x + (g_idx as u32) * 5;
        let bits = glyph[row];
        for col in 0..3u32 {
            if ((bits >> (2 - col)) & 1) != 0 {
                let px = gx + col;
                if px >= local_x0 && px < x_end {
                    dst[(px - local_x0) as usize] = gold;
                }
            }
        }
    }
}

fn draw_finish_countdown_row(
    local_x0: u32,
    local_y: u32,
    x: u32,
    y: u32,
    secs: u8,
    dst: &mut [Color],
) {
    const S_GLYPH: [u8; 5] = [0b011, 0b100, 0b010, 0b001, 0b110];
    let badge_w = 20u32;
    draw_hud_pill_row(local_x0, local_y, x, y, badge_w, 8, dst);
    if local_y < y + 1 || local_y >= y + 6 {
        return;
    }
    let clamped = secs.min(99);
    let tens = clamped / 10;
    let ones = clamped % 10;
    let color = if clamped <= 10 {
        Color::rgb(255, 84, 72)
    } else {
        Color::rgb(255, 206, 64)
    };
    draw_digit_row(local_x0, local_y, x + 3, y + 1, tens, color, dst);
    draw_digit_row(local_x0, local_y, x + 8, y + 1, ones, color, dst);
    let row = (local_y - (y + 1)) as usize;
    let x_end = local_x0 + dst.len() as u32;
    for col in 0..3u32 {
        if ((S_GLYPH[row] >> (2 - col)) & 1) != 0 {
            let px = x + 13 + col;
            if px >= local_x0 && px < x_end {
                dst[(px - local_x0) as usize] = color;
            }
        }
    }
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

/// Grounded 16×16 banana peel sprite with high-contrast dark outline so dropped bananas
/// remain unmistakably readable against asphalt, sand, snow, and night tracks.
const BANANA_PEEL_SPRITE: [&[u8; 16]; 16] = [
    b"................",
    b"......oooo......",
    b".....oBBBBoo....",
    b".....oBYYBBo....",
    b"......oYYo......",
    b".....oYHHYo.....",
    b"....oYHHYYGo....",
    b"....oYHYYGGo....",
    b"...oYHYYYYGGo...",
    b"..oYYHYYYYGGoo..",
    b".oYYoYHHYYGoYYo.",
    b"oYYo.oYYYYo.oGGo",
    b"oGGo.oYGGGo.oGGo",
    b".oo..oGGGGoo.oo.",
    b"......oooo......",
    b"................",
];

#[inline]
const fn banana_peel_pixel(u: i32, v: i32) -> Option<Color> {
    if u < 0 || u >= 16 || v < 0 || v >= 16 {
        return None;
    }
    match BANANA_PEEL_SPRITE[v as usize][u as usize] {
        b'o' => Some(Color::rgb(28, 22, 18)),
        b'B' => Some(Color::rgb(112, 68, 26)),
        b'H' => Some(Color::rgb(255, 252, 148)),
        b'Y' => Some(Color::rgb(255, 226, 36)),
        b'G' => Some(Color::rgb(218, 168, 20)),
        _ => None,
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
    let d2 = dx * dx + dy * dy;
    if d2 > 36 {
        return None;
    }
    if d2 > 26 {
        return Some(Color::rgb(22, 24, 32));
    }
    if dy < -1 && dx.abs() <= 2 {
        Some(highlight)
    } else if dy >= 3 {
        Some(rim)
    } else {
        Some(body)
    }
}

/// Bold 40×6 pixel lettering (`"FINISH"`) centered on the start/finish overhead gantry banner.
const FINISH_TEXT_ROWS: [&[u8; 40]; 6] = [
    b"FFFFF..IIIII..N...N..IIIII..SSSSS..H...H",
    b"F........I....NN..N....I....S......H...H",
    b"FFFF.....I....N.N.N....I....SSSSS..HHHHH",
    b"F........I....N..NN....I........S..H...H",
    b"F........I....N...N....I........S..H...H",
    b"F......IIIII..N...N..IIIII..SSSSS..H...H",
];

#[allow(clippy::too_many_arguments)]
fn draw_finish_gantry_row(
    g: ProjectedGantry,
    row_x0: i32,
    row_x1: i32,
    row_y: i32,
    track_id: TrackId,
    theme: &TrackTheme,
    countdown_stage: u8,
    tick: u32,
    dst: &mut [Color],
) {
    let min_top = g.top_y0.min(g.top_y1);
    let max_gnd = g.ground_y0.max(g.ground_y1);
    if row_y < min_top || row_y >= max_gnd {
        return;
    }
    let x_min = g.sx0.max(row_x0);
    let x_max = (g.sx1 + 1).min(row_x1);
    if x_min >= x_max {
        return;
    }
    let span = i64::from((g.sx1 - g.sx0).max(1));
    let d_top = i64::from(g.top_y1 - g.top_y0);
    let d_bar = i64::from(g.bar_bot_y1 - g.bar_bot_y0);
    let d_gnd = i64::from(g.ground_y1 - g.ground_y0);
    let d_u = i64::from(g.u1_q8 - g.u0_q8);

    for px in x_min..x_max {
        let dx = i64::from(px - g.sx0);
        let top_y = g.top_y0 + ((dx * d_top) / span) as i32;
        let ground_y = g.ground_y0 + ((dx * d_gnd) / span) as i32;
        if row_y < top_y || row_y >= ground_y {
            continue;
        }
        let bar_bot_y = g.bar_bot_y0 + ((dx * d_bar) / span) as i32;
        let u_q8 = (g.u0_q8 + ((dx * d_u) / span) as i32).clamp(0, 256);

        let color = if row_y < bar_bot_y {
            let bu = ((u_q8 * 64) / 257).clamp(0, 63);
            let bar_h = (bar_bot_y - top_y).max(1);
            let bv = (((row_y - top_y) * 12) / bar_h).clamp(0, 11);
            Some(finish_gantry_banner_pixel(
                bu,
                bv,
                track_id,
                theme,
                countdown_stage,
                tick,
            ))
        } else if u_q8 <= 20 || u_q8 >= 236 {
            let pillar_h = (ground_y - bar_bot_y).max(1);
            let pv = (((row_y - bar_bot_y) * 16) / pillar_h).clamp(0, 15);
            let edge = u_q8 <= 3
                || u_q8 >= 253
                || (18..=20).contains(&u_q8)
                || (236..=238).contains(&u_q8);
            Some(if edge || pv >= 14 {
                Color::rgb(26, 30, 42)
            } else if matches!(track_id, TrackId::StarlightRaceway) {
                if (((pv >> 1) + (tick as i32 / 6)) & 1) == 0 {
                    theme.curb_a
                } else {
                    theme.curb_b
                }
            } else if (pv & 2) == 0 {
                theme.curb_a
            } else {
                theme.curb_b
            })
        } else {
            None
        };

        if let Some(c) = color {
            dst[(px - row_x0) as usize] = c;
        }
    }
}

#[inline]
const fn finish_gantry_banner_pixel(
    bu: i32,
    bv: i32,
    track_id: TrackId,
    theme: &TrackTheme,
    countdown_stage: u8,
    tick: u32,
) -> Color {
    // Top truss: integrated 3-lamp countdown traffic light during 3-2-1-GO!, otherwise chasing
    // track-themed stadium lamps (with snowdrift frost on Frost Lake).
    if bv == 0 {
        if countdown_stage > 0 && countdown_stage <= 4 {
            let lamp_idx = if bu >= 16 && bu <= 22 {
                Some(0u8)
            } else if bu >= 29 && bu <= 35 {
                Some(1u8)
            } else if bu >= 42 && bu <= 48 {
                Some(2u8)
            } else {
                None
            };
            if let Some(lamp) = lamp_idx {
                return if countdown_stage == 4 {
                    Color::rgb(48, 242, 92)
                } else if lamp < countdown_stage {
                    Color::rgb(248, 48, 48)
                } else {
                    Color::rgb(64, 36, 36)
                };
            }
            return Color::rgb(26, 30, 42);
        }
        let lamp_slot = (bu & 7) == 3 || (bu & 7) == 4;
        let lit = (((bu >> 3) + (tick as i32 / 6)) & 1) == 0;
        if lamp_slot && lit {
            return match track_id {
                TrackId::BadgerCircuit => Color::rgb(255, 232, 120),
                TrackId::DuneDrift => Color::rgb(255, 198, 72),
                TrackId::FrostLake => Color::rgb(148, 238, 255),
                TrackId::StarlightRaceway => {
                    if ((bu >> 3) & 1) == 0 {
                        Color::rgb(72, 244, 255)
                    } else {
                        Color::rgb(255, 72, 212)
                    }
                }
            };
        }
        if matches!(track_id, TrackId::FrostLake) && ((bu & 3) != 0) {
            return Color::rgb(238, 248, 255);
        }
        return Color::rgb(34, 40, 56);
    }
    // Bottom dark steel beam.
    if bv == 11 {
        return Color::rgb(26, 30, 42);
    }
    // High-contrast top and bottom checkered racing stripes (with Frost Lake snow trim).
    if bv == 1 || bv == 10 {
        if bv == 1 && matches!(track_id, TrackId::FrostLake) && ((bu + 1) & 7) < 3 {
            return Color::rgb(240, 248, 255);
        }
        return if (((bu >> 1) ^ bv) & 1) == 0 {
            Color::rgb(244, 246, 252)
        } else {
            Color::rgb(22, 24, 34)
        };
    }
    // Left & right checkered racing flags.
    if bu < 10 || bu >= 54 {
        return if (((bu >> 1) ^ (bv >> 1)) & 1) == 0 {
            Color::rgb(244, 246, 252)
        } else {
            Color::rgb(22, 24, 34)
        };
    }
    // Vertical accent trim framing the center signboard.
    if bu == 10 || bu == 53 {
        if matches!(track_id, TrackId::StarlightRaceway) && ((tick / 4) & 1) == 1 {
            return theme.curb_b;
        }
        return theme.curb_a;
    }
    // Centered "FINISH" lettering on dark stadium signboard.
    if bv >= 3
        && bv <= 8
        && bu >= 12
        && bu <= 51
        && FINISH_TEXT_ROWS[(bv - 3) as usize][(bu - 12) as usize] != b'.'
    {
        return Color::rgb(248, 250, 255);
    }
    match track_id {
        TrackId::DuneDrift => Color::rgb(46, 32, 24),
        TrackId::FrostLake => Color::rgb(22, 38, 64),
        TrackId::StarlightRaceway => Color::rgb(18, 14, 42),
        TrackId::BadgerCircuit => Color::rgb(22, 28, 46),
    }
}

/// Animated `24×16` pixel-art cheering spectator cluster (3 fans + waving pennant + track rail).
#[derive(Clone, Copy)]
struct SpectatorCrowdSprite {
    frame: usize,
    track_id: TrackId,
    shirt_a: Color,
    shirt_b: Color,
    shirt_c: Color,
    hat_a: Color,
    hat_b: Color,
    flag: Color,
}

impl SpectatorCrowdSprite {
    /// 2-frame alternating cheering & jumping animation (`24×16` texels).
    const FRAMES: [&'static [&'static [u8; 24]; 16]; 2] = [
        // Frame 0: Outer fans jump with arms raised high; center fan waves pennant flag.
        &[
            b".S....S........F.S....S.",
            b".SSKKSS..FFFF..P.SSKKSS.",
            b"..KHHK...FFFF..P..KHHK..",
            b"..KSSK....KK...P..KSSK..",
            b"..KAAK...KCCK.SP..KBBK..",
            b"..KAAK...KSSKSS...KBBK..",
            b"..KAAK..SKDDKK....KBBK..",
            b"..KAAK..KDDDDK....KBBK..",
            b"..KKKK...KDDK.....KKKK..",
            b"..KPPK...KDDK.....KPPK..",
            b"..KPPK...KKKK.....KPPK..",
            b"..KKKK...KPPK.....KKKK..",
            b"KKKKKKKKKKKKKKKKKKKKKKKK",
            b"KWWWWWKKWWWWWKKWWWWWKKWK",
            b"KRRRRRKKRRRRRKKRRRRRKKRK",
            b"KKKKKKKKKKKKKKKKKKKKKKKK",
        ],
        // Frame 1: Center fan jumps with arms raised; left fan waves pennant flag.
        &[
            b".........S....S.........",
            b".FFFF....SSKKSS.........",
            b".FFFF..P..KCCK...KK.....",
            b"...KK..P..KSSK..KHHK....",
            b"..KHHK.P..KDDK..KSSK....",
            b"..KSSKSP..KDDK.SKBBKS...",
            b".SKAAKK...KDDK..KBBK....",
            b"..KAAK....KDDK..KBBK....",
            b"..KAAK....KKKK..KBBK....",
            b"..KKKK....KPPK..KKKK....",
            b"..KPPK....KPPK..KPPK....",
            b"..KPPK....KKKK..KPPK....",
            b"KKKKKKKKKKKKKKKKKKKKKKKK",
            b"KWWWWWKKWWWWWKKWWWWWKKWK",
            b"KRRRRRKKRRRRRKKRRRRRKKRK",
            b"KKKKKKKKKKKKKKKKKKKKKKKK",
        ],
    ];

    #[must_use]
    const fn for_track_variant(
        track_id: TrackId,
        variant: u8,
        tick: u32,
        celebrating: bool,
    ) -> Self {
        let rate = if celebrating { 3 } else { 6 };
        let frame = (((tick / rate) + variant as u32) & 1) as usize;
        let (shirt_a, shirt_b, shirt_c, hat_a, hat_b, mut flag) = match track_id {
            TrackId::DuneDrift => match variant & 1 {
                0 => (
                    Color::rgb(224, 96, 36),
                    Color::rgb(38, 164, 168),
                    Color::rgb(242, 186, 48),
                    Color::rgb(244, 224, 176),
                    Color::rgb(232, 142, 48),
                    Color::rgb(244, 198, 48),
                ),
                _ => (
                    Color::rgb(196, 68, 48),
                    Color::rgb(236, 174, 52),
                    Color::rgb(46, 152, 132),
                    Color::rgb(246, 232, 192),
                    Color::rgb(196, 68, 48),
                    Color::rgb(48, 206, 198),
                ),
            },
            TrackId::FrostLake => match variant & 1 {
                0 => (
                    Color::rgb(44, 128, 224),
                    Color::rgb(214, 52, 74),
                    Color::rgb(52, 176, 148),
                    Color::rgb(240, 248, 255),
                    Color::rgb(214, 52, 74),
                    Color::rgb(138, 232, 255),
                ),
                _ => (
                    Color::rgb(132, 86, 218),
                    Color::rgb(52, 168, 224),
                    Color::rgb(224, 82, 96),
                    Color::rgb(164, 224, 255),
                    Color::rgb(240, 248, 255),
                    Color::rgb(244, 248, 255),
                ),
            },
            TrackId::StarlightRaceway => match variant & 1 {
                0 => (
                    Color::rgb(232, 56, 184),
                    Color::rgb(44, 212, 242),
                    Color::rgb(148, 72, 238),
                    Color::rgb(56, 236, 248),
                    Color::rgb(248, 72, 192),
                    Color::rgb(72, 248, 255),
                ),
                _ => (
                    Color::rgb(56, 232, 156),
                    Color::rgb(238, 74, 176),
                    Color::rgb(72, 164, 248),
                    Color::rgb(250, 212, 64),
                    Color::rgb(72, 244, 255),
                    Color::rgb(255, 78, 214),
                ),
            },
            TrackId::BadgerCircuit => match variant & 3 {
                0 => (
                    Color::rgb(228, 48, 52),
                    Color::rgb(48, 122, 232),
                    Color::rgb(244, 192, 40),
                    Color::rgb(244, 192, 40),
                    Color::rgb(228, 48, 52),
                    Color::rgb(244, 192, 40),
                ),
                1 => (
                    Color::rgb(48, 192, 82),
                    Color::rgb(168, 76, 224),
                    Color::rgb(242, 124, 38),
                    Color::rgb(48, 122, 232),
                    Color::rgb(48, 192, 82),
                    Color::rgb(48, 224, 242),
                ),
                2 => (
                    Color::rgb(44, 196, 228),
                    Color::rgb(228, 48, 52),
                    Color::rgb(138, 214, 52),
                    Color::rgb(242, 124, 38),
                    Color::rgb(244, 192, 40),
                    Color::rgb(232, 64, 168),
                ),
                _ => (
                    Color::rgb(244, 192, 40),
                    Color::rgb(232, 64, 168),
                    Color::rgb(48, 122, 232),
                    Color::rgb(168, 76, 224),
                    Color::rgb(44, 196, 228),
                    Color::rgb(48, 192, 82),
                ),
            },
        };
        // Neon glowstick pulse on Starlight Raceway.
        if matches!(track_id, TrackId::StarlightRaceway) && ((tick / 4) & 1) == 1 {
            flag = Color::rgb(96, 255, 164);
        }
        Self {
            frame,
            track_id,
            shirt_a,
            shirt_b,
            shirt_c,
            hat_a,
            hat_b,
            flag,
        }
    }

    #[must_use]
    const fn pixel(self, u: i32, v: i32, theme: &TrackTheme) -> Option<Color> {
        if u < 0 || u >= 24 || v < 0 || v >= 16 {
            return None;
        }
        // Snow-capped top rail edge on Frost Lake.
        if matches!(self.track_id, TrackId::FrostLake) && v == 12 && ((u & 3) != 0) {
            return Some(Color::rgb(238, 248, 255));
        }
        match Self::FRAMES[self.frame][v as usize][u as usize] {
            b'K' => Some(Color::rgb(22, 24, 34)),
            b'S' => Some(Color::rgb(248, 206, 162)),
            b'H' => Some(self.hat_a),
            b'C' => Some(self.hat_b),
            b'A' => Some(self.shirt_a),
            b'D' => Some(self.shirt_b),
            b'B' => Some(self.shirt_c),
            b'F' => Some(self.flag),
            b'P' => Some(Color::rgb(52, 62, 88)),
            b'W' => Some(Color::rgb(244, 246, 250)),
            b'R' => Some(theme.curb_a),
            _ => None,
        }
    }
}

/// Crisp SNES-style edge speedlines during Turbo boost or Super Star invincibility.
fn draw_boost_speedlines_row(
    vp: Viewport,
    horizon_y: u32,
    tick: u32,
    local_x0: u32,
    local_y: u32,
    dst: &mut [Color],
) {
    if local_y < horizon_y / 2 || ((local_y + tick * 3) & 7) != 0 {
        return;
    }
    let streak_len = (10 + ((local_y + tick) & 5)).min(vp.w / 6);
    let x_end = local_x0 + dst.len() as u32;
    let streak_color = Color::rgb(236, 248, 255);

    // Left edge streak.
    let ls = local_x0;
    let le = x_end.min(streak_len);
    for px in ls..le {
        let i = (px - local_x0) as usize;
        dst[i] = blend_color(dst[i], streak_color, 175);
    }

    // Right edge streak.
    let r_start = vp.w.saturating_sub(streak_len);
    let rs = local_x0.max(r_start);
    let re = x_end.min(vp.w);
    for px in rs..re {
        let i = (px - local_x0) as usize;
        dst[i] = blend_color(dst[i], streak_color, 175);
    }
}

/// Deterministic zero-heap confetti shower rendered on lap completion and race finish.
fn draw_confetti_row(vp: Viewport, tick: u32, local_x0: u32, local_y: u32, dst: &mut [Color]) {
    const PALETTE: [Color; 6] = [
        Color::rgb(242, 56, 72),
        Color::rgb(244, 198, 44),
        Color::rgb(56, 228, 248),
        Color::rgb(64, 232, 98),
        Color::rgb(248, 78, 188),
        Color::rgb(248, 250, 255),
    ];
    let max_y = ((vp.h * 3) / 4).max(1);
    if local_y >= max_y || vp.w < 8 {
        return;
    }
    let x_end = local_x0 + dst.len() as u32;
    for i in 0..24u32 {
        let py = (tick * (2 + (i % 3)) + i * 19) % max_y;
        if local_y != py && local_y != py + 1 {
            continue;
        }
        let base_x = (i * 37 + 13) % vp.w;
        let sway = (((tick as i32 + (i as i32) * 5) / 3) & 7) - 4;
        let px0 = (base_x as i32 + sway).clamp(0, (vp.w as i32) - 2) as u32;
        let color = PALETTE[(i as usize) % PALETTE.len()];
        for dx in 0..2u32 {
            let px = px0 + dx;
            if px >= local_x0 && px < x_end {
                dst[(px - local_x0) as usize] = color;
            }
        }
    }
}

/// Compact `"REC!"` gold badge drawn below P1's rank/lap pill after setting a new best lap.
fn draw_record_badge_row(local_x0: u32, local_y: u32, x: u32, y: u32, dst: &mut [Color]) {
    const GLYPHS: [[u8; 5]; 4] = [
        [0b110, 0b101, 0b110, 0b101, 0b101], // R
        [0b111, 0b100, 0b110, 0b100, 0b111], // E
        [0b111, 0b100, 0b100, 0b100, 0b111], // C
        [0b010, 0b010, 0b010, 0b000, 0b010], // !
    ];
    let badge_w = 22u32;
    draw_hud_pill_row(local_x0, local_y, x, y, badge_w, 8, dst);
    if local_y < y + 1 || local_y >= y + 6 {
        return;
    }
    let row = (local_y - (y + 1)) as usize;
    let gold = Color::rgb(255, 214, 48);
    let x_end = local_x0 + dst.len() as u32;
    for (g_idx, glyph) in GLYPHS.iter().enumerate() {
        let gx = x + 3 + (g_idx as u32) * 4;
        let bits = glyph[row];
        for col in 0..3u32 {
            if ((bits >> (2 - col)) & 1) != 0 {
                let px = gx + col;
                if px >= local_x0 && px < x_end {
                    dst[(px - local_x0) as usize] = gold;
                }
            }
        }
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
    use crate::entity::{racer_kart_colors, ControllerKind};

    const TEST_RANKS: [u8; MAX_RACERS] = [1, 2, 3, 4, 5, 6, 7, 8];

    fn test_karts(track: &TrackMap, human_gamepads: usize) -> [Kart; MAX_RACERS] {
        core::array::from_fn(|i| {
            let ctrl = if human_gamepads == 0 && i == 0 {
                ControllerKind::Keyboard
            } else if i < human_gamepads {
                ControllerKind::Gamepad(i as u8)
            } else {
                ControllerKind::Cpu
            };
            Kart::on_grid(i as u8, ctrl, track, 0)
        })
    }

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
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let base_karts = test_karts(&track, 0);
        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];

        let empty_scene = RaceScene::new(&track, &base_karts, TEST_RANKS, &hazards, &cds, 0, 0, 1);
        let vp_1p = Viewport {
            x: 0,
            y: 0,
            w: SURFACE_WIDTH,
            h: SURFACE_HEIGHT,
            kart_slot: 0,
        };
        let empty_projected =
            empty_scene.collect_projected_sprites(Mode7Camera::trailing(vp_1p, &base_karts[0]));
        assert!(
            !empty_projected
                .as_slice()
                .iter()
                .any(|s| matches!(s.kind, SpriteKind::HeldItem(_))),
            "no held item sprite should be emitted when karts hold nothing"
        );

        let mut empty_top_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        empty_scene.sample_row(0, 4, &mut empty_top_row);

        let mut karts = base_karts;
        karts[0].collect_item(ItemKind::TurboBerry);
        karts[1].collect_item(ItemKind::Banana);
        let held_scene = RaceScene::new(&track, &karts, TEST_RANKS, &hazards, &cds, 0, 0, 1);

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
            let projected = held_scene.collect_projected_sprites(cam);
            let player = projected
                .as_slice()
                .iter()
                .find(|s| matches!(s.kind, SpriteKind::Kart(0)))
                .expect("player kart must be projected");
            let held = projected
                .as_slice()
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
        use crate::math::POS_SHIFT;
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let mut karts = test_karts(&track, 0);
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
        let scene = RaceScene::new(&track, &karts, TEST_RANKS, &hazards, &cds, 0, 0, 1);

        let vp = Viewport {
            x: 0,
            y: 0,
            w: SURFACE_WIDTH,
            h: SURFACE_HEIGHT,
            kart_slot: 0,
        };
        let cam = Mode7Camera::trailing(vp, &karts[0]);
        let projected = scene.collect_projected_sprites(cam);

        let player = projected
            .as_slice()
            .iter()
            .find(|s| matches!(s.kind, SpriteKind::Kart(0)))
            .expect("player kart must be projected through Mode7Camera");
        let rival = projected
            .as_slice()
            .iter()
            .find(|s| matches!(s.kind, SpriteKind::Kart(1)))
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
                character: RacerCharacter::Frost,
                variant: KartVariant::AeroBolt,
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
        use crate::math::POS_SHIFT;
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let mut karts = test_karts(&track, 0);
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
        let scene = RaceScene::new(&track, &karts, TEST_RANKS, &hazards, &cds, 0, 0, 1);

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
        use crate::entity::{KartInput, RaceClass, RacePace};
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let mut karts = test_karts(&track, 2);
        let reverse = KartInput::new(0, false, true, false, false);
        let forward = KartInput::new(0, true, false, false, false);
        for _ in 0..20 {
            karts[0].step(reverse, &track, RaceClass::Cc100, RacePace::STANDARD);
            karts[1].step(forward, &track, RaceClass::Cc100, RacePace::STANDARD);
        }
        assert!(karts[0].is_wrong_way());
        assert!(!karts[1].is_wrong_way());

        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];
        let scene = RaceScene::new(&track, &karts, TEST_RANKS, &hazards, &cds, 5, 0, 2);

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
    fn banana_hazard_renders_visibly_ahead_of_player_kart_until_impact() {
        use crate::entity::{KartInput, RaceClass, RacePace};
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let karts = test_karts(&track, 0);

        // Drive a temporary clone forward so its dropped banana lands ~10 texels ahead of P0.
        let mut ahead = karts[0];
        let throttle = KartInput::new(0, true, false, false, false);
        for _ in 0..24 {
            ahead.step(throttle, &track, RaceClass::Cc100, RacePace::STANDARD);
        }
        let mut banana = Hazard::dropped_banana(&ahead);
        while !banana.is_active() {
            assert!(banana.advance(&track));
        }
        let mut hazards = [None; MAX_HAZARDS];
        hazards[0] = Some(banana);
        let cds = [0u16; MAX_ITEM_BOXES];

        let scene = RaceScene::new(&track, &karts, TEST_RANKS, &hazards, &cds, 10, 0, 1);
        let vp = Viewport {
            x: 0,
            y: 0,
            w: SURFACE_WIDTH,
            h: SURFACE_HEIGHT,
            kart_slot: 0,
        };
        let cam = Mode7Camera::trailing(vp, &karts[0]);
        let projected = scene.collect_projected_sprites(cam);
        let player = projected
            .as_slice()
            .iter()
            .find(|s| matches!(s.kind, SpriteKind::Kart(0)))
            .expect("player kart must project");
        let peel = projected
            .as_slice()
            .iter()
            .find(|s| matches!(s.kind, SpriteKind::Banana))
            .expect("banana ahead of player must project");

        let player_top = player.bottom_y - player.height;
        let peel_top = peel.bottom_y - peel.height;
        assert!(
            peel_top < player_top,
            "banana ahead of player must peek clearly above the player kart ({peel_top} < {player_top})"
        );

        let peel_yellow = Color::rgb(255, 226, 36);
        let peel_outline = Color::rgb(28, 22, 18);
        let mut yellow_px = 0usize;
        let mut outline_px = 0usize;
        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        for y in peel_top.max(0) as u32..player_top.max(0) as u32 {
            scene.sample_row(0, y, &mut row);
            let x0 = (peel.sx - peel.half_w).max(0) as usize;
            let x1 = (peel.sx + peel.half_w).min(SURFACE_WIDTH as i32) as usize;
            for &c in &row[x0..x1] {
                if c == peel_yellow {
                    yellow_px += 1;
                } else if c == peel_outline {
                    outline_px += 1;
                }
            }
        }
        assert!(
            yellow_px >= 8 && outline_px >= 6,
            "banana must render high-contrast yellow ({yellow_px}) and outline ({outline_px}) pixels above the player kart"
        );
    }

    #[test]
    fn shared_minimap_renders_in_1p_2p_and_4p_with_expected_placement() {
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
            let karts = test_karts(&track, usize::from(human_count));
            let scene = RaceScene::new(
                &track,
                &karts,
                TEST_RANKS,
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
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let karts = test_karts(&track, 4);
        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];
        let scene = RaceScene::new(&track, &karts, TEST_RANKS, &hazards, &cds, 0, 0, 4);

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

    #[test]
    fn finish_gantry_and_cheering_spectators_render_on_start_straight() {
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let karts = test_karts(&track, 0);
        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];
        let scene = RaceScene::new(&track, &karts, TEST_RANKS, &hazards, &cds, 0, 0, 1);

        let vp = Viewport {
            x: 0,
            y: 0,
            w: SURFACE_WIDTH,
            h: SURFACE_HEIGHT,
            kart_slot: 0,
        };
        let cam = Mode7Camera::trailing(vp, &karts[0]);
        let projected = scene.collect_projected_sprites(cam);

        assert!(
            projected.gantry.is_some()
                && projected
                    .as_slice()
                    .iter()
                    .any(|s| matches!(s.kind, SpriteKind::FinishGantry)),
            "finish gantry must project ahead of the starting grid"
        );
        let left_spectators = projected
            .as_slice()
            .iter()
            .filter(|s| {
                matches!(s.kind, SpriteKind::Spectators(_)) && s.sx < (SURFACE_WIDTH as i32 / 2)
            })
            .count();
        let right_spectators = projected
            .as_slice()
            .iter()
            .filter(|s| {
                matches!(s.kind, SpriteKind::Spectators(_)) && s.sx >= (SURFACE_WIDTH as i32 / 2)
            })
            .count();
        assert!(
            left_spectators >= 1 && right_spectators >= 1,
            "cheering spectators must be visible on both left ({left_spectators}) and right ({right_spectators}) sides"
        );

        // Verify overhead banner ("FINISH" white lettering on dark stadium signboard) renders in
        // the upper sky region above the road.
        let banner_bg = Color::rgb(22, 28, 46);
        let banner_letter = Color::rgb(248, 250, 255);
        let mut bg_px = 0usize;
        let mut letter_px = 0usize;
        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        for y in 18..58u32 {
            scene.sample_row(0, y, &mut row);
            for &c in &row[40..280] {
                if c == banner_bg {
                    bg_px += 1;
                } else if c == banner_letter {
                    letter_px += 1;
                }
            }
        }
        assert!(
            bg_px >= 200 && letter_px >= 80,
            "finish gantry banner must render signboard ({bg_px}) and FINISH lettering ({letter_px})"
        );

        // Verify cached frame rendering produces pixel-identical output to uncached rendering.
        let cache = scene.build_sprite_cache();
        let cached_scene = scene.with_sprite_cache(&cache);
        let mut uncached_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        let mut cached_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        for y in [24u32, 48, 96, 150] {
            scene.sample_row(0, y, &mut uncached_row);
            cached_scene.sample_row(0, y, &mut cached_row);
            assert_eq!(
                uncached_row, cached_row,
                "cached sprite scanline y={y} must match uncached rendering"
            );
        }

        // Verify spectators animate across ticks (cheering arms / waving flags) and cheer faster
        // during celebration mode.
        let theme = track.theme();
        let render_crowd = |track_id, tick, celebrating| {
            let spr = SpectatorCrowdSprite::for_track_variant(track_id, 0, tick, celebrating);
            let mut buf = [None; 24 * 16];
            for v in 0..16i32 {
                for u in 0..24i32 {
                    buf[(v * 24 + u) as usize] = spr.pixel(u, v, &theme);
                }
            }
            buf
        };
        let f0 = render_crowd(TrackId::BadgerCircuit, 0, false);
        let f1 = render_crowd(TrackId::BadgerCircuit, 6, false);
        assert!(f0.iter().filter(|c| c.is_some()).count() >= 180);
        assert_ne!(f0, f1, "cheering spectators must animate across ticks");
        assert_ne!(
            render_crowd(TrackId::BadgerCircuit, 0, true),
            render_crowd(TrackId::BadgerCircuit, 3, true),
            "celebrating spectators must animate twice as fast"
        );
        assert_ne!(
            render_crowd(TrackId::FrostLake, 0, false),
            render_crowd(TrackId::StarlightRaceway, 0, false),
            "spectator crowds must reflect track-specific themes"
        );
    }

    #[test]
    fn gantry_countdown_lights_confetti_and_boost_speedlines_render() {
        use crate::track::TrackId;

        let track = TrackMap::generate(TrackId::FrostLake);
        let karts = test_karts(&track, 0);
        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];

        // Stage 4 ("GO!") must light the gantry top truss lamps bright green.
        let go_green = Color::rgb(48, 242, 92);
        let theme = track.theme();
        assert_eq!(
            finish_gantry_banner_pixel(18, 0, TrackId::FrostLake, &theme, 4, 0),
            go_green
        );
        assert_eq!(
            finish_gantry_banner_pixel(18, 0, TrackId::FrostLake, &theme, 1, 0),
            Color::rgb(248, 48, 48)
        );

        // Celebration confetti + boost speedlines must alter pixels visibly.
        let base_scene = RaceScene::new(&track, &karts, TEST_RANKS, &hazards, &cds, 12, 0, 1);
        let mut boost_karts = karts;
        boost_karts[0].trigger_boost(20);
        let hype_scene = RaceScene::new(&track, &boost_karts, TEST_RANKS, &hazards, &cds, 12, 0, 1)
            .with_celebration(60)
            .with_new_record(60);

        let mut base_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        let mut hype_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        let mut diff_px = 0usize;
        for y in 0..120u32 {
            base_scene.sample_row(0, y, &mut base_row);
            hype_scene.sample_row(0, y, &mut hype_row);
            for x in 0..SURFACE_WIDTH as usize {
                if base_row[x] != hype_row[x] {
                    diff_px += 1;
                }
            }
        }
        assert!(
            diff_px >= 60,
            "celebration confetti, boost speedlines, and REC! badge must render visibly (diff={diff_px})"
        );
    }

    #[test]
    fn finished_kart_renders_fin_badge_and_trailing_player_sees_countdown() {
        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let mut karts = test_karts(&track, 4);
        karts[0].mark_finished(1);
        let hazards = [None; MAX_HAZARDS];
        let cds = [0u16; MAX_ITEM_BOXES];

        let scene = RaceScene::new(&track, &karts, TEST_RANKS, &hazards, &cds, 0, 0, 4)
            .with_finish_countdown(Some(9));
        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        let fin_gold = Color::rgb(255, 224, 68);
        let urgent_red = Color::rgb(255, 84, 72);

        // P1 (top-left viewport) must render gold "FIN" in its top pill and NO countdown below.
        let mut p1_has_fin = false;
        for y in 6..11u32 {
            scene.sample_row(0, y, &mut row);
            if row[20..42].contains(&fin_gold) {
                p1_has_fin = true;
            }
        }
        assert!(
            p1_has_fin,
            "finished P1 viewport must render gold FIN badge"
        );

        for y in 17..22u32 {
            scene.sample_row(0, y, &mut row);
            assert!(
                !row[4..24].contains(&urgent_red),
                "finished P1 must not see finish countdown badge"
            );
        }

        // P2 (top-right viewport, x >= 161, pill docked top-right) must see urgent red "09s" countdown.
        let mut p2_has_countdown = false;
        for y in 17..22u32 {
            scene.sample_row(0, y, &mut row);
            if row[260..316].contains(&urgent_red) {
                p2_has_countdown = true;
            }
        }
        assert!(
            p2_has_countdown,
            "trailing P2 viewport must render urgent finish countdown pill"
        );
    }
}
