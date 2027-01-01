//! Projecting high-rise balconies with animated sliding glass doors, warm & party interiors,
//! expressive pixel-art residents who repeatedly step out, dance to the beat (including occasional
//! dancing pairs and a Badger mascot resident), and walk back inside, framed behind 2.5D iron
//! railings, potted plants, fairy lights, and floating musical notes.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{scale_color, PixelCanvas, Wave16};
use super::super::{
    BalconyDancer, BalconyPhase, BalconySlotSpec, DanceStyle, HighriseScene, BALCONY_SPECS,
    BALCONY_WALK_FRAMES,
};

/// Vibrant urban party outfit palettes `(top, accent, pants)`.
const OUTFIT_PALETTES: [(Color, Color, Color); 6] = [
    (
        Color::rgb(0xFF, 0x38, 0x8C), // Hot Magenta Jacket
        Color::rgb(0xFF, 0xE2, 0x48), // Gold Trim
        Color::rgb(0x28, 0x36, 0x72), // Denim Blue
    ),
    (
        Color::rgb(0x18, 0xD8, 0xFF), // Electric Cyan Shirt
        Color::rgb(0xFF, 0xFF, 0xFA), // Crisp White
        Color::rgb(0x52, 0x26, 0x8C), // Club Violet
    ),
    (
        Color::rgb(0xFF, 0xC6, 0x24), // Disco Gold Top
        Color::rgb(0xFF, 0x48, 0x62), // Coral Belt
        Color::rgb(0x20, 0x22, 0x36), // Night Slacks
    ),
    (
        Color::rgb(0x32, 0xE6, 0x7A), // Emerald Hoodie
        Color::rgb(0xFF, 0xE8, 0x70), // Neon Lime
        Color::rgb(0x28, 0x4A, 0x88), // Indigo Jeans
    ),
    (
        Color::rgb(0xB4, 0x4C, 0xFF), // Violet Blazer
        Color::rgb(0x40, 0xF0, 0xFF), // Aqua Collar
        Color::rgb(0x1C, 0x1E, 0x30), // Charcoal
    ),
    (
        Color::rgb(0xFF, 0x68, 0x2C), // Sunset Orange Jacket
        Color::rgb(0xFF, 0xF2, 0xB8), // Cream Tee
        Color::rgb(0x22, 0x7C, 0x8A), // Teal Pants
    ),
];

const SKIN_TONES: [Color; 4] = [
    Color::rgb(0xF6, 0xC6, 0xA2),
    Color::rgb(0xE8, 0xAE, 0x84),
    Color::rgb(0xC6, 0x86, 0x58),
    Color::rgb(0x8C, 0x56, 0x36),
];

const HAIR_COLORS: [Color; 5] = [
    Color::rgb(0x20, 0x16, 0x14),
    Color::rgb(0xF2, 0xCC, 0x52),
    Color::rgb(0xC8, 0x42, 0x26),
    Color::rgb(0x4A, 0x2E, 0x1E),
    Color::rgb(0x34, 0x24, 0x44),
];

const INTERIOR_PARTY_WASH: [Color; 4] = [
    Color::rgb(0xCC, 0x2C, 0x92),
    Color::rgb(0x24, 0xB8, 0xDC),
    Color::rgb(0xE2, 0x94, 0x28),
    Color::rgb(0x8A, 0x3E, 0xD8),
];

/// Layer composing all 8 balconies, sliding glass doors, animated dancers, and foreground railings.
pub(super) struct BalconiesLayer<'a> {
    scene: &'a HighriseScene,
}

impl<'a> BalconiesLayer<'a> {
    pub(super) const fn new(scene: &'a HighriseScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for (idx, (&spec, &phase)) in BALCONY_SPECS
            .iter()
            .zip(self.scene.balconies.iter())
            .enumerate()
        {
            BalconyView::new(spec, phase, self.scene.frame, idx).draw(canvas);
        }
    }
}

/// One projecting apartment balcony with animated door, resident dancer(s), rail, and details.
struct BalconyView {
    spec: BalconySlotSpec,
    phase: BalconyPhase,
    frame: u32,
    idx: usize,
}

impl BalconyView {
    const fn new(spec: BalconySlotSpec, phase: BalconyPhase, frame: u32, idx: usize) -> Self {
        Self {
            spec,
            phase,
            frame,
            idx,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let bx = self.spec.x;
        let by = self.spec.y;
        let open_px = self.door_open_pixels();

        self.draw_doorway_and_glass(canvas, bx, by, open_px);
        self.draw_active_dancer(canvas, bx, by);
        self.draw_foreground_balcony(canvas, bx, by);
        self.draw_music_notes(canvas, bx, by);
    }

    /// Computes how far (`0..=11 px`) the sliding balcony glass door is currently open.
    const fn door_open_pixels(&self) -> i32 {
        match self.phase {
            BalconyPhase::Empty { .. } => 0,
            BalconyPhase::SteppingOut { progress, .. } => {
                ((progress as i32) * 11) / (BALCONY_WALK_FRAMES as i32)
            }
            BalconyPhase::Dancing { .. } => 11,
            BalconyPhase::GoingInside { progress, .. } => {
                let rem = BALCONY_WALK_FRAMES.saturating_sub(progress) as i32;
                (rem * 11) / (BALCONY_WALK_FRAMES as i32)
            }
        }
    }

    fn draw_doorway_and_glass<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        bx: i32,
        by: i32,
        open_px: i32,
    ) {
        // Recessed balcony doorway frame (`bx + 2..bx + 30`, `by + 4..by + 24`).
        let dx = bx + 2;
        let dy = by + 4;
        canvas.rect(dx, dy, 28, 20, Color::rgb(0x16, 0x18, 0x26));

        let ix = dx + 1;
        let iy = dy + 1;
        let iw = 26;
        let ih = 19;

        // Warm or party-pulsing apartment interior visible behind the glass balcony doors.
        let beat = (self.frame / 6 + self.idx as u32) as usize;
        let interior = if self.spec.interior_party {
            let base = INTERIOR_PARTY_WASH[beat % INTERIOR_PARTY_WASH.len()];
            scale_color(base, if open_px > 0 { 195 } else { 135 })
        } else if open_px > 0 {
            Color::rgb(0xE8, 0xAF, 0x58)
        } else {
            Color::rgb(0x7C, 0x5A, 0x3A)
        };
        canvas.rect(ix, iy, iw, ih, interior);

        // Warm ceiling light strip inside the apartment.
        let ceiling_glow = if self.spec.interior_party {
            INTERIOR_PARTY_WASH[(beat + 2) % INTERIOR_PARTY_WASH.len()]
        } else {
            Color::rgb(0xFF, 0xEC, 0xA8)
        };
        canvas.rect(ix + 3, iy + 1, iw - 6, 2, ceiling_glow);

        // Two-pane sliding glass door: one fixed pane + one animated sliding pane.
        let pane_w = 13;
        let glass_tint = if self.spec.interior_party {
            scale_color(interior, 175)
        } else {
            Color::rgb(0x46, 0x56, 0x74)
        };
        let frame_col = Color::rgb(0x2A, 0x30, 0x44);

        let (fixed_x, slide_x) = if self.spec.door_on_left {
            (ix + pane_w, ix + open_px)
        } else {
            (ix, ix + pane_w - open_px)
        };

        // Fixed glass panel.
        canvas.rect(fixed_x, iy, pane_w, ih, frame_col);
        canvas.rect(fixed_x + 1, iy + 1, pane_w - 2, ih - 2, glass_tint);
        canvas.rect(fixed_x + 3, iy + 3, 2, 4, Color::rgb(0x98, 0xB8, 0xDC));

        // Sliding glass door panel (moves over the fixed pane as the resident steps out!).
        canvas.rect(slide_x, iy, pane_w, ih, frame_col);
        canvas.rect(slide_x + 1, iy + 1, pane_w - 2, ih - 2, glass_tint);
        canvas.px(slide_x + 2, iy + 2, Color::rgb(0xD4, 0xEA, 0xFF));
        canvas.px(slide_x + 3, iy + 3, Color::rgb(0xA4, 0xC8, 0xEC));
    }

    fn draw_active_dancer<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        bx: i32,
        by: i32,
    ) {
        let feet_y = by + 24;
        let door_x = if self.spec.door_on_left {
            bx + 8
        } else {
            bx + 24
        };
        let dance_x = if self.spec.door_on_left {
            bx + 20
        } else {
            bx + 12
        };

        match self.phase {
            BalconyPhase::Empty { .. } => {}
            BalconyPhase::SteppingOut { dancer, progress } => {
                if progress < 2 {
                    return;
                }
                let cx = door_x
                    + ((dance_x - door_x) * (progress as i32)) / (BALCONY_WALK_FRAMES as i32);
                let walk_pose = (progress / 3) % 2;
                draw_balcony_figure(canvas, cx, feet_y, dancer, FigurePose::Walking(walk_pose));
                if dancer.has_partner && progress >= 6 {
                    let p_prog = progress - 5;
                    let px = door_x
                        + ((bx + 16 - door_x) * (p_prog as i32)) / (BALCONY_WALK_FRAMES as i32);
                    draw_partner_figure(
                        canvas,
                        px,
                        feet_y,
                        dancer,
                        FigurePose::Walking((walk_pose + 1) % 2),
                    );
                }
            }
            BalconyPhase::Dancing { dancer, ticks, .. } => {
                let t = (self.frame + u32::from(dancer.phase) * 3) as usize;
                let sway = Wave16::STANDARD.at(t / 4) / 2; // -2..=2 px
                let cx = dance_x + sway;
                let beat = ((ticks as u32 + u32::from(dancer.phase)) / 4) % 4;
                draw_balcony_figure(
                    canvas,
                    cx,
                    feet_y,
                    dancer,
                    FigurePose::Dancing {
                        style: dancer.style,
                        beat,
                    },
                );
                if dancer.has_partner {
                    let partner_x = if self.spec.door_on_left {
                        bx + 11 - sway / 2
                    } else {
                        bx + 21 - sway / 2
                    };
                    draw_partner_figure(
                        canvas,
                        partner_x,
                        feet_y,
                        dancer,
                        FigurePose::Dancing {
                            style: DanceStyle::HandsUp,
                            beat: (beat + 2) % 4,
                        },
                    );
                }
            }
            BalconyPhase::GoingInside { dancer, progress } => {
                if progress > BALCONY_WALK_FRAMES - 2 {
                    return;
                }
                let rem = (BALCONY_WALK_FRAMES - progress) as i32;
                let cx = door_x + ((dance_x - door_x) * rem) / (BALCONY_WALK_FRAMES as i32);
                let walk_pose = (progress / 3) % 2;
                draw_balcony_figure(canvas, cx, feet_y, dancer, FigurePose::Walking(walk_pose));
            }
        }
    }

    fn draw_foreground_balcony<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        bx: i32,
        by: i32,
    ) {
        // Projecting concrete balcony slab (`bx - 1..bx + 33`, `by + 24..by + 27`) + drop shadow.
        canvas.rect(bx - 1, by + 24, 34, 3, Color::rgb(0x52, 0x58, 0x72));
        canvas.rect(bx - 1, by + 24, 34, 1, Color::rgb(0x7C, 0x84, 0xA4));
        canvas.rect(bx, by + 27, 32, 2, Color::rgb(0x18, 0x1A, 0x2A));

        // Corner potted balcony plant sitting on the deck beside the railing.
        let plant_x = if self.spec.plant_on_right {
            bx + 28
        } else {
            bx + 1
        };
        canvas.rect(plant_x, by + 22, 3, 2, Color::rgb(0xB8, 0x58, 0x36));
        canvas.rect(plant_x - 1, by + 20, 5, 2, Color::rgb(0x2E, 0x9C, 0x54));
        canvas.px(plant_x + 1, by + 19, Color::rgb(0x4E, 0xCE, 0x74));

        // Waist-high wrought-iron balcony railing drawn IN FRONT of the dancer's legs (`by + 18..by + 24`).
        let rail_dark = Color::rgb(0x1C, 0x20, 0x30);
        let rail_hi = Color::rgb(0x6E, 0x78, 0x96);
        canvas.rect(bx - 1, by + 18, 34, 1, rail_hi);
        canvas.rect(bx - 1, by + 19, 34, 1, rail_dark);

        // Vertical balusters spaced every 4 px so dancer's legs peek cleanly through!
        let mut rx = bx - 1;
        while rx <= bx + 32 {
            canvas.rect(rx, by + 19, 1, 5, rail_dark);
            rx += 4;
        }
        canvas.rect(bx + 32, by + 19, 1, 5, rail_dark);

        // Optional twinkling warm fairy lights draped along the balcony handrail.
        if self.spec.has_fairy_lights {
            for b in 0..6i32 {
                let lx = bx + 2 + b * 6;
                let ly = by + 19 + if (b & 1) == 1 { 1 } else { 0 };
                let on = ((self.frame / 7 + self.idx as u32 + b as u32) % 3) != 0;
                let col = if on {
                    if self.spec.interior_party && (b & 1) == 0 {
                        Color::rgb(0xFF, 0x62, 0xD8)
                    } else {
                        Color::rgb(0xFF, 0xEE, 0x94)
                    }
                } else {
                    Color::rgb(0x78, 0x62, 0x3E)
                };
                canvas.px(lx, ly, col);
            }
        }
    }

    fn draw_music_notes<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, bx: i32, by: i32) {
        let BalconyPhase::Dancing { ticks, .. } = self.phase else {
            return;
        };
        // Float a tiny musical note (`♪`) rising gently above the balcony dancer on rhythm!
        let rise = (ticks % 22) as i32;
        if rise > 16 {
            return;
        }
        let nx = bx
            + if self.spec.door_on_left { 26 } else { 5 }
            + Wave16::GENTLE.at((ticks / 3) as usize) / 2;
        let ny = by + 10 - rise / 2;
        let fade = 256u16.saturating_sub((rise as u16) * 12);
        let note_col = scale_color(
            if (self.idx & 1) == 0 {
                Color::rgb(0xFF, 0xEC, 0x58)
            } else {
                Color::rgb(0x4C, 0xF4, 0xFF)
            },
            fade,
        );
        // Tiny `3 × 4` eighth-note pixel glyph.
        canvas.px(nx, ny + 2, note_col);
        canvas.rect(nx + 1, ny, 1, 3, note_col);
        canvas.px(nx + 2, ny, note_col);
    }
}

#[derive(Clone, Copy)]
enum FigurePose {
    Walking(u8),
    Dancing { style: DanceStyle, beat: u32 },
}

fn draw_balcony_figure<F: Framebuffer>(
    canvas: &mut PixelCanvas<'_, F>,
    cx: i32,
    feet_y: i32,
    dancer: BalconyDancer,
    pose: FigurePose,
) {
    let (top, accent, pants) =
        OUTFIT_PALETTES[(dancer.outfit_idx as usize) % OUTFIT_PALETTES.len()];
    let skin = SKIN_TONES[(dancer.skin_idx as usize) % SKIN_TONES.len()];
    let hair = HAIR_COLORS[(dancer.hair_idx as usize) % HAIR_COLORS.len()];

    if dancer.is_badger {
        draw_badger_dancer(canvas, cx, feet_y, top, accent, pose);
        return;
    }

    draw_human_dancer(canvas, cx, feet_y, top, accent, pants, skin, hair, pose);
}

fn draw_partner_figure<F: Framebuffer>(
    canvas: &mut PixelCanvas<'_, F>,
    cx: i32,
    feet_y: i32,
    dancer: BalconyDancer,
    pose: FigurePose,
) {
    let (top, accent, pants) =
        OUTFIT_PALETTES[(dancer.partner_outfit_idx as usize) % OUTFIT_PALETTES.len()];
    let skin = SKIN_TONES[((dancer.skin_idx + 2) as usize) % SKIN_TONES.len()];
    let hair = HAIR_COLORS[((dancer.hair_idx + 2) as usize) % HAIR_COLORS.len()];
    draw_human_dancer(canvas, cx, feet_y, top, accent, pants, skin, hair, pose);
}

#[allow(clippy::too_many_arguments)]
fn draw_human_dancer<F: Framebuffer>(
    canvas: &mut PixelCanvas<'_, F>,
    cx: i32,
    feet_y: i32,
    top: Color,
    accent: Color,
    pants: Color,
    skin: Color,
    hair: Color,
    pose: FigurePose,
) {
    let bounce = match pose {
        FigurePose::Walking(step) => i32::from(step & 1),
        FigurePose::Dancing { beat, .. } => {
            if (beat & 1) == 1 {
                -1
            } else {
                0
            }
        }
    };

    let leg_top = feet_y - 5 + bounce.max(0);
    let torso_top = feet_y - 11 + bounce;
    let head_top = torso_top - 4;

    // Legs (partially peeking behind the wrought-iron balcony railing!).
    let stride = match pose {
        FigurePose::Walking(0) => -1,
        FigurePose::Walking(_) => 1,
        FigurePose::Dancing { beat: 0, .. } => -1,
        FigurePose::Dancing { beat: 2, .. } => 1,
        FigurePose::Dancing { .. } => 0,
    };
    canvas.rect(cx - 2 + stride.min(0), leg_top, 2, 5, pants);
    canvas.rect(cx + stride.max(0), leg_top, 2, 5, pants);

    // Colorful party torso & belt/collar accent.
    canvas.rect(cx - 2, torso_top, 4, 6, top);
    canvas.rect(cx - 1, torso_top, 2, 2, accent);
    canvas.rect(cx - 2, torso_top + 5, 4, 1, accent);

    // Head, face, and hairstyle.
    canvas.rect(cx - 2, head_top, 4, 4, skin);
    canvas.rect(cx - 2, head_top - 1, 4, 2, hair);
    canvas.px(cx - 1, head_top + 2, Color::rgb(0x16, 0x16, 0x22));
    canvas.px(cx + 1, head_top + 2, Color::rgb(0x16, 0x16, 0x22));

    // Expressive walking or dancing arms!
    match pose {
        FigurePose::Walking(step) => {
            let swing = if step == 0 { 1 } else { -1 };
            canvas.rect(cx - 3, torso_top + 1 + swing, 1, 3, top);
            canvas.px(cx - 3, torso_top + 4 + swing, skin);
            canvas.rect(cx + 2, torso_top + 1 - swing, 1, 3, top);
            canvas.px(cx + 2, torso_top + 4 - swing, skin);
        }
        FigurePose::Dancing { style, beat } => match (style, beat) {
            (DanceStyle::DiscoPoint, 0 | 1) => {
                // Classic right arm pointing diagonally up-right!
                canvas.rect(cx + 2, torso_top - 1, 2, 2, top);
                canvas.px(cx + 4, torso_top - 2, skin);
                canvas.rect(cx - 3, torso_top + 2, 1, 3, top);
                canvas.px(cx - 3, torso_top + 4, skin);
            }
            (DanceStyle::DiscoPoint, _) => {
                // Left arm pointing diagonally up-left!
                canvas.rect(cx - 4, torso_top - 1, 2, 2, top);
                canvas.px(cx - 5, torso_top - 2, skin);
                canvas.rect(cx + 2, torso_top + 2, 1, 3, top);
                canvas.px(cx + 2, torso_top + 4, skin);
            }
            (DanceStyle::HandsUp, 0 | 2) => {
                // Both hands raised high in the air!
                canvas.rect(cx - 3, torso_top - 2, 1, 4, top);
                canvas.px(cx - 4, torso_top - 3, skin);
                canvas.rect(cx + 2, torso_top - 2, 1, 4, top);
                canvas.px(cx + 3, torso_top - 3, skin);
            }
            (DanceStyle::HandsUp, _) => {
                // Pumping arms out wide at shoulder level!
                canvas.rect(cx - 4, torso_top, 2, 2, top);
                canvas.px(cx - 4, torso_top - 1, skin);
                canvas.rect(cx + 2, torso_top, 2, 2, top);
                canvas.px(cx + 3, torso_top - 1, skin);
            }
            (DanceStyle::SideGroove, 0 | 1) => {
                // Both arms grooving to the right!
                canvas.rect(cx + 2, torso_top, 2, 2, top);
                canvas.px(cx + 4, torso_top, skin);
                canvas.rect(cx - 3, torso_top + 1, 1, 2, top);
                canvas.px(cx - 2, torso_top + 3, skin);
            }
            (DanceStyle::SideGroove, _) => {
                // Both arms grooving to the left!
                canvas.rect(cx - 4, torso_top, 2, 2, top);
                canvas.px(cx - 5, torso_top, skin);
                canvas.rect(cx + 2, torso_top + 1, 1, 2, top);
                canvas.px(cx + 1, torso_top + 3, skin);
            }
            (DanceStyle::PartyHop, 1 | 3) => {
                // Overhead clap!
                canvas.rect(cx - 3, torso_top - 2, 2, 3, top);
                canvas.rect(cx + 1, torso_top - 2, 2, 3, top);
                canvas.rect(cx - 1, head_top - 2, 2, 1, skin);
            }
            (DanceStyle::PartyHop, _) => {
                // Wide party bounce!
                canvas.rect(cx - 4, torso_top + 1, 2, 2, top);
                canvas.px(cx - 4, torso_top, skin);
                canvas.rect(cx + 2, torso_top + 1, 2, 2, top);
                canvas.px(cx + 3, torso_top, skin);
            }
        },
    }
}

/// Cute Arcade Badger mascot resident stepping out onto a balcony in a bright party shirt!
fn draw_badger_dancer<F: Framebuffer>(
    canvas: &mut PixelCanvas<'_, F>,
    cx: i32,
    feet_y: i32,
    shirt: Color,
    accent: Color,
    pose: FigurePose,
) {
    let bounce = match pose {
        FigurePose::Dancing { beat, .. } if (beat & 1) == 1 => -1,
        _ => 0,
    };
    let fur_dark = Color::rgb(0x28, 0x2A, 0x34);
    let fur_white = Color::rgb(0xF2, 0xF4, 0xFA);

    let torso_top = feet_y - 10 + bounce;
    let head_top = torso_top - 5;

    // Legs & bright party shirt.
    canvas.rect(cx - 2, feet_y - 4, 2, 4, fur_dark);
    canvas.rect(cx + 1, feet_y - 4, 2, 4, fur_dark);
    canvas.rect(cx - 3, torso_top, 6, 6, shirt);
    canvas.rect(cx - 1, torso_top + 1, 2, 4, accent);

    // Classic striped Badger head & round ears!
    canvas.rect(cx - 3, head_top, 6, 5, fur_white);
    canvas.rect(cx - 3, head_top, 2, 5, fur_dark);
    canvas.rect(cx + 1, head_top, 2, 5, fur_dark);
    canvas.px(cx - 3, head_top - 1, fur_dark);
    canvas.px(cx + 2, head_top - 1, fur_dark);
    // Cute dark snout & bright eyes.
    canvas.px(cx - 2, head_top + 2, Color::rgb(0xFF, 0xF8, 0xE6));
    canvas.px(cx + 1, head_top + 2, Color::rgb(0xFF, 0xF8, 0xE6));
    canvas.rect(cx - 1, head_top + 3, 2, 1, Color::rgb(0x16, 0x16, 0x1E));

    // Cheerfully waving badger paws!
    let wave_up = matches!(
        pose,
        FigurePose::Dancing {
            beat: 0 | 1 | 3,
            ..
        }
    );
    if wave_up {
        canvas.rect(cx - 4, torso_top - 2, 1, 4, fur_dark);
        canvas.rect(cx + 3, torso_top - 2, 1, 4, fur_dark);
    } else {
        canvas.rect(cx - 4, torso_top + 1, 1, 3, fur_dark);
        canvas.rect(cx + 3, torso_top + 1, 1, 3, fur_dark);
    }
}
