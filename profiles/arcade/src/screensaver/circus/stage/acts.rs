//! Live centerpiece performers inside the circus Manege: Ringmaster (`Zirkusdirektor`),
//! Juggling Clown, Circus Badger leaping through a flaming hoop, Unicycle Acrobat, and
//! Grand Finale confetti cannons.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{PixelCanvas, Wave16};
use super::super::CircusAct;
use super::{
    FESTIVE_COLORS, SAWDUST_BASE, SAWDUST_DEEP, SKIN_TONES, TENT_CREAM, TENT_GOLD, TENT_GOLD_DARK,
    TENT_RED, TENT_RED_DARK,
};

/// Active centerpiece performers inside the circus ring (`Zirkusmanege`).
pub(super) struct RingPerformers {
    act: CircusAct,
    frame: u32,
}

impl RingPerformers {
    pub(super) const fn new(act: CircusAct, frame: u32) -> Self {
        Self { act, frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        match self.act {
            CircusAct::JugglingClown { age, .. } => {
                Ringmaster::new(78, 152, false, self.frame).draw(canvas);
                JugglingClown::new(176, 154, age).draw(canvas);
            }
            CircusAct::FlamingHoopLeap { age, .. } => {
                Ringmaster::new(62, 152, false, self.frame).draw(canvas);
                FlamingHoopAct::new(age, self.frame).draw(canvas);
            }
            CircusAct::UnicycleBalance { age, .. } => {
                Ringmaster::new(66, 152, false, self.frame).draw(canvas);
                UnicycleAct::new(age).draw(canvas);
            }
            CircusAct::GrandFinale { age, .. } => {
                let bowing = (age / 14) % 2 == 0;
                Ringmaster::new(102, 154, bowing, self.frame).draw(canvas);
                JugglingClown::new(160, 156, age).draw(canvas);
                CircusBadger::new(216, 154, bowing, 0, self.frame).draw(canvas);
                ConfettiCannons::new(self.frame).draw(canvas);
            }
        }
    }
}

/// Dapper Ringmaster (`Zirkusdirektor`) in crimson tailcoat, gold epaulettes, and black top hat.
struct Ringmaster {
    cx: i32,
    feet_y: i32,
    bowing: bool,
    frame: u32,
}

impl Ringmaster {
    const fn new(cx: i32, feet_y: i32, bowing: bool, frame: u32) -> Self {
        Self {
            cx,
            feet_y,
            bowing,
            frame,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = self.cx;
        let feet_y = self.feet_y;
        let bow = if self.bowing { 2 } else { 0 };
        let gesture = Wave16::STANDARD.at((self.frame / 3) as usize) / 2;

        // Ground shadow on sawdust.
        canvas.rect(cx - 8, feet_y - 1, 16, 3, SAWDUST_DEEP);

        // Tall black riding boots & white trousers.
        canvas.rect(cx - 4, feet_y - 7, 3, 7, Color::rgb(0x1C, 0x1A, 0x24));
        canvas.rect(cx + 1, feet_y - 7, 3, 7, Color::rgb(0x1C, 0x1A, 0x24));
        canvas.rect(cx - 4, feet_y - 12, 3, 5, TENT_CREAM);
        canvas.rect(cx + 1, feet_y - 12, 3, 5, TENT_CREAM);

        // Crimson tailcoat, white waistcoat & brass buttons.
        let torso_y = feet_y - 24 + bow;
        canvas.rect(cx - 6, torso_y, 12, 12, TENT_RED);
        canvas.rect(cx - 2, torso_y + 1, 4, 9, TENT_CREAM);
        canvas.rect(cx - 6, torso_y, 3, 2, TENT_GOLD); // Left epaulette
        canvas.rect(cx + 3, torso_y, 3, 2, TENT_GOLD); // Right epaulette
        canvas.px(cx - 3, torso_y + 4, TENT_GOLD);
        canvas.px(cx + 2, torso_y + 4, TENT_GOLD);
        canvas.px(cx - 3, torso_y + 7, TENT_GOLD);
        canvas.px(cx + 2, torso_y + 7, TENT_GOLD);
        // Coat tails.
        canvas.rect(cx - 7, torso_y + 10, 3, 5, TENT_RED_DARK);
        canvas.rect(cx + 4, torso_y + 10, 3, 5, TENT_RED_DARK);

        // Right arm gesturing enthusiastically with golden presentation baton.
        canvas.rect(cx + 6, torso_y + 1 + gesture, 6, 3, TENT_RED);
        canvas.rect(cx + 11, torso_y + 1 + gesture, 2, 2, SKIN_TONES[0]);
        canvas.rect(cx + 12, torso_y - 5 + gesture, 2, 8, TENT_GOLD);

        // Left arm on hip or holding hat during bow.
        canvas.rect(cx - 9, torso_y + 3, 3, 6, TENT_RED);

        // Head, curled mustache & tall black top hat (`Zylinder`).
        let head_y = torso_y - 7;
        canvas.rect(cx - 3, head_y, 6, 7, SKIN_TONES[0]);
        canvas.px(cx - 2, head_y + 2, Color::rgb(0x1A, 0x16, 0x20));
        canvas.px(cx + 1, head_y + 2, Color::rgb(0x1A, 0x16, 0x20));
        // Classic curled mustache.
        canvas.rect(cx - 3, head_y + 4, 6, 1, Color::rgb(0x2E, 0x1A, 0x12));
        // Top hat.
        let hat_y = head_y - 8 - if self.bowing { 2 } else { 0 };
        canvas.rect(cx - 6, head_y - 1, 12, 2, Color::rgb(0x18, 0x16, 0x22));
        canvas.rect(cx - 4, hat_y, 8, 7, Color::rgb(0x22, 0x20, 0x2E));
        canvas.rect(cx - 4, head_y - 3, 8, 2, TENT_GOLD);
    }
}

/// Cheerful polka-dot Circus Clown juggling 4 colorful balls in a parabolic arc.
struct JugglingClown {
    cx: i32,
    feet_y: i32,
    age: u16,
}

impl JugglingClown {
    const fn new(cx: i32, feet_y: i32, age: u16) -> Self {
        Self { cx, feet_y, age }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = self.cx;
        let feet_y = self.feet_y;
        let bounce = if (self.age / 4) % 2 == 0 { 1 } else { 0 };
        let cy = feet_y - bounce;

        // Ground shadow.
        canvas.rect(cx - 10, feet_y - 1, 20, 3, SAWDUST_DEEP);

        // Oversized red clown shoes!
        canvas.rect(cx - 10, feet_y - 3, 8, 3, TENT_RED);
        canvas.rect(cx + 2, feet_y - 3, 8, 3, TENT_RED);
        canvas.px(cx - 9, feet_y - 3, TENT_CREAM);
        canvas.px(cx + 8, feet_y - 3, TENT_CREAM);

        // Baggy polka-dot clown trousers & tunic.
        let suit = Color::rgb(0x24, 0x9E, 0xEC);
        canvas.rect(cx - 6, cy - 12, 5, 9, suit);
        canvas.rect(cx + 1, cy - 12, 5, 9, suit);
        canvas.rect(cx - 7, cy - 24, 14, 13, suit);
        // Polka dots & big pom-pom buttons!
        canvas.rect(cx - 5, cy - 20, 2, 2, TENT_GOLD);
        canvas.rect(cx + 3, cy - 18, 2, 2, FESTIVE_COLORS[0]);
        canvas.rect(cx - 4, cy - 14, 2, 2, FESTIVE_COLORS[3]);
        canvas.rect(cx - 1, cy - 21, 2, 2, TENT_RED);
        canvas.rect(cx - 1, cy - 16, 2, 2, TENT_GOLD);

        // Ruffled white clown collar.
        canvas.rect(cx - 6, cy - 26, 12, 3, TENT_CREAM);

        // Juggling arms moving rhythmically up & down.
        let arm_l = Wave16::STANDARD.at(self.age as usize) / 2;
        let arm_r = -arm_l;
        canvas.rect(cx - 12, cy - 22 + arm_l, 5, 3, suit);
        canvas.rect(cx - 14, cy - 23 + arm_l, 3, 3, TENT_CREAM);
        canvas.rect(cx + 7, cy - 22 + arm_r, 5, 3, suit);
        canvas.rect(cx + 11, cy - 23 + arm_r, 3, 3, TENT_CREAM);

        // White-painted clown face, bright red nose, happy grin & curly orange side wigs!
        let head_y = cy - 33;
        canvas.rect(cx - 4, head_y, 8, 7, TENT_CREAM);
        // Curly orange side-tufts wig.
        let wig = Color::rgb(0xFF, 0x6E, 0x1E);
        canvas.rect(cx - 7, head_y - 1, 3, 5, wig);
        canvas.rect(cx + 4, head_y - 1, 3, 5, wig);
        canvas.rect(cx - 6, head_y - 2, 2, 2, TENT_GOLD);
        canvas.rect(cx + 4, head_y - 2, 2, 2, TENT_GOLD);
        // Tiny tilted party hat.
        canvas.rect(cx - 2, head_y - 3, 4, 3, FESTIVE_COLORS[4]);
        canvas.px(cx, head_y - 4, TENT_GOLD);
        // Eyes, red nose, wide smile.
        canvas.px(cx - 2, head_y + 2, Color::rgb(0x18, 0x18, 0x26));
        canvas.px(cx + 2, head_y + 2, Color::rgb(0x18, 0x18, 0x26));
        canvas.rect(cx - 1, head_y + 3, 2, 2, TENT_RED);
        canvas.rect(cx - 2, head_y + 5, 4, 1, TENT_RED);

        // 4 colorful juggling balls orbiting smoothly in an arc overhead!
        for (b, &color) in FESTIVE_COLORS.iter().enumerate().take(4) {
            let phase = (self.age as usize + b * 4) % 16;
            let bx = cx + Wave16::STANDARD.at(phase) * 4;
            let arc_h = 20 - (Wave16::STANDARD.at(phase).abs() * 3);
            let by = cy - 26 - arc_h;
            canvas.rect(bx - 2, by - 2, 4, 4, color);
            canvas.px(bx - 1, by - 1, TENT_CREAM);
        }
    }
}

/// Fearless Circus Badger leaping through a blazing ring of fire onto a circus podium!
struct FlamingHoopAct {
    age: u16,
    frame: u32,
}

impl FlamingHoopAct {
    const fn new(age: u16, frame: u32) -> Self {
        Self { age, frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let hoop = FlamingHoop::new(172, 132, self.frame);

        // Red-and-gold landing podium on the right.
        canvas.rect(224, 142, 28, 12, TENT_RED);
        canvas.rect(222, 140, 32, 3, TENT_GOLD);
        canvas.rect(230, 145, 16, 6, TENT_CREAM);
        canvas.rect(236, 146, 4, 4, TENT_GOLD); // Star emblem

        // Pedestal base for the flaming hoop.
        canvas.rect(hoop.cx - 7, 151, 14, 4, TENT_GOLD_DARK);
        canvas.rect(hoop.cx - 2, 145, 4, 7, TENT_GOLD);

        // Back half of the flaming hoop (drawn behind the leaping badger).
        hoop.draw_half(canvas, true);

        // Compute badger leap trajectory (repeats cleanly twice during the act).
        let cycle = (self.age % 56) as i32;
        let (bx, by, tilt) = if cycle < 16 {
            // Crouching & sprinting toward the flaming hoop!
            (114 + cycle * 2, 154 - (cycle % 2) * 2, 0)
        } else if cycle < 40 {
            // High heroic parabolic arc right through the flames!
            let t = cycle - 16; // 0..24
            let x = 146 + (t * 92) / 24;
            let arc = (t * (24 - t)) / 5;
            (x, 152 - arc, if t < 12 { -1 } else { 1 })
        } else {
            // Triumphant pose on top of the podium!
            (238, 140 - ((cycle / 4) % 2), 0)
        };
        CircusBadger::new(bx, by, false, tilt, self.frame).draw(canvas);

        // Front half of the flaming hoop so the badger visibly passes *through* the ring of fire!
        hoop.draw_half(canvas, false);
    }
}

/// Blazing perspective ring of fire split into back and front halves for depth layering.
struct FlamingHoop {
    cx: i32,
    cy: i32,
    frame: u32,
}

impl FlamingHoop {
    const fn new(cx: i32, cy: i32, frame: u32) -> Self {
        Self { cx, cy, frame }
    }

    fn draw_half<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, back_half: bool) {
        let flicker = (self.frame % 4) as i32;
        let flame_outer = Color::rgb(0xFF, 0x4E, 0x18);
        let flame_mid = Color::rgb(0xFF, 0xA8, 0x22);
        let flame_core = Color::rgb(0xFF, 0xF4, 0x8A);

        // 16 points around a vertical perspective ellipse (rx = 8, ry = 16).
        for idx in 0..16usize {
            let dx = Wave16::STANDARD.at(idx + 4) * 2; // -8..=8
            let dy = Wave16::STANDARD.at(idx) * 4; // -16..=16
            if back_half && dx > 0 {
                continue;
            }
            if !back_half && dx <= 0 {
                continue;
            }
            let px = self.cx + dx;
            let py = self.cy + dy;
            // Iron/gold hoop ring.
            canvas.rect(px - 1, py - 1, 2, 2, TENT_GOLD);
            // Animated flickering flames rising off the hoop!
            let f_h = 2 + (((idx as i32) + flicker) % 3);
            canvas.rect(px - 1, py - 1 - f_h, 2, f_h, flame_outer);
            canvas.px(px, py - f_h, flame_mid);
            if ((idx as i32 + flicker) & 1) == 0 {
                canvas.px(px, py - 1, flame_core);
            }
        }
    }
}

/// Adorable caped **Circus Badger** mascot (black & white striped face, crimson-gold cape).
struct CircusBadger {
    cx: i32,
    feet_y: i32,
    bowing: bool,
    leap_tilt: i32,
    frame: u32,
}

impl CircusBadger {
    const fn new(cx: i32, feet_y: i32, bowing: bool, leap_tilt: i32, frame: u32) -> Self {
        Self {
            cx,
            feet_y,
            bowing,
            leap_tilt,
            frame,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = self.cx;
        let feet_y = self.feet_y;
        let bow = if self.bowing { 2 } else { 0 };
        let body_y = feet_y - 12 + bow;

        // Ground shadow when near the sawdust.
        if feet_y >= 150 {
            canvas.rect(cx - 8, feet_y - 1, 16, 3, SAWDUST_DEEP);
        }

        // Fluttering crimson-and-gold circus cape!
        let cape_flap = if (self.frame / 2) % 2 == 0 { 0 } else { -2 };
        canvas.rect(
            cx - 12,
            body_y - 1 + cape_flap + self.leap_tilt,
            9,
            7,
            TENT_RED,
        );
        canvas.rect(
            cx - 12,
            body_y + 5 + cape_flap + self.leap_tilt,
            9,
            1,
            TENT_GOLD,
        );

        // Plump silver-grey badger body & paws.
        let fur_grey = Color::rgb(0x64, 0x6A, 0x76);
        let fur_dark = Color::rgb(0x22, 0x24, 0x2C);
        canvas.rect(cx - 6, body_y, 12, 9, fur_grey);
        canvas.rect(cx - 5, body_y + 2, 10, 5, TENT_CREAM); // Belly

        // Paws.
        canvas.rect(cx - 5, feet_y - 3, 4, 3, fur_dark);
        canvas.rect(cx + 2, feet_y - 3, 4, 3, fur_dark);

        // Iconic black-and-white striped badger head!
        let hx = cx + 4;
        let hy = body_y - 6 + self.leap_tilt;
        canvas.rect(hx - 4, hy, 9, 7, TENT_CREAM);
        canvas.rect(hx - 3, hy, 3, 6, fur_dark); // Left eye stripe
        canvas.rect(hx + 2, hy, 3, 6, fur_dark); // Right eye stripe
        canvas.rect(hx, hy, 2, 7, TENT_CREAM); // Center white blaze

        // Cute rounded ears with white tips.
        canvas.rect(hx - 4, hy - 2, 2, 2, fur_dark);
        canvas.px(hx - 4, hy - 2, TENT_CREAM);
        canvas.rect(hx + 3, hy - 2, 2, 2, fur_dark);
        canvas.px(hx + 4, hy - 2, TENT_CREAM);
        // Bright eyes & button nose.
        canvas.px(hx - 1, hy + 2, TENT_CREAM);
        canvas.px(hx + 3, hy + 2, TENT_CREAM);
        canvas.rect(hx + 4, hy + 4, 2, 2, fur_dark);
    }
}

/// Agile acrobat riding a tall unicycle across the Manege while spinning golden plates.
struct UnicycleAct {
    age: u16,
}

impl UnicycleAct {
    const fn new(age: u16) -> Self {
        Self { age }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let travel = Wave16::STANDARD.at((self.age / 4) as usize) * 14;
        let cx = 174 + travel;
        let wheel_y = 148i32;

        // Ground shadow.
        canvas.rect(cx - 7, 155, 14, 3, SAWDUST_DEEP);

        // Spinning unicycle wheel & tire.
        let tire = Color::rgb(0x22, 0x20, 0x2A);
        canvas.rect(cx - 6, wheel_y - 6, 12, 13, tire);
        canvas.rect(cx - 4, wheel_y - 4, 8, 9, SAWDUST_BASE);
        // Animated rotating wheel spokes.
        if (self.age / 2) % 2 == 0 {
            canvas.rect(cx, wheel_y - 4, 1, 9, TENT_CREAM);
            canvas.rect(cx - 4, wheel_y, 9, 1, TENT_CREAM);
        } else {
            for d in -3..=3i32 {
                canvas.px(cx + d, wheel_y + d, TENT_CREAM);
                canvas.px(cx + d, wheel_y - d, TENT_CREAM);
            }
        }
        canvas.rect(cx - 1, wheel_y - 1, 3, 3, TENT_GOLD);

        // Tall unicycle fork & saddle.
        canvas.rect(cx - 1, wheel_y - 18, 2, 18, TENT_RED);
        canvas.rect(cx - 4, wheel_y - 20, 8, 3, TENT_GOLD);

        // Acrobat seated on the unicycle.
        let suit = Color::rgb(0x20, 0xC8, 0xB8);
        let torso_y = wheel_y - 31;
        canvas.rect(cx - 4, torso_y, 8, 11, suit);
        canvas.rect(cx - 4, torso_y + 4, 8, 2, TENT_GOLD);
        // Head & feathered circus headband.
        canvas.rect(cx - 3, torso_y - 6, 6, 6, SKIN_TONES[1]);
        canvas.rect(cx - 3, torso_y - 7, 6, 2, TENT_RED);
        canvas.rect(cx - 1, torso_y - 10, 2, 3, TENT_GOLD);

        // Outstretched arms holding tall poles with spinning plates!
        let wobble = Wave16::STANDARD.at(self.age as usize) / 2;
        canvas.rect(cx - 13, torso_y + 2, 9, 2, suit);
        canvas.rect(cx + 4, torso_y + 2, 9, 2, suit);
        // Left & right spinning plate poles.
        for &(px, dir) in &[(cx - 13, 1i32), (cx + 13, -1i32)] {
            let py = torso_y - 14 + wobble * dir;
            canvas.rect(px, py, 1, 16, TENT_CREAM);
            // Spinning golden plate!
            canvas.rect(px - 4, py - 1, 9, 2, TENT_GOLD);
            canvas.rect(px - 2, py - 2, 5, 1, TENT_CREAM);
        }
    }
}

/// Twin brass confetti cannons at the left & right edges of the Manege during the Grand Finale.
struct ConfettiCannons {
    frame: u32,
}

impl ConfettiCannons {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for &(cx, dir) in &[(42i32, 1i32), (278i32, -1i32)] {
            canvas.rect(cx - 4, 150, 8, 5, TENT_GOLD_DARK);
            canvas.rect(cx - 2, 144, 5, 7, TENT_GOLD);
            canvas.rect(cx + dir * 2, 141, 4, 4, TENT_RED);
            // Muzzle sparkle!
            if (self.frame / 2) % 2 == 0 {
                canvas.rect(cx + dir * 5, 138, 3, 3, Color::rgb(0xFF, 0xFA, 0xB8));
            }
        }
    }
}
