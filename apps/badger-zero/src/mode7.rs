//! Pure `#![no_std]`, zero-heap SNES Mode-7 scanline renderer for Badger Zero with
//! 1P / 2P / 4P splitscreen, dynamic jump camera height, futuristic parallax skylines,
//! depth-sorted hover-craft & cyber-pylon billboards, compact per-viewport SHIELD/SPEED HUD,
//! and shared live minimap.

use badger_compositor::Color;

use crate::entity::{HoverCraft, MachineKind, MAX_PLAYERS, MAX_RACERS, MAX_SHIELD, TOTAL_LAPS};
use crate::math::{cos_q10_fine, sin_q10_fine, POS_SHIFT, TRIG_SHIFT};
use crate::select::sample_text;
use crate::track::{TileKind, TrackId, TrackMap, SURFACE_HEIGHT, SURFACE_WIDTH, WORLD_TEXELS};

/// Stable capability-gated [`badger_compositor::UiNode::MediaSurface`] ID (`"BZRO"`).
pub const BADGER_ZERO_SURFACE_ID: u32 = 0x425A_524F;

const DIVIDER_COLOR: Color = Color::rgb(12, 16, 28);
const MAX_VISIBLE_SPRITES: usize = 36;
const CAMERA_TRAIL_TEXELS: i32 = 28;
const CAMERA_BASE_HEIGHT_TEXELS: i32 = 24;

#[derive(Clone, Copy)]
struct Viewport {
    player_slot: usize,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
}

#[derive(Clone, Copy)]
struct MinimapRect {
    x0: u32,
    y0: u32,
    size: u32,
}

#[derive(Clone, Copy)]
enum SpriteKind {
    Craft {
        machine: MachineKind,
        lean: i8,
        boosting: bool,
        attacking: bool,
        sparking: bool,
        pit_charging: bool,
        exploding: bool,
        airborne_px: i32,
    },
    Pylon {
        accent_alt: bool,
    },
    GantryPost,
}

#[derive(Clone, Copy)]
struct ProjectedSprite {
    depth: i32,
    screen_x: i32,
    bottom_y: i32,
    half_w: i32,
    height: i32,
    kind: SpriteKind,
}

#[derive(Clone, Copy)]
struct ViewportSprites {
    items: [Option<ProjectedSprite>; MAX_VISIBLE_SPRITES],
    count: usize,
}

impl ViewportSprites {
    const fn empty() -> Self {
        Self {
            items: [None; MAX_VISIBLE_SPRITES],
            count: 0,
        }
    }

    fn push(&mut self, sp: ProjectedSprite) {
        if self.count < MAX_VISIBLE_SPRITES {
            self.items[self.count] = Some(sp);
            self.count += 1;
        }
    }

    /// Insertion-sorts sprites back-to-front (largest depth first, nearest drawn last).
    fn sort_back_to_front(&mut self) {
        for i in 1..self.count {
            let key = self.items[i];
            let key_depth = key.map_or(0, |s| s.depth);
            let mut j = i;
            while j > 0 && self.items[j - 1].map_or(0, |s| s.depth) < key_depth {
                self.items[j] = self.items[j - 1];
                j -= 1;
            }
            self.items[j] = key;
        }
    }
}

/// Pre-projected per-frame billboard cache (zero-heap, populated once per simulation tick).
#[derive(Clone, Copy)]
pub struct FrameSpriteCache {
    viewports: [ViewportSprites; MAX_PLAYERS],
}

impl FrameSpriteCache {
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            viewports: [ViewportSprites::empty(); MAX_PLAYERS],
        }
    }

    /// Rebuilds depth-sorted billboard lists for all active splitscreen viewports.
    pub fn rebuild(
        &mut self,
        track: &TrackMap,
        crafts: &[HoverCraft; MAX_RACERS],
        human_count: u8,
    ) {
        let (vps, vp_count) = compute_viewports(human_count);
        for (vi, vp) in vps.iter().enumerate().take(vp_count) {
            let mut list = ViewportSprites::empty();
            let cam = Camera::trailing(*vp, &crafts[vp.player_slot]);

            // Project all 8 hover-craft.
            for craft in crafts {
                if let Some((sx, by, depth)) = cam.project_point(craft.x_texels(), craft.y_texels())
                {
                    let scale_num = cam.focal * 13;
                    let half_w = ((scale_num / depth.max(4)) / 2).clamp(2, (vp.w as i32) / 3);
                    let height = ((cam.focal * 9) / depth.max(4)).clamp(3, (vp.h as i32) / 2);
                    let airborne_px = ((craft.airborne_texels() * cam.focal) / depth.max(4))
                        .clamp(0, (vp.h as i32) / 3);
                    list.push(ProjectedSprite {
                        depth,
                        screen_x: sx,
                        bottom_y: by,
                        half_w,
                        height,
                        kind: SpriteKind::Craft {
                            machine: craft.machine(),
                            lean: craft.lean_visual(),
                            boosting: craft.is_boosting(),
                            attacking: craft.is_attacking(),
                            sparking: craft.is_sparking(),
                            pit_charging: craft.is_pit_charging(),
                            exploding: craft.is_exploding(),
                            airborne_px,
                        },
                    });
                }
            }

            // Project trackside cyber-pylons.
            for pylon in track.pylons().iter().take(track.pylon_count()).flatten() {
                if let Some((sx, by, depth)) = cam.project_point(pylon.x, pylon.y) {
                    if depth < 340 {
                        let half_w = ((cam.focal * 5) / depth.max(6)).clamp(1, 14);
                        let height = ((cam.focal * 22) / depth.max(6)).clamp(4, 58);
                        list.push(ProjectedSprite {
                            depth,
                            screen_x: sx,
                            bottom_y: by,
                            half_w,
                            height,
                            kind: SpriteKind::Pylon {
                                accent_alt: pylon.accent_alt,
                            },
                        });
                    }
                }
            }

            // Project start/finish gantry posts.
            let g = track.finish_gantry();
            for (gx, gy) in [(g.left_x, g.left_y), (g.right_x, g.right_y)] {
                if let Some((sx, by, depth)) = cam.project_point(gx, gy) {
                    if depth < 320 {
                        let half_w = ((cam.focal * 4) / depth.max(6)).clamp(1, 10);
                        let height = ((cam.focal * 28) / depth.max(6)).clamp(5, 68);
                        list.push(ProjectedSprite {
                            depth,
                            screen_x: sx,
                            bottom_y: by,
                            half_w,
                            height,
                            kind: SpriteKind::GantryPost,
                        });
                    }
                }
            }

            list.sort_back_to_front();
            self.viewports[vi] = list;
        }
    }
}

#[derive(Clone, Copy)]
struct Camera {
    vp: Viewport,
    x: i32,
    y: i32,
    cos_a: i32,
    sin_a: i32,
    angle_u8: u8,
    height: i32,
    horizon_y: i32,
    focal: i32,
}

impl Camera {
    fn trailing(vp: Viewport, craft: &HoverCraft) -> Self {
        let cos_a = cos_q10_fine(craft.angle_q8());
        let sin_a = sin_q10_fine(craft.angle_q8());
        let trail = if craft.is_boosting() {
            CAMERA_TRAIL_TEXELS + 4
        } else {
            CAMERA_TRAIL_TEXELS
        };
        let x = craft.x_texels() - ((cos_a * trail) >> TRIG_SHIFT);
        let y = craft.y_texels() - ((sin_a * trail) >> TRIG_SHIFT);
        let height = CAMERA_BASE_HEIGHT_TEXELS + (craft.airborne_texels() / 2);
        let horizon_y = (vp.h as i32 * 36) / 100;
        let focal = (vp.w as i32 * 56) / 100;
        Self {
            vp,
            x,
            y,
            cos_a,
            sin_a,
            angle_u8: craft.angle_u8(),
            height,
            horizon_y,
            focal,
        }
    }

    fn project_point(&self, wx: i32, wy: i32) -> Option<(i32, i32, i32)> {
        let dx = wx - self.x;
        let dy = wy - self.y;
        let depth = (dx * self.cos_a + dy * self.sin_a) >> TRIG_SHIFT;
        if depth <= 6 || depth > 420 {
            return None;
        }
        let right = (-dx * self.sin_a + dy * self.cos_a) >> TRIG_SHIFT;
        let sx = (self.vp.w as i32 / 2) + (right * self.focal) / depth;
        let sy = self.horizon_y + (self.height * self.focal) / depth;
        if sx < -48 || sx > (self.vp.w as i32) + 48 {
            return None;
        }
        Some((sx, sy, depth))
    }
}

/// Immutable snapshot of one racing frame rendered scanline-by-scanline.
#[derive(Clone, Copy)]
pub struct RaceScene<'a> {
    track: &'a TrackMap,
    crafts: &'a [HoverCraft; MAX_RACERS],
    ranks: [u8; MAX_RACERS],
    tick: u32,
    countdown_stage: u8,
    human_count: u8,
    paused: bool,
    sprite_cache: &'a FrameSpriteCache,
}

impl<'a> RaceScene<'a> {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        track: &'a TrackMap,
        crafts: &'a [HoverCraft; MAX_RACERS],
        ranks: [u8; MAX_RACERS],
        tick: u32,
        countdown_stage: u8,
        human_count: u8,
        paused: bool,
        sprite_cache: &'a FrameSpriteCache,
    ) -> Self {
        Self {
            track,
            crafts,
            ranks,
            tick,
            countdown_stage,
            human_count,
            paused,
            sprite_cache,
        }
    }

    /// Samples one full or partial scanline `y` into `out` starting at `x_start`.
    pub fn sample_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        if y >= SURFACE_HEIGHT || out.is_empty() {
            out.fill(DIVIDER_COLOR);
            return;
        }

        let (vps, vp_count) = compute_viewports(self.human_count);
        let minimap = compute_minimap(self.human_count);
        out.fill(DIVIDER_COLOR);

        // Render each viewport intersecting scanline `y`.
        for (vi, vp) in vps.iter().enumerate().take(vp_count) {
            if y < vp.y0 || y >= vp.y0 + vp.h {
                continue;
            }
            let x_end = (x_start + out.len() as u32).min(SURFACE_WIDTH);
            let draw_x0 = x_start.max(vp.x0);
            let draw_x1 = x_end.min(vp.x0 + vp.w);
            if draw_x0 >= draw_x1 {
                continue;
            }

            let local_y = (y - vp.y0) as i32;
            let craft = &self.crafts[vp.player_slot];
            let cam = Camera::trailing(*vp, craft);
            let sprites = &self.sprite_cache.viewports[vi];

            // Precompute Mode-7 scanline floor step (1 division per scanline!).
            let is_floor = local_y > cam.horizon_y;
            let (mut wx_fp, mut wy_fp, step_x_fp, step_y_fp) = if is_floor {
                let row_dy = (local_y - cam.horizon_y).max(1);
                let dist = (cam.height * cam.focal) / row_dy;
                let half_w = (vp.w as i32) / 2;
                let start_lx = (draw_x0 - vp.x0) as i32 - half_w;

                // World point at center of scanline (in Q8 texels)
                let center_x =
                    (cam.x << POS_SHIFT) + ((dist * cam.cos_a) >> (TRIG_SHIFT - POS_SHIFT));
                let center_y =
                    (cam.y << POS_SHIFT) + ((dist * cam.sin_a) >> (TRIG_SHIFT - POS_SHIFT));

                // Horizontal world step per screen pixel
                let sx_fp = (-(dist * cam.sin_a) / cam.focal) >> (TRIG_SHIFT - POS_SHIFT);
                let sy_fp = ((dist * cam.cos_a) / cam.focal) >> (TRIG_SHIFT - POS_SHIFT);

                (
                    center_x + sx_fp * start_lx,
                    center_y + sy_fp * start_lx,
                    sx_fp,
                    sy_fp,
                )
            } else {
                (0, 0, 0, 0)
            };

            let rank_pos = self
                .ranks
                .iter()
                .position(|&s| usize::from(s) == vp.player_slot)
                .unwrap_or(0) as u8;

            for px in draw_x0..draw_x1 {
                let lx = (px - vp.x0) as i32;
                let out_idx = (px - x_start) as usize;

                let mut color = if is_floor {
                    let c =
                        self.track
                            .sample_texel(wx_fp >> POS_SHIFT, wy_fp >> POS_SHIFT, self.tick);
                    wx_fp += step_x_fp;
                    wy_fp += step_y_fp;
                    c
                } else {
                    sample_sky_and_skyline(self.track.id(), &cam, lx, local_y)
                };

                // Composite depth-sorted billboards intersecting `(lx, local_y)`.
                for sp in sprites.items.iter().take(sprites.count).flatten() {
                    if let Some(sc) = sample_sprite(sp, lx, local_y, self.tick) {
                        color = sc;
                    }
                }

                // Composite compact per-viewport F-Zero HUD (SHIELD bar, SPEED, RANK, LAP, BOOST).
                if let Some(hc) = sample_viewport_hud(
                    *vp,
                    craft,
                    rank_pos,
                    lx as u32,
                    local_y as u32,
                    self.tick,
                    self.countdown_stage,
                ) {
                    color = hc;
                }

                out[out_idx] = color;
            }
        }

        // Composite shared live minimap on top.
        if y >= minimap.y0 && y < minimap.y0 + minimap.size {
            let x_end = (x_start + out.len() as u32).min(SURFACE_WIDTH);
            let mx0 = x_start.max(minimap.x0);
            let mx1 = x_end.min(minimap.x0 + minimap.size);
            for px in mx0..mx1 {
                let out_idx = (px - x_start) as usize;
                out[out_idx] = sample_minimap_pixel(
                    self.track,
                    self.crafts,
                    minimap,
                    px - minimap.x0,
                    y - minimap.y0,
                );
            }
        }

        // Optional PAUSED banner across center of screen.
        if self.paused && (78..=102).contains(&y) {
            let x_end = (x_start + out.len() as u32).min(SURFACE_WIDTH);
            for px in x_start.max(106)..x_end.min(214) {
                let out_idx = (px - x_start) as usize;
                let border = px == 106 || px == 213 || y == 78 || y == 102;
                let mut c = if border {
                    Color::rgb(64, 236, 255)
                } else {
                    Color::rgb(14, 20, 38)
                };
                if let Some(tc) = sample_text("PAUSED", 124, 84, 2, Color::rgb(255, 214, 64), px, y)
                {
                    c = tc;
                }
                out[out_idx] = c;
            }
        }
    }
}

fn compute_viewports(human_count: u8) -> ([Viewport; MAX_PLAYERS], usize) {
    let dummy = Viewport {
        player_slot: 0,
        x0: 0,
        y0: 0,
        w: SURFACE_WIDTH,
        h: SURFACE_HEIGHT,
    };
    let mut list = [dummy; MAX_PLAYERS];
    match human_count {
        0 | 1 => {
            list[0] = dummy;
            (list, 1)
        }
        2 => {
            let half_h = (SURFACE_HEIGHT - 2) / 2; // 89
            list[0] = Viewport {
                player_slot: 0,
                x0: 0,
                y0: 0,
                w: SURFACE_WIDTH,
                h: half_h,
            };
            list[1] = Viewport {
                player_slot: 1,
                x0: 0,
                y0: half_h + 2,
                w: SURFACE_WIDTH,
                h: half_h,
            };
            (list, 2)
        }
        _ => {
            let half_w = (SURFACE_WIDTH - 2) / 2; // 159
            let half_h = (SURFACE_HEIGHT - 2) / 2; // 89
            let count = usize::from(human_count.min(MAX_PLAYERS as u8));
            list[0] = Viewport {
                player_slot: 0,
                x0: 0,
                y0: 0,
                w: half_w,
                h: half_h,
            };
            list[1] = Viewport {
                player_slot: 1,
                x0: half_w + 2,
                y0: 0,
                w: half_w,
                h: half_h,
            };
            list[2] = Viewport {
                player_slot: 2,
                x0: 0,
                y0: half_h + 2,
                w: half_w,
                h: half_h,
            };
            list[3] = Viewport {
                player_slot: 3,
                x0: half_w + 2,
                y0: half_h + 2,
                w: half_w,
                h: half_h,
            };
            (list, count)
        }
    }
}

fn compute_minimap(human_count: u8) -> MinimapRect {
    match human_count {
        0 | 1 => MinimapRect {
            x0: SURFACE_WIDTH - 46,
            y0: SURFACE_HEIGHT - 46,
            size: 40,
        },
        2 => MinimapRect {
            x0: SURFACE_WIDTH - 40,
            y0: (SURFACE_HEIGHT - 34) / 2,
            size: 34,
        },
        _ => MinimapRect {
            x0: (SURFACE_WIDTH - 34) / 2,
            y0: (SURFACE_HEIGHT - 34) / 2,
            size: 34,
        },
    }
}

fn sample_sky_and_skyline(id: TrackId, cam: &Camera, lx: i32, ly: i32) -> Color {
    let theme = id.theme();
    let h = cam.horizon_y.max(1);
    let t = (ly.clamp(0, h) * 255) / h;

    // Parallax futuristic skyline silhouettes just above the horizon.
    let scroll = (i32::from(cam.angle_u8) * 3) + lx;
    let far_bldg = ((scroll >> 4) * 19 + 7) & 15;
    let near_bldg = ((scroll >> 3) * 13 + 3) & 15;
    let far_h = (h * (18 + far_bldg)) / 100;
    let near_h = (h * (10 + near_bldg)) / 100;

    if ly >= h - near_h {
        // Glowing neon skyscraper windows on urban/cyber circuits.
        if matches!(
            id,
            TrackId::NeonCity
                | TrackId::NeonCityII
                | TrackId::SilentVoid
                | TrackId::HarborDistrict
                | TrackId::HarborDistrictII
                | TrackId::MagmaCore
        ) && (scroll & 3) == 1
            && (ly & 3) == 1
        {
            return theme.skyline_glow;
        }
        return theme.skyline_near;
    }
    if ly >= h - far_h {
        return theme.skyline_far;
    }

    // Smooth vertical sky gradient.
    let r =
        (i32::from(theme.sky_top.red()) * (255 - t) + i32::from(theme.sky_horizon.red()) * t) >> 8;
    let g = (i32::from(theme.sky_top.green()) * (255 - t)
        + i32::from(theme.sky_horizon.green()) * t)
        >> 8;
    let b = (i32::from(theme.sky_top.blue()) * (255 - t) + i32::from(theme.sky_horizon.blue()) * t)
        >> 8;
    Color::rgb(r as u8, g as u8, b as u8)
}

fn sample_sprite(sp: &ProjectedSprite, lx: i32, ly: i32, tick: u32) -> Option<Color> {
    match sp.kind {
        SpriteKind::Craft {
            machine,
            lean,
            boosting,
            attacking,
            sparking,
            pit_charging,
            exploding,
            airborne_px,
            ..
        } => {
            // Ground hover shadow directly below the craft.
            let shadow_y = sp.bottom_y;
            if (shadow_y - 2..=shadow_y + 1).contains(&ly) {
                let sw = (sp.half_w * 8) / 10;
                if (lx - sp.screen_x).abs() <= sw {
                    return Some(Color::rgb(12, 14, 24));
                }
            }

            let craft_bottom = sp.bottom_y - airborne_px - 2;
            let craft_top = craft_bottom - sp.height;
            if ly < craft_top || ly > craft_bottom {
                return None;
            }
            let dx = lx - sp.screen_x;
            if dx.abs() > sp.half_w + 3 {
                return None;
            }

            // Explosion burst!
            if exploding {
                let cy = (craft_top + craft_bottom) / 2;
                let dist2 = dx * dx + (ly - cy) * (ly - cy);
                let r = sp.half_w.max(6);
                if dist2 <= r * r {
                    return Some(if ((dx ^ ly ^ tick as i32) & 2) == 0 {
                        Color::rgb(255, 236, 92)
                    } else {
                        Color::rgb(255, 82, 28)
                    });
                }
                return None;
            }

            let colors = machine.colors();
            let norm_y = ((ly - craft_top) * 16) / sp.height.max(1); // 0 = top, 16 = bottom
            let bank_shift = (i32::from(lean) * (8 - norm_y)) / 8;
            let bx = dx - bank_shift;
            let ax = bx.abs();

            // Side-attack neon spin aura.
            if attacking && ax >= sp.half_w - 1 && ax <= sp.half_w + 2 && (4..=13).contains(&norm_y)
            {
                return Some(if (tick & 1) == 0 {
                    Color::rgb(255, 248, 128)
                } else {
                    Color::rgb(64, 240, 255)
                });
            }

            // Wall spark flash.
            if sparking && ax >= sp.half_w - 1 && ((lx + ly + tick as i32) & 3) == 0 {
                return Some(Color::rgb(255, 242, 110));
            }

            // Sleek rear-view F-Zero hover-craft hull profile.
            let half_at_y = if norm_y < 5 {
                (sp.half_w * (norm_y + 2)) / 10
            } else if norm_y < 12 {
                (sp.half_w * (norm_y + 3)) / 13
            } else {
                sp.half_w
            };

            if ax > half_at_y {
                return None;
            }

            // Twin glowing rear turbines & afterburner flames!
            if norm_y >= 11 {
                let thruster_x = (sp.half_w * 4) / 10;
                if (ax - thruster_x).abs() <= (sp.half_w / 5).max(1) {
                    return Some(if boosting {
                        if ((ly + tick as i32) & 1) == 0 {
                            Color::rgb(255, 252, 196)
                        } else {
                            Color::rgb(255, 112, 36)
                        }
                    } else {
                        colors.thruster
                    });
                }
            }

            // Cockpit canopy
            if (2..=7).contains(&norm_y) && ax <= (sp.half_w / 3).max(1) {
                return Some(colors.canopy);
            }

            // Pit-zone recharge shimmer
            if pit_charging && ((lx + ly + tick as i32) & 3) == 0 {
                return Some(Color::rgb(255, 118, 224));
            }

            // Wingtip trim vs main hull
            if ax >= half_at_y - (sp.half_w / 5).max(1) || norm_y == 8 {
                Some(colors.trim)
            } else {
                Some(colors.hull)
            }
        }
        SpriteKind::Pylon { accent_alt } => {
            let top = sp.bottom_y - sp.height;
            if ly < top || ly > sp.bottom_y {
                return None;
            }
            let ax = (lx - sp.screen_x).abs();
            if ax > sp.half_w {
                return None;
            }
            if ly < top + (sp.height / 4).max(2) {
                Some(if accent_alt {
                    Color::rgb(255, 72, 186)
                } else {
                    Color::rgb(52, 238, 255)
                })
            } else if ax == sp.half_w {
                Some(Color::rgb(28, 36, 56))
            } else {
                Some(Color::rgb(68, 82, 112))
            }
        }
        SpriteKind::GantryPost => {
            let top = sp.bottom_y - sp.height;
            if ly < top || ly > sp.bottom_y {
                return None;
            }
            let ax = (lx - sp.screen_x).abs();
            if ax > sp.half_w {
                return None;
            }
            if ((ly >> 2) & 1) == 0 {
                Some(Color::rgb(240, 246, 255))
            } else {
                Some(Color::rgb(52, 228, 255))
            }
        }
    }
}

fn sample_viewport_hud(
    vp: Viewport,
    craft: &HoverCraft,
    rank_pos: u8,
    lx: u32,
    ly: u32,
    tick: u32,
    countdown_stage: u8,
) -> Option<Color> {
    // 1. Top-left: SHIELD / POWER bar (compact, readable in 1P, 2P, and 4P!)
    let bar_x = 4u32;
    let bar_y = 4u32;
    let bar_w = if vp.w >= 240 { 66u32 } else { 44u32 };
    let bar_h = 6u32;
    if lx >= bar_x && lx < bar_x + bar_w && ly >= bar_y && ly < bar_y + bar_h {
        let border =
            lx == bar_x || lx == bar_x + bar_w - 1 || ly == bar_y || ly == bar_y + bar_h - 1;
        if border {
            return Some(Color::rgb(200, 220, 245));
        }
        let inner_w = bar_w - 2;
        let filled = (u32::from(craft.shield()) * inner_w) / u32::from(MAX_SHIELD);
        let rel = lx - (bar_x + 1);
        if rel < filled {
            let col = if craft.is_pit_charging() {
                Color::rgb(255, 88, 212)
            } else if craft.shield() <= 25 {
                if (tick & 4) == 0 {
                    Color::rgb(255, 52, 52)
                } else {
                    Color::rgb(255, 196, 48)
                }
            } else if craft.shield() <= 55 {
                Color::rgb(255, 214, 52)
            } else {
                Color::rgb(52, 236, 138)
            };
            return Some(col);
        }
        return Some(Color::rgb(22, 28, 44));
    }

    // BOOST READY indicator below shield bar
    if craft.boost_ready() && (12..19).contains(&ly) {
        let bcol = if craft.is_boosting() {
            Color::rgb(255, 214, 52)
        } else {
            Color::rgb(64, 240, 255)
        };
        if let Some(c) = sample_text("BOOST", 4, 12, 1, bcol, lx, ly) {
            return Some(c);
        }
    }

    // 2. Top-right: RANK + LAP (`1ST L1/3`)
    let rank_str = match rank_pos {
        0 => "1ST",
        1 => "2ND",
        2 => "3RD",
        3 => "4TH",
        4 => "5TH",
        5 => "6TH",
        6 => "7TH",
        _ => "8TH",
    };
    let rx = vp.w.saturating_sub(54);
    if let Some(c) = sample_text(rank_str, rx, 4, 1, Color::rgb(255, 214, 64), lx, ly) {
        return Some(c);
    }
    let lap_bytes = [
        b'L',
        b'0' + craft.lap().min(TOTAL_LAPS),
        b'/',
        b'0' + TOTAL_LAPS,
    ];
    if let Ok(lap_str) = core::str::from_utf8(&lap_bytes) {
        if let Some(c) = sample_text(lap_str, rx + 24, 4, 1, Color::rgb(242, 248, 255), lx, ly) {
            return Some(c);
        }
    }

    // 3. Bottom-left: Digital KM/H speedometer
    let sy = vp.h.saturating_sub(11);
    if ly >= sy && ly < sy + 7 && lx < 62 {
        let mut spd_buf = [b' '; 8];
        format_kmh(craft.speed_kmh(), &mut spd_buf);
        if let Ok(s) = core::str::from_utf8(&spd_buf) {
            let scol = if craft.is_boosting() {
                Color::rgb(255, 196, 48)
            } else {
                Color::rgb(96, 236, 255)
            };
            if let Some(c) = sample_text(s, 4, sy, 1, scol, lx, ly) {
                return Some(c);
            }
        }
    }

    // 4. Center countdown ("3", "2", "1", "GO!")
    if countdown_stage > 0 {
        let (msg, col) = match countdown_stage {
            3 => ("3", Color::rgb(255, 82, 82)),
            2 => ("2", Color::rgb(255, 206, 52)),
            1 => ("1", Color::rgb(255, 242, 92)),
            _ => ("GO!", Color::rgb(64, 246, 138)),
        };
        let scale = if vp.h >= 120 { 2 } else { 1 };
        let mw = (msg.len() as u32) * 6 * scale;
        let cx = vp.w.saturating_sub(mw) / 2;
        let cy = vp.h.saturating_sub(7 * scale) / 2;
        if let Some(c) = sample_text(msg, cx, cy, scale, col, lx, ly) {
            return Some(c);
        }
    }

    None
}

fn sample_minimap_pixel(
    track: &TrackMap,
    crafts: &[HoverCraft; MAX_RACERS],
    rect: MinimapRect,
    mx: u32,
    my: u32,
) -> Color {
    if mx == 0 || my == 0 || mx == rect.size - 1 || my == rect.size - 1 {
        return Color::rgb(64, 196, 240);
    }
    let inner = rect.size.saturating_sub(2).max(1);
    let wx = (((mx - 1) as i32) * WORLD_TEXELS) / (inner as i32);
    let wy = (((my - 1) as i32) * WORLD_TEXELS) / (inner as i32);

    // Draw hover-craft blips on top of the track outline.
    for craft in crafts {
        let cx = ((craft.x_texels() * (inner as i32)) / WORLD_TEXELS) + 1;
        let cy = ((craft.y_texels() * (inner as i32)) / WORLD_TEXELS) + 1;
        if (mx as i32 - cx).abs() <= 1 && (my as i32 - cy).abs() <= 1 {
            return if craft.controller().is_human() {
                craft.machine().colors().hull
            } else {
                Color::rgb(220, 228, 240)
            };
        }
    }

    match track.tile_at_texel(wx, wy) {
        TileKind::Void | TileKind::Guardrail => Color::rgb(10, 14, 26),
        TileKind::Finish => Color::rgb(255, 255, 255),
        TileKind::PitZone => Color::rgb(255, 68, 186),
        TileKind::DashPlate => Color::rgb(255, 236, 64),
        TileKind::JumpPlate => Color::rgb(255, 168, 28),
        _ => Color::rgb(78, 96, 126),
    }
}

fn format_kmh(val: u16, out: &mut [u8; 8]) {
    let v = val.min(9999);
    out[0] = if v >= 1000 {
        b'0' + (v / 1000) as u8
    } else {
        b' '
    };
    out[1] = if v >= 100 {
        b'0' + ((v / 100) % 10) as u8
    } else {
        b' '
    };
    out[2] = if v >= 10 {
        b'0' + ((v / 10) % 10) as u8
    } else {
        b' '
    };
    out[3] = b'0' + (v % 10) as u8;
    out[4] = b'K';
    out[5] = b'M';
    out[6] = b'/';
    out[7] = b'H';
}
