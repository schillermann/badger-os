//! Vehicle sprites for **Badger Sunset**: NPC highway traffic, foreground player Badger
//! convertibles, and depth-sorted rival player roadsters (`#![no_std]`, `#![forbid(unsafe_code)]`,
//! zero-heap).

use badger_compositor::Color;

use crate::engine::{DriverState, MAX_PLAYERS};
use crate::stage::CarKind;
use crate::surface::{ACCENT_GOLD, PLAYER_PALETTES};

const TRAFFIC_COLORS: [Color; 5] = [
    Color::rgb(0x34, 0xB8, 0xFF), // Electric cyan coupe
    Color::rgb(0xFF, 0xD4, 0x38), // Canary yellow sports car
    Color::rgb(0xF0, 0xF2, 0xF8), // Pearl white cruiser
    Color::rgb(0x3A, 0xD8, 0x74), // Mint green compact
    Color::rgb(0xB8, 0x52, 0xF4), // Synth violet coupe
];

/// Immutable NPC traffic car billboard projected at a fixed perspective scale.
#[derive(Clone, Copy)]
pub(crate) struct TrafficCarSprite {
    kind: CarKind,
    scale_q8: i32,
    half_w_px: i32,
    color_idx: u8,
}

impl TrafficCarSprite {
    /// Code-free primary constructor binding vehicle class, scale, width, and paint index.
    pub(crate) const fn new(kind: CarKind, scale_q8: i32, half_w_px: i32, color_idx: u8) -> Self {
        Self {
            kind,
            scale_q8,
            half_w_px,
            color_idx,
        }
    }

    /// Returns the projected screen height in pixels for a traffic car of `kind`.
    pub(crate) const fn height_px(kind: CarKind, scale_q8: i32) -> i32 {
        let base = match kind {
            CarKind::Compact => 18,
            CarKind::Coupe => 16,
            CarKind::Van => 24,
            CarKind::Empty => 0,
        };
        let h = (base * scale_q8) >> 8;
        if h < 4 {
            4
        } else {
            h
        }
    }

    /// Returns the projected screen half-width in pixels for a traffic car of `kind`.
    pub(crate) const fn half_width_px(kind: CarKind, scale_q8: i32) -> i32 {
        let base = match kind {
            CarKind::Compact => 14,
            CarKind::Coupe => 16,
            CarKind::Van => 15,
            CarKind::Empty => 0,
        };
        let w = (base * scale_q8) >> 8;
        if w < 3 {
            3
        } else {
            w
        }
    }

    /// Samples this NPC vehicle at screen offset `(dx, dy_from_base)` from its ground anchor.
    pub(crate) fn sample(self, dx: i32, dy_from_base: i32) -> Option<Color> {
        let h = Self::height_px(self.kind, self.scale_q8);
        if dy_from_base > 2 || dy_from_base < -h {
            return None;
        }
        let up = -dy_from_base;
        let body_color = TRAFFIC_COLORS[(self.color_idx as usize) % TRAFFIC_COLORS.len()];

        // Ground drop shadow
        if dy_from_base >= 0 {
            return Some(Color::rgb(0x18, 0x16, 0x24));
        }
        // Rear tires
        if up <= h / 4 && dx.abs() >= (self.half_w_px * 5) / 8 {
            return Some(Color::rgb(0x16, 0x18, 0x20));
        }
        // Lower chassis + glowing red taillights + rear bumper
        if up <= (h * 56) / 100 {
            if up >= (h * 34) / 100 && up <= (h * 48) / 100 && dx.abs() >= (self.half_w_px * 5) / 9
            {
                return Some(Color::rgb(0xFF, 0x2C, 0x34));
            }
            if up <= h / 4 {
                return Some(Color::rgb(0x28, 0x2C, 0x3A));
            }
            return Some(body_color);
        }
        // Upper cabin & tinted rear windshield
        let roof_half_w = match self.kind {
            CarKind::Van => (self.half_w_px * 8) / 9,
            _ => (self.half_w_px * 2) / 3,
        };
        if dx.abs() <= roof_half_w {
            if dx.abs() <= (roof_half_w * 4) / 5 && up < (h * 88) / 100 {
                return Some(Color::rgb(0x22, 0x34, 0x52)); // Tinted rear window
            }
            return Some(body_color);
        }
        None
    }
}

/// Foreground Badger convertible roadster driven by the viewport's owning player.
#[derive(Clone, Copy)]
pub(crate) struct PlayerRoadster<'a> {
    driver: &'a DriverState,
    slot: usize,
    tick_counter: u32,
    center_x: i32,
}

impl<'a> PlayerRoadster<'a> {
    /// Code-free primary constructor binding driver state, slot palette, tick, and center X.
    pub(crate) const fn new(
        driver: &'a DriverState,
        slot: usize,
        tick_counter: u32,
        center_x: i32,
    ) -> Self {
        Self {
            driver,
            slot,
            tick_counter,
            center_x,
        }
    }

    /// Samples the foreground convertible at virtual screen pixel `(px, py)`.
    pub(crate) fn sample(&self, px: i32, py: i32) -> Option<Color> {
        let base_y = 192;
        let dx = px - self.center_x;
        let up = base_y - py; // 0 at tires bottom, ~36 at windshield/driver top
        if !(-4..=38).contains(&up) || dx.abs() > 44 {
            return None;
        }

        let (body_paint, body_highlight, _badge) = PLAYER_PALETTES[self.slot.min(MAX_PLAYERS - 1)];

        // Tire smoke / drift sparks / off-road sand plumes
        let tick = self.tick_counter as i32;
        if (self.driver.is_drifting() || self.driver.is_offroad())
            && up <= 8
            && (24..=42).contains(&dx.abs())
        {
            let puff = ((px * 5 + py * 3 + tick * 7) & 7) < 4;
            if puff {
                return Some(if self.driver.is_offroad() {
                    Color::rgb(0xDC, 0xB8, 0x7A)
                } else {
                    Color::rgb(0xEA, 0xEE, 0xF8)
                });
            }
        }

        // Ground drop shadow
        if up <= 0 && dx.abs() <= 30 {
            return Some(Color::rgb(0x16, 0x12, 0x20));
        }

        // Wide rear sports tires (with animated tread shimmer when moving)
        if (1..=10).contains(&up) && (16..=29).contains(&dx.abs()) {
            let tread = self.driver.speed_kmh() > 10 && (((up + (tick >> 1)) & 3) == 0);
            return Some(if tread {
                Color::rgb(0x28, 0x2C, 0x38)
            } else {
                Color::rgb(0x12, 0x14, 0x1C)
            });
        }

        // Rear diffuser & quad chrome exhaust tips
        if (2..=6).contains(&up) && dx.abs() <= 15 {
            if (7..=12).contains(&dx.abs()) && (3..=5).contains(&up) {
                return Some(Color::rgb(0xD8, 0xE2, 0xF0)); // Chrome exhaust
            }
            return Some(Color::rgb(0x24, 0x22, 0x2C));
        }

        // Widebody exotic roadster rear deck & fenders (color-coded per player)
        if (7..=19).contains(&up) {
            let half_w = if up <= 13 { 28 } else { 25 - (up - 13) / 2 };
            if dx.abs() <= half_w {
                // Iconic 80s louvered taillight grille across the rear
                if (11..=14).contains(&up) && dx.abs() >= 11 && dx.abs() <= 24 {
                    let brake = self.driver.is_braking();
                    if (up == 12 || up == 13) && (dx.abs() >= 15 || brake) {
                        return Some(if brake {
                            Color::rgb(0xFF, 0x4E, 0x38)
                        } else {
                            Color::rgb(0xE8, 0x22, 0x2E)
                        });
                    }
                    return Some(Color::rgb(0x26, 0x16, 0x1E)); // Dark rear louver grille
                }
                // Golden license plate in the center
                if (8..=11).contains(&up) && dx.abs() <= 5 {
                    return Some(ACCENT_GOLD);
                }
                // Sunlit top highlight along the rear deck
                if up >= 18 {
                    return Some(body_highlight);
                }
                // Signature roadster body paint
                return Some(body_paint);
            }
        }

        // Open-top convertible cockpit, windshield frame, and Badger driver!
        if (20..=32).contains(&up) {
            let cabin_w = 21 - (up - 20) / 3;
            if dx.abs() <= cabin_w {
                // Chrome windshield surround on edges & top
                if dx.abs() >= cabin_w - 1 || up == 32 {
                    return Some(Color::rgb(0xE8, 0xEE, 0xF8));
                }

                // Badger driver (left seat, `dx ~ -7`) with black-and-white stripes + fluttering scarf!
                let bdx = dx + 7;
                let bdy = up - 26;
                if bdx * bdx + bdy * bdy <= 20 {
                    if bdx.abs() <= 1 {
                        return Some(Color::rgb(0xF8, 0xFA, 0xFE)); // White badger blaze
                    }
                    if bdx.abs() <= 3 {
                        return Some(Color::rgb(0x1E, 0x22, 0x30)); // Dark badger stripes
                    }
                    return Some(Color::rgb(0xEA, 0xEE, 0xF6));
                }
                // Fluttering golden-pink sunset scarf streaming in the breeze
                let flutter = if ((tick >> 2) & 1) == 0 { 1 } else { -1 };
                if (21..=23).contains(&(up + flutter)) && (-15..=-10).contains(&dx) {
                    return Some(ACCENT_GOLD);
                }

                // Co-pilot silhouette (right seat, `dx ~ +7`)
                let pdx = dx - 7;
                let pdy = up - 25;
                if pdx * pdx + pdy * pdy <= 16 {
                    return Some(if pdy >= 1 {
                        Color::rgb(0xF4, 0xC6, 0x62) // Sunlit hair in the wind
                    } else {
                        Color::rgb(0xFF, 0x68, 0x8A) // 80s coral jacket
                    });
                }

                // Dark convertible interior + subtle blue-tinted windshield glass
                return Some(if up >= 27 {
                    Color::rgb(0x32, 0x4E, 0x72)
                } else {
                    Color::rgb(0x20, 0x1A, 0x28)
                });
            }
        }

        None
    }
}

/// Another human player's convertible roadster projected as a depth-sorted 3D billboard.
#[derive(Clone, Copy)]
pub(crate) struct RivalRoadster {
    scale_q8: i32,
    half_w: i32,
    rival_slot: usize,
}

impl RivalRoadster {
    /// Code-free primary constructor binding projection scale, half-width, and rival player slot.
    pub(crate) const fn new(scale_q8: i32, half_w: i32, rival_slot: usize) -> Self {
        Self {
            scale_q8,
            half_w,
            rival_slot,
        }
    }

    /// Projected screen height in pixels at `scale_q8`.
    pub(crate) const fn height_px(scale_q8: i32) -> i32 {
        let h = (15 * scale_q8) >> 8;
        if h < 4 {
            4
        } else {
            h
        }
    }

    /// Projected screen half-width in pixels at `scale_q8`.
    pub(crate) const fn half_width_px(scale_q8: i32) -> i32 {
        let w = (17 * scale_q8) >> 8;
        if w < 4 {
            4
        } else {
            w
        }
    }

    /// Samples this rival convertible at screen offset `(dx, dy)` from its ground anchor.
    pub(crate) fn sample(self, dx: i32, dy: i32) -> Option<Color> {
        let h = Self::height_px(self.scale_q8);
        let up = -dy;
        if up < 0 || up > h {
            return None;
        }

        let (body_paint, body_highlight, _) = PLAYER_PALETTES[self.rival_slot.min(MAX_PLAYERS - 1)];

        // Ground shadow + wide rear tires
        if up <= (h / 5).max(1) {
            if dx.abs() <= self.half_w && dx.abs() >= (self.half_w * 5) / 10 {
                return Some(Color::rgb(0x14, 0x14, 0x1E));
            }
            return if dx.abs() <= (self.half_w * 9) / 10 {
                Some(Color::rgb(0x1E, 0x18, 0x28))
            } else {
                None
            };
        }

        // Open-top convertible cockpit & twin headrests
        let deck_top = (h * 64) / 100;
        if up > deck_top {
            let cabin_w = (self.half_w * 72) / 100;
            if dx.abs() > cabin_w {
                return None;
            }
            if up == h || dx.abs() >= cabin_w - 1 {
                return Some(Color::rgb(0xE8, 0xEE, 0xF8)); // Chrome windshield frame
            }
            // Badger driver silhouette on left
            if (dx + (cabin_w / 3)).abs() <= (cabin_w / 5).max(1) {
                return Some(Color::rgb(0xF0, 0xF4, 0xFC));
            }
            return Some(Color::rgb(0x28, 0x3C, 0x5C));
        }

        // Sleek exotic rear deck, taillights & license plate
        if dx.abs() <= self.half_w {
            let tail_y = (h * 42) / 100;
            if (up - tail_y).abs() <= 1 && dx.abs() >= (self.half_w * 42) / 100 {
                return Some(Color::rgb(0xFF, 0x2C, 0x38));
            }
            if up <= tail_y && dx.abs() <= (self.half_w / 5).max(1) {
                return Some(ACCENT_GOLD);
            }
            if up >= deck_top - 1 {
                return Some(body_highlight);
            }
            return Some(body_paint);
        }
        None
    }
}
