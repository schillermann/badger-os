//! Central big-city high-rise (*Hochhaus*) architecture: rooftop water tower, radio mast with
//! blinking aviation beacon, HVAC vent emitting shared [`RisingPuff`] steam plumes, warm brick &
//! concrete masonry facade, illuminated ground-floor lobby, and all 8 panoramic apartment windows
//! (lively indoor house parties alongside cozy lamps and flickering late-night TVs).

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{scale_color, PixelCanvas, Wave16};
use super::super::{HighriseScene, PartyWindowStyle, WindowMood, WINDOW_SPECS};

/// Main centerpiece high-rise tower horizontal footprint (`x = 78..242`, `164 px` wide).
const TOWER_X: i32 = 78;
const TOWER_W: i32 = 164;
const TOWER_TOP_Y: i32 = 22;
const TOWER_LOBBY_Y: i32 = 146;
const TOWER_BOTTOM_Y: i32 = 164;

/// Vivid neon house-party lighting palettes `(primary, secondary, accent)` cycled on the beat.
const PARTY_PALETTES: [(Color, Color, Color); 6] = [
    (
        Color::rgb(0xFF, 0x2E, 0xA8), // Hot Magenta
        Color::rgb(0x20, 0xEE, 0xFF), // Electric Cyan
        Color::rgb(0xFF, 0xDC, 0x38), // Disco Gold
    ),
    (
        Color::rgb(0x28, 0xD8, 0xFF), // Neon Sky
        Color::rgb(0xB4, 0x44, 0xFF), // Club Violet
        Color::rgb(0xFF, 0x62, 0xC8), // Pink Flash
    ),
    (
        Color::rgb(0xFF, 0x9E, 0x24), // Amber Gold
        Color::rgb(0xFF, 0x36, 0x62), // Ruby Rose
        Color::rgb(0xFF, 0xF0, 0x98), // Champagne Glow
    ),
    (
        Color::rgb(0x36, 0xF0, 0x86), // Acid Emerald
        Color::rgb(0xFF, 0x3A, 0xCC), // Neon Fuchsia
        Color::rgb(0x4C, 0xC8, 0xFF), // Ice Cyan
    ),
    (
        Color::rgb(0x9E, 0x42, 0xFF), // Electric Purple
        Color::rgb(0xFF, 0xD4, 0x28), // Gold Strobe
        Color::rgb(0x2C, 0xF2, 0xD8), // Mint Glow
    ),
    (
        Color::rgb(0xFF, 0x52, 0x48), // Coral Neon
        Color::rgb(0x24, 0xE6, 0xFF), // Turquoise
        Color::rgb(0xFF, 0xEA, 0x62), // Lemon Flash
    ),
];

/// Centerpiece big-city high-rise building with rooftop props, facade, lobby, and apartment windows.
pub(super) struct HighriseTower<'a> {
    scene: &'a HighriseScene,
}

impl<'a> HighriseTower<'a> {
    pub(super) const fn new(scene: &'a HighriseScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        self.draw_rooftop(canvas);
        self.draw_facade(canvas);
        self.draw_windows(canvas);
        self.draw_lobby(canvas);
    }

    fn draw_rooftop<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;

        // Rising wispy HVAC vent steam puffs using shared RisingPuff building block.
        for puff in &self.scene.roof_puffs {
            puff.draw(canvas, Color::rgb(0xB8, 0xC4, 0xE2), 20);
        }

        // Classic wooden metropolitan rooftop water tower on steel stilts (`x = 92..112`).
        let wx = 94;
        canvas.rect(wx + 2, 16, 2, 6, Color::rgb(0x36, 0x3A, 0x52));
        canvas.rect(wx + 12, 16, 2, 6, Color::rgb(0x36, 0x3A, 0x52));
        canvas.rect(wx + 7, 17, 2, 5, Color::rgb(0x2C, 0x30, 0x46));
        canvas.rect(wx, 8, 16, 9, Color::rgb(0x5A, 0x3E, 0x32));
        canvas.rect(wx, 10, 16, 1, Color::rgb(0x38, 0x26, 0x22));
        canvas.rect(wx, 14, 16, 1, Color::rgb(0x38, 0x26, 0x22));
        // Conical water-tower roof cap.
        canvas.rect(wx + 2, 6, 12, 2, Color::rgb(0x46, 0x4A, 0x62));
        canvas.rect(wx + 5, 4, 6, 2, Color::rgb(0x52, 0x58, 0x72));
        canvas.rect(wx + 7, 3, 2, 1, Color::rgb(0x66, 0x6E, 0x8A));

        // Central rooftop neon marquee sign & radio antenna spire (`x = 136..184`).
        let sx = 138;
        canvas.rect(sx + 6, 18, 2, 4, Color::rgb(0x42, 0x48, 0x62));
        canvas.rect(sx + 36, 18, 2, 4, Color::rgb(0x42, 0x48, 0x62));
        canvas.rect(sx, 10, 44, 9, Color::rgb(0x14, 0x16, 0x26));
        let border_col = PARTY_PALETTES[((frame / 14) as usize) % PARTY_PALETTES.len()].0;
        canvas.rect(sx, 10, 44, 1, border_col);
        canvas.rect(sx, 18, 44, 1, border_col);
        canvas.rect(sx, 10, 1, 9, border_col);
        canvas.rect(sx + 43, 10, 1, 9, border_col);
        // Illuminated neon rooftop light bar ("CLUB / TOWER" retro equalizer tubes).
        for tube in 0..8i32 {
            let tx = sx + 4 + tube * 5;
            let wave = (Wave16::STANDARD.at((frame / 3) as usize + (tube as usize) * 2) + 4) / 2;
            let h = 2 + (wave.clamp(0, 3));
            let col =
                PARTY_PALETTES[(tube as usize + (frame / 12) as usize) % PARTY_PALETTES.len()].1;
            canvas.rect(tx, 17 - h, 3, h, col);
        }

        // Tall radio spire with blinking red aviation warning beacon (`x = 160`).
        canvas.rect(160, 2, 1, 8, Color::rgb(0x7C, 0x88, 0xAC));
        if (frame / 7) % 2 == 0 {
            canvas.rect(159, 1, 3, 2, Color::rgb(0xFF, 0x24, 0x38));
            canvas.px(160, 1, Color::rgb(0xFF, 0xE8, 0xEC));
        }

        // Rooftop HVAC unit & steam vent stack (`x = 198..224`).
        canvas.rect(198, 15, 22, 7, Color::rgb(0x3A, 0x40, 0x58));
        canvas.rect(200, 17, 6, 3, Color::rgb(0x22, 0x26, 0x38));
        canvas.rect(208, 13, 6, 9, Color::rgb(0x4C, 0x54, 0x70));
        canvas.rect(207, 12, 8, 2, Color::rgb(0x64, 0x6E, 0x8E));

        // Roof cornice parapet & ornamental trim.
        canvas.rect(
            TOWER_X - 2,
            TOWER_TOP_Y,
            TOWER_W + 4,
            3,
            Color::rgb(0x52, 0x56, 0x70),
        );
        canvas.rect(
            TOWER_X - 2,
            TOWER_TOP_Y,
            TOWER_W + 4,
            1,
            Color::rgb(0x78, 0x7E, 0x9C),
        );
        canvas.rect(
            TOWER_X,
            TOWER_TOP_Y + 3,
            TOWER_W,
            1,
            Color::rgb(0x22, 0x24, 0x36),
        );
    }

    fn draw_facade<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Warm metropolitan dusk-slate brick/concrete tower body.
        let body = Color::rgb(0x2C, 0x2E, 0x44);
        let side_light = Color::rgb(0x3A, 0x3E, 0x58);
        let side_shadow = Color::rgb(0x1E, 0x20, 0x32);
        let pier = Color::rgb(0x34, 0x38, 0x50);
        let slab = Color::rgb(0x48, 0x4C, 0x66);
        let slab_hi = Color::rgb(0x62, 0x68, 0x84);

        canvas.rect(
            TOWER_X,
            TOWER_TOP_Y + 4,
            TOWER_W,
            TOWER_BOTTOM_Y - (TOWER_TOP_Y + 4),
            body,
        );
        // Subtle 3D side bevels on the outer left/right corners of the high-rise.
        canvas.rect(
            TOWER_X,
            TOWER_TOP_Y + 4,
            4,
            TOWER_BOTTOM_Y - (TOWER_TOP_Y + 4),
            side_light,
        );
        canvas.rect(
            TOWER_X + TOWER_W - 4,
            TOWER_TOP_Y + 4,
            4,
            TOWER_BOTTOM_Y - (TOWER_TOP_Y + 4),
            side_shadow,
        );

        // Vertical masonry pilasters separating the 4 apartment columns.
        for &px in &[119i32, 157, 195] {
            canvas.rect(
                px,
                TOWER_TOP_Y + 4,
                4,
                TOWER_LOBBY_Y - (TOWER_TOP_Y + 4),
                pier,
            );
            canvas.rect(
                px,
                TOWER_TOP_Y + 4,
                1,
                TOWER_LOBBY_Y - (TOWER_TOP_Y + 4),
                side_light,
            );
        }

        // Horizontal concrete floor slabs separating all 4 residential stories.
        for &fy in &[56i32, 86, 116, 146] {
            canvas.rect(TOWER_X - 1, fy, TOWER_W + 2, 2, slab);
            canvas.rect(TOWER_X - 1, fy, TOWER_W + 2, 1, slab_hi);
            canvas.rect(TOWER_X, fy + 2, TOWER_W, 1, side_shadow);
        }
    }

    fn draw_windows<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;
        for (idx, (&spec, &mood)) in WINDOW_SPECS
            .iter()
            .zip(self.scene.windows.iter())
            .enumerate()
        {
            ApartmentWindowView::new(spec.x, spec.y, mood, frame, idx).draw(canvas);
        }
    }

    fn draw_lobby<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;
        // Ground-floor dark stone lobby facade (`y = 148..164`).
        canvas.rect(TOWER_X, 148, TOWER_W, 16, Color::rgb(0x20, 0x22, 0x34));

        // Flanking ground-floor warm retail / lobby showcase windows.
        for &wx in &[88i32, 204] {
            canvas.rect(wx, 151, 30, 11, Color::rgb(0x12, 0x14, 0x22));
            canvas.rect(wx + 1, 152, 28, 9, Color::rgb(0x8A, 0x62, 0x3A));
            canvas.rect(wx + 2, 153, 26, 7, Color::rgb(0xD8, 0xA2, 0x56));
            // Subtle warm interior display shelves / silhouette.
            canvas.rect(wx + 5, 156, 6, 4, Color::rgb(0x6E, 0x46, 0x2C));
            canvas.rect(wx + 17, 155, 8, 5, Color::rgb(0x78, 0x4E, 0x30));
        }

        // Grand central entrance awning & warmly lit glass lobby doors (`x = 136..184`).
        let lx = 138;
        canvas.rect(lx - 2, 148, 48, 4, Color::rgb(0xA8, 0x26, 0x44));
        for stripe in 0..8i32 {
            let sx = lx - 1 + stripe * 6;
            canvas.rect(sx, 148, 3, 4, Color::rgb(0xEE, 0xDF, 0xC4));
        }
        // Twinkling gold awning under-lights.
        for bulb in 0..7i32 {
            let bx = lx + 1 + bulb * 7;
            let glow = if ((frame / 6 + bulb as u32) % 2) == 0 {
                Color::rgb(0xFF, 0xF0, 0x9E)
            } else {
                Color::rgb(0xD8, 0x9E, 0x44)
            };
            canvas.px(bx, 152, glow);
        }

        // Warm illuminated glass entrance vestibule.
        canvas.rect(lx + 4, 153, 36, 11, Color::rgb(0xF6, 0xC8, 0x6E));
        canvas.rect(lx + 6, 154, 32, 10, Color::rgb(0xFF, 0xE6, 0xA8));
        // Double glass doors + brass handles.
        canvas.rect(lx + 15, 154, 1, 10, Color::rgb(0x52, 0x46, 0x3C));
        canvas.rect(lx + 21, 154, 2, 10, Color::rgb(0x52, 0x46, 0x3C));
        canvas.rect(lx + 28, 154, 1, 10, Color::rgb(0x52, 0x46, 0x3C));
        canvas.px(lx + 20, 159, Color::rgb(0xFF, 0xD2, 0x48));
        canvas.px(lx + 23, 159, Color::rgb(0xFF, 0xD2, 0x48));

        // Flanking potted entrance shrubs beside the canopy.
        for &px in &[lx - 4, lx + 43] {
            canvas.rect(px, 159, 5, 4, Color::rgb(0x7A, 0x42, 0x2E));
            canvas.rect(px - 1, 155, 7, 4, Color::rgb(0x28, 0x8A, 0x4C));
            canvas.rect(px, 154, 5, 2, Color::rgb(0x40, 0xB8, 0x68));
        }
    }
}

/// One panoramic apartment window rendering either an animated indoor house party or quiet flat.
struct ApartmentWindowView {
    x: i32,
    y: i32,
    mood: WindowMood,
    frame: u32,
    idx: usize,
}

impl ApartmentWindowView {
    const fn new(x: i32, y: i32, mood: WindowMood, frame: u32, idx: usize) -> Self {
        Self {
            x,
            y,
            mood,
            frame,
            idx,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Outer recessed window frame & stone sill (`x + 1..x + 31`, `y + 4..y + 25`).
        let fx = self.x + 1;
        let fy = self.y + 4;
        canvas.rect(fx, fy, 30, 21, Color::rgb(0x16, 0x18, 0x28));
        canvas.rect(fx - 1, fy + 20, 32, 2, Color::rgb(0x5E, 0x64, 0x82));
        canvas.rect(fx - 1, fy + 22, 32, 1, Color::rgb(0x1A, 0x1C, 0x2C));

        let ix = fx + 1;
        let iy = fy + 1;
        let iw = 28;
        let ih = 19;

        match self.mood {
            WindowMood::HouseParty {
                palette_idx,
                style,
                phase,
            } => {
                self.draw_house_party(canvas, ix, iy, iw, ih, palette_idx, style, phase);
            }
            WindowMood::CozyLamp => {
                self.draw_cozy_lamp(canvas, ix, iy, iw, ih);
            }
            WindowMood::LateNightTv => {
                self.draw_late_night_tv(canvas, ix, iy, iw, ih);
            }
            WindowMood::Dark => {
                self.draw_dark_window(canvas, ix, iy, iw, ih);
            }
        }

        // Crisp subtle vertical glass mullion & upper-left sheen pixel so it reads as a window.
        canvas.rect(ix + 14, iy, 1, ih, Color::rgb(0x18, 0x1B, 0x2C));
        canvas.px(ix + 2, iy + 2, Color::rgb(0xE8, 0xF4, 0xFF));
        canvas.px(ix + 3, iy + 1, Color::rgb(0xC2, 0xDC, 0xF8));
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_house_party<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        ix: i32,
        iy: i32,
        iw: i32,
        ih: i32,
        palette_idx: u8,
        style: PartyWindowStyle,
        phase: u8,
    ) {
        let t = self.frame + u32::from(phase) * 5;
        let beat = t / 5;
        let pal_a =
            PARTY_PALETTES[(usize::from(palette_idx) + (beat as usize / 2)) % PARTY_PALETTES.len()];
        let (primary, secondary, accent) = pal_a;

        // Pulsing colorful indoor party room wash!
        let wash = if (beat & 1) == 0 {
            scale_color(primary, 130)
        } else {
            scale_color(secondary, 130)
        };
        canvas.rect(ix, iy, iw, ih, wash);
        // Brighter upper party glow band near ceiling lights.
        canvas.rect(ix, iy, iw, 6, scale_color(accent, 115));

        match style {
            PartyWindowStyle::DiscoBall => {
                // Diagonal sweeping club light beams from the ceiling mini disco ball.
                let sway = Wave16::STANDARD.at((t / 3) as usize);
                for row in 0..14i32 {
                    let bx_l = ix + 14 - (row * 6) / 14 + sway / 2;
                    let bx_r = ix + 14 + (row * 6) / 14 - sway / 2;
                    canvas.rect(bx_l, iy + 4 + row, 2, 1, scale_color(secondary, 210));
                    canvas.rect(bx_r, iy + 4 + row, 2, 1, scale_color(accent, 210));
                }
                // Mini spinning ceiling mirror ball (`3 × 3 px`).
                canvas.px(ix + 14, iy, Color::rgb(0x90, 0x9A, 0xB8));
                canvas.rect(ix + 13, iy + 1, 3, 3, Color::rgb(0xD8, 0xE8, 0xFF));
                let glint = if (t / 2) % 2 == 0 {
                    primary
                } else {
                    Color::rgb(0xFF, 0xFF, 0xFF)
                };
                canvas.px(ix + 13 + ((t as i32) % 3), iy + 2, glint);
            }
            PartyWindowStyle::NeonClub => {
                // Flashing club spotlight bars & glowing equalizer along the bottom wall.
                let strobe = if (beat % 3) == 0 { primary } else { secondary };
                canvas.rect(ix + 2, iy + 1, 8, 2, strobe);
                canvas.rect(ix + 18, iy + 1, 8, 2, accent);
                for bar in 0..6i32 {
                    let bh = 2
                        + ((Wave16::STANDARD.at((t / 2) as usize + (bar as usize) * 3) + 4) / 2)
                            .clamp(0, 4);
                    canvas.rect(
                        ix + 2 + bar * 4,
                        iy + ih - bh,
                        3,
                        bh,
                        scale_color(if bar % 2 == 0 { primary } else { secondary }, 220),
                    );
                }
            }
            PartyWindowStyle::CocktailBash => {
                // Warm golden festive string lights draped across the top of the room.
                for bulb in 0..6i32 {
                    let bx = ix + 2 + bulb * 5;
                    let by = iy + 2 + if bulb == 2 || bulb == 3 { 1 } else { 0 };
                    let col = if ((beat + bulb as u32) % 2) == 0 {
                        Color::rgb(0xFF, 0xF4, 0xA8)
                    } else {
                        primary
                    };
                    canvas.rect(bx, by, 2, 1, col);
                }
            }
        }

        // Three animated bouncing partygoers visible inside the room!
        let sil_dark = Color::rgb(0x16, 0x10, 0x24);
        for guest in 0..3i32 {
            let gx = ix + 5 + guest * 9;
            let g_beat = (beat + guest as u32) % 4;
            let bob = if (g_beat & 1) == 1 { -1 } else { 0 };
            let head_y = iy + 7 + bob;
            let shirt = match guest {
                0 => scale_color(primary, 230),
                1 => scale_color(accent, 235),
                _ => scale_color(secondary, 230),
            };
            // Head & torso inside the window.
            canvas.rect(gx - 1, head_y, 3, 3, sil_dark);
            canvas.rect(gx - 2, head_y + 3, 5, 7 - bob, shirt);
            // Pumping party arms alternating up & down!
            let left_up = g_beat == 0 || g_beat == 1;
            let right_up = g_beat == 1 || g_beat == 2;
            canvas.rect(
                gx - 3,
                if left_up { head_y } else { head_y + 4 },
                1,
                3,
                sil_dark,
            );
            canvas.rect(
                gx + 3,
                if right_up { head_y } else { head_y + 4 },
                1,
                3,
                sil_dark,
            );
            // Tiny raised party cup glint on cocktail / peak beats.
            if left_up && guest == 1 {
                canvas.px(gx - 3, head_y - 1, Color::rgb(0xFF, 0xF4, 0xA2));
            }
        }

        // Twinkling pixel confetti specks floating through the party room!
        for speck in 0..4i32 {
            let cx = ix + 2 + (((self.idx as i32) * 7 + speck * 7 + (t as i32 / 3)) % (iw - 4));
            let cy = iy + 3 + ((speck * 5 + (t as i32 / 2)) % 9);
            let col = if (speck & 1) == 0 {
                Color::rgb(0xFF, 0xFA, 0xE6)
            } else {
                accent
            };
            canvas.px(cx, cy, col);
        }
    }

    fn draw_cozy_lamp<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        ix: i32,
        iy: i32,
        iw: i32,
        ih: i32,
    ) {
        // Warm golden-amber living room.
        canvas.rect(ix, iy, iw, ih, Color::rgb(0x9C, 0x6A, 0x36));
        canvas.rect(ix + 2, iy + 2, iw - 4, ih - 4, Color::rgb(0xD8, 0x9C, 0x4E));
        // Cozy floor lamp with bright cream shade.
        canvas.rect(ix + 6, iy + 6, 6, 4, Color::rgb(0xFF, 0xEC, 0xA4));
        canvas.rect(ix + 8, iy + 10, 2, 9, Color::rgb(0x4E, 0x34, 0x24));
        // Curtain drapes on sides & houseplant silhouette.
        canvas.rect(ix, iy, 3, ih, Color::rgb(0x5E, 0x3A, 0x2E));
        canvas.rect(ix + iw - 3, iy, 3, ih, Color::rgb(0x5E, 0x3A, 0x2E));
        canvas.rect(ix + 19, iy + 12, 5, 7, Color::rgb(0x3C, 0x52, 0x38));
    }

    fn draw_late_night_tv<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        ix: i32,
        iy: i32,
        iw: i32,
        ih: i32,
    ) {
        let flicker = match (self.frame / 4 + self.idx as u32) % 6 {
            0 => Color::rgb(0x4E, 0x86, 0xCC),
            2 => Color::rgb(0x3A, 0x6A, 0xB2),
            4 => Color::rgb(0x5C, 0x9C, 0xDC),
            _ => Color::rgb(0x32, 0x58, 0x98),
        };
        canvas.rect(ix, iy, iw, ih, Color::rgb(0x1C, 0x2A, 0x4A));
        canvas.rect(ix + 2, iy + 3, iw - 4, ih - 5, flicker);
        // Couch & viewer silhouette facing the flickering TV glow.
        canvas.rect(ix + 4, iy + 13, 12, 6, Color::rgb(0x14, 0x1A, 0x2E));
        canvas.rect(ix + 8, iy + 10, 4, 3, Color::rgb(0x14, 0x1A, 0x2E));
    }

    fn draw_dark_window<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        ix: i32,
        iy: i32,
        iw: i32,
        ih: i32,
    ) {
        canvas.rect(ix, iy, iw, ih, Color::rgb(0x14, 0x1A, 0x30));
        // Faint diagonal night-sky sheen on dark apartment glass.
        canvas.rect(ix + 3, iy + 3, 5, 2, Color::rgb(0x20, 0x2A, 0x48));
        canvas.rect(ix + 18, iy + 9, 6, 2, Color::rgb(0x1C, 0x24, 0x40));
    }
}
