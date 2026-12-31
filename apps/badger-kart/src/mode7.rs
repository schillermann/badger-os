//! Pure `#![no_std]`, zero-heap SNES Mode-7 scanline renderer with parallax horizon, perspective
//! 2D floor projection, depth-sorted billboard sprites, minimap, and 1P/2P/4P splitscreen.

use badger_compositor::Color;

use crate::entity::{
    racer_kart_colors, racer_outfit, Hazard, HazardKind, ItemKind, Kart, MAX_HAZARDS, MAX_PLAYERS,
    TOTAL_LAPS,
};
use crate::math::{cos_q10_fine, sin_q10_fine, TRIG_SHIFT};
use crate::track::{
    TileKind, TrackMap, TrackTheme, MAX_ITEM_BOXES, SURFACE_HEIGHT, SURFACE_WIDTH, WORLD_TEXELS,
};

/// Stable capability-gated [`badger_compositor::UiNode::MediaSurface`] ID (`"BKRT"`).
pub const BADGER_KART_SURFACE_ID: u32 = 0x424B_5254;

const DIVIDER_COLOR: Color = Color::rgb(18, 22, 36);
const MAX_VISIBLE_SPRITES: usize = 28;
/// Distance in world texels between the trailing Mode-7 camera and the player's kart.
///
/// Chosen so the player's world position projects to `bottom_y ≈ vp.h - 10 * scale` on the
/// Mode-7 perspective floor across 1P (`320×180`), 2P (`320×89`), and 4P (`159×89`) viewports.
const CAMERA_TRAIL_TEXELS: i32 = 26;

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
        }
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

#[derive(Clone, Copy)]
enum SpriteKind {
    Kart {
        slot: u8,
        drifting: i8,
        charge: u8,
        boost: bool,
        spin: u8,
    },
    ItemBox,
    Banana,
    BadgerShell,
    Prop(u8),
}

#[derive(Clone, Copy)]
struct ProjectedSprite {
    sx: i32,
    bottom_y: i32,
    half_w: i32,
    height: i32,
    depth: i32,
    kind: SpriteKind,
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
        let horizon_y = (vp.h * 36) / 100;
        let cam_angle_q8 = kart.angle_q8();
        let cos_a = cos_q10_fine(cam_angle_q8);
        let sin_a = sin_q10_fine(cam_angle_q8);

        // Camera trails behind the kart so the player sits on their exact Mode-7 floor position.
        let cam_x_tex = kart.x_texel() - ((cos_a * CAMERA_TRAIL_TEXELS) >> TRIG_SHIFT);
        let cam_y_tex = kart.y_texel() - ((sin_a * CAMERA_TRAIL_TEXELS) >> TRIG_SHIFT);

        // 1. Sky + parallax horizon OR Mode-7 perspective ground scanline.
        if local_y < horizon_y {
            render_sky_row(
                vp.w,
                horizon_y,
                local_x0,
                local_y,
                kart.angle_u8(),
                theme,
                dst,
            );
        } else {
            let dy = (local_y - horizon_y) as i32 + 2;
            let focal = (vp.h as i32 * 58) / 100;
            let cam_height = 24;
            // Distance in texels along camera forward axis for this scanline.
            let dist = ((cam_height * focal) / dy).max(4);
            // Horizontal world half-span across the viewport width.
            let half_span = (dist * (vp.w as i32) * 58) / ((vp.h as i32) * 100).max(1);

            // World coordinates at center of this scanline (Q12 fixed-point for smooth stepping).
            let cx_q12 = (cam_x_tex << 12) + ((cos_a * dist) << 2);
            let cy_q12 = (cam_y_tex << 12) + ((sin_a * dist) << 2);

            // Right vector is (-sin_a, cos_a) in screen-right world coordinates.
            let rx_q12 = (-sin_a * half_span) << 2;
            let ry_q12 = (cos_a * half_span) << 2;

            let left_u = cx_q12 - rx_q12;
            let left_v = cy_q12 - ry_q12;
            let span_w = (vp.w as i32).max(1);
            let du = (rx_q12 * 2) / span_w;
            let dv = (ry_q12 * 2) / span_w;

            let mut u = left_u + du * (local_x0 as i32);
            let mut v = left_v + dv * (local_x0 as i32);

            let haze = dy <= 5;
            for slot in dst.iter_mut() {
                let c = self.track.sample_texel(u >> 12, v >> 12, theme);
                *slot = if haze {
                    blend_color(c, theme.sky_horizon, 96)
                } else {
                    c
                };
                u += du;
                v += dv;
            }
        }

        // 2. Depth-sorted billboard sprites interleaved with the player's own kart at
        //    `depth == CAMERA_TRAIL_TEXELS` (back-to-front painter's order).
        let (sprites, sprite_count) =
            self.collect_projected_sprites(vp, cam_x_tex, cam_y_tex, cos_a, sin_a, horizon_y);
        let active_sprites = &sprites[..sprite_count];
        let split = active_sprites
            .iter()
            .position(|spr| spr.depth < CAMERA_TRAIL_TEXELS)
            .unwrap_or(sprite_count);

        draw_billboard_sprites_row(
            &active_sprites[..split],
            local_x0,
            local_y,
            theme,
            self.tick,
            dst,
        );

        // 3. Player's own kart at `depth == CAMERA_TRAIL_TEXELS`.
        draw_player_kart_row(vp, kart, local_x0, local_y, self.tick, dst);

        // Sprites strictly behind the player (closer to the camera) occlude the player kart.
        draw_billboard_sprites_row(
            &active_sprites[split..],
            local_x0,
            local_y,
            theme,
            self.tick,
            dst,
        );

        // 4. Live minimap in 1-player fullscreen mode (bottom-right corner).
        if self.human_count <= 1 {
            self.draw_minimap_row(vp, local_x0, local_y, dst);
        }

        // 5. Crisp per-viewport micro-HUD (rank, lap, held item box, start traffic light).
        self.draw_viewport_hud_row(vp, kart, local_x0, local_y, dst);
    }

    fn collect_projected_sprites(
        &self,
        vp: Viewport,
        cam_x: i32,
        cam_y: i32,
        cos_a: i32,
        sin_a: i32,
        horizon_y: u32,
    ) -> ([ProjectedSprite; MAX_VISIBLE_SPRITES], usize) {
        let placeholder = ProjectedSprite {
            sx: 0,
            bottom_y: 0,
            half_w: 0,
            height: 0,
            depth: 0,
            kind: SpriteKind::ItemBox,
        };
        let mut list = [placeholder; MAX_VISIBLE_SPRITES];
        let mut count = 0usize;

        let focal = (vp.h as i32 * 58) / 100;
        let cam_height = 24;

        let mut push_world =
            |wx: i32, wy: i32, base_w: i32, base_h: i32, lift_z: u8, kind: SpriteKind| {
                if count >= MAX_VISIBLE_SPRITES {
                    return;
                }
                let dx = wx - cam_x;
                let dy = wy - cam_y;
                let forward = (dx * cos_a + dy * sin_a) >> TRIG_SHIFT;
                if !(10..=420).contains(&forward) {
                    return;
                }
                let lateral = (-dx * sin_a + dy * cos_a) >> TRIG_SHIFT;
                let half_span =
                    ((forward * (vp.w as i32) * 58) / ((vp.h as i32) * 100).max(1)).max(1);
                let sx = (vp.w as i32 / 2) + (lateral * (vp.w as i32 / 2)) / half_span;
                let height = ((base_h * focal) / forward).clamp(3, (vp.h as i32) / 2);
                let half_w = ((base_w * focal) / (forward * 2)).clamp(2, (vp.w as i32) / 3);
                if sx + half_w < 0 || sx - half_w >= vp.w as i32 {
                    return;
                }
                let ground_dy = (cam_height * focal) / forward;
                let lift = (i32::from(lift_z) * height) / 18;
                let bottom_y = (horizon_y as i32) + ground_dy - 1 - lift;
                list[count] = ProjectedSprite {
                    sx,
                    bottom_y,
                    half_w,
                    height,
                    depth: forward,
                    kind,
                };
                count += 1;
            };

        // Rival karts (base 12×10 projects to 48×40 at `forward == CAMERA_TRAIL_TEXELS`, matching
        // the player kart sprite dimensions).
        for (slot, other) in self.karts.iter().enumerate() {
            if slot == vp.kart_slot {
                continue;
            }
            push_world(
                other.x_texel(),
                other.y_texel(),
                12,
                10,
                other.hop_z(),
                SpriteKind::Kart {
                    slot: slot as u8,
                    drifting: other.drifting(),
                    charge: other.drift_charge(),
                    boost: other.boost_ticks() > 0,
                    spin: other.spin_ticks(),
                },
            );
        }

        // Active item boxes.
        for (idx, spawn) in self.track.item_boxes().iter().enumerate() {
            if self.item_box_cooldowns[idx] == 0 {
                push_world(spawn.x, spawn.y, 10, 10, 0, SpriteKind::ItemBox);
            }
        }

        // Active hazards (bananas & shells).
        for hazard in self.hazards.iter().flatten() {
            let kind = match hazard.kind() {
                HazardKind::Banana => SpriteKind::Banana,
                HazardKind::BadgerShell => SpriteKind::BadgerShell,
            };
            push_world(hazard.x_texel(), hazard.y_texel(), 8, 8, 0, kind);
        }

        // Trackside scenery props.
        for prop in self.track.props() {
            push_world(prop.x, prop.y, 20, 26, 0, SpriteKind::Prop(prop.variant));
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

    fn draw_minimap_row(&self, vp: Viewport, local_x0: u32, local_y: u32, dst: &mut [Color]) {
        let map_size = 44u32;
        let mx0 = vp.w.saturating_sub(map_size + 6);
        let my0 = vp.h.saturating_sub(map_size + 6);
        if local_y < my0 || local_y >= my0 + map_size {
            return;
        }
        let ly = local_y - my0;
        let x_end = local_x0 + dst.len() as u32;
        let seg_s = local_x0.max(mx0);
        let seg_e = x_end.min(mx0 + map_size);
        if seg_s >= seg_e {
            return;
        }
        for px in seg_s..seg_e {
            let lx = px - mx0;
            let slot = (px - local_x0) as usize;
            if lx == 0 || ly == 0 || lx + 1 == map_size || ly + 1 == map_size {
                dst[slot] = Color::rgb(220, 228, 244);
                continue;
            }
            let wx = ((lx as i32) * WORLD_TEXELS) / (map_size as i32);
            let wy = ((ly as i32) * WORLD_TEXELS) / (map_size as i32);
            let tile = self.track.tile_at_texel(wx, wy);
            let base = if tile == TileKind::StartLine {
                Color::rgb(255, 255, 255)
            } else if tile.is_road() {
                Color::rgb(176, 182, 198)
            } else {
                blend_color(dst[slot], Color::rgb(12, 16, 28), 160)
            };
            dst[slot] = base;

            // Draw colored kart markers on the minimap.
            for (idx, k) in self.karts.iter().enumerate() {
                let kx = ((k.x_texel().clamp(0, WORLD_TEXELS - 1) * (map_size as i32))
                    / WORLD_TEXELS) as u32;
                let ky = ((k.y_texel().clamp(0, WORLD_TEXELS - 1) * (map_size as i32))
                    / WORLD_TEXELS) as u32;
                if lx.abs_diff(kx) <= 1 && ly.abs_diff(ky) <= 1 {
                    dst[slot] = racer_outfit(idx).accent();
                }
            }
        }
    }

    fn draw_viewport_hud_row(
        &self,
        vp: Viewport,
        kart: &Kart,
        local_x0: u32,
        local_y: u32,
        dst: &mut [Color],
    ) {
        // Top-left rank & lap pill: e.g. "1ST L1/3"
        let rank = self.ranks[usize::from(kart.slot())];
        let rank_color = match rank {
            1 => Color::rgb(255, 214, 48),
            2 => Color::rgb(210, 220, 236),
            3 => Color::rgb(228, 136, 62),
            _ => Color::rgb(178, 146, 212),
        };
        if (4..14).contains(&local_y) {
            draw_hud_pill_row(local_x0, local_y, 4, 4, 48, 10, dst);
            draw_digit_row(local_x0, local_y, 7, 6, rank, rank_color, dst);
            // Tiny 'L' + lap number.
            draw_lap_badge_row(local_x0, local_y, 20, 6, kart.lap(), TOTAL_LAPS, dst);
        }

        // Top-right held item box (20x20 framed badge around a 16x16 pixel-art icon).
        let bx = vp.w.saturating_sub(ItemBadge::SIZE + 4);
        let by = 4u32;
        if local_y >= by && local_y < by + ItemBadge::SIZE {
            let badge = ItemBadge::new(kart.held_item());
            let ly = local_y - by;
            for lx in 0..ItemBadge::SIZE {
                let px = bx + lx;
                if px >= local_x0 && px < local_x0 + dst.len() as u32 {
                    dst[(px - local_x0) as usize] = badge.pixel(lx, ly);
                }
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
    for spr in sprites {
        let top_y = spr.bottom_y - spr.height;
        if (local_y as i32) < top_y || (local_y as i32) >= spr.bottom_y {
            continue;
        }
        let sy = (local_y as i32) - top_y;
        let x_min = (spr.sx - spr.half_w).max(local_x0 as i32);
        let x_max = (spr.sx + spr.half_w).min((local_x0 as i32) + (dst.len() as i32));
        if x_min >= x_max {
            continue;
        }
        let w_full = (spr.half_w * 2).max(1);
        let h_full = spr.height.max(1);
        for sx_px in x_min..x_max {
            let u_norm = ((sx_px - (spr.sx - spr.half_w)) * 16) / w_full;
            let v_norm = (sy * 16) / h_full;
            if let Some(c) = sample_billboard_pixel(spr.kind, u_norm, v_norm, theme, tick) {
                dst[(sx_px - (local_x0 as i32)) as usize] = c;
            }
        }
    }
}

fn draw_player_kart_row(
    vp: Viewport,
    kart: &Kart,
    local_x0: u32,
    local_y: u32,
    tick: u32,
    dst: &mut [Color],
) {
    let scale: i32 = if vp.w >= 280 && vp.h >= 160 { 2 } else { 1 };
    let kart_w = 24 * scale;
    let kart_h = 20 * scale;
    let cx = (vp.w as i32) / 2 + i32::from(kart.drifting()) * 3 * scale;
    let base_bottom = (vp.h as i32) - (10 * scale);
    let hop_lift = i32::from(kart.hop_z()) * scale;
    let top_y = base_bottom - kart_h - hop_lift;

    // Ground shadow beneath kart (stays grounded during hops).
    if (local_y as i32) >= base_bottom - 2 && (local_y as i32) <= base_bottom + 1 {
        let sx0 = cx - kart_w / 2 + 2;
        let sx1 = cx + kart_w / 2 - 2;
        for px in sx0.max(local_x0 as i32)..sx1.min(local_x0 as i32 + dst.len() as i32) {
            let i = (px - local_x0 as i32) as usize;
            dst[i] = blend_color(dst[i], Color::rgb(12, 14, 22), 140);
        }
    }

    if (local_y as i32) < top_y || (local_y as i32) >= top_y + kart_h {
        return;
    }

    let v_norm = (((local_y as i32) - top_y) * 16) / kart_h.max(1);
    let left_x = cx - kart_w / 2;
    let x_min = left_x.max(local_x0 as i32);
    let x_max = (left_x + kart_w).min(local_x0 as i32 + dst.len() as i32);
    let sprite = KartSprite::from_kart(kart, tick);

    for px in x_min..x_max {
        let u_raw = ((px - left_x) * 16) / kart_w.max(1);
        let tilt = if v_norm < 8 {
            i32::from(kart.steer_visual())
        } else {
            0
        };
        if let Some(c) = sprite.pixel(u_raw - tilt, v_norm) {
            dst[(px - local_x0 as i32) as usize] = c;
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
        SpriteKind::Kart {
            slot,
            drifting,
            charge,
            boost,
            spin,
        } => {
            let (body, trim) = racer_kart_colors(usize::from(slot));
            KartSprite {
                body,
                trim,
                drifting,
                drift_charge: charge,
                boost,
                spin,
                tick,
            }
            .pixel(u, v)
        }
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
        SpriteKind::BadgerShell => {
            let dx = u - 8;
            let dy = v - 9;
            if dx * dx + dy * dy <= 28 {
                if dy < -1 && (dx.abs() <= 2) {
                    Some(Color::rgb(142, 248, 128))
                } else if dy >= 3 {
                    Some(Color::rgb(242, 232, 186))
                } else {
                    Some(Color::rgb(32, 176, 56))
                }
            } else {
                None
            }
        }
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

/// Immutable procedural kart sprite view (eliminates 9-argument free function).
#[derive(Clone, Copy)]
struct KartSprite {
    body: Color,
    trim: Color,
    drifting: i8,
    drift_charge: u8,
    boost: bool,
    spin: u8,
    tick: u32,
}

impl KartSprite {
    fn from_kart(kart: &Kart, tick: u32) -> Self {
        let (body, trim) = racer_kart_colors(usize::from(kart.slot()));
        Self {
            body,
            trim,
            drifting: kart.drifting(),
            drift_charge: kart.drift_charge(),
            boost: kart.boost_ticks() > 0,
            spin: kart.spin_ticks(),
            tick,
        }
    }

    fn pixel(&self, u: i32, v: i32) -> Option<Color> {
        if !(0..16).contains(&u) || !(0..16).contains(&v) {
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

        if (10..=14).contains(&v) && ((1..=3).contains(&u) || (12..=14).contains(&u)) {
            let tread = ((v + (self.tick as i32)) & 1) == 0;
            return Some(if tread {
                Color::rgb(26, 28, 34)
            } else {
                Color::rgb(52, 56, 66)
            });
        }

        if self.boost && (11..=14).contains(&v) && (6..=9).contains(&u) {
            return Some(if ((self.tick + v as u32) & 1) == 0 {
                Color::rgb(255, 236, 72)
            } else {
                Color::rgb(255, 92, 24)
            });
        }

        if (8..=13).contains(&v) && (3..=12).contains(&u) {
            if v == 12 || v == 13 {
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
            if (5..=7).contains(&v) {
                return Some(if u == 6 || u == 9 {
                    Color::rgb(28, 30, 36)
                } else {
                    Color::rgb(240, 242, 246)
                });
            }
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

/// Immutable 20×20 HUD badge rendering a framed 16×16 pixel-art item icon.
#[derive(Clone, Copy)]
struct ItemBadge {
    item: ItemKind,
}

impl ItemBadge {
    const SIZE: u32 = 20;
    const BORDER: Color = Color::rgb(255, 218, 64);
    const BEVEL: Color = Color::rgb(124, 92, 26);
    const BG: Color = Color::rgb(18, 24, 46);

    const fn new(item: ItemKind) -> Self {
        Self { item }
    }

    fn pixel(&self, lx: u32, ly: u32) -> Color {
        if lx == 0 || ly == 0 || lx + 1 == Self::SIZE || ly + 1 == Self::SIZE {
            Self::BORDER
        } else if lx == 1 || ly == 1 || lx + 2 == Self::SIZE || ly + 2 == Self::SIZE {
            Self::BEVEL
        } else {
            self.icon_pixel((lx - 2) as usize, (ly - 2) as usize)
                .unwrap_or(Self::BG)
        }
    }

    fn icon_pixel(&self, ix: usize, iy: usize) -> Option<Color> {
        if ix >= 16 || iy >= 16 {
            return None;
        }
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
    fn item_badge_renders_distinct_silhouettes_and_empty_slot() {
        let render = |item| {
            let badge = ItemBadge::new(item);
            let mut out = [ItemBadge::BG; 256];
            for y in 0..16u32 {
                for x in 0..16u32 {
                    out[(y * 16 + x) as usize] = badge.pixel(x + 2, y + 2);
                }
            }
            out
        };

        let empty = render(ItemKind::None);
        let berry = render(ItemKind::TurboBerry);
        let banana = render(ItemKind::Banana);
        let shell = render(ItemKind::BadgerShell);

        assert!(empty.iter().all(|&c| c == ItemBadge::BG));
        assert_eq!(
            ItemBadge::new(ItemKind::None).pixel(0, 0),
            ItemBadge::BORDER
        );
        for icon in [berry, banana, shell] {
            assert!(icon.iter().filter(|&&c| c != ItemBadge::BG).count() >= 50);
        }
        assert_ne!(berry, banana);
        assert_ne!(banana, shell);
        assert_ne!(berry, shell);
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
        let horizon_y = (vp.h * 36) / 100;
        let cam_x = karts[0].x_texel() - ((cos_a * CAMERA_TRAIL_TEXELS) >> TRIG_SHIFT);
        let cam_y = karts[0].y_texel() - ((sin_a * CAMERA_TRAIL_TEXELS) >> TRIG_SHIFT);
        let (sprites, count) =
            scene.collect_projected_sprites(vp, cam_x, cam_y, cos_a, sin_a, horizon_y);

        let rival = sprites[..count]
            .iter()
            .find(|s| matches!(s.kind, SpriteKind::Kart { slot: 1, .. }))
            .expect("side-by-side rival kart must be projected");

        // Player kart in 1P is 48×40 with bottom_y = 160; side-by-side rival must match closely.
        assert!((rival.height - 40).abs() <= 2, "height={}", rival.height);
        assert!(
            (rival.half_w * 2 - 48).abs() <= 4,
            "width={}",
            rival.half_w * 2
        );
        assert!(
            (rival.bottom_y - 160).abs() <= 2,
            "bottom_y={}",
            rival.bottom_y
        );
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
}
