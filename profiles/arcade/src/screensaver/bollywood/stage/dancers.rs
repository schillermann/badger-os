//! Expressive pixel-art Bollywood dance ensemble, festive Badger mascot cameo, and fluttering
//! marigold/rose petal shower in the marble palace courtyard:
//! - Centerpiece lead Bollywood couple: lead female in crimson & gold lehenga choli with billowing
//!   saffron dupatta scarf, paired with lead male in royal emerald & gold sherwani
//! - Four synchronized backing troupe dancers in vibrant saffron, peacock turquoise, hot fuchsia,
//!   and royal amethyst outfits performing 4 rotating Bollywood & Bhangra choreography formations
//! - Periodic festive Badger mascot cameo in a golden turban joining the courtyard dance
//! - Drifting marigold, saffron, and rose petals fluttering across the palace terrace.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{PixelCanvas, Wave16};
use super::super::{BollywoodMove, BollywoodScene, MarigoldPetal};

/// Vibrant Indian festival outfit palette `(primary, gold_trim, accent_dupatta, is_lehenga)`.
#[derive(Clone, Copy)]
struct TroupeOutfit {
    primary: Color,
    trim: Color,
    accent: Color,
    is_lehenga: bool,
}

impl TroupeOutfit {
    const fn new(primary: Color, trim: Color, accent: Color, is_lehenga: bool) -> Self {
        Self {
            primary,
            trim,
            accent,
            is_lehenga,
        }
    }
}

const TROUPE_OUTFITS: [TroupeOutfit; 4] = [
    TroupeOutfit::new(
        Color::rgb(0xFF, 0x6E, 0x18), // Marigold Saffron
        Color::rgb(0xFF, 0xDC, 0x48), // Gold Zari
        Color::rgb(0xE8, 0x20, 0x72), // Rani Pink Dupatta
        true,
    ),
    TroupeOutfit::new(
        Color::rgb(0x14, 0xB8, 0xB8), // Peacock Turquoise
        Color::rgb(0xFF, 0xD8, 0x48), // Gold Trim
        Color::rgb(0xFF, 0x8A, 0x24), // Saffron Stole
        false,
    ),
    TroupeOutfit::new(
        Color::rgb(0xE8, 0x24, 0x84), // Hot Fuchsia
        Color::rgb(0xFF, 0xE2, 0x58), // Gold Border
        Color::rgb(0x36, 0xDC, 0xD4), // Aqua Dupatta
        true,
    ),
    TroupeOutfit::new(
        Color::rgb(0x8A, 0x2E, 0xD6), // Royal Amethyst
        Color::rgb(0xFF, 0xD2, 0x44), // Gold Zari
        Color::rgb(0xFF, 0x52, 0x74), // Coral Stole
        false,
    ),
];

/// Backing troupe anchor X positions flanking the central lead couple.
const TROUPE_X: [i32; 4] = [60, 96, 224, 260];

const PETAL_COLORS: [Color; 4] = [
    Color::rgb(0xFF, 0x7E, 0x18), // Marigold Orange
    Color::rgb(0xFF, 0xD4, 0x2C), // Turmeric Gold
    Color::rgb(0xF6, 0x34, 0x7E), // Rose Magenta
    Color::rgb(0xFF, 0xF4, 0xCC), // Jasmine Cream
];

const SKIN_WARM: Color = Color::rgb(0xD8, 0x94, 0x62);
const SKIN_DEEP: Color = Color::rgb(0xB8, 0x72, 0x44);
const HAIR_DARK: Color = Color::rgb(0x1C, 0x12, 0x16);
const GOLD_BRIGHT: Color = Color::rgb(0xFF, 0xE4, 0x5C);
const SHADOW_FLOOR: Color = Color::rgb(0x6E, 0x42, 0x44);

/// Synchronized Bollywood courtyard dancers (backing troupe, lead couple, and Badger cameo).
pub(super) struct CourtyardDancers<'a> {
    scene: &'a BollywoodScene,
}

impl<'a> CourtyardDancers<'a> {
    pub(super) const fn new(scene: &'a BollywoodScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Backing troupe stands slightly further upstage on the marble terrace (`y = 148`).
        for (idx, (&base_x, &outfit)) in TROUPE_X.iter().zip(TROUPE_OUTFITS.iter()).enumerate() {
            self.draw_troupe_dancer(canvas, base_x, 148, outfit, idx);
        }

        // Centerpiece lead Bollywood couple on the central Rangoli medallion (`y = 160`).
        self.draw_lead_couple(canvas);

        // Periodic festive Badger mascot cameo on the right foreground terrace.
        if self.scene.badger_cameo.is_dancing() {
            self.draw_badger_cameo(canvas, 286, 166);
        }
    }

    fn draw_troupe_dancer<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        base_x: i32,
        foot_y: i32,
        outfit: TroupeOutfit,
        idx: usize,
    ) {
        let f = self.scene.frame;
        let phase = (f / 3) as usize + idx * 2;
        let beat = (f / 5 + idx as u32) % 4;
        let sway = Wave16::STANDARD.at(phase) / 2;
        let bounce = if (beat & 1) == 0 { -2 } else { 0 };

        let (dx, dy, arm_l, arm_r, flare) = match self.scene.choreography {
            BollywoodMove::BhangraArms => (sway / 2, bounce, -7, -7, 1),
            BollywoodMove::LotusTwirl => (
                sway,
                if (f / 4) % 2 == 0 { -1 } else { 0 },
                if (beat & 1) == 0 { -6 } else { -2 },
                if (beat & 1) == 0 { -2 } else { -6 },
                3,
            ),
            BollywoodMove::DiyaWave => (sway * 2, bounce / 2, -5 + sway, -5 - sway, 1),
            BollywoodMove::ClapSpin => (
                if (beat & 1) == 0 { -2 } else { 2 },
                bounce - 1,
                if (beat & 1) == 0 { -8 } else { -3 },
                if (beat & 1) == 0 { -8 } else { -3 },
                2,
            ),
        };

        let cx = base_x + dx;
        let fy = foot_y + dy;
        let skin = if (idx & 1) == 0 { SKIN_WARM } else { SKIN_DEEP };

        // Ground shadow on the marble courtyard.
        canvas.rect(cx - 5, foot_y, 11, 2, SHADOW_FLOOR);

        // Feet & golden ghungroo ankle bells.
        let step_l = if (beat & 1) == 0 { -3 } else { -2 };
        let step_r = if (beat & 1) == 0 { 2 } else { 3 };
        canvas.rect(cx + step_l, fy - 2, 2, 2, skin);
        canvas.rect(cx + step_r, fy - 2, 2, 2, skin);
        canvas.px(cx + step_l, fy - 3, GOLD_BRIGHT);
        canvas.px(cx + step_r + 1, fy - 3, GOLD_BRIGHT);

        // Skirt (flared lehenga) or royal kurta & churidar trousers.
        if outfit.is_lehenga {
            let sw = 9 + flare * 2;
            canvas.rect(cx - sw / 2, fy - 11, sw, 9, outfit.primary);
            canvas.rect(cx - sw / 2, fy - 4, sw, 2, outfit.trim);
            // Flowing dupatta scarf fluttering out to the side.
            let scarf_dir = if idx < 2 { -1 } else { 1 };
            let scarf_wave = Wave16::GENTLE.at(phase + 3) / 2;
            canvas.rect(
                cx + scarf_dir * (sw / 2),
                fy - 16 + scarf_wave,
                4,
                2,
                outfit.accent,
            );
            canvas.rect(
                cx + scarf_dir * (sw / 2 + 2),
                fy - 14 + scarf_wave,
                3,
                3,
                outfit.accent,
            );
        } else {
            canvas.rect(cx - 3, fy - 8, 2, 6, Color::rgb(0xF8, 0xEC, 0xD4));
            canvas.rect(cx + 1, fy - 8, 2, 6, Color::rgb(0xF8, 0xEC, 0xD4));
            canvas.rect(cx - 4, fy - 15, 9, 8, outfit.primary);
            canvas.rect(cx - 4, fy - 8, 9, 1, outfit.trim);
            // Festive diagonal stole.
            canvas.rect(cx - 3, fy - 15, 2, 6, outfit.accent);
        }

        // Torso / choli blouse with golden embroidery.
        canvas.rect(cx - 3, fy - 18, 7, 7, outfit.primary);
        canvas.rect(cx - 1, fy - 17, 3, 2, outfit.trim);

        // Expressive Bollywood dance arms & golden bangles.
        canvas.rect(cx - 6, fy - 17 + (arm_l / 2), 3, 2, skin);
        canvas.rect(cx - 7, fy - 16 + arm_l, 2, 4, skin);
        canvas.px(cx - 7, fy - 14 + arm_l, GOLD_BRIGHT);

        canvas.rect(cx + 4, fy - 17 + (arm_r / 2), 3, 2, skin);
        canvas.rect(cx + 6, fy - 16 + arm_r, 2, 4, skin);
        canvas.px(cx + 7, fy - 14 + arm_r, GOLD_BRIGHT);

        // Head, dark hair, and bindi / turban accent.
        canvas.rect(cx - 2, fy - 24, 5, 5, skin);
        canvas.rect(cx - 3, fy - 25, 7, 2, HAIR_DARK);
        if outfit.is_lehenga {
            canvas.px(cx, fy - 23, Color::rgb(0xFF, 0x24, 0x48)); // Bindi
            canvas.rect(cx + 2, fy - 23, 2, 4, HAIR_DARK); // Braid
        } else {
            canvas.rect(cx - 3, fy - 26, 7, 2, outfit.accent); // Festive turban
            canvas.px(cx, fy - 26, GOLD_BRIGHT);
        }
    }

    fn draw_lead_couple<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let f = self.scene.frame;
        let phase = (f / 3) as usize;
        let beat = (f / 4) % 4;
        let sway = Wave16::STANDARD.at(phase);
        let bounce = if (beat & 1) == 0 { -2 } else { 0 };

        // Partner spacing subtly breathes in & out with the choreography.
        let spread = match self.scene.choreography {
            BollywoodMove::BhangraArms => 18,
            BollywoodMove::LotusTwirl => 15 + (sway.abs() / 2),
            BollywoodMove::DiyaWave => 17,
            BollywoodMove::ClapSpin => 14,
        };

        let male_x = 160 - spread + (sway / 2);
        let female_x = 160 + spread + (sway / 2);
        let base_y = 164;

        self.draw_lead_male(canvas, male_x, base_y, bounce, beat, phase);
        self.draw_lead_female(canvas, female_x, base_y, bounce, beat, phase);

        // Golden festival sparkles flickering around the lead couple's dance moves.
        if (f / 3) % 2 == 0 {
            let sx = 160 + sway * 3;
            let sy = 128 + (Wave16::GENTLE.at(phase + 4));
            canvas.px(sx, sy, GOLD_BRIGHT);
            canvas.px(sx - 1, sy, Color::rgb(0xFF, 0xFA, 0xD4));
            canvas.px(sx + 1, sy, Color::rgb(0xFF, 0xFA, 0xD4));
            canvas.px(sx, sy - 1, GOLD_BRIGHT);
            canvas.px(sx, sy + 1, GOLD_BRIGHT);
        }
    }

    fn draw_lead_male<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        cx: i32,
        foot_y: i32,
        bounce: i32,
        beat: u32,
        phase: usize,
    ) {
        let fy = foot_y + bounce;
        let emerald = Color::rgb(0x0E, 0x8A, 0x62);
        let emerald_hi = Color::rgb(0x20, 0xB8, 0x82);
        let cream = Color::rgb(0xFA, 0xF0, 0xDC);
        let saffron = Color::rgb(0xFF, 0x82, 0x1E);

        // Ground shadow.
        canvas.rect(cx - 7, foot_y, 15, 3, SHADOW_FLOOR);

        // Embroidered mojari shoes & cream churidar trousers.
        let kick = if (beat & 1) == 0 { -1 } else { 1 };
        canvas.rect(cx - 4 + kick, fy - 10, 3, 8, cream);
        canvas.rect(cx + 2 - kick, fy - 10, 3, 8, cream);
        canvas.rect(cx - 5 + kick, fy - 2, 4, 2, GOLD_BRIGHT);
        canvas.rect(cx + 2 - kick, fy - 2, 4, 2, GOLD_BRIGHT);

        // Royal emerald & gold sherwani coat.
        canvas.rect(cx - 5, fy - 22, 11, 13, emerald);
        canvas.rect(cx - 5, fy - 22, 3, 13, emerald_hi);
        canvas.rect(cx, fy - 22, 1, 13, GOLD_BRIGHT); // Gold buttons & placket
        canvas.rect(cx - 5, fy - 11, 11, 2, GOLD_BRIGHT); // Hem zari trim

        // Flowing saffron silk dupatta stole draped across the shoulder.
        let stole_wave = Wave16::GENTLE.at(phase) / 2;
        canvas.rect(cx - 4, fy - 22, 3, 8, saffron);
        canvas.rect(cx - 7, fy - 16 + stole_wave, 4, 5, saffron);
        canvas.px(cx - 7, fy - 12 + stole_wave, GOLD_BRIGHT);

        // Energetic Bollywood arms based on active choreography.
        let (arm_l_y, arm_r_y) = match self.scene.choreography {
            BollywoodMove::BhangraArms => (-9, -9),
            BollywoodMove::LotusTwirl => (-7, -3),
            BollywoodMove::DiyaWave => (-5 + kick * 2, -5 - kick * 2),
            BollywoodMove::ClapSpin => (-8, -8),
        };
        canvas.rect(cx - 8, fy - 20 + arm_l_y / 2, 3, 3, emerald_hi);
        canvas.rect(cx - 9, fy - 19 + arm_l_y, 2, 5, SKIN_WARM);
        canvas.rect(cx + 6, fy - 20 + arm_r_y / 2, 3, 3, emerald);
        canvas.rect(cx + 8, fy - 19 + arm_r_y, 2, 5, SKIN_WARM);

        // Head, royal saffron turban with gold kalgi feather jewel.
        canvas.rect(cx - 3, fy - 29, 7, 6, SKIN_WARM);
        canvas.rect(cx - 2, fy - 26, 5, 1, HAIR_DARK); // Expressive mustache / smile framing
        canvas.rect(cx - 4, fy - 32, 9, 4, saffron);
        canvas.rect(cx - 3, fy - 33, 7, 2, GOLD_BRIGHT);
        canvas.px(cx + 1, fy - 34, Color::rgb(0xFF, 0x2A, 0x58)); // Ruby jewel
    }

    fn draw_lead_female<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        cx: i32,
        foot_y: i32,
        bounce: i32,
        beat: u32,
        phase: usize,
    ) {
        let fy = foot_y + bounce;
        let crimson = Color::rgb(0xE0, 0x1A, 0x4F);
        let crimson_hi = Color::rgb(0xFF, 0x3C, 0x74);
        let dupatta_gold = Color::rgb(0xFF, 0xB8, 0x2C);
        let dupatta_hi = Color::rgb(0xFF, 0xE6, 0x7A);

        // Ground shadow.
        canvas.rect(cx - 8, foot_y, 17, 3, SHADOW_FLOOR);

        // Swirling flared crimson & gold lehenga skirt (widens dramatically during LotusTwirl!).
        let twirl_extra = match self.scene.choreography {
            BollywoodMove::LotusTwirl => 4 + (Wave16::STANDARD.at(phase).abs() / 2),
            BollywoodMove::ClapSpin => 3,
            _ => 1 + (beat as i32 & 1),
        };
        let skirt_w = 12 + twirl_extra * 2;
        canvas.rect(cx - skirt_w / 2, fy - 14, skirt_w, 12, crimson);
        canvas.rect(cx - skirt_w / 2 + 1, fy - 13, skirt_w / 3, 10, crimson_hi);
        // Ornate golden zari border along the bottom of the lehenga.
        canvas.rect(cx - skirt_w / 2, fy - 4, skirt_w, 2, GOLD_BRIGHT);
        canvas.rect(cx - skirt_w / 2 + 2, fy - 7, skirt_w - 4, 1, dupatta_gold);

        // Ankles with gleaming brass ghungroo bells.
        canvas.rect(cx - 3, fy - 2, 2, 2, SKIN_WARM);
        canvas.rect(cx + 2, fy - 2, 2, 2, SKIN_WARM);
        canvas.px(cx - 3, fy - 2, GOLD_BRIGHT);
        canvas.px(cx + 3, fy - 2, GOLD_BRIGHT);

        // Fitted crimson & gold choli blouse + midriff.
        canvas.rect(cx - 3, fy - 17, 7, 3, SKIN_WARM);
        canvas.rect(cx - 4, fy - 22, 9, 5, crimson_hi);
        canvas.rect(cx - 3, fy - 18, 7, 1, GOLD_BRIGHT);

        // Billowing golden saffron dupatta scarf flowing gracefully in the evening breeze!
        let wave1 = Wave16::STANDARD.at(phase);
        let wave2 = Wave16::STANDARD.at(phase + 4);
        canvas.rect(cx + 4, fy - 21 + wave1 / 2, 6, 3, dupatta_gold);
        canvas.rect(cx + 8, fy - 19 + wave2 / 2, 7, 3, dupatta_hi);
        canvas.rect(cx + 12, fy - 16 + wave1 / 2, 5, 2, dupatta_gold);
        canvas.px(cx + 16, fy - 15 + wave1 / 2, GOLD_BRIGHT);

        // Graceful Bollywood mudra arms & gleaming gold bangles.
        let (arm_l_y, arm_r_y) = match self.scene.choreography {
            BollywoodMove::BhangraArms => (-8, -8),
            BollywoodMove::LotusTwirl => (-9, -4),
            BollywoodMove::DiyaWave => (-7, -3),
            BollywoodMove::ClapSpin => (-7, -7),
        };
        canvas.rect(cx - 7, fy - 21 + arm_l_y / 2, 3, 2, SKIN_WARM);
        canvas.rect(cx - 8, fy - 20 + arm_l_y, 2, 5, SKIN_WARM);
        canvas.px(cx - 8, fy - 18 + arm_l_y, GOLD_BRIGHT);
        canvas.rect(cx + 5, fy - 21 + arm_r_y / 2, 3, 2, SKIN_WARM);
        canvas.rect(cx + 7, fy - 20 + arm_r_y, 2, 5, SKIN_WARM);
        canvas.px(cx + 8, fy - 18 + arm_r_y, GOLD_BRIGHT);

        // Head, flowing dark hair braid, forehead maang-tikka jewel, and crimson bindi.
        canvas.rect(cx - 3, fy - 29, 7, 6, SKIN_WARM);
        canvas.rect(cx - 4, fy - 30, 9, 3, HAIR_DARK);
        canvas.rect(cx + 3, fy - 28, 3, 9, HAIR_DARK); // Long flowing braid
        canvas.px(cx, fy - 29, GOLD_BRIGHT); // Golden maang-tikka
        canvas.px(cx, fy - 27, Color::rgb(0xFF, 0x20, 0x48)); // Bindi
    }

    fn draw_badger_cameo<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        cx: i32,
        foot_y: i32,
    ) {
        let f = self.scene.frame;
        let hop = if (f / 4) % 2 == 0 { -2 } else { 0 };
        let fy = foot_y + hop;

        let fur_dark = Color::rgb(0x2A, 0x2C, 0x34);
        let fur_mid = Color::rgb(0x5A, 0x60, 0x6E);
        let fur_white = Color::rgb(0xF6, 0xF6, 0xF8);
        let marigold = Color::rgb(0xFF, 0x86, 0x1A);

        // Shadow & bouncy badger feet.
        canvas.rect(cx - 6, foot_y, 13, 2, SHADOW_FLOOR);
        canvas.rect(cx - 4, fy - 2, 3, 2, fur_dark);
        canvas.rect(cx + 2, fy - 2, 3, 2, fur_dark);

        // Festive saffron & gold kurta body with marigold garland!
        canvas.rect(cx - 5, fy - 11, 11, 9, Color::rgb(0xE8, 0x34, 0x6C));
        canvas.rect(cx - 5, fy - 4, 11, 2, GOLD_BRIGHT);
        canvas.rect(cx - 4, fy - 11, 9, 2, marigold); // Marigold neck garland

        // Raised dancing badger paws.
        let paw_off = if (f / 4) % 2 == 0 { -3 } else { 0 };
        canvas.rect(cx - 8, fy - 11 + paw_off, 3, 3, fur_dark);
        canvas.rect(cx + 6, fy - 11 - paw_off, 3, 3, fur_dark);

        // Iconic striped Badger head + royal golden turban!
        canvas.rect(cx - 5, fy - 18, 11, 7, fur_white);
        canvas.rect(cx - 4, fy - 18, 3, 6, fur_dark); // Left eye stripe
        canvas.rect(cx + 2, fy - 18, 3, 6, fur_dark); // Right eye stripe
        canvas.px(cx - 3, fy - 16, fur_white); // Left eye glint
        canvas.px(cx + 3, fy - 16, fur_white); // Right eye glint
        canvas.rect(cx - 1, fy - 14, 3, 2, fur_mid); // Snout
        canvas.px(cx, fy - 13, fur_dark); // Nose

        // Tiny royal golden turban with ruby crest.
        canvas.rect(cx - 5, fy - 21, 11, 3, GOLD_BRIGHT);
        canvas.rect(cx - 4, fy - 22, 9, 2, marigold);
        canvas.px(cx, fy - 23, Color::rgb(0xFF, 0x26, 0x52));
    }
}

/// Drifting marigold, saffron, and rose petals fluttering gently across the festival scene.
pub(super) struct PetalShower<'a> {
    petals: &'a [MarigoldPetal],
}

impl<'a> PetalShower<'a> {
    pub(super) const fn new(petals: &'a [MarigoldPetal]) -> Self {
        Self { petals }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for petal in self.petals {
            let col = PETAL_COLORS[(petal.color_idx() as usize) % PETAL_COLORS.len()];
            let x = petal.x();
            let y = petal.y();
            canvas.rect(x, y, 2, 1, col);
            canvas.px(x + 1, y + 1, col);
        }
    }
}
