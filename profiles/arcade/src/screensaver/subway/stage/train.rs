//! Three-car yellow German U-Bahn train with animated sliding double doors, warm illuminated
//! cabin interior, boarded passenger silhouettes visible through the windows, front cab with
//! headlights, and rear red tail lamps.

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::canvas::PixelCanvas;

/// Total width of one U-Bahn car in virtual pixels.
const CAR_WIDTH: i32 = 88;

/// Accordion gangway coupler width between adjacent cars.
const CAR_GAP: i32 = 4;

/// Number of coupled cars forming one U-Bahn trainset.
const CAR_COUNT: i32 = 3;

/// Three-car illuminated yellow U-Bahn train running along the recessed station track.
pub(super) struct SubwayTrain {
    x: i32,
    door_open: u8,
    boarded_count: u8,
    frame: u32,
}

impl SubwayTrain {
    pub(super) const fn new(x: i32, door_open: u8, boarded_count: u8, frame: u32) -> Self {
        Self {
            x,
            door_open,
            boarded_count,
            frame,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let train_y = 60;
        let total_w = CAR_COUNT * CAR_WIDTH + (CAR_COUNT - 1) * CAR_GAP;

        // Warm headlight beam cone ahead of the front cab (`x + total_w`).
        let nose_x = self.x + total_w;
        canvas.rect(nose_x, train_y + 30, 18, 12, Color::rgb(0x46, 0x4E, 0x52));
        canvas.rect(
            nose_x + 14,
            train_y + 33,
            18,
            7,
            Color::rgb(0x2E, 0x36, 0x40),
        );

        // Flexible dark accordion couplers between cars.
        for c in 0..(CAR_COUNT - 1) {
            let gx = self.x + c * (CAR_WIDTH + CAR_GAP) + CAR_WIDTH;
            canvas.rect(gx, train_y + 6, CAR_GAP, 42, Color::rgb(0x1A, 0x1E, 0x28));
            canvas.rect(gx + 1, train_y + 8, 2, 38, Color::rgb(0x2C, 0x32, 0x40));
        }

        for c in 0..CAR_COUNT {
            let cx = self.x + c * (CAR_WIDTH + CAR_GAP);
            self.draw_car(canvas, cx, train_y, c);
        }
    }

    fn draw_car<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        cx: i32,
        y: i32,
        car_idx: i32,
    ) {
        let yellow = Color::rgb(0xF2, 0xC2, 0x1E);
        let yellow_hi = Color::rgb(0xFF, 0xDF, 0x58);
        let yellow_shade = Color::rgb(0xC8, 0x96, 0x12);
        let roof = Color::rgb(0x36, 0x3E, 0x4E);
        let roof_hi = Color::rgb(0x52, 0x5E, 0x72);
        let skirt = Color::rgb(0x2A, 0x30, 0x3E);
        let window_band = Color::rgb(0x18, 0x1E, 0x2A);

        // Roof & rooftop HVAC / ventilation boxes (`y..y+6`).
        canvas.rect(cx + 2, y, CAR_WIDTH - 4, 6, roof);
        canvas.rect(cx + 4, y, CAR_WIDTH - 8, 1, roof_hi);
        canvas.rect(cx + 18, y - 2, 16, 2, Color::rgb(0x46, 0x50, 0x64));
        canvas.rect(cx + 54, y - 2, 16, 2, Color::rgb(0x46, 0x50, 0x64));

        // Iconic bright yellow German U-Bahn car body (`y+6..y+48`).
        canvas.rect(cx, y + 6, CAR_WIDTH, 42, yellow);
        canvas.rect(cx + 1, y + 6, CAR_WIDTH - 2, 2, yellow_hi);
        canvas.rect(cx, y + 44, CAR_WIDTH, 4, yellow_shade);

        // Crisp dark window band & lower metallic skirt + bogie wheel trucks.
        canvas.rect(cx + 2, y + 10, CAR_WIDTH - 4, 18, window_band);
        canvas.rect(cx, y + 48, CAR_WIDTH, 5, skirt);
        // Bogie wheel clusters resting on the rails.
        for wx in [cx + 10, cx + 22, cx + 62, cx + 74] {
            canvas.rect(wx, y + 50, 6, 4, Color::rgb(0x14, 0x18, 0x22));
            canvas.rect(wx + 2, y + 51, 2, 2, Color::rgb(0x64, 0x70, 0x86));
        }

        // Left & right wide illuminated passenger windows flanking the central sliding double door.
        let win_warm = Color::rgb(0xFF, 0xE6, 0x9C);
        let win_top = Color::rgb(0xFF, 0xF6, 0xCC);
        let left_win_x = cx + 6;
        let right_win_x = cx + 58;
        let win_w = 24;

        for (w_idx, wx) in [left_win_x, right_win_x].into_iter().enumerate() {
            canvas.rect(wx, y + 12, win_w, 14, win_warm);
            canvas.rect(wx, y + 12, win_w, 3, win_top);
            // Yellow interior vertical grab pole.
            canvas.rect(wx + win_w / 2, y + 12, 1, 14, Color::rgb(0xD8, 0xA8, 0x24));

            // Draw cheerful boarded passenger silhouettes inside the windows once boarded!
            let seat_slot = (car_idx * 2 + w_idx as i32) as u8;
            if self.boarded_count > seat_slot {
                let bob = if ((self.frame / 6) + u32::from(seat_slot)) % 2 == 0 {
                    0
                } else {
                    1
                };
                let px = wx + 8 + ((seat_slot as i32) % 2) * 5;
                let silhouette = Color::rgb(0x3C, 0x36, 0x4A);
                canvas.rect(px, y + 15 + bob, 4, 4, silhouette);
                canvas.rect(px - 2, y + 19 + bob, 8, 7 - bob, silhouette);
            }
        }

        // Central sliding double doorway (`cx + 34 .. cx + 54`, centered at `cx + 44` -> 60, 152, 244!).
        let door_cx = cx + 44;
        let door_w = 18;
        let door_x = door_cx - door_w / 2;
        let door_y = y + 9;
        let door_h = 39;

        // Warm brightly lit interior doorway recess behind the sliding leaves.
        canvas.rect(door_x, door_y, door_w, door_h, Color::rgb(0xFF, 0xEE, 0xB4));
        canvas.rect(
            door_x + 2,
            door_y + 2,
            door_w - 4,
            door_h - 4,
            Color::rgb(0xFF, 0xF8, 0xDA),
        );
        // Interior center yellow stanchion pole visible when doors open.
        canvas.rect(
            door_cx,
            door_y + 2,
            1,
            door_h - 4,
            Color::rgb(0xDE, 0xAE, 0x1E),
        );

        // Sliding left & right door leaves (each 9 px wide, sliding outward by `door_open`).
        let slide = i32::from(self.door_open);
        let leaf_w = 9;
        let left_leaf_x = door_x - slide;
        let right_leaf_x = door_cx + slide;

        for lx in [left_leaf_x, right_leaf_x] {
            canvas.rect(lx, door_y, leaf_w, door_h, Color::rgb(0xE6, 0xB6, 0x18));
            canvas.rect(lx, door_y, 1, door_h, Color::rgb(0x30, 0x36, 0x44));
            canvas.rect(
                lx + leaf_w - 1,
                door_y,
                1,
                door_h,
                Color::rgb(0x30, 0x36, 0x44),
            );
            // Door window pane.
            canvas.rect(
                lx + 2,
                door_y + 3,
                leaf_w - 4,
                14,
                Color::rgb(0xB8, 0xD8, 0xEC),
            );
            canvas.rect(
                lx + 2,
                door_y + 3,
                leaf_w - 4,
                3,
                Color::rgb(0xEA, 0xF6, 0xFF),
            );
            // Green door-open button dot.
            let btn = if self.door_open > 0 {
                Color::rgb(0x34, 0xFF, 0x7E)
            } else {
                Color::rgb(0xFF, 0x52, 0x48)
            };
            canvas.px(lx + leaf_w / 2, door_y + 24, btn);
        }

        // Front cab (rightmost car) headlights & illuminated destination strip.
        if car_idx == CAR_COUNT - 1 {
            canvas.rect(
                cx + CAR_WIDTH - 4,
                y + 10,
                4,
                16,
                Color::rgb(0x28, 0x38, 0x4E),
            );
            canvas.rect(
                cx + CAR_WIDTH - 3,
                y + 11,
                2,
                5,
                Color::rgb(0xFF, 0xB4, 0x24),
            );
            // Bright twin white headlights.
            canvas.rect(
                cx + CAR_WIDTH - 3,
                y + 32,
                3,
                4,
                Color::rgb(0xFF, 0xFC, 0xDC),
            );
            canvas.rect(
                cx + CAR_WIDTH - 3,
                y + 38,
                3,
                3,
                Color::rgb(0xFF, 0xF0, 0xA8),
            );
        }

        // Rear car (leftmost car) glowing red tail lamps.
        if car_idx == 0 {
            canvas.rect(cx, y + 33, 3, 4, Color::rgb(0xFF, 0x2E, 0x44));
            canvas.rect(cx, y + 39, 3, 3, Color::rgb(0xC8, 0x1E, 0x32));
        }
    }
}
