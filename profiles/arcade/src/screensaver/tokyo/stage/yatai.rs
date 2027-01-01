//! Centerpiece warm-lit wooden Tokyo ramen yatai (street stall), animated ramen chef,
//! ceramic ramen bowls, late-night stool customer, swaying red chochin paper lanterns,
//! and rising wispy ramen steam plumes.

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::canvas::{PixelCanvas, Wave16};
use crate::screensaver::particles::RisingPuff;

use super::super::{AlleyEvent, ChefPose};

/// Cozy warm-lit wooden Tokyo ramen yatai (street stall) with noren curtains, chef, bowls & lanterns.
pub(super) struct RamenYatai {
    frame: u32,
    chef_pose: ChefPose,
    event: AlleyEvent,
}

impl RamenYatai {
    pub(super) const fn new(frame: u32, chef_pose: ChefPose, event: AlleyEvent) -> Self {
        Self {
            frame,
            chef_pose,
            event,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let sx = 86;
        let sw = 148;

        // Warm golden interior backdrop (extra glow during WokFlare).
        let flare_boost = matches!(self.event, AlleyEvent::WokFlare { .. });
        let interior_bg = if flare_boost {
            Color::rgb(0x6E, 0x42, 0x1A)
        } else {
            Color::rgb(0x52, 0x30, 0x14)
        };
        let wall_light = if flare_boost {
            Color::rgb(0xF6, 0xB8, 0x4E)
        } else {
            Color::rgb(0xD8, 0x94, 0x38)
        };

        // Wooden stall back & warm glowing interior (`x = 92..228`, `y = 82..144`).
        canvas.rect(sx + 6, 82, sw - 12, 62, interior_bg);
        canvas.rect(sx + 10, 86, sw - 20, 34, wall_light);

        // Warm menu wooden plaques hanging on the back wall.
        for i in 0..4 {
            let mx = sx + 18 + i * 12;
            canvas.rect(mx, 90, 7, 15, Color::rgb(0xF2, 0xDF, 0xB4));
            canvas.rect(mx + 2, 92, 3, 10, Color::rgb(0x2E, 0x1E, 0x14));
        }

        // Warm hanging pendant light bulb inside the stall.
        canvas.rect(159, 84, 2, 6, Color::rgb(0x24, 0x18, 0x10));
        canvas.rect(156, 90, 8, 3, Color::rgb(0xFF, 0xF4, 0xB8));

        // Animated Ramen Chef standing behind the counter (`cx = 160`).
        RamenChef::new(164, 96, self.chef_pose, self.frame).draw(canvas);

        // Simmering metallic tonkotsu broth pot on the counter burner (`x = 134..154`, `y = 109..121`).
        canvas.rect(134, 110, 20, 11, Color::rgb(0x76, 0x80, 0x8E));
        canvas.rect(136, 110, 16, 2, Color::rgb(0xB8, 0xC4, 0xD4));
        canvas.rect(135, 113, 4, 7, Color::rgb(0x98, 0xA4, 0xB4));
        // Subtle blue-orange gas flame under the pot.
        let flame = if (self.frame / 4) % 2 == 0 {
            Color::rgb(0x3C, 0xB8, 0xFF)
        } else {
            Color::rgb(0xFF, 0x9C, 0x2E)
        };
        canvas.rect(138, 121, 12, 1, flame);

        // Slanted Japanese tiled roof awning (`x = 80..240`, `y = 66..84`).
        for row in 0..16 {
            let expand = row / 2;
            let tile_col = if row % 3 == 0 {
                Color::rgb(0x2E, 0x36, 0x4E)
            } else {
                Color::rgb(0x1E, 0x24, 0x38)
            };
            canvas.rect(sx + 2 - expand, 66 + row, sw - 4 + expand * 2, 1, tile_col);
        }
        // Wooden awning fascia beam.
        canvas.rect(sx - 6, 81, sw + 12, 4, Color::rgb(0x5E, 0x38, 0x1E));
        canvas.rect(sx - 6, 81, sw + 12, 1, Color::rgb(0x8A, 0x56, 0x32));

        // Left & right wooden corner posts.
        canvas.rect(sx + 4, 85, 5, 61, Color::rgb(0x56, 0x32, 0x1A));
        canvas.rect(sx + sw - 9, 85, 5, 61, Color::rgb(0x56, 0x32, 0x1A));

        // Fluttering crimson Noren curtains hanging under the awning (`y = 85..97`).
        let noren_sway = Wave16::GENTLE.at((self.frame / 6) as usize) / 2;
        for panel in 0..5 {
            let nx = sx + 12 + panel * 25;
            let nh = 12
                + if (panel + (self.frame as i32 / 10)) % 2 == 0 {
                    1
                } else {
                    0
                };
            canvas.rect(nx + noren_sway, 85, 22, nh, Color::rgb(0xA8, 0x1E, 0x2E));
            canvas.rect(nx + noren_sway, 85, 22, 2, Color::rgb(0x7C, 0x14, 0x22));
            // White circular Japanese crest emblem on each noren panel.
            canvas.rect(nx + 8 + noren_sway, 90, 6, 4, Color::rgb(0xF6, 0xEC, 0xDC));
            canvas.rect(nx + 9 + noren_sway, 91, 4, 2, Color::rgb(0xA8, 0x1E, 0x2E));
        }

        // Wooden ramen counter top (`y = 121..126`) and slatted wooden front base (`y = 126..145`).
        canvas.rect(sx + 2, 121, sw - 4, 5, Color::rgb(0xA8, 0x6E, 0x3B));
        canvas.rect(sx + 2, 121, sw - 4, 1, Color::rgb(0xD8, 0x9C, 0x5E));
        canvas.rect(sx + 6, 126, sw - 12, 19, Color::rgb(0x5A, 0x36, 0x1C));
        // Vertical wooden slats on stall front.
        let mut slat_x = sx + 12;
        while slat_x < sx + sw - 10 {
            canvas.rect(slat_x, 126, 2, 19, Color::rgb(0x42, 0x26, 0x12));
            slat_x += 10;
        }

        // Steaming ceramic ramen bowls & chopsticks on the wooden counter.
        RamenBowl::new(119, 117).draw(canvas);
        RamenBowl::new(172, 117).draw(canvas);
        // Red chopstick cup & ceramic sake bottle.
        canvas.rect(194, 115, 5, 6, Color::rgb(0xC8, 0x28, 0x30));
        canvas.rect(195, 112, 1, 3, Color::rgb(0xE8, 0xC8, 0x92));
        canvas.rect(197, 113, 1, 2, Color::rgb(0xE8, 0xC8, 0x92));
        canvas.rect(204, 116, 4, 5, Color::rgb(0xE6, 0xE2, 0xD6));
        canvas.rect(205, 114, 2, 2, Color::rgb(0xE6, 0xE2, 0xD6));

        // Wooden customer stools in front of the stall.
        for &stool_x in &[118, 158, 196] {
            canvas.rect(stool_x, 134, 14, 3, Color::rgb(0x96, 0x5E, 0x30));
            canvas.rect(stool_x + 2, 137, 2, 10, Color::rgb(0x64, 0x3C, 0x1E));
            canvas.rect(stool_x + 10, 137, 2, 10, Color::rgb(0x64, 0x3C, 0x1E));
        }

        // Cozy late-night customer sitting on the left stool enjoying steaming ramen.
        CounterCustomer::new(124, 106, self.frame).draw(canvas);

        // Twin glowing swaying red Chochin paper lanterns hanging on both corners.
        let lantern_sway = Wave16::GENTLE.at((self.frame / 7) as usize) / 2;
        ChochinLantern::new(sx - 2 + lantern_sway, 86).draw(canvas);
        ChochinLantern::new(sx + sw - 8 + lantern_sway, 86).draw(canvas);
    }
}

/// Animated ramen chef behind the stall counter wearing a happi coat and hachimaki headband.
struct RamenChef {
    cx: i32,
    cy: i32,
    pose: ChefPose,
    frame: u32,
}

impl RamenChef {
    const fn new(cx: i32, cy: i32, pose: ChefPose, frame: u32) -> Self {
        Self {
            cx,
            cy,
            pose,
            frame,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let bob = if (self.frame / 8) % 2 == 0 { 0 } else { 1 };
        let head_y = self.cy + bob;
        let cx = self.cx;

        // Dark indigo happi coat / apron torso.
        canvas.rect(cx - 8, head_y + 11, 16, 14, Color::rgb(0x20, 0x2C, 0x48));
        // White collar V-trim.
        canvas.rect(cx - 3, head_y + 11, 6, 3, Color::rgb(0xEE, 0xF0, 0xF4));

        // Chef's warm face & dark hair.
        canvas.rect(cx - 5, head_y + 2, 10, 9, Color::rgb(0xF0, 0xC2, 0x98));
        canvas.rect(cx - 5, head_y, 10, 3, Color::rgb(0x22, 0x1C, 0x24));
        // Iconic white Hachimaki chef headband with trailing knot.
        canvas.rect(cx - 6, head_y + 2, 12, 2, Color::rgb(0xF8, 0xF8, 0xFC));
        canvas.rect(cx + 6, head_y + 3, 2, 2, Color::rgb(0xE2, 0xE6, 0xF0));
        // Happy focused eyes & smile.
        canvas.px(cx - 2, head_y + 6, Color::rgb(0x24, 0x18, 0x14));
        canvas.px(cx + 2, head_y + 6, Color::rgb(0x24, 0x18, 0x14));
        canvas.rect(cx - 1, head_y + 9, 3, 1, Color::rgb(0xB8, 0x5E, 0x4A));

        // Animated arms based on current ChefPose.
        match self.pose {
            ChefPose::Stirring => {
                // Left arm reaching toward the simmering broth pot with wooden ladle.
                let stir = if (self.frame / 5) % 2 == 0 { 0 } else { 2 };
                canvas.rect(cx - 14, head_y + 14, 6, 3, Color::rgb(0xF0, 0xC2, 0x98));
                canvas.rect(
                    cx - 16 + stir,
                    head_y + 10,
                    2,
                    8,
                    Color::rgb(0xC8, 0x90, 0x4A),
                );
            }
            ChefPose::LiftingNoodles => {
                // Raising golden steaming noodles high with chopsticks!
                canvas.rect(cx - 12, head_y + 10, 4, 5, Color::rgb(0xF0, 0xC2, 0x98));
                canvas.rect(cx - 15, head_y + 9, 6, 1, Color::rgb(0xE6, 0xC6, 0x86));
                canvas.rect(cx - 14, head_y + 10, 3, 6, Color::rgb(0xFF, 0xDC, 0x62));
            }
            ChefPose::LadlingBroth => {
                // Ladling rich broth toward the counter bowls.
                canvas.rect(cx + 8, head_y + 13, 6, 3, Color::rgb(0xF0, 0xC2, 0x98));
                canvas.rect(cx + 12, head_y + 15, 3, 4, Color::rgb(0xD8, 0xA8, 0x54));
            }
            ChefPose::Nodding => {
                // Arms resting cheerfully on the counter.
                canvas.rect(cx - 10, head_y + 16, 4, 3, Color::rgb(0xF0, 0xC2, 0x98));
                canvas.rect(cx + 6, head_y + 16, 4, 3, Color::rgb(0xF0, 0xC2, 0x98));
            }
        }
    }
}

/// Classic ceramic ramen bowl with golden broth and pink narutomaki garnish.
struct RamenBowl {
    x: i32,
    y: i32,
}

impl RamenBowl {
    const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        canvas.rect(self.x, self.y + 1, 10, 3, Color::rgb(0xD6, 0x36, 0x32));
        canvas.rect(self.x + 1, self.y + 4, 8, 1, Color::rgb(0x9C, 0x20, 0x20));
        canvas.rect(self.x + 1, self.y, 8, 1, Color::rgb(0xF4, 0xC8, 0x54));
        canvas.px(self.x + 4, self.y, Color::rgb(0xFF, 0x98, 0xB4));
        canvas.px(self.x + 7, self.y, Color::rgb(0x4E, 0xC4, 0x52));
    }
}

/// Late-night customer in a trench coat and scarf seated on a wooden stool at the stall.
struct CounterCustomer {
    cx: i32,
    cy: i32,
    frame: u32,
}

impl CounterCustomer {
    const fn new(cx: i32, cy: i32, frame: u32) -> Self {
        Self { cx, cy, frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let nod = if (self.frame / 14) % 3 == 0 { 1 } else { 0 };
        let cx = self.cx;
        let cy = self.cy;
        // Silhouetted late-night salaryman / traveler in cozy trench coat sitting from behind.
        canvas.rect(cx - 5, cy + nod, 10, 9, Color::rgb(0x22, 0x1E, 0x28));
        canvas.rect(cx - 7, cy + 9, 14, 17, Color::rgb(0x30, 0x42, 0x58));
        // Scarf accent.
        canvas.rect(cx - 6, cy + 9, 12, 3, Color::rgb(0xC8, 0x46, 0x3C));
        // Legs dangling by the stool.
        canvas.rect(cx - 5, cy + 26, 4, 14, Color::rgb(0x1E, 0x24, 0x34));
        canvas.rect(cx + 1, cy + 26, 4, 14, Color::rgb(0x1E, 0x24, 0x34));
    }
}

/// Glowing red-orange chochin paper lantern hanging from a corner of the ramen yatai.
struct ChochinLantern {
    x: i32,
    y: i32,
}

impl ChochinLantern {
    const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let x = self.x;
        let y = self.y;
        // Warm soft halo behind the paper lantern.
        canvas.rect(x - 2, y + 1, 14, 16, Color::rgb(0x64, 0x1E, 0x18));
        // Top & bottom black wooden caps.
        canvas.rect(x + 2, y, 6, 2, Color::rgb(0x1C, 0x16, 0x16));
        canvas.rect(x + 2, y + 16, 6, 2, Color::rgb(0x1C, 0x16, 0x16));
        // Glowing red-orange chochin paper body with horizontal ribs.
        canvas.rect(x, y + 2, 10, 14, Color::rgb(0xF0, 0x38, 0x28));
        canvas.rect(x + 2, y + 3, 6, 12, Color::rgb(0xFF, 0x7A, 0x38));
        canvas.rect(x + 3, y + 5, 4, 8, Color::rgb(0xFF, 0xC8, 0x62));
        // Dark paper ribs.
        canvas.rect(x, y + 6, 10, 1, Color::rgb(0xA8, 0x22, 0x18));
        canvas.rect(x, y + 11, 10, 1, Color::rgb(0xA8, 0x22, 0x18));
    }
}

/// Rising wispy ramen steam plumes from the simmering broth pot and bowls.
pub(super) struct RamenSteam<'a> {
    puffs: &'a [RisingPuff],
    event: AlleyEvent,
}

impl<'a> RamenSteam<'a> {
    pub(super) const fn new(puffs: &'a [RisingPuff], event: AlleyEvent) -> Self {
        Self { puffs, event }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let boost = if matches!(self.event, AlleyEvent::WokFlare { .. }) {
            40u16
        } else {
            0u16
        };
        for puff in self.puffs {
            puff.draw(canvas, Color::rgb(0xE8, 0xEE, 0xF8), boost);
        }
    }
}
