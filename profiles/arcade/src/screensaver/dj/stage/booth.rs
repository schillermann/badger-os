//! Backstage LED spectrum wall, thumping subwoofer speaker stacks, animated DJ performer,
//! and neon DJ booth with spinning turntables and dual VU meters.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{scale_color, PixelCanvas, Wave16};
use super::super::DjPose;
use super::PartyTheme;

/// Giant backstage LED spectrum visualizer wall with pulsing diamond motif and 16 EQ bars.
pub(super) struct LedVisualizerWall {
    frame: u32,
    track_index: usize,
    theme: PartyTheme,
}

impl LedVisualizerWall {
    pub(super) const fn new(frame: u32, track_index: usize, theme: PartyTheme) -> Self {
        Self {
            frame,
            track_index,
            theme,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let wall_x = 80i32;
        let wall_y = 26i32;
        let wall_w = 160i32;
        let wall_h = 62i32;

        // Bezel & dark LED panel background.
        canvas.rect(
            wall_x - 2,
            wall_y - 2,
            wall_w + 4,
            wall_h + 4,
            Color::rgb(0x1E, 0x20, 0x32),
        );
        canvas.rect(wall_x, wall_y, wall_w, wall_h, Color::rgb(0x0A, 0x08, 0x16));
        // Neon top & bottom trim.
        canvas.rect(wall_x - 2, wall_y - 2, wall_w + 4, 1, self.theme.primary);
        canvas.rect(
            wall_x - 2,
            wall_y + wall_h + 1,
            wall_w + 4,
            1,
            self.theme.secondary,
        );

        // Pulsing club diamond / wave motif in the upper center of the LED wall.
        let pulse = ((self.frame / 3) % 4) as i32;
        let cx = wall_x + wall_w / 2;
        let cy = wall_y + 16;
        let radius = 6 + pulse * 2;
        let ring_col = scale_color(self.theme.accent, 140);
        for d in -radius..=radius {
            let span = radius - d.abs();
            canvas.px(cx - span, cy + d, ring_col);
            canvas.px(cx + span, cy + d, ring_col);
        }

        // 16 animated stereo-symmetric spectrum analyzer EQ bars.
        let beat_kick = if self.frame % 6 < 2 { 8 } else { 0 };
        let bar_count = 16i32;
        let bar_pitch = 9i32;
        let start_x = wall_x + 9;
        let bottom_y = wall_y + wall_h - 4;

        for idx in 0..bar_count {
            let dist_from_center = (idx * 2 - (bar_count - 1)).abs();
            let wave_idx = (self.frame as usize) / 2 + (idx as usize) * 3 + self.track_index * 5;
            let wave_val = (Wave16::STANDARD.at(wave_idx) + 4) * 3; // 0..24
            let bass_boost = if dist_from_center >= 10 {
                beat_kick
            } else {
                beat_kick / 2
            };
            let height = (10 + wave_val + bass_boost).clamp(6, 46);
            let bx = start_x + idx * bar_pitch;

            // Segmented LED bar (3 px tall blocks with 1 px gap).
            let mut seg = 0i32;
            while seg < height {
                let sy = bottom_y - seg - 3;
                let color = if seg + 4 >= height {
                    Color::rgb(0xFF, 0xFF, 0xFA) // Bright white peak cap
                } else if seg > 28 {
                    self.theme.accent
                } else if seg > 14 {
                    self.theme.secondary
                } else {
                    self.theme.primary
                };
                canvas.rect(bx, sy, 6, 3, color);
                seg += 4;
            }
        }
    }
}

/// Flanking stage speaker cabinets with beat-thumping dual subwoofer cones.
pub(super) struct SpeakerStacks {
    frame: u32,
    theme: PartyTheme,
}

impl SpeakerStacks {
    pub(super) const fn new(frame: u32, theme: PartyTheme) -> Self {
        Self { frame, theme }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let thump = if self.frame % 6 < 2 { 1i32 } else { 0 };
        let cab_dark = Color::rgb(0x16, 0x18, 0x24);
        let cab_mid = Color::rgb(0x28, 0x2C, 0x3E);
        let cone_col = Color::rgb(0x3E, 0x44, 0x5A);
        let dustcap = scale_color(self.theme.primary, 190);

        for &sx in &[58i32, 236i32] {
            // Main speaker stack cabinet (`26 x 44`).
            canvas.rect(sx, 80, 26, 44, cab_dark);
            canvas.rect(sx + 1, 81, 24, 42, cab_mid);
            canvas.rect(sx + 2, 82, 22, 40, cab_dark);
            // Neon vertical accent strip on inner edge.
            let trim_x = if sx < 160 { sx + 24 } else { sx + 1 };
            canvas.rect(trim_x, 82, 1, 40, self.theme.secondary);

            // Upper & lower thumping subwoofer cones.
            for &cy in &[92i32, 111i32] {
                let cx = sx + 13;
                let r = 6 + thump;
                for dy in -r..=r {
                    for dx in -r..=r {
                        let d2 = dx * dx + dy * dy;
                        if d2 <= r * r {
                            let col = if d2 <= 4 {
                                dustcap
                            } else if d2 >= (r - 1) * (r - 1) {
                                Color::rgb(0x10, 0x12, 0x1C)
                            } else {
                                cone_col
                            };
                            canvas.px(cx + dx, cy + dy, col);
                        }
                    }
                }
            }
        }
    }
}

/// Animated rooftop DJ performer wearing neon visor shades and glowing over-ear headphones.
pub(super) struct DjPerformer {
    frame: u32,
    pose: DjPose,
    theme: PartyTheme,
}

impl DjPerformer {
    pub(super) const fn new(frame: u32, pose: DjPose, theme: PartyTheme) -> Self {
        Self { frame, pose, theme }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = 160i32;
        let beat_bob = if (self.frame / 3) % 2 == 0 { 0i32 } else { 1 };
        let head_y = 72 + beat_bob;
        let torso_y = head_y + 11;

        let skin = Color::rgb(0xE8, 0xB4, 0x8E);
        let jacket = Color::rgb(0x1A, 0x18, 0x2E);
        let shirt = Color::rgb(0x2E, 0x2A, 0x48);
        let neon_trim = self.theme.primary;
        let headphone_glow = self.theme.secondary;

        // Torso & stylish neon-trimmed DJ jacket.
        canvas.rect(cx - 10, torso_y, 20, 16, jacket);
        canvas.rect(cx - 4, torso_y, 8, 16, shirt);
        // Neon lapels.
        canvas.rect(cx - 5, torso_y, 1, 14, neon_trim);
        canvas.rect(cx + 4, torso_y, 1, 14, neon_trim);
        // Shoulders.
        canvas.rect(cx - 12, torso_y + 1, 24, 5, jacket);

        // Neck & head.
        canvas.rect(cx - 2, torso_y - 2, 4, 3, skin);
        canvas.rect(cx - 5, head_y, 10, 9, skin);
        // Cool spiky/styled hair.
        canvas.rect(cx - 6, head_y - 2, 12, 3, Color::rgb(0x1E, 0x16, 0x2C));
        canvas.rect(cx - 4, head_y - 4, 8, 2, Color::rgb(0x2A, 0x20, 0x3C));

        // Glowing neon visor sunglasses.
        canvas.rect(cx - 5, head_y + 3, 10, 2, Color::rgb(0x0E, 0x0C, 0x18));
        canvas.rect(cx - 4, head_y + 3, 3, 2, neon_trim);
        canvas.rect(cx + 1, head_y + 3, 3, 2, neon_trim);

        // Over-ear glowing DJ headphones (arc + ear cups).
        canvas.rect(cx - 6, head_y - 3, 12, 1, headphone_glow);
        canvas.rect(cx - 7, head_y - 2, 1, 4, headphone_glow);
        canvas.rect(cx + 6, head_y - 2, 1, 4, headphone_glow);
        canvas.rect(cx - 8, head_y + 1, 3, 5, headphone_glow);
        canvas.rect(cx + 5, head_y + 1, 3, 5, headphone_glow);
        canvas.rect(cx - 7, head_y + 2, 1, 3, Color::rgb(0xFF, 0xFF, 0xFF));
        canvas.rect(cx + 6, head_y + 2, 1, 3, Color::rgb(0xFF, 0xFF, 0xFF));

        // Dynamic DJ arms based on performance pose.
        match self.pose {
            DjPose::Mixing => {
                // Both hands down on mixer & decks.
                canvas.rect(cx - 15, torso_y + 4, 4, 10, jacket);
                canvas.rect(cx + 11, torso_y + 4, 4, 10, jacket);
                canvas.rect(cx - 16, torso_y + 13, 4, 3, skin);
                canvas.rect(cx + 12, torso_y + 13, 4, 3, skin);
            }
            DjPose::ScratchLeft => {
                // Left hand scratching left turntable; right arm raised hyping the crowd!
                let scratch_dx = if self.frame % 4 < 2 { -2 } else { 1 };
                canvas.rect(cx - 18 + scratch_dx, torso_y + 6, 7, 4, jacket);
                canvas.rect(cx - 21 + scratch_dx, torso_y + 10, 4, 4, skin);
                // Right arm up!
                canvas.rect(cx + 12, torso_y - 8, 4, 12, jacket);
                canvas.rect(cx + 12, torso_y - 11, 4, 3, skin);
            }
            DjPose::ScratchRight => {
                // Left hand holding headphone cup; right hand scratching right turntable!
                let scratch_dx = if self.frame % 4 < 2 { 2 } else { -1 };
                canvas.rect(cx - 14, torso_y - 2, 4, 7, jacket);
                canvas.rect(cx - 11, torso_y - 5, 3, 4, skin);
                canvas.rect(cx + 11 + scratch_dx, torso_y + 6, 7, 4, jacket);
                canvas.rect(cx + 17 + scratch_dx, torso_y + 10, 4, 4, skin);
            }
            DjPose::HandsUp => {
                // Both arms raised high in a festival V-shape!
                let pump = if (self.frame / 2) % 2 == 0 { 0i32 } else { -2 };
                canvas.rect(cx - 16, torso_y - 10 + pump, 4, 14, jacket);
                canvas.rect(cx - 17, torso_y - 13 + pump, 4, 3, skin);
                canvas.rect(cx + 12, torso_y - 10 + pump, 4, 14, jacket);
                canvas.rect(cx + 13, torso_y - 13 + pump, 4, 3, skin);
            }
        }
    }
}

/// Illuminated neon DJ booth with elevated platform, dual turntables, VU mixer, and `"DJ"` emblem.
pub(super) struct DjBooth {
    frame: u32,
    theme: PartyTheme,
}

impl DjBooth {
    pub(super) const fn new(frame: u32, theme: PartyTheme) -> Self {
        Self { frame, theme }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let bx = 108i32;
        let by = 98i32;
        let bw = 104i32;
        let bh = 30i32;

        // Elevated stage platform under the DJ booth.
        canvas.rect(92, 124, 136, 8, Color::rgb(0x18, 0x16, 0x28));
        canvas.rect(92, 124, 136, 1, self.theme.primary);

        // Turntable deck top surface (`y = 97..102`).
        canvas.rect(bx - 2, by - 1, bw + 4, 5, Color::rgb(0x28, 0x2C, 0x40));

        // Left & right spinning vinyl turntables / CDJ jog wheels.
        let spin_phase = (self.frame % 8) as i32;
        for &tx in &[118i32, 180i32] {
            canvas.rect(tx, by - 3, 22, 4, Color::rgb(0x12, 0x14, 0x1E));
            canvas.rect(tx + 2, by - 4, 18, 2, self.theme.primary);
            // Spinning platter marker dot.
            let dot_x = tx + 3 + (spin_phase * 2);
            canvas.rect(dot_x, by - 4, 2, 1, Color::rgb(0xFF, 0xFF, 0xFF));
        }

        // Center DJ mixer with animated dual VU meters.
        canvas.rect(146, by - 3, 28, 4, Color::rgb(0x16, 0x18, 0x24));
        let vu_len = 3 + ((self.frame * 3) % 7) as i32;
        for i in 0..vu_len {
            let vu_col = if i >= 7 {
                Color::rgb(0xFF, 0x30, 0x40)
            } else if i >= 5 {
                Color::rgb(0xFF, 0xD8, 0x28)
            } else {
                Color::rgb(0x38, 0xFF, 0x76)
            };
            canvas.px(150 + i, by - 2, vu_col);
            canvas.px(169 - i, by - 2, vu_col);
        }

        // Main neon DJ booth front facade.
        canvas.rect(bx, by + 4, bw, bh - 4, Color::rgb(0x10, 0x0E, 0x20));
        // Outer neon border.
        canvas.rect(bx, by + 4, bw, 2, self.theme.primary);
        canvas.rect(bx, by + bh - 2, bw, 2, self.theme.secondary);
        canvas.rect(bx, by + 4, 2, bh - 4, self.theme.primary);
        canvas.rect(bx + bw - 2, by + 4, 2, bh - 4, self.theme.primary);

        // Animated scrolling neon beat chevrons on left & right of the booth facade.
        let scroll = ((self.frame / 2) % 6) as i32;
        for side in 0..2 {
            let start_x = if side == 0 { bx + 6 } else { bx + 72 };
            for i in 0..4 {
                let cx = start_x + ((i * 6 + scroll) % 24);
                let col = if (i + (self.frame as i32 / 4)) % 2 == 0 {
                    self.theme.secondary
                } else {
                    self.theme.accent
                };
                canvas.rect(cx, by + 10, 3, 12, scale_color(col, 180));
            }
        }

        // Crisp glowing pixel-art "DJ" emblem in the center of the booth!
        let logo_col = if self.frame % 8 < 4 {
            Color::rgb(0xFF, 0xFF, 0xFF)
        } else {
            self.theme.accent
        };
        // Letter 'D' (`x = 151..158, y = 109..121`)
        canvas.rect(151, 109, 2, 12, logo_col);
        canvas.rect(153, 109, 4, 2, logo_col);
        canvas.rect(153, 119, 4, 2, logo_col);
        canvas.rect(157, 111, 2, 8, logo_col);
        // Letter 'J' (`x = 162..169, y = 109..121`)
        canvas.rect(162, 109, 7, 2, logo_col);
        canvas.rect(166, 111, 2, 8, logo_col);
        canvas.rect(162, 119, 5, 2, logo_col);
        canvas.rect(161, 116, 2, 3, logo_col);
    }
}
