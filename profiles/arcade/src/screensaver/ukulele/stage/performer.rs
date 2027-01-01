//! Centerpiece cheerful plump Hawaiian ukulele player in a floral aloha shirt and flower lei,
//! cradling and strumming a classic wooden soprano ukulele.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{PixelCanvas, Wave16};
use super::super::StrumPose;

/// Seated cheerful plump Hawaiian performer strumming and singing along to the island groove.
pub(super) struct UkulelePerformer {
    frame: u32,
    pose: StrumPose,
}

impl UkulelePerformer {
    pub(super) const fn new(frame: u32, pose: StrumPose) -> Self {
        Self { frame, pose }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Rhythmic gentle sway & happy belly bounce in sync with the island strum.
        let sway_x = Wave16::STANDARD.at((self.frame / 6) as usize) / 3;
        let bounce_y: i32 = match self.pose {
            StrumPose::DownStrum => 1,
            StrumPose::UpStrum => -1,
            StrumPose::JoyfulSing => Wave16::STANDARD.at((self.frame / 4) as usize) / 4,
            StrumPose::SwayRest => 0,
        };

        let cx = 160 + sway_x;
        let hip_y = 148i32;
        let torso_y = 112 + bounce_y;
        let head_cy = 96 + bounce_y;

        // Warm skin tones, tropical floral aloha shirt, and board shorts palette.
        let skin = Color::rgb(0xD8, 0x94, 0x62);
        let skin_hi = Color::rgb(0xEC, 0xAE, 0x7A);
        let skin_shadow = Color::rgb(0xAC, 0x6C, 0x42);
        let shirt_base = Color::rgb(0xE0, 0x36, 0x3C); // Vibrant red-coral aloha shirt
        let shirt_shadow = Color::rgb(0xA8, 0x22, 0x2C);
        let shirt_hi = Color::rgb(0xF6, 0x58, 0x54);
        let shorts = Color::rgb(0x1E, 0x62, 0x8E);
        let shorts_hi = Color::rgb(0x2E, 0x82, 0xB2);

        // 1. Crossed legs, board shorts & bare feet (right foot tapping gently to the beat!).
        let tap = if matches!(self.pose, StrumPose::DownStrum) {
            -1
        } else {
            0
        };
        // Wide seated thighs / shorts.
        canvas.rect(cx - 32, hip_y - 4, 64, 14, shorts);
        canvas.rect(cx - 28, hip_y - 2, 56, 4, shorts_hi);
        // Crossed calves & bare feet.
        canvas.rect(cx - 34, hip_y + 4, 18, 9, skin);
        canvas.rect(cx + 16, hip_y + 4, 18, 9, skin);
        canvas.rect(cx - 20, hip_y + 9, 20, 6, skin_shadow);
        canvas.rect(cx + 2, hip_y + 9, 18, 6, skin);
        // Left bare foot resting on mat, right bare foot tapping!
        canvas.rect(cx - 36, hip_y + 8, 9, 6, skin_hi);
        canvas.rect(cx + 27, hip_y + 7 + tap, 9, 6, skin_hi);

        // 2. Big, round, cozy plump belly & broad shoulders in floral Hawaiian aloha shirt!
        let belly_cx = cx;
        let belly_cy = torso_y + 20;
        let rx = 27i32;
        let ry = 21i32;
        for dy in -ry..=ry {
            for dx in -rx..=rx {
                // Smooth wide plump ellipse (rx = 27, ry = 21).
                let norm = (dx * dx * 100) / (rx * rx) + (dy * dy * 100) / (ry * ry);
                if norm <= 100 {
                    let col = if dx < -12 || dy > 12 {
                        shirt_shadow
                    } else if dx > 10 && dy < 6 {
                        shirt_hi
                    } else {
                        shirt_base
                    };
                    canvas.px(belly_cx + dx, belly_cy + dy, col);
                }
            }
        }

        // Open aloha shirt collar & center button placket.
        canvas.rect(cx - 6, torso_y - 1, 12, 6, skin);
        canvas.rect(cx - 4, torso_y + 4, 8, 3, skin_shadow);
        canvas.rect(cx - 9, torso_y, 4, 6, shirt_hi);
        canvas.rect(cx + 5, torso_y, 4, 6, shirt_hi);

        // Cheerful yellow & white hibiscus floral prints across his wide round aloha shirt.
        let flowers = [
            (-16, 12),
            (-12, 26),
            (15, 10),
            (18, 24),
            (-4, 33),
            (8, 34),
            (-20, 20),
            (21, 16),
        ];
        for (idx, &(fx, fy)) in flowers.iter().enumerate() {
            let px = cx + fx;
            let py = torso_y + fy;
            let petal = if idx % 2 == 0 {
                Color::rgb(0xFF, 0xE2, 0x58)
            } else {
                Color::rgb(0xFF, 0xF8, 0xE4)
            };
            let center = Color::rgb(0xFF, 0x7A, 0x38);
            canvas.px(px, py - 1, petal);
            canvas.px(px, py + 1, petal);
            canvas.px(px - 1, py, petal);
            canvas.px(px + 1, py, petal);
            canvas.px(px, py, center);
            // Tiny green palm leaf next to each flower.
            canvas.px(px + 2, py + 1, Color::rgb(0x38, 0xB8, 0x58));
        }

        // Colorful Hawaiian flower lei garland draped around his broad neck & shoulders!
        let lei_colors = [
            Color::rgb(0xFF, 0x78, 0xB8),
            Color::rgb(0xFF, 0xE8, 0x58),
            Color::rgb(0xFF, 0xFA, 0xF0),
            Color::rgb(0xFF, 0x92, 0x54),
        ];
        let lei_pts = [
            (-12, 2),
            (-9, 6),
            (-6, 9),
            (-2, 11),
            (2, 11),
            (6, 9),
            (9, 6),
            (12, 2),
        ];
        for (i, &(lx, ly)) in lei_pts.iter().enumerate() {
            canvas.rect(
                cx + lx - 1,
                torso_y + ly,
                3,
                3,
                lei_colors[i % lei_colors.len()],
            );
        }

        // 3. Round, jovial head, curly island hair, hibiscus behind ear, and happy singing face.
        // Wide neck.
        canvas.rect(cx - 7, head_cy + 10, 14, 7, skin_shadow);
        canvas.rect(cx - 5, head_cy + 10, 10, 6, skin);

        // Fluffy dark curly hair silhouette behind & above the head.
        let hair_dark = Color::rgb(0x22, 0x16, 0x14);
        let hair_hi = Color::rgb(0x3E, 0x2A, 0x24);
        for dy in -15..=8i32 {
            for dx in -16..=16i32 {
                if dx * dx * 100 / (16 * 16) + dy * dy * 100 / (14 * 14) <= 100 {
                    let col = if (dx + dy) % 4 == 0 && dy < -2 {
                        hair_hi
                    } else {
                        hair_dark
                    };
                    canvas.px(cx + dx, head_cy + dy - 2, col);
                }
            }
        }
        // Extra wavy curls on both sides.
        canvas.rect(cx - 17, head_cy - 4, 4, 11, hair_dark);
        canvas.rect(cx + 13, head_cy - 4, 4, 11, hair_dark);

        // Round plump face with full cheeks and gentle double-chin curve.
        for dy in -10..=12i32 {
            for dx in -13..=13i32 {
                if dx * dx * 100 / (13 * 13) + dy * dy * 100 / (11 * 11) <= 100 {
                    let col = if dy > 8 {
                        skin_shadow
                    } else if dx > 4 && dy < 3 {
                        skin_hi
                    } else {
                        skin
                    };
                    canvas.px(cx + dx, head_cy + dy, col);
                }
            }
        }

        // Cute ears + bright coral hibiscus flower tucked behind his right ear!
        canvas.rect(cx - 14, head_cy - 1, 3, 5, skin);
        canvas.rect(cx + 11, head_cy - 1, 3, 5, skin_hi);
        canvas.rect(cx + 12, head_cy - 5, 4, 4, Color::rgb(0xFF, 0x4E, 0x7A));
        canvas.px(cx + 13, head_cy - 4, Color::rgb(0xFF, 0xEC, 0x5E));

        // Rosy happy cheeks.
        canvas.rect(cx - 9, head_cy + 2, 3, 2, Color::rgb(0xEC, 0x78, 0x6E));
        canvas.rect(cx + 6, head_cy + 2, 3, 2, Color::rgb(0xEC, 0x78, 0x6E));

        // Happy eyes (blissfully closed `^ ^` while singing or during periodic blinks).
        let eye_col = Color::rgb(0x1E, 0x14, 0x12);
        let blinking = (self.frame % 90) >= 86;
        if self.pose == StrumPose::JoyfulSing || blinking {
            // Happy arched closed eyes.
            canvas.px(cx - 6, head_cy - 2, eye_col);
            canvas.px(cx - 5, head_cy - 3, eye_col);
            canvas.px(cx - 4, head_cy - 2, eye_col);
            canvas.px(cx + 4, head_cy - 2, eye_col);
            canvas.px(cx + 5, head_cy - 3, eye_col);
            canvas.px(cx + 6, head_cy - 2, eye_col);
        } else {
            canvas.rect(cx - 6, head_cy - 3, 2, 2, eye_col);
            canvas.rect(cx + 4, head_cy - 3, 2, 2, eye_col);
            canvas.px(cx - 6, head_cy - 3, Color::rgb(0xFF, 0xFF, 0xFF));
            canvas.px(cx + 4, head_cy - 3, Color::rgb(0xFF, 0xFF, 0xFF));
        }

        // Friendly rounded nose.
        canvas.rect(cx - 1, head_cy, 3, 2, skin_shadow);

        // Big warm smile (opens joyfully when singing along!).
        if self.pose == StrumPose::JoyfulSing {
            canvas.rect(cx - 4, head_cy + 4, 8, 4, Color::rgb(0x7A, 0x22, 0x28));
            canvas.rect(cx - 3, head_cy + 4, 6, 1, Color::rgb(0xFF, 0xFC, 0xF4));
        } else {
            canvas.rect(cx - 4, head_cy + 5, 8, 2, Color::rgb(0xFF, 0xFC, 0xF4));
            canvas.px(cx - 5, head_cy + 4, eye_col);
            canvas.px(cx + 4, head_cy + 4, eye_col);
        }

        // 4. Left arm (sleeves + forearm) reaching to cradle the ukulele neck.
        let fret_shift = (((self.frame / 24) % 3) as i32) - 1;
        // Left aloha sleeve.
        canvas.rect(cx - 33, torso_y + 4, 10, 12, shirt_base);
        canvas.rect(cx - 33, torso_y + 4, 3, 12, shirt_shadow);
        // Left plump forearm curving up to the fretboard.
        canvas.rect(cx - 33, torso_y + 14, 9, 8, skin);
        canvas.rect(cx - 28 + fret_shift, torso_y + 11, 8, 6, skin_hi);

        // 5. Classic Wooden Soprano Ukulele cradled snugly across his big round belly!
        SopranoUkulele::new(cx, torso_y + 20, self.pose).draw(canvas);

        // 6. Left fretting fingers curled gently over the ukulele neck.
        canvas.rect(cx - 22 + fret_shift, torso_y + 9, 5, 4, skin_hi);
        canvas.rect(cx - 21 + fret_shift, torso_y + 10, 3, 2, skin);

        // 7. Right arm (sleeve + forearm) & animated strumming hand sweeping across the strings!
        canvas.rect(cx + 23, torso_y + 4, 10, 12, shirt_hi);
        canvas.rect(cx + 24, torso_y + 14, 9, 10, skin_hi);
        let strum_dy: i32 = match self.pose {
            StrumPose::DownStrum => 4,
            StrumPose::UpStrum => -3,
            StrumPose::JoyfulSing => {
                if (self.frame / 6) % 2 == 0 {
                    3
                } else {
                    -2
                }
            }
            StrumPose::SwayRest => 0,
        };
        // Forearm crossing over lower bout toward the sound hole.
        canvas.rect(cx + 12, torso_y + 20 + strum_dy / 2, 16, 6, skin);
        // Strumming hand right over the ukulele strings!
        canvas.rect(cx + 6, torso_y + 19 + strum_dy, 7, 5, skin_hi);
        canvas.px(cx + 5, torso_y + 21 + strum_dy, skin);
    }
}

/// Classic wooden figure-8 soprano ukulele with diagonal fretboard, headstock, rosette, and strings.
struct SopranoUkulele {
    cx: i32,
    uke_y: i32,
    pose: StrumPose,
}

impl SopranoUkulele {
    const fn new(cx: i32, uke_y: i32, pose: StrumPose) -> Self {
        Self { cx, uke_y, pose }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = self.cx;
        let uke_y = self.uke_y;
        let wood_dark = Color::rgb(0x88, 0x4A, 0x1E);
        let wood_mid = Color::rgb(0xC8, 0x7A, 0x32);
        let wood_light = Color::rgb(0xE8, 0xA4, 0x4E);
        let binding = Color::rgb(0xF8, 0xE6, 0xB8);
        let fretboard = Color::rgb(0x46, 0x28, 0x18);
        let hole = Color::rgb(0x2A, 0x14, 0x0C);
        let string_col = if matches!(self.pose, StrumPose::DownStrum | StrumPose::UpStrum) {
            Color::rgb(0xFF, 0xFC, 0xDC)
        } else {
            Color::rgb(0xE8, 0xDC, 0xBE)
        };

        // Diagonal wooden neck & fretboard extending up-left from the body.
        for i in 0..22i32 {
            let nx = cx - 8 - i;
            let ny = uke_y - 2 - (i / 3);
            canvas.rect(nx, ny, 2, 5, fretboard);
            canvas.px(nx, ny + 4, wood_dark);
            if i % 4 == 2 {
                canvas.px(nx, ny + 2, Color::rgb(0xD8, 0xD2, 0xC4)); // Fret marker
            }
        }

        // Headstock & 4 tiny pearl tuning pegs at the top-left of the neck.
        let hx = cx - 35;
        let hy = uke_y - 11;
        canvas.rect(hx, hy, 7, 7, wood_dark);
        canvas.rect(hx + 1, hy + 1, 5, 5, wood_mid);
        canvas.px(hx + 1, hy - 1, binding);
        canvas.px(hx + 4, hy - 1, binding);
        canvas.px(hx + 1, hy + 7, binding);
        canvas.px(hx + 4, hy + 7, binding);

        // Classic figure-8 ukulele body (upper bout + waist + larger lower bout).
        // Upper bout (left side of body).
        for dy in -6..=6i32 {
            for dx in -6..=6i32 {
                if dx * dx + dy * dy <= 38 {
                    let col = if dx * dx + dy * dy >= 28 {
                        wood_dark
                    } else if dy < 0 {
                        wood_light
                    } else {
                        wood_mid
                    };
                    canvas.px(cx - 3 + dx, uke_y + dy, col);
                }
            }
        }
        // Lower bout (right side of body, slightly larger).
        for dy in -8..=8i32 {
            for dx in -8..=8i32 {
                if dx * dx + dy * dy <= 66 {
                    let col = if dx * dx + dy * dy >= 52 {
                        wood_dark
                    } else if dy < -1 {
                        wood_light
                    } else {
                        wood_mid
                    };
                    canvas.px(cx + 8 + dx, uke_y + 2 + dy, col);
                }
            }
        }
        // Cream rosette ring & dark round sound hole.
        canvas.rect(cx - 2, uke_y - 2, 7, 7, binding);
        canvas.rect(cx - 1, uke_y - 1, 5, 5, hole);

        // Wooden bridge on the lower bout.
        canvas.rect(cx + 9, uke_y - 1, 3, 7, fretboard);

        // Four fine nylon strings running from headstock across sound hole to bridge.
        for s in 0..4i32 {
            let sy_end = uke_y + s;
            let sy_start = hy + 2 + (s / 2);
            let steps = 16i32;
            for k in 0..=steps {
                let px = (hx + 5) + ((cx + 9 - (hx + 5)) * k) / steps;
                let py = sy_start + ((sy_end - sy_start) * k) / steps;
                if (k & 1) == 0 {
                    canvas.px(px, py, string_col);
                }
            }
        }
    }
}
