//! Midway and foreground layers of the Kirmes (German Funfair / Volksfest) stage:
//! overhead catenary fairy-light garlands, striped midway stalls (Zuckerwatte, Badger Prize Booth,
//! Bratwurst & Brezel grill with savory steam), reflective cobblestone promenade, strolling crowd,
//! waving Badger mascot cameo, and drifting helium balloon cluster.

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::canvas::{scale_color, PixelCanvas, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::screensaver::particles::RisingPuff;

use super::super::{MidwayVisitor, VisitorProp};
use super::{Circle64, BULB_PALETTE};

/// Visitor jacket colors for the strolling fairground crowd.
const VISITOR_JACKETS: [Color; 6] = [
    Color::rgb(0xE6, 0x3E, 0x5A),
    Color::rgb(0x2C, 0x9C, 0xE8),
    Color::rgb(0xF0, 0xB4, 0x28),
    Color::rgb(0x38, 0xB8, 0x6E),
    Color::rgb(0xB8, 0x52, 0xE0),
    Color::rgb(0xF0, 0x70, 0x34),
];

/// Two gently sagging catenary fairy-light garlands strung overhead across the midway.
pub(super) struct FairyLights {
    frame: u32,
}

impl FairyLights {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let wire = Color::rgb(0x30, 0x28, 0x46);
        let mut x = 0;
        while x < VIRTUAL_WIDTH as i32 {
            // Left garland: x = 0..160, Right garland: x = 160..320.
            let local = (x % 160) - 80;
            let sag = 14 - (local * local) / 480;
            let y = 96 + sag;
            canvas.px(x, y, wire);
            if (x % 9) == 0 {
                let idx = ((x as u32 / 9) + self.frame / 8) as usize % BULB_PALETTE.len();
                let col = BULB_PALETTE[idx];
                canvas.rect(x, y + 1, 2, 2, col);
                canvas.px(x, y + 3, scale_color(col, 110));
            }
            x += 1;
        }
    }
}

/// Reusable striped-awning fairground stall shell with warm interior, counter, and pillars.
struct StripedStall {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    stripe_a: Color,
    stripe_b: Color,
    base_color: Color,
}

impl StripedStall {
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Warm illuminated interior backdrop.
        canvas.rect(
            self.x + 2,
            self.y + 8,
            self.w - 4,
            self.h - 10,
            Color::rgb(0x3E, 0x28, 0x38),
        );
        canvas.rect(
            self.x + 4,
            self.y + 10,
            self.w - 8,
            self.h - 16,
            Color::rgb(0x64, 0x42, 0x3C),
        );

        // Striped awning roof (`h = 9`).
        for sx in 0..self.w {
            let col = if ((sx / 6) % 2) == 0 {
                self.stripe_a
            } else {
                self.stripe_b
            };
            canvas.rect(self.x + sx, self.y, 1, 9, col);
        }
        // Awning scallop shadow & warm under-awning lamp strip.
        canvas.rect(
            self.x + 2,
            self.y + 9,
            self.w - 4,
            2,
            Color::rgb(0xFF, 0xEA, 0x9C),
        );

        // Lower wooden counter & trim.
        let counter_y = self.y + self.h - 10;
        canvas.rect(self.x, counter_y, self.w, 10, self.base_color);
        canvas.rect(
            self.x - 1,
            counter_y,
            self.w + 2,
            2,
            Color::rgb(0xFF, 0xD8, 0x84),
        );
        // Side pillars.
        canvas.rect(self.x, self.y + 9, 3, self.h - 9, self.base_color);
        canvas.rect(
            self.x + self.w - 3,
            self.y + 9,
            3,
            self.h - 9,
            self.base_color,
        );
    }
}

/// Trio of illuminated Kirmes midway booths: Zuckerwatte, Badger Prize Booth, and Bratwurst Grill.
pub(super) struct MidwayStalls<'a> {
    frame: u32,
    grill_puffs: &'a [RisingPuff],
}

impl<'a> MidwayStalls<'a> {
    pub(super) const fn new(frame: u32, grill_puffs: &'a [RisingPuff]) -> Self {
        Self { frame, grill_puffs }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // 1. Left Stall: Zuckerwatte & Gebrannte Mandeln (`x = 12..82, y = 114..148`).
        StripedStall {
            x: 12,
            y: 114,
            w: 70,
            h: 34,
            stripe_a: Color::rgb(0xFF, 0x5E, 0xAE),
            stripe_b: Color::rgb(0xFF, 0xF4, 0xF8),
            base_color: Color::rgb(0x6E, 0x26, 0x52),
        }
        .draw(canvas);
        // Fluffy glowing pink/blue cotton candy puffs displayed in the stall window.
        let puff_bob = if (self.frame / 10) % 2 == 0 { 0 } else { 1 };
        for (px, col) in [
            (24, Color::rgb(0xFF, 0x86, 0xC8)),
            (34, Color::rgb(0x78, 0xE6, 0xFF)),
            (44, Color::rgb(0xFF, 0x9C, 0xD4)),
            (66, Color::rgb(0xFF, 0xD6, 0x62)),
        ] {
            canvas.rect(px, 130 + puff_bob, 6, 5, col);
            canvas.rect(px + 2, 135 + puff_bob, 2, 4, Color::rgb(0xF5, 0xE8, 0xD0));
        }

        // 2. Center Stall: Badger Losbude / Prize Booth (`x = 116..204, y = 110..148`).
        StripedStall {
            x: 116,
            y: 110,
            w: 88,
            h: 38,
            stripe_a: Color::rgb(0x1E, 0x6E, 0xE8),
            stripe_b: Color::rgb(0xFF, 0xD4, 0x38),
            base_color: Color::rgb(0x28, 0x2A, 0x58),
        }
        .draw(canvas);
        // Blinking marquee signboard above the Badger Prize Booth.
        canvas.rect(126, 102, 68, 9, Color::rgb(0x24, 0x16, 0x42));
        canvas.rect(128, 104, 64, 5, Color::rgb(0xD8, 0x26, 0x58));
        for bx in (128..192).step_by(6) {
            let lit = (((bx as u32) / 6 + self.frame / 4) % 2) == 0;
            canvas.px(
                bx,
                103,
                if lit {
                    Color::rgb(0xFF, 0xF0, 0x70)
                } else {
                    Color::rgb(0xFF, 0x64, 0x98)
                },
            );
            canvas.px(
                bx + 2,
                109,
                if !lit {
                    Color::rgb(0x38, 0xF2, 0xFF)
                } else {
                    Color::rgb(0xFF, 0xD8, 0x48)
                },
            );
        }
        // Dangling prize plushies inside the booth (including a tiny pixel Badger plushie!).
        for (px, col) in [
            (126, Color::rgb(0xFF, 0x78, 0x9A)),
            (140, Color::rgb(0x52, 0xE0, 0x96)),
            (178, Color::rgb(0xFF, 0xC8, 0x44)),
            (190, Color::rgb(0x88, 0xA8, 0xFF)),
        ] {
            canvas.rect(px, 124, 6, 7, col);
            canvas.px(px + 1, 126, Color::rgb(0x18, 0x18, 0x24));
            canvas.px(px + 4, 126, Color::rgb(0x18, 0x18, 0x24));
        }
        // Center hanging Badger plushie prize!
        canvas.rect(156, 124, 8, 7, Color::rgb(0xF4, 0xF6, 0xFC));
        canvas.rect(157, 124, 2, 6, Color::rgb(0x20, 0x22, 0x2E));
        canvas.rect(161, 124, 2, 6, Color::rgb(0x20, 0x22, 0x2E));
        canvas.rect(159, 128, 2, 2, Color::rgb(0x18, 0x18, 0x24));

        // Friendly booth vendor behind the counter waving slightly.
        let wave = if (self.frame / 12) % 2 == 0 { 0 } else { -1 };
        canvas.rect(156, 132, 8, 6, Color::rgb(0xF5, 0xC8, 0x9E));
        canvas.rect(154, 138, 12, 5, Color::rgb(0xE8, 0x3A, 0x56));
        canvas.rect(166, 135 + wave, 3, 4, Color::rgb(0xF5, 0xC8, 0x9E));

        // 3. Right Stall: Bratwurst & Brezel Grill (`x = 224..304, y = 114..148`).
        StripedStall {
            x: 224,
            y: 114,
            w: 80,
            h: 34,
            stripe_a: Color::rgb(0xDC, 0x34, 0x2A),
            stripe_b: Color::rgb(0xFF, 0xC8, 0x42),
            base_color: Color::rgb(0x52, 0x22, 0x1E),
        }
        .draw(canvas);
        // Glowing charcoal grill grate & sizzling sausages.
        let ember = if (self.frame / 4) % 2 == 0 {
            Color::rgb(0xFF, 0x72, 0x22)
        } else {
            Color::rgb(0xFF, 0xA8, 0x30)
        };
        canvas.rect(244, 136, 28, 4, ember);
        for sx in [247, 254, 261, 267] {
            canvas.rect(sx, 135, 4, 2, Color::rgb(0xC8, 0x5A, 0x28));
        }
        // Golden hanging pretzels on the left of the grill booth.
        for bx in [232, 284, 293] {
            canvas.rect(bx, 128, 5, 4, Color::rgb(0xD8, 0x86, 0x28));
            canvas.px(bx + 2, 129, Color::rgb(0xFF, 0xF4, 0xDC));
        }

        // Rising savory steam puffs from the Bratwurst grill!
        for puff in self.grill_puffs {
            puff.draw(canvas, Color::rgb(0xF2, 0xEA, 0xDC), 0);
        }
    }
}

/// Dark cobblestone midway promenade with shimmering colorful neon reflection pools.
pub(super) struct CobblestoneMidway {
    frame: u32,
}

impl CobblestoneMidway {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Dark cobblestone promenade (`y = 148..180`).
        canvas.rect(
            0,
            148,
            VIRTUAL_WIDTH as i32,
            VIRTUAL_HEIGHT as i32 - 148,
            Color::rgb(0x1C, 0x1A, 0x2E),
        );
        canvas.rect(
            0,
            148,
            VIRTUAL_WIDTH as i32,
            2,
            Color::rgb(0x36, 0x30, 0x50),
        );

        // Soft colorful neon reflection pools shimmering across the cobblestones.
        let shimmer = ((self.frame / 5) % 4) as i32;
        let pools = [
            (22, 48, Color::rgb(0x52, 0x26, 0x48)),
            (126, 68, Color::rgb(0x38, 0x36, 0x62)),
            (236, 56, Color::rgb(0x54, 0x2E, 0x2A)),
        ];
        for (px, pw, col) in pools {
            canvas.rect(px + shimmer, 152, pw, 3, col);
            canvas.rect(px + 6 - shimmer, 159, pw - 12, 2, scale_color(col, 190));
            canvas.rect(px + 10 + shimmer, 166, pw - 20, 2, scale_color(col, 140));
        }
    }
}

/// Strolling Kirmes visitors along the promenade carrying cotton candy and floating balloons.
pub(super) struct MidwayCrowd<'a> {
    frame: u32,
    visitors: &'a [MidwayVisitor],
}

impl<'a> MidwayCrowd<'a> {
    pub(super) const fn new(frame: u32, visitors: &'a [MidwayVisitor]) -> Self {
        Self { frame, visitors }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for visitor in self.visitors {
            let x = visitor.x();
            let y = visitor.y();
            if x < -12 || x > VIRTUAL_WIDTH as i32 + 12 {
                continue;
            }
            let walk = ((self.frame + u32::from(visitor.phase())) / 6) % 2;
            let jacket = VISITOR_JACKETS[(visitor.palette_idx() as usize) % VISITOR_JACKETS.len()];
            let skin = Color::rgb(0xF2, 0xC2, 0x9C);
            let pants = Color::rgb(0x28, 0x32, 0x52);

            // Head & hair
            canvas.rect(x - 1, y - 10, 4, 4, skin);
            canvas.rect(x - 1, y - 11, 4, 2, Color::rgb(0x36, 0x24, 0x1A));
            // Jacket torso
            canvas.rect(x - 2, y - 6, 6, 6, jacket);
            // Walking legs
            let leg_l = if walk == 0 { 0 } else { -1 };
            let leg_r = if walk == 0 { -1 } else { 0 };
            canvas.rect(x - 1, y, 2, 4 + leg_l, pants);
            canvas.rect(x + 1, y, 2, 4 + leg_r, pants);

            // Fairground prop (glowing pink cotton candy or floating helium balloon!)
            let prop_x = if visitor.moving_right() { x + 5 } else { x - 5 };
            match visitor.prop() {
                VisitorProp::CottonCandy => {
                    canvas.rect(prop_x, y - 6, 1, 5, Color::rgb(0xF0, 0xE6, 0xD2));
                    canvas.rect(prop_x - 2, y - 11, 5, 5, Color::rgb(0xFF, 0x80, 0xC4));
                    canvas.rect(prop_x - 1, y - 12, 3, 2, Color::rgb(0xFF, 0xB8, 0xDE));
                }
                VisitorProp::Balloon => {
                    let sway = if ((self.frame / 7) + u32::from(visitor.phase())) % 2 == 0 {
                        0
                    } else {
                        1
                    };
                    let b_col =
                        BULB_PALETTE[(visitor.palette_idx() as usize + 1) % BULB_PALETTE.len()];
                    canvas.rect(prop_x, y - 16, 1, 12, Color::rgb(0xD4, 0xD8, 0xE8));
                    canvas.rect(prop_x - 2 + sway, y - 22, 5, 6, b_col);
                    canvas.px(prop_x - 1 + sway, y - 21, Color::rgb(0xFF, 0xFF, 0xFF));
                }
                VisitorProp::None => {}
            }
        }
    }
}

/// Cheerful pixel Badger mascot strolling the Kirmes midway holding pink cotton candy & waving.
pub(super) struct BadgerMascot {
    x: i32,
    from_left: bool,
    wave_ticks: u16,
    frame: u32,
}

impl BadgerMascot {
    pub(super) const fn new(x: i32, from_left: bool, wave_ticks: u16, frame: u32) -> Self {
        Self {
            x,
            from_left,
            wave_ticks,
            frame,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let x = self.x;
        let y = 160;
        let step = if self.wave_ticks > 0 && self.wave_ticks < 28 {
            0
        } else {
            ((self.frame / 5) % 2) as i32
        };
        let white = Color::rgb(0xF6, 0xF8, 0xFC);
        let charcoal = Color::rgb(0x1E, 0x22, 0x2E);
        let vest = Color::rgb(0xE8, 0x36, 0x52);

        // Badger mascot feet & legs.
        canvas.rect(x - 3, y + 2, 3, 4 - step, charcoal);
        canvas.rect(x + 1, y + 2, 3, 4 - (1 - step), charcoal);

        // Festive Kirmes vest & plump badger body.
        canvas.rect(x - 5, y - 6, 11, 9, charcoal);
        canvas.rect(x - 4, y - 5, 9, 7, vest);
        canvas.rect(x - 1, y - 5, 3, 7, Color::rgb(0xFF, 0xD8, 0x48));

        // Recognizable black-and-white striped Badger head + round ears!
        canvas.rect(x - 5, y - 15, 11, 9, white);
        canvas.rect(x - 5, y - 17, 3, 3, charcoal); // Left ear
        canvas.rect(x + 3, y - 17, 3, 3, charcoal); // Right ear
        canvas.px(x - 4, y - 16, white);
        canvas.px(x + 4, y - 16, white);
        // Signature badger eye stripes
        canvas.rect(x - 4, y - 14, 3, 6, charcoal);
        canvas.rect(x + 2, y - 14, 3, 6, charcoal);
        // Bright cheerful eyes & little black snout
        canvas.px(x - 3, y - 12, white);
        canvas.px(x + 3, y - 12, white);
        canvas.rect(x - 1, y - 9, 3, 2, charcoal);

        // Waving paw when paused at center!
        let waving = self.wave_ticks > 0 && self.wave_ticks < 28;
        let arm_y = if waving && (self.frame / 4) % 2 == 0 {
            y - 10
        } else {
            y - 6
        };
        let wave_x = if self.from_left { x - 7 } else { x + 6 };
        let candy_x = if self.from_left { x + 7 } else { x - 8 };
        canvas.rect(wave_x, arm_y, 2, 5, charcoal);

        // Giant pink Kirmes cotton candy cloud held in the other paw!
        canvas.rect(candy_x, y - 8, 1, 6, Color::rgb(0xF6, 0xEE, 0xDC));
        canvas.rect(candy_x - 3, y - 15, 7, 7, Color::rgb(0xFF, 0x7A, 0xC6));
        canvas.rect(candy_x - 2, y - 16, 5, 2, Color::rgb(0xFF, 0xB6, 0xE2));
    }
}

/// Trio of glowing helium balloons swaying upward into the fairground night sky.
pub(super) struct BalloonCluster {
    base_x: i32,
    y: i32,
    age: u16,
}

impl BalloonCluster {
    pub(super) const fn new(base_x: i32, y: i32, age: u16) -> Self {
        Self { base_x, y, age }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let sway = (Circle64::sin((self.age as usize) & 63) * 5) / 256;
        let offsets = [
            (-8 + sway, 2, Color::rgb(0xFF, 0x3B, 0x62)),
            (sway / 2, -4, Color::rgb(0xFF, 0xD8, 0x38)),
            (8 + sway, 0, Color::rgb(0x28, 0xEE, 0xFF)),
        ];
        for (dx, dy, col) in offsets {
            let bx = self.base_x + dx;
            let by = self.y + dy;
            canvas.rect(bx, by + 6, 1, 10, Color::rgb(0xD8, 0xDE, 0xEC));
            canvas.rect(bx - 2, by, 5, 6, col);
            canvas.rect(bx - 1, by - 1, 3, 8, col);
            canvas.px(bx - 1, by + 1, Color::rgb(0xFF, 0xFF, 0xFF));
        }
    }
}
