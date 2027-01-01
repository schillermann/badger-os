//! Colossal King-Kong-scale gorilla cameos peeking over the rooftop terrace balustrade or
//! climbing and peeking behind Manhattan Tower 8.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::PixelCanvas;
use super::super::{ParapetGorilla, SkyscraperGorilla, SkyscraperGorillaPose};

impl ParapetGorilla {
    /// Draws a colossal King-Kong-scale gorilla rising behind the rooftop terrace so the floor and
    /// back balustrade (`y = 96..104`) occlude its body while its massive face peeks upward over
    /// the railing up to its nose.
    pub(super) fn draw_behind<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        let rise = self.rise();
        if rise <= 0 {
            return;
        }
        let cx = self.x();
        let parapet_y = 96;
        let hy = parapet_y - rise;

        let fur_deep = Color::rgb(0x0B, 0x0C, 0x12);
        let fur_dark = Color::rgb(0x16, 0x17, 0x20);
        let fur_mid = Color::rgb(0x28, 0x2B, 0x36);
        let fur_hi = Color::rgb(0x3C, 0x40, 0x50);
        let silverback = Color::rgb(0x88, 0x90, 0xA4);
        let face_skin = Color::rgb(0x3E, 0x3A, 0x42);
        let face_hi = Color::rgb(0x54, 0x4E, 0x5A);
        let eye_white = Color::rgb(0xF4, 0xEE, 0xDC);
        let eye_amber = Color::rgb(0xD8, 0x92, 0x2C);

        // Colossal looming shoulders behind the balustrade (occluded below y = 96 by terrace).
        if rise >= 28 {
            let sy = parapet_y - (rise - 28) / 3;
            canvas.rect(cx - 68, sy, 136, 32, fur_dark);
            canvas.rect(cx - 60, sy, 120, 8, silverback);
        }

        // Colossal domed gorilla skull, sagittal crest, furry cheeks & ears.
        canvas.rect(cx - 12, hy - 12, 24, 4, fur_dark); // Top crest tuft
        canvas.rect(cx - 22, hy - 8, 44, 8, fur_dark); // Sagittal crest
        canvas.rect(cx - 16, hy - 6, 32, 4, fur_mid);
        canvas.rect(cx - 36, hy, 72, 72, fur_dark); // Colossal head (clipped at parapet_y)
        canvas.rect(cx - 42, hy + 12, 84, 48, fur_dark); // Broad furry cheeks
        canvas.rect(cx - 44, hy + 24, 88, 32, fur_mid); // Cheek fur texture
        canvas.rect(cx - 34, hy + 2, 68, 6, fur_mid); // Crown sheen

        // Huge gorilla ears on both sides of the head.
        canvas.rect(cx - 48, hy + 20, 8, 16, face_skin);
        canvas.rect(cx - 46, hy + 24, 4, 8, fur_deep);
        canvas.rect(cx + 40, hy + 20, 8, 16, face_skin);
        canvas.rect(cx + 42, hy + 24, 4, 8, fur_deep);

        // Massive overhanging Kong brow ridge.
        canvas.rect(cx - 32, hy + 12, 64, 10, fur_mid);
        canvas.rect(cx - 28, hy + 12, 56, 2, fur_hi);
        canvas.rect(cx - 30, hy + 22, 60, 4, fur_deep);

        // Colossal expressive Kong eyes glancing across the rooftop party (with occasional blink).
        canvas.rect(cx - 26, hy + 24, 20, 12, fur_deep);
        canvas.rect(cx + 6, hy + 24, 20, 12, fur_deep);
        let blinking = (frame % 43) < 2;
        if blinking {
            canvas.rect(cx - 24, hy + 30, 16, 2, fur_mid);
            canvas.rect(cx + 8, hy + 30, 16, 2, fur_mid);
        } else {
            let look = match (frame / 16) % 4 {
                0 => -2,
                2 => 2,
                _ => 0,
            };
            canvas.rect(cx - 22, hy + 26, 12, 8, eye_white);
            canvas.rect(cx + 10, hy + 26, 12, 8, eye_white);
            // Intense amber iris + dark pupil + bright glint.
            canvas.rect(cx - 18 + look, hy + 26, 6, 8, eye_amber);
            canvas.rect(cx + 14 + look, hy + 26, 6, 8, eye_amber);
            canvas.rect(cx - 18 + look, hy + 28, 4, 4, fur_deep);
            canvas.rect(cx + 14 + look, hy + 28, 4, 4, fur_deep);
            canvas.rect(cx - 20 + look, hy + 26, 2, 2, eye_white);
            canvas.rect(cx + 12 + look, hy + 26, 2, 2, eye_white);
        }

        // Colossal broad gorilla nose & flared nostrils resting right above the stone balustrade.
        canvas.rect(cx - 10, hy + 34, 20, 12, face_skin); // Nose bridge
        canvas.rect(cx - 26, hy + 44, 52, 28, face_skin); // Broad flared nose & upper muzzle
        canvas.rect(cx - 20, hy + 44, 40, 4, face_hi); // Nose ridge highlight
        canvas.rect(cx - 16, hy + 52, 8, 6, fur_deep); // Left colossal nostril
        canvas.rect(cx + 8, hy + 52, 8, 6, fur_deep); // Right colossal nostril
        canvas.rect(cx - 2, hy + 50, 4, 12, fur_mid); // Nasal septum
    }

    /// Draws the colossal gorilla's massive furry hands gripping the top of the back balustrade.
    pub(super) fn draw_hands<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>) {
        if self.rise() < 16 {
            return;
        }
        let cx = self.x();
        let rail_y = 96;
        let fur_deep = Color::rgb(0x0B, 0x0C, 0x12);
        let fur_dark = Color::rgb(0x16, 0x17, 0x20);
        let fur_mid = Color::rgb(0x28, 0x2B, 0x36);
        let face_skin = Color::rgb(0x3E, 0x3A, 0x42);

        // Colossal left & right Kong paws hooked over the stone & gold balustrade rail.
        for &hx in &[cx - 68, cx + 40] {
            canvas.rect(hx, rail_y - 4, 28, 10, fur_dark);
            canvas.rect(hx + 4, rail_y - 4, 20, 4, fur_mid);
            // Four huge curled gorilla fingers gripping down over the front of the parapet.
            for f in 0..4 {
                let fx = hx + 2 + f * 6;
                canvas.rect(fx, rail_y + 4, 4, 8, face_skin);
                canvas.rect(fx + 4, rail_y + 6, 2, 4, fur_deep);
            }
        }
    }
}

impl SkyscraperGorilla {
    /// Draws a colossal King-Kong-scale gorilla head rising from behind Tower 8
    /// (`x = 178..198, top_y = 48`) up to its nose; Tower 8 occludes everything below the nostrils.
    pub(super) fn draw_behind<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        let SkyscraperGorillaPose::Peeking { rise } = self.pose() else {
            return;
        };
        if rise <= 0 {
            return;
        }
        let cx = 188;
        let roof_y = 48;
        let hy = roof_y - rise;

        let fur_deep = Color::rgb(0x0B, 0x0C, 0x12);
        let fur_dark = Color::rgb(0x16, 0x17, 0x20);
        let fur_mid = Color::rgb(0x28, 0x2B, 0x36);
        let face_skin = Color::rgb(0x3E, 0x3A, 0x42);
        let face_hi = Color::rgb(0x54, 0x4E, 0x5A);
        let eye_white = Color::rgb(0xF4, 0xEE, 0xDC);
        let eye_amber = Color::rgb(0xD8, 0x92, 0x2C);

        // Colossal domed Kong skull, crest, ears & heavy brow ridge looming over the skyscraper.
        canvas.rect(cx - 12, hy - 6, 24, 6, fur_dark); // Sagittal crest
        canvas.rect(cx - 22, hy, 44, 40, fur_dark); // Colossal head (occluded below roof_y)
        canvas.rect(cx - 26, hy + 8, 52, 24, fur_dark); // Broad furry cheeks
        canvas.rect(cx - 30, hy + 10, 4, 10, face_skin); // Left ear
        canvas.rect(cx + 26, hy + 10, 4, 10, face_skin); // Right ear
        canvas.rect(cx - 20, hy + 6, 40, 6, fur_mid); // Heavy brow ridge
        canvas.rect(cx - 18, hy + 12, 36, 2, fur_deep);

        // Expressive eyes glancing left/right over the Manhattan skyline (with occasional blink).
        let blinking = (frame % 47) < 2;
        if blinking {
            canvas.rect(cx - 14, hy + 16, 10, 2, fur_mid);
            canvas.rect(cx + 4, hy + 16, 10, 2, fur_mid);
        } else {
            let look = if ((frame / 16) % 2) == 0 { 0 } else { 2 };
            canvas.rect(cx - 14, hy + 14, 8, 6, eye_white);
            canvas.rect(cx + 6, hy + 14, 8, 6, eye_white);
            canvas.rect(cx - 12 + look, hy + 14, 4, 6, eye_amber);
            canvas.rect(cx + 8 + look, hy + 14, 4, 6, eye_amber);
            canvas.rect(cx - 12 + look, hy + 16, 2, 2, fur_deep);
            canvas.rect(cx + 8 + look, hy + 16, 2, 2, fur_deep);
        }

        // Broad gorilla nose & nostrils resting right at the roofline (mouth stays hidden behind).
        canvas.rect(cx - 14, hy + 22, 28, 16, face_skin);
        canvas.rect(cx - 10, hy + 22, 20, 2, face_hi);
        canvas.rect(cx - 10, hy + 28, 6, 4, fur_deep);
        canvas.rect(cx + 4, hy + 28, 6, 4, fur_deep);
    }

    /// Draws the colossal King Kong gorilla climbing up/down Tower 8's left wall (`x = 178`), or
    /// its massive paws gripping both edges of the skyscraper roofline (`y = 48`) while peeking.
    pub(super) fn draw_front<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        let fur_dark = Color::rgb(0x16, 0x17, 0x20);
        let fur_mid = Color::rgb(0x28, 0x2B, 0x36);
        let silverback = Color::rgb(0x88, 0x90, 0xA4);
        let face_skin = Color::rgb(0x3E, 0x3A, 0x42);
        let eye_white = Color::rgb(0xF4, 0xEE, 0xDC);

        match self.pose() {
            SkyscraperGorillaPose::Climbing { y } => {
                let wall_x = 178;
                let step = if ((frame / 4) % 2) == 0 { 0 } else { 6 };

                // Colossal King Kong climbing hand-over-hand up the skyscraper facade.
                canvas.rect(wall_x - 26, y, 26, 30, fur_dark); // Colossal torso
                canvas.rect(wall_x - 26, y + 4, 14, 18, silverback); // Silverback mantle
                canvas.rect(wall_x - 22, y - 16, 18, 16, fur_dark); // Colossal domed head
                canvas.rect(wall_x - 18, y - 20, 10, 4, fur_dark); // Sagittal crest
                canvas.rect(wall_x - 12, y - 12, 10, 8, face_skin); // Broad muzzle
                canvas.rect(wall_x - 10, y - 12, 4, 2, eye_white); // Eye
                                                                   // Colossal alternating arms & legs gripping onto the skyscraper facade.
                canvas.rect(wall_x - 12, y - 8 + step, 18, 8, fur_mid); // Upper arm
                canvas.rect(wall_x + 2, y - 8 + step, 6, 8, face_skin); // Upper fist
                canvas.rect(wall_x - 16, y + 22 - step, 18, 8, fur_mid); // Lower leg
                canvas.rect(wall_x - 2, y + 22 - step, 6, 8, face_skin); // Foot
            }
            SkyscraperGorillaPose::Peeking { rise } if rise >= 10 => {
                // Colossal furry Kong paws gripping both corners of Tower 8's roofline.
                let roof_y = 48;
                canvas.rect(171, roof_y - 2, 14, 8, fur_dark);
                canvas.rect(174, roof_y + 4, 10, 4, face_skin);
                canvas.rect(191, roof_y - 2, 14, 8, fur_dark);
                canvas.rect(192, roof_y + 4, 10, 4, face_skin);
            }
            SkyscraperGorillaPose::Peeking { .. } => {}
        }
    }
}
