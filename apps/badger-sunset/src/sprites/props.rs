//! Roadside Super-Scaler billboard props (palms, cacti, pines, rocks, neon signs, streetlamps,
//! fork gantries, and checkpoint/goal arches) for **Badger Sunset** (`#![no_std]`,
//! `#![forbid(unsafe_code)]`, zero-heap).

use badger_compositor::Color;

use crate::stage::{PropKind, ROAD_HALF_WIDTH_Q8};
use crate::surface::{ACCENT_CYAN, ACCENT_GOLD, ACCENT_PINK, ACCENT_RED, ACCENT_SUNSET};

/// Immutable roadside billboard prop projected at a fixed perspective scale.
#[derive(Clone, Copy)]
pub(crate) struct RoadsideProp {
    kind: PropKind,
    scale_q8: i32,
    half_w_px: i32,
    variant: u8,
    tick: u32,
}

impl RoadsideProp {
    /// Code-free primary constructor binding prop kind, projection scale, width, variant, and tick.
    pub(crate) const fn new(
        kind: PropKind,
        scale_q8: i32,
        half_w_px: i32,
        variant: u8,
        tick: u32,
    ) -> Self {
        Self {
            kind,
            scale_q8,
            half_w_px,
            variant,
            tick,
        }
    }

    /// Returns the projected screen height in pixels for a prop of `kind` at `scale_q8`.
    pub(crate) const fn height_px(kind: PropKind, scale_q8: i32) -> i32 {
        let base = match kind {
            PropKind::PalmTree => 56,
            PropKind::PineTree => 48,
            PropKind::StreetLamp => 52,
            PropKind::NeonBillboard => 36,
            PropKind::Cactus => 30,
            PropKind::CanyonRock => 24,
            PropKind::ForkSign => 44,
            PropKind::CheckpointArch | PropKind::GoalArch => 58,
            PropKind::Empty => 0,
        };
        let h = (base * scale_q8) >> 8;
        if h < 4 {
            4
        } else {
            h
        }
    }

    /// Returns the projected screen half-width in pixels for a prop of `kind`.
    pub(crate) const fn half_width_px(kind: PropKind, scale_q8: i32, dy: i32) -> i32 {
        match kind {
            PropKind::CheckpointArch | PropKind::GoalArch | PropKind::ForkSign => {
                Self::max_i32((ROAD_HALF_WIDTH_Q8 * dy) / 230, 14)
            }
            PropKind::PalmTree => Self::max_i32((22 * scale_q8) >> 8, 4),
            PropKind::NeonBillboard => Self::max_i32((20 * scale_q8) >> 8, 4),
            PropKind::PineTree | PropKind::CanyonRock => Self::max_i32((16 * scale_q8) >> 8, 3),
            PropKind::Cactus | PropKind::StreetLamp => Self::max_i32((12 * scale_q8) >> 8, 3),
            PropKind::Empty => 0,
        }
    }

    const fn max_i32(a: i32, b: i32) -> i32 {
        if a > b {
            a
        } else {
            b
        }
    }

    /// Samples this prop at screen offset `(dx, dy_from_base)` relative to its ground anchor.
    pub(crate) fn sample(self, dx: i32, dy_from_base: i32) -> Option<Color> {
        let h = Self::height_px(self.kind, self.scale_q8);
        if dy_from_base > 2 || dy_from_base < -h {
            return None;
        }
        let up = -dy_from_base; // 0 at ground base, `h` at top

        match self.kind {
            PropKind::PalmTree => self.palm_pixel(dx, up, h),
            PropKind::Cactus => self.cactus_pixel(dx, up, h),
            PropKind::PineTree => self.pine_pixel(dx, up, h),
            PropKind::CanyonRock => self.canyon_rock_pixel(dx, up, h),
            PropKind::NeonBillboard => self.neon_billboard_pixel(dx, up, h),
            PropKind::StreetLamp => self.street_lamp_pixel(dx, up, h),
            PropKind::ForkSign => self.fork_sign_pixel(dx, up, h),
            PropKind::CheckpointArch | PropKind::GoalArch => self.arch_pixel(dx, up, h),
            PropKind::Empty => None,
        }
    }

    fn palm_pixel(self, dx: i32, up: i32, h: i32) -> Option<Color> {
        // Gently curved palm trunk + tropical frond canopy
        let sway = if ((self.tick >> 3) & 1) == 0 { 1 } else { -1 };
        let bend = ((up * up) / (h * 4).max(1)) * if (self.variant & 1) == 0 { 1 } else { -1 };
        let trunk_w = (self.half_w_px / 6).max(1);
        if up < (h * 7) / 10 && (dx - bend).abs() <= trunk_w {
            return Some(if (up & 3) == 0 {
                Color::rgb(0x52, 0x30, 0x1A)
            } else {
                Color::rgb(0x7C, 0x4A, 0x26)
            });
        }
        // Lush swaying palm fronds
        let crown_y = (h * 74) / 100;
        let fdx = dx - bend - sway;
        let fdy = up - crown_y;
        if fdy >= -h / 5 && fdy <= h / 4 {
            let arch = (fdx.abs() * fdx.abs()) / (self.half_w_px * 2).max(1);
            if (fdy + arch).abs() <= (h / 10).max(2) && fdx.abs() <= self.half_w_px {
                return Some(if fdy > 0 {
                    Color::rgb(0x28, 0xA8, 0x48)
                } else {
                    Color::rgb(0x16, 0x6E, 0x34)
                });
            }
        }
        None
    }

    fn cactus_pixel(self, dx: i32, up: i32, h: i32) -> Option<Color> {
        let trunk_w = (self.half_w_px / 3).max(2);
        if dx.abs() <= trunk_w {
            return Some(if dx < 0 {
                Color::rgb(0x36, 0x9C, 0x4A)
            } else {
                Color::rgb(0x22, 0x6E, 0x34)
            });
        }
        // Classic saguaro arms
        let arm_y = h / 2;
        if up >= arm_y && up <= (h * 4) / 5 && dx.abs() >= self.half_w_px - trunk_w {
            return Some(Color::rgb(0x2C, 0x86, 0x40));
        }
        if (up - arm_y).abs() <= trunk_w && dx.abs() <= self.half_w_px {
            return Some(Color::rgb(0x2C, 0x86, 0x40));
        }
        None
    }

    fn pine_pixel(self, dx: i32, up: i32, h: i32) -> Option<Color> {
        if up < h / 5 && dx.abs() <= (self.half_w_px / 5).max(1) {
            return Some(Color::rgb(0x58, 0x36, 0x20));
        }
        if up >= h / 5 {
            let frac = ((h - up) * self.half_w_px) / (h * 4 / 5).max(1);
            if dx.abs() <= frac.max(1) {
                return Some(if (up & 4) == 0 {
                    Color::rgb(0x1C, 0x62, 0x38)
                } else {
                    Color::rgb(0x12, 0x44, 0x28)
                });
            }
        }
        None
    }

    fn canyon_rock_pixel(self, dx: i32, up: i32, h: i32) -> Option<Color> {
        let top_w = (self.half_w_px * (h - up / 2)) / h.max(1);
        if dx.abs() <= top_w.max(2) {
            return Some(if dx < 0 {
                Color::rgb(0xC6, 0x62, 0x3A)
            } else {
                Color::rgb(0x7E, 0x38, 0x26)
            });
        }
        None
    }

    fn neon_billboard_pixel(self, dx: i32, up: i32, h: i32) -> Option<Color> {
        // Twin steel posts + glowing 80s sunset/cyan billboard panel
        let post_x = (self.half_w_px * 2) / 3;
        if up < h / 3 {
            if (dx.abs() - post_x).abs() <= 1 {
                return Some(Color::rgb(0x64, 0x6C, 0x82));
            }
            return None;
        }
        let border = (self.half_w_px / 7).max(1);
        if dx.abs() >= self.half_w_px - border || up <= h / 3 + border || up >= h - border {
            return Some(if (self.variant & 1) == 0 {
                ACCENT_CYAN
            } else {
                ACCENT_PINK
            });
        }
        // Retro striped neon interior
        Some(if ((up + (self.tick as i32 >> 2)) & 4) == 0 {
            Color::rgb(0x28, 0x12, 0x4C)
        } else if (self.variant & 1) == 0 {
            ACCENT_SUNSET
        } else {
            Color::rgb(0x46, 0x20, 0x7A)
        })
    }

    fn street_lamp_pixel(self, dx: i32, up: i32, h: i32) -> Option<Color> {
        let pole_w = (self.half_w_px / 6).max(1);
        if dx.abs() <= pole_w {
            return Some(Color::rgb(0x68, 0x70, 0x88));
        }
        // Overhead lamp arm + glowing neon bulb
        if up >= h - 4 && dx.abs() <= self.half_w_px {
            return Some(if dx.abs() >= self.half_w_px / 2 {
                ACCENT_CYAN
            } else {
                Color::rgb(0x88, 0x92, 0xAA)
            });
        }
        None
    }

    fn fork_sign_pixel(self, dx: i32, up: i32, h: i32) -> Option<Color> {
        // Overhead gantry with bright Left/Right directional chevrons
        let pillar_w = (self.half_w_px / 14).max(2);
        if (dx.abs() - self.half_w_px).abs() <= pillar_w {
            return Some(Color::rgb(0xD8, 0xDE, 0xEC));
        }
        if up >= (h * 62) / 100 && up <= (h * 92) / 100 {
            let blink = ((self.tick >> 3) & 1) == 0;
            if dx.abs() <= 2 {
                return Some(Color::rgb(0xF8, 0xF8, 0xFC));
            }
            if dx < 0 {
                return Some(if blink {
                    ACCENT_CYAN
                } else {
                    Color::rgb(0x16, 0x6A, 0x94)
                });
            }
            return Some(if !blink {
                ACCENT_PINK
            } else {
                Color::rgb(0x9C, 0x22, 0x58)
            });
        }
        None
    }

    fn arch_pixel(self, dx: i32, up: i32, h: i32) -> Option<Color> {
        let pillar_w = (self.half_w_px / 12).max(2);
        if (dx.abs() - self.half_w_px).abs() <= pillar_w {
            return Some(if (up & 4) == 0 {
                Color::rgb(0xF6, 0xF6, 0xFC)
            } else {
                ACCENT_RED
            });
        }
        if up >= (h * 68) / 100 && up <= (h * 95) / 100 {
            let is_goal = matches!(self.kind, PropKind::GoalArch);
            if is_goal {
                // Classic checkered racing finish banner
                let cell = (((dx + self.half_w_px) / 4) + (up / 4)) & 1;
                return Some(if cell == 0 {
                    Color::rgb(0xFC, 0xFC, 0xFE)
                } else {
                    Color::rgb(0x16, 0x16, 0x22)
                });
            }
            // Glowing sunset CHECKPOINT banner
            return Some(if up >= (h * 88) / 100 || up <= (h * 72) / 100 {
                ACCENT_GOLD
            } else {
                Color::rgb(0xC8, 0x22, 0x4C)
            });
        }
        None
    }
}
