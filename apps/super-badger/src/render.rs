//! Zero-framebuffer-RAM, fast scanline SNES 16-bit renderer ([`MediaSurfaceSource`]) for
//! [`SuperBadgerSession`] (`#![no_std]`, `#![forbid(unsafe_code)]`).

use badger_compositor::{Color, GlyphMap, MediaSurfaceSource, UppercaseAsciiGlyphs};

use crate::engine::{GamePhase, SuperBadgerSession};
use crate::entity::{
    Enemy, EnemyState, Facing, Fireball, MovingPlatform, Particle, ParticleKind, Player,
    PowerState, PowerUp, PowerUpKind, ReserveItem,
};
use crate::level::{
    EnemySpawnKind, StageTheme, Tile, LEVEL_COLS, LEVEL_ROWS, SURFACE_HEIGHT, SURFACE_WIDTH,
    TILE_SIZE,
};
use crate::world_map::{MAP_EDGES, MAP_NODES, MAP_NODE_COUNT};

/// Stable [`MediaSurfaceSource`] surface identifier for Super Badger (`"SBDG"`).
pub const SUPER_BADGER_SURFACE_ID: u32 = 0x5342_4447;

const BLACK: Color = Color::rgb(0x08, 0x0A, 0x10);
const WHITE: Color = Color::rgb(0xFC, 0xFC, 0xFC);
const GOLD_HI: Color = Color::rgb(0xFF, 0xF4, 0x84);
const GOLD_MID: Color = Color::rgb(0xFF, 0xC8, 0x20);
const GOLD_DARK: Color = Color::rgb(0xB8, 0x6C, 0x10);

impl MediaSurfaceSource for SuperBadgerSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != SUPER_BADGER_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return BLACK;
        }
        let mut px = [BLACK; 1];
        self.render_scanline(x, y, &mut px);
        px[0]
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id != SUPER_BADGER_SURFACE_ID || y >= SURFACE_HEIGHT {
            out.fill(BLACK);
            return;
        }
        let valid_len = (SURFACE_WIDTH.saturating_sub(x_start) as usize).min(out.len());
        if valid_len < out.len() {
            out[valid_len..].fill(BLACK);
        }
        if valid_len == 0 {
            return;
        }
        self.render_scanline(x_start, y, &mut out[..valid_len]);
    }
}

impl SuperBadgerSession {
    fn render_scanline(&self, x_start: u32, y: u32, out: &mut [Color]) {
        // Full-screen Overworld Map, StageIntro, and GameOver views.
        if let GamePhase::WorldMap = self.phase() {
            self.render_world_map_row(x_start, y, out);
            return;
        }
        if let GamePhase::StageIntro { .. } = self.phase() {
            self.render_stage_intro_row(x_start, y, out);
            return;
        }
        if let GamePhase::GameOver { .. } = self.phase() {
            self.render_gameover_row(x_start, y, out);
            return;
        }

        let theme = self.stage().theme();
        let cam_x = self.camera_x_px();
        let cam_y = self.camera_y_px();
        let world_y = (y as i32) + cam_y;
        let tick = self.tick_count();

        // 1. Parallax SNES sky, clouds/crystals/arches, and SMW spotted hills.
        render_parallax_row(theme, cam_x, x_start, y, tick, out);

        // 2. Visible course tiles on this scanline.
        let tile_row = world_y.div_euclid(TILE_SIZE);
        let local_ty = world_y.rem_euclid(TILE_SIZE);
        let goal_col = i32::from(self.map().goal_col());
        let tape_y = self.goal_tape_y_px();

        for (i, slot) in out.iter_mut().enumerate() {
            let sx = (x_start as i32) + (i as i32);
            let wx = sx + cam_x;
            let col = wx.div_euclid(TILE_SIZE);
            let lx = wx.rem_euclid(TILE_SIZE);

            // Check goal gate rising white tape between goal_col and goal_col + 1!
            if !theme.is_castle
                && (col == goal_col || col == goal_col + 1)
                && (world_y - tape_y).abs() <= 2
            {
                *slot = if world_y == tape_y { WHITE } else { GOLD_HI };
            }

            if (0..LEVEL_COLS as i32).contains(&col) && (0..LEVEL_ROWS as i32).contains(&tile_row) {
                // Account for upward block bump animation (up to 4px).
                let bump = self.map().bump_offset_px(col as usize, tile_row as usize);
                let tile = self.map().tile(col, tile_row);
                if tile != Tile::Empty {
                    let eff_ly = local_ty + bump;
                    if (0..TILE_SIZE).contains(&eff_ly) {
                        if let Some(c) =
                            sample_tile(tile, lx, eff_ly, theme, tick, self.checkpoint_reached())
                        {
                            *slot = c;
                        }
                    }
                }
                // Check if the tile directly below is bumped upward into this row!
                if tile_row + 1 < LEVEL_ROWS as i32 {
                    let below_bump = self
                        .map()
                        .bump_offset_px(col as usize, (tile_row + 1) as usize);
                    if below_bump > 0 && local_ty >= TILE_SIZE - below_bump {
                        let below_tile = self.map().tile(col, tile_row + 1);
                        let eff_ly = local_ty - (TILE_SIZE - below_bump);
                        if let Some(c) = sample_tile(
                            below_tile,
                            lx,
                            eff_ly,
                            theme,
                            tick,
                            self.checkpoint_reached(),
                        ) {
                            *slot = c;
                        }
                    }
                }
            }
        }

        // 3. Moving platforms intersecting this scanline.
        for plat in self.platforms() {
            if plat.active {
                render_platform_row(*plat, cam_x, x_start, world_y, out);
            }
        }

        // 4. Power-ups intersecting this scanline.
        for item in self.powerups() {
            if item.active {
                render_powerup_row(*item, cam_x, x_start, world_y, tick, out);
            }
        }

        // 5. Enemies intersecting this scanline.
        for enemy in self.enemies() {
            if enemy.active {
                render_enemy_row(*enemy, cam_x, x_start, world_y, tick, out);
            }
        }

        // 6. Super Badger hero! (Hide during Title screen so backdrop stays clean, blink on hurt)
        if !matches!(self.phase(), GamePhase::Title) {
            let p = self.player();
            let blink_hide = p.hurt_invuln_ticks > 0 && ((p.hurt_invuln_ticks / 2) & 1) == 1;
            if !blink_hide {
                render_player_row(*p, cam_x, x_start, world_y, tick, out);
            }
        }

        // 7. Fireballs & particles.
        for fb in self.fireballs() {
            if fb.active {
                render_fireball_row(*fb, cam_x, x_start, world_y, tick, out);
            }
        }
        for part in self.particles() {
            if part.active {
                render_particle_row(*part, cam_x, x_start, world_y, tick, out);
            }
        }

        // 8. Top SMW HUD bar OR Title / Pause / Clear / Victory overlays!
        match self.phase() {
            GamePhase::Title => self.render_title_overlay_row(x_start, y, out),
            GamePhase::Paused => {
                self.render_hud_row(x_start, y, out);
                render_centered_banner_row(x_start, y, "PAUSED", "PRESS START TO RESUME", out);
            }
            GamePhase::StageClear { bonus, .. } => {
                self.render_hud_row(x_start, y, out);
                let mut buf = [b' '; 24];
                write_str(&mut buf, 0, "COURSE BONUS +");
                write_u32(&mut buf, 14, bonus);
                let sub = core::str::from_utf8(&buf).unwrap_or("COURSE CLEAR");
                render_centered_banner_row(x_start, y, "COURSE CLEAR!", sub.trim_end(), out);
            }
            GamePhase::Victory { .. } => {
                self.render_hud_row(x_start, y, out);
                render_centered_banner_row(
                    x_start,
                    y,
                    "SUPER BADGER WINS!",
                    "ALL 4 WORLDS CLEARED - PRESS B3",
                    out,
                );
            }
            _ => {
                self.render_hud_row(x_start, y, out);
            }
        }
    }

    fn render_hud_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        if y >= 18 {
            return;
        }
        // Subtle translucent dark top scrim for crisp SNES HUD readability.
        if y < 16 {
            for slot in out.iter_mut() {
                *slot = slot.lerp(BLACK, 1, 3);
            }
        }

        // Left: "BADGER X03"
        let mut lives_buf = [b' '; 10];
        write_str(&mut lives_buf, 0, "BADGER X");
        write_u32_padded(&mut lives_buf, 8, u32::from(self.lives()), 2);
        let lives_str = core::str::from_utf8(&lives_buf).unwrap_or("BADGER X03");

        // World code: "1-1"
        let world_str = self.stage().world_code();

        // Coins: "C:00"
        let mut coin_buf = [b' '; 4];
        write_str(&mut coin_buf, 0, "C:");
        write_u32_padded(&mut coin_buf, 2, u32::from(self.coins()), 2);
        let coin_str = core::str::from_utf8(&coin_buf).unwrap_or("C:00");

        // Time: "T:300"
        let mut time_buf = [b' '; 5];
        write_str(&mut time_buf, 0, "T:");
        write_u32_padded(&mut time_buf, 2, u32::from(self.time_left()), 3);
        let time_str = core::str::from_utf8(&time_buf).unwrap_or("T:300");

        // Score: 6 digits
        let mut score_buf = [b'0'; 6];
        write_u32_padded(&mut score_buf, 0, self.score().min(999_999), 6);
        let score_str = core::str::from_utf8(&score_buf).unwrap_or("000000");

        let reserve = self.player().reserve;
        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            // SMW Top-Center Reserve Item Box (x = 150..170, y = 1..17).
            if (150..170).contains(&x) && (1..17).contains(&y) {
                let bx = (x - 150) as i32;
                let by = (y - 1) as i32;
                if bx == 0 || bx == 19 || by == 0 || by == 15 {
                    *slot = Color::rgb(0x48, 0x98, 0xFF);
                } else if bx == 1 || bx == 18 || by == 1 || by == 14 {
                    *slot = BLACK;
                } else {
                    *slot = Color::rgb(0x10, 0x18, 0x30);
                    match reserve {
                        ReserveItem::Mushroom => {
                            if let Some(c) =
                                sample_powerup_pixel(PowerUpKind::Mushroom, bx - 3, by - 1, 0)
                            {
                                *slot = c;
                            }
                        }
                        ReserveItem::FireFlower => {
                            if let Some(c) =
                                sample_powerup_pixel(PowerUpKind::FireFlower, bx - 3, by - 1, 0)
                            {
                                *slot = c;
                            }
                        }
                        ReserveItem::None => {}
                    }
                }
                continue;
            }

            if let Some(c) = draw_shadow_text(x, y, 6, 4, lives_str, Color::rgb(0xFF, 0x64, 0x58)) {
                *slot = c;
            } else if let Some(c) = draw_shadow_text(x, y, 76, 4, world_str, WHITE) {
                *slot = c;
            } else if let Some(c) = draw_shadow_text(x, y, 180, 4, coin_str, GOLD_HI) {
                *slot = c;
            } else if let Some(c) = draw_shadow_text(x, y, 214, 4, time_str, GOLD_MID) {
                *slot = c;
            } else if let Some(c) = draw_shadow_text(x, y, 276, 4, score_str, WHITE) {
                *slot = c;
            }
        }
    }

    fn render_title_overlay_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        // Bold multicolored SNES-style "SUPER BADGER" title plaque!
        let plaque_y0 = 18u32;
        let plaque_y1 = 76u32;
        let plaque_x0 = 36u32;
        let plaque_x1 = 284u32;

        let trimmed = "BADGER LAND - 8 COURSES";
        let label_x = (SURFACE_WIDTH.saturating_sub((trimmed.len() as u32) * 6)) / 2;
        let blink_on = ((self.tick_count() / 16) & 1) == 0;

        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            // Wooden/gold-framed SNES title plaque (Mario World style).
            if (plaque_x0..plaque_x1).contains(&x) && (plaque_y0..plaque_y1).contains(&y) {
                let border = x <= plaque_x0 + 2
                    || x + 3 >= plaque_x1
                    || y <= plaque_y0 + 2
                    || y + 3 >= plaque_y1;
                if border {
                    *slot = if x == plaque_x0 || y == plaque_y0 {
                        GOLD_HI
                    } else if x + 1 == plaque_x1 || y + 1 == plaque_y1 {
                        BLACK
                    } else {
                        GOLD_MID
                    };
                } else {
                    *slot = Color::rgb(0x16, 0x26, 0x58).lerp(
                        Color::rgb(0x0C, 0x14, 0x34),
                        y - plaque_y0,
                        plaque_y1 - plaque_y0,
                    );
                }
                // Multicolored scaled SNES letters "SUPER" (scale 3) and "BADGER" (scale 3).
                if let Some(c) = sample_rainbow_title("SUPER", x, y, 115, 25, 3) {
                    *slot = c;
                } else if let Some(c) = sample_rainbow_title("BADGER", x, y, 106, 49, 3) {
                    *slot = c;
                }
            }

            // Stage select pill at y = 96..114.
            if (68..252).contains(&x) && (96..114).contains(&y) {
                let border = x == 68 || x == 251 || y == 96 || y == 113;
                *slot = if border {
                    GOLD_MID
                } else {
                    Color::rgb(0x0E, 0x14, 0x28)
                };
                if let Some(c) = draw_shadow_text(x, y, label_x, 101, trimmed, GOLD_HI) {
                    *slot = c;
                }
            }

            // Blinking start prompt at y = 126..136.
            if blink_on {
                if let Some(c) = draw_shadow_text(x, y, 94, 126, "PRESS B3 / START TO PLAY", WHITE)
                {
                    *slot = c;
                }
            }
            if let Some(c) = draw_shadow_text(
                x,
                y,
                56,
                142,
                "B3:JUMP  B2:SPIN  B4:RUN/FIRE",
                Color::rgb(0xD8, 0xF0, 0xFF),
            ) {
                *slot = c;
            }
        }
    }

    fn render_stage_intro_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        out.fill(BLACK);
        let title = self.stage().title();
        let mut world_buf = [b' '; 10];
        write_str(&mut world_buf, 0, "WORLD ");
        write_str(&mut world_buf, 6, self.stage().world_code());
        let world_str = core::str::from_utf8(&world_buf).unwrap_or("WORLD 1-1");
        let title_x = (SURFACE_WIDTH.saturating_sub((title.len() as u32) * 6)) / 2;

        let mut lives_buf = [b' '; 10];
        write_str(&mut lives_buf, 0, "LIVES X ");
        write_u32_padded(&mut lives_buf, 8, u32::from(self.lives()), 2);
        let lives_str = core::str::from_utf8(&lives_buf).unwrap_or("LIVES X 03");

        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            if let Some(c) = draw_shadow_text(x, y, 130, 62, world_str, GOLD_HI) {
                *slot = c;
            } else if let Some(c) = draw_shadow_text(x, y, title_x, 78, title, WHITE) {
                *slot = c;
            } else if let Some(c) =
                draw_shadow_text(x, y, 130, 102, lives_str, Color::rgb(0xFF, 0x64, 0x58))
            {
                *slot = c;
            }
        }
    }

    fn render_gameover_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        out.fill(BLACK);
        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start + (i as u32);
            if let Some(c) = sample_rainbow_title("GAME OVER", x, y, 79, 68, 3) {
                *slot = c;
            } else if let Some(c) =
                draw_shadow_text(x, y, 98, 108, "PRESS B3 / START TO RETRY", WHITE)
            {
                *slot = c;
            }
        }
    }

    /// Renders one scanline of the 16-bit SNES Super Mario World-style Badger Land Overworld Map!
    fn render_world_map_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        let tick = self.tick_count();
        let wm = self.world_map();
        let yi = y as i32;

        // Top SMW Overworld Header (y = 0..18).
        if y < 18 {
            out.fill(Color::rgb(0x10, 0x18, 0x34));
            let mut lives_buf = [b' '; 6];
            write_str(&mut lives_buf, 0, "X");
            write_u32_padded(&mut lives_buf, 1, u32::from(self.lives()), 2);
            let lives_str = core::str::from_utf8(&lives_buf).unwrap_or("X03");

            let mut clear_buf = [b' '; 12];
            write_str(&mut clear_buf, 0, "CLEARED ");
            write_u32_padded(&mut clear_buf, 8, wm.cleared_count(), 1);
            write_str(&mut clear_buf, 9, "/");
            write_u32_padded(&mut clear_buf, 10, MAP_NODE_COUNT as u32, 1);
            let clear_str = core::str::from_utf8(&clear_buf).unwrap_or("CLEARED 0/8");

            let mut score_buf = [b'0'; 6];
            write_u32_padded(&mut score_buf, 0, self.score().min(999_999), 6);
            let score_str = core::str::from_utf8(&score_buf).unwrap_or("000000");

            for (i, slot) in out.iter_mut().enumerate() {
                let x = x_start + (i as u32);
                if y == 17 {
                    *slot = GOLD_MID;
                    continue;
                }
                if let Some(c) = draw_shadow_text(x, y, 8, 5, "BADGER LAND", GOLD_HI) {
                    *slot = c;
                } else if let Some(c) =
                    draw_shadow_text(x, y, 96, 5, lives_str, Color::rgb(0xFF, 0x64, 0x58))
                {
                    *slot = c;
                } else if let Some(c) =
                    draw_shadow_text(x, y, 146, 5, clear_str, Color::rgb(0x78, 0xF0, 0x98))
                {
                    *slot = c;
                } else if let Some(c) = draw_shadow_text(x, y, 276, 5, score_str, WHITE) {
                    *slot = c;
                }
            }
            return;
        }

        // Bottom Selected Stage Banner (y = 160..180).
        if y >= 160 {
            out.fill(Color::rgb(0x10, 0x18, 0x34));
            let stage = wm.current_stage();
            let mut label_buf = [b' '; 24];
            let code = stage.world_code();
            write_str(&mut label_buf, 0, code);
            write_str(&mut label_buf, code.len(), " ");
            write_str(&mut label_buf, code.len() + 1, stage.title());
            let label = core::str::from_utf8(&label_buf)
                .unwrap_or("1-1 BADGER ISLAND")
                .trim_end();
            for (i, slot) in out.iter_mut().enumerate() {
                let x = x_start + (i as u32);
                if y == 160 {
                    *slot = GOLD_MID;
                    continue;
                }
                if let Some(c) = draw_shadow_text(x, y, 10, 167, label, GOLD_HI) {
                    *slot = c;
                } else if let Some(c) = draw_shadow_text(
                    x,
                    y,
                    188,
                    167,
                    "D-PAD:MOVE  B3:PLAY",
                    Color::rgb(0xC8, 0xE8, 0xFF),
                ) {
                    *slot = c;
                }
            }
            return;
        }

        // 1. Shimmering SNES turquoise ocean + multi-biome Badger Land island continent!
        let (cur_x, cur_y) = wm.cursor_pos();
        let bob = if wm.is_walking() {
            (((tick / 3) & 1) as i32) * 2
        } else {
            ((tick / 12) & 1) as i32
        };
        let pulse = ((tick / 8) & 1) == 0;

        for (i, slot) in out.iter_mut().enumerate() {
            let xi = (x_start as i32) + (i as i32);
            let mut c = sample_overworld_terrain(xi, yi, tick);

            // 2. Dotted stepping-stone paths connecting nodes (showing branches & merges!).
            for edge in MAP_EDGES {
                let a = MAP_NODES[edge.from as usize];
                let b = MAP_NODES[edge.to as usize];
                let unlocked = wm.is_edge_unlocked(edge.from as usize, edge.to as usize);
                if let Some(pc) = sample_map_edge_dot(
                    xi, yi, a.x as i32, a.y as i32, b.x as i32, b.y as i32, unlocked,
                ) {
                    c = pc;
                }
            }

            // 3. Stage nodes (pulsing red/gold unlocked, blue/gold cleared, or miniature Castle!).
            for (idx, node) in MAP_NODES.iter().enumerate() {
                let nx = node.x as i32;
                let ny = node.y as i32;
                if (xi - nx).abs() > 12 || (yi - ny).abs() > 12 {
                    continue;
                }
                let unlocked = wm.is_unlocked(idx);
                let cleared = wm.is_cleared(idx);
                if node.stage.is_final_castle() {
                    if let Some(cc) = sample_map_castle(xi - nx, yi - ny, unlocked, cleared, pulse)
                    {
                        c = cc;
                    }
                } else if let Some(nc) = sample_map_node(xi - nx, yi - ny, unlocked, cleared, pulse)
                {
                    c = nc;
                }
            }

            // 4. Miniature Super Badger hero standing / walking on the Overworld Map!
            let bx = xi - cur_x;
            let by = yi - (cur_y - 10 - bob);
            if let Some(hc) = sample_map_badger(bx, by) {
                c = hc;
            }

            *slot = c;
        }
    }
}

fn sample_overworld_terrain(x: i32, y: i32, tick: u32) -> Color {
    // Organic Badger Land island shape built from overlapping landmass ellipses.
    let in_west = (x - 52) * (x - 52) * 2 + (y - 94) * (y - 94) * 3 <= 44 * 44 * 2;
    let in_north = (x - 134) * (x - 134) + (y - 58) * (y - 58) * 3 <= 76 * 76;
    let in_south = (x - 134) * (x - 134) + (y - 126) * (y - 126) * 3 <= 76 * 76;
    let in_mid = (x - 210) * (x - 210) * 2 + (y - 92) * (y - 92) * 2 <= 54 * 54 * 2;
    let in_ne = (x - 256) * (x - 256) * 2 + (y - 56) * (y - 56) * 3 <= 36 * 36 * 2;
    let in_se = (x - 278) * (x - 278) * 2 + (y - 114) * (y - 114) * 3 <= 34 * 34 * 2;

    let on_land = in_west || in_north || in_south || in_mid || in_ne || in_se;
    if !on_land {
        // Sandy coastline foam border (check 3px radius).
        let near_west = (x - 52) * (x - 52) * 2 + (y - 94) * (y - 94) * 3 <= 48 * 48 * 2;
        let near_north = (x - 134) * (x - 134) + (y - 58) * (y - 58) * 3 <= 80 * 80;
        let near_south = (x - 134) * (x - 134) + (y - 126) * (y - 126) * 3 <= 80 * 80;
        let near_mid = (x - 210) * (x - 210) * 2 + (y - 92) * (y - 92) * 2 <= 58 * 58 * 2;
        let near_ne = (x - 256) * (x - 256) * 2 + (y - 56) * (y - 56) * 3 <= 40 * 40 * 2;
        let near_se = (x - 278) * (x - 278) * 2 + (y - 114) * (y - 114) * 3 <= 38 * 38 * 2;
        if near_west || near_north || near_south || near_mid || near_ne || near_se {
            return Color::rgb(0xF8, 0xDC, 0x88); // Warm SNES beach sand!
        }

        // Animated turquoise ocean waves!
        let wave_x = (x + (tick as i32) / 3).rem_euclid(24);
        let wave_y = y.rem_euclid(14);
        if wave_y == 4 && (4..=9).contains(&wave_x) {
            return Color::rgb(0x88, 0xE8, 0xFF);
        }
        return Color::rgb(0x20, 0x88, 0xDC).lerp(
            Color::rgb(0x18, 0x6C, 0xC4),
            (y - 18).max(0) as u32,
            142,
        );
    }

    // Biome coloring across the island!
    if in_se && x > 246 && y > 82 {
        // Volcanic obsidian castle peninsula with subtle lava cracks!
        let crack = ((x * 3 + y * 5) & 31) == 0;
        return if crack {
            Color::rgb(0xF8, 0x58, 0x18)
        } else {
            Color::rgb(0x3C, 0x2C, 0x38)
        };
    }
    if in_ne && x > 234 && y < 78 {
        // Twilight Starlight Ridge highland!
        let star = ((x * 7 + y * 11) & 63) == 0;
        return if star {
            GOLD_HI
        } else {
            Color::rgb(0x34, 0x54, 0x9C)
        };
    }
    if in_south && y > 106 && x > 74 && x < 194 {
        // Crystal Cavern rocky indigo foothills!
        let crystal = ((x * 5 + y * 3) & 31) == 2;
        return if crystal {
            Color::rgb(0x98, 0xC8, 0xFF)
        } else {
            Color::rgb(0x3C, 0x54, 0x8C)
        };
    }
    if in_north && y < 72 && x > 76 && x < 192 {
        // Bright highland meadows & cloud-tops!
        let hill_dot = ((x / 10 + y / 10) & 3) == 0 && (x % 10) < 3 && (y % 10) < 3;
        return if hill_dot {
            Color::rgb(0x78, 0xEC, 0x74)
        } else {
            Color::rgb(0x44, 0xC4, 0x54)
        };
    }

    // Lush emerald SMW meadow with tiny decorative trees/tufts!
    let tuft = ((x * 3 + y * 7) & 31) == 0;
    if tuft {
        Color::rgb(0x20, 0x84, 0x38)
    } else {
        Color::rgb(0x34, 0xB4, 0x48)
    }
}

fn sample_map_edge_dot(
    x: i32,
    y: i32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    unlocked: bool,
) -> Option<Color> {
    // Quick bounding box rejection.
    let min_x = x0.min(x1) - 3;
    let max_x = x0.max(x1) + 3;
    let min_y = y0.min(y1) - 3;
    let max_y = y0.max(y1) + 3;
    if x < min_x || x > max_x || y < min_y || y > max_y {
        return None;
    }
    // 6 evenly spaced stepping-stone dots along the segment (skipping endpoints).
    for step in 1..=5 {
        let px = x0 + ((x1 - x0) * step) / 6;
        let py = y0 + ((y1 - y0) * step) / 6;
        let dx = x - px;
        let dy = y - py;
        let d2 = dx * dx + dy * dy;
        if unlocked {
            if d2 <= 2 {
                return Some(GOLD_HI);
            }
            if d2 <= 5 {
                return Some(BLACK);
            }
        } else if d2 <= 2 {
            return Some(Color::rgb(0x64, 0x6C, 0x78));
        }
    }
    None
}

fn sample_map_node(dx: i32, dy: i32, unlocked: bool, cleared: bool, pulse: bool) -> Option<Color> {
    let d2 = dx * dx + dy * dy;
    if d2 > 36 {
        return None;
    }
    if d2 >= 25 {
        return Some(BLACK);
    }
    if !unlocked {
        return Some(Color::rgb(0x52, 0x5A, 0x68));
    }
    if cleared {
        // Gleaming blue/gold cleared SMW course dot!
        if d2 <= 4 {
            Some(GOLD_HI)
        } else {
            Some(Color::rgb(0x38, 0xA8, 0xFF))
        }
    } else {
        // Pulsing crimson-gold active course dot!
        if d2 <= 4 {
            Some(if pulse { GOLD_HI } else { WHITE })
        } else {
            Some(Color::rgb(0xE8, 0x2C, 0x28))
        }
    }
}

fn sample_map_castle(
    dx: i32,
    dy: i32,
    unlocked: bool,
    cleared: bool,
    pulse: bool,
) -> Option<Color> {
    if dx.abs() > 9 || !(-10..=6).contains(&dy) {
        return None;
    }
    // Flag on top when cleared!
    if cleared && dy <= -6 && (0..=5).contains(&dx) {
        return Some(if dx == 0 { WHITE } else { GOLD_HI });
    }
    // Crenellations along top of castle.
    if (-7..=-5).contains(&dy) && dx.abs() <= 7 {
        if ((dx + 8) & 3) < 2 {
            return Some(if unlocked {
                Color::rgb(0xB8, 0xC0, 0xCE)
            } else {
                Color::rgb(0x58, 0x5E, 0x6A)
            });
        }
        return None;
    }
    // Castle body + arched glowing gate!
    if (-4..=6).contains(&dy) && dx.abs() <= 7 {
        if dx.abs() == 7 || dy == 6 {
            return Some(BLACK);
        }
        if dx.abs() <= 2 && dy >= 1 {
            return Some(if cleared {
                Color::rgb(0x28, 0x2C, 0x38)
            } else if pulse {
                Color::rgb(0xFF, 0x78, 0x20)
            } else {
                Color::rgb(0xD8, 0x28, 0x18)
            });
        }
        return Some(if unlocked {
            Color::rgb(0x88, 0x90, 0xA0)
        } else {
            Color::rgb(0x48, 0x4E, 0x5A)
        });
    }
    None
}

fn sample_map_badger(dx: i32, dy: i32) -> Option<Color> {
    // 14×14 front-facing pixel-art Super Badger for the Badger Land Overworld Map:
    // rounded white-tipped black ears, twin vertical black eye-stripes on white face,
    // black button nose, red hero scarf, and blue overalls with gold buttons.
    const MAP_BADGER: [&[u8; 14]; 14] = [
        b".KKK......KKK.",
        b"KWWK.KKKK.KWWK",
        b"KDDKKWWWWKKDDK",
        b".KGDDWWWWDDGK.",
        b".KWDDWWWWDDWK.",
        b".KWDEWWWWEDWK.",
        b"..KDDWNNWDDK..",
        b"..KKWWWWWWKK..",
        b"...KCCCCCCK...",
        b"..KCOYOOYOCK..",
        b"..KDKOOOOKDK..",
        b"...KKOOOOKK...",
        b"...KDDKKDDK...",
        b"...KKK..KKK...",
    ];
    let lx = dx + 7;
    let ly = dy + 8;
    if !(0..14).contains(&lx) || !(0..14).contains(&ly) {
        return None;
    }
    let ch = MAP_BADGER[ly as usize][lx as usize];
    sample_badger_palette(
        ch,
        Color::rgb(0xE8, 0x28, 0x28),
        Color::rgb(0x24, 0x58, 0xE0),
    )
}

// ---------------------------------------------------------------------------
// 3-Layer SNES Parallax Background (Sky + Clouds/Crystals + SMW Spotted Hills)
// ---------------------------------------------------------------------------

fn render_parallax_row(
    theme: StageTheme,
    cam_x: i32,
    x_start: u32,
    y: u32,
    tick: u32,
    out: &mut [Color],
) {
    let sky = theme.sky_top.lerp(theme.sky_bottom, y, SURFACE_HEIGHT);
    out.fill(sky);

    let yi = y as i32;
    let far_scroll = cam_x / 5;
    let mid_scroll = cam_x / 3;
    let near_scroll = cam_x / 2;

    for (i, slot) in out.iter_mut().enumerate() {
        let sx = (x_start as i32) + (i as i32);

        if theme.is_castle {
            // Castle arched stone wall pillars & flickering torches in far layer.
            let px = (sx + far_scroll).rem_euclid(64);
            if (10..26).contains(&px) && (32..140).contains(&yi) {
                let arch = yi < 44 && ((px - 18) * (px - 18) + (yi - 44) * (yi - 44) > 64);
                if !arch {
                    *slot = if px == 10 || px == 25 {
                        theme.hill_far_spot
                    } else {
                        theme.hill_far
                    };
                }
            }
            // Distant lava glow along the bottom.
            if yi > 136 {
                *slot = slot.lerp(Color::rgb(0xC8, 0x38, 0x10), (yi - 136) as u32, 60);
            }
            continue;
        }

        // Far sky layer: fluffy SNES clouds (overworld/skyline) or glowing crystals (cavern).
        if theme.is_underground {
            let cx = (sx + far_scroll).rem_euclid(72);
            if yi < 54 {
                let dist = (cx - 24).abs();
                if dist * 2 + yi < 48 {
                    *slot = if dist < 3 {
                        theme.hill_near_spot
                    } else {
                        theme.hill_far
                    };
                }
            }
        } else if (20..64).contains(&yi) {
            let cx = (sx + far_scroll + ((tick / 8) as i32)).rem_euclid(96);
            let cy = yi - 38;
            let in_cloud = (cx - 32) * (cx - 32) + cy * cy * 2 <= 180
                || (cx - 46) * (cx - 46) + (cy + 3) * (cy + 3) * 2 <= 220
                || (cx - 60) * (cx - 60) + cy * cy * 2 <= 160;
            if in_cloud {
                *slot = if cy > 4 {
                    Color::rgb(0xD8, 0xEC, 0xFF)
                } else {
                    WHITE
                };
            }
        }

        // Mid layer: iconic tall rounded Super Mario World hills with oval spots!
        if yi >= 58 {
            let hx = (sx + mid_scroll).rem_euclid(112) - 56;
            let hill_top = 66 + (hx * hx) / 28;
            if yi >= hill_top {
                let on_rim = yi <= hill_top + 1;
                let spot1 = (hx + 16) * (hx + 16) + (yi - 102) * (yi - 102) / 2 <= 22;
                let spot2 = (hx - 14) * (hx - 14) + (yi - 124) * (yi - 124) / 2 <= 28;
                *slot = if on_rim {
                    BLACK
                } else if spot1 || spot2 {
                    theme.hill_far_spot
                } else {
                    theme.hill_far
                };
            }
        }

        // Near layer: closer SMW rolling hills with oval highlights!
        if yi >= 96 {
            let nx = (sx + near_scroll + 40).rem_euclid(92) - 46;
            let hill_top = 104 + (nx * nx) / 22;
            if yi >= hill_top {
                let on_rim = yi <= hill_top + 1;
                let spot = (nx - 10) * (nx - 10) + (yi - 134) * (yi - 134) / 2 <= 20;
                *slot = if on_rim {
                    BLACK
                } else if spot {
                    theme.hill_near_spot
                } else {
                    theme.hill_near
                };
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 16×16 SNES Tile Sampler
// ---------------------------------------------------------------------------

fn sample_tile(
    tile: Tile,
    lx: i32,
    ly: i32,
    theme: StageTheme,
    tick: u32,
    checkpoint_reached: bool,
) -> Option<Color> {
    match tile {
        Tile::Empty => None,
        Tile::GroundTop => {
            if ly == 0 {
                return Some(BLACK);
            }
            if ly == 1 {
                return Some(theme.ground_top_hi);
            }
            if ly <= 4 || (ly == 5 && ((lx / 2) & 1) == 0) {
                return Some(theme.ground_top);
            }
            if ly == 5 || (ly == 6 && ((lx / 2) & 1) == 0) {
                return Some(BLACK);
            }
            // Speckled 16-bit soil.
            let speckle = ((lx * 3 + ly * 7) & 15) == 0;
            Some(if speckle {
                theme.ground_shade
            } else {
                theme.ground_fill
            })
        }
        Tile::GroundFill => {
            let is_border =
                (ly == 7 && (lx & 7) != 0) || (lx == 0 && ly < 7) || (lx == 8 && ly > 7);
            if is_border || ((lx + ly * 3) & 15) == 1 {
                Some(theme.ground_shade)
            } else {
                Some(theme.ground_fill)
            }
        }
        Tile::Brick => {
            if lx == 0
                || lx == 15
                || ly == 0
                || ly == 15
                || ly == 7
                || (ly < 7 && lx == 8)
                || (ly > 7 && lx == 4)
            {
                Some(theme.brick_dark)
            } else if ly == 1 || ly == 8 || lx == 1 {
                Some(theme.brick_hi)
            } else {
                Some(theme.brick_main)
            }
        }
        Tile::QuestionCoin | Tile::QuestionPower | Tile::QuestionStar | Tile::QuestionOneUp => {
            if lx == 0 || lx == 15 || ly == 0 || ly == 15 {
                return Some(BLACK);
            }
            // 4 corner rivets.
            if (lx == 2 || lx == 13) && (ly == 2 || ly == 13) {
                return Some(GOLD_DARK);
            }
            // Pulsing SNES gold shimmer.
            let pulse = ((tick / 6) % 4) as i32;
            let body = if pulse == 0 {
                GOLD_HI
            } else if pulse == 2 {
                GOLD_DARK.lerp(GOLD_MID, 2, 3)
            } else {
                GOLD_MID
            };
            // Crisp "?" mark in the center.
            let q_lit = matches!(
                (lx, ly),
                (5..=10, 3)
                    | (4..=5, 4..=5)
                    | (10..=11, 4..=6)
                    | (8..=9, 7)
                    | (7..=8, 8..=9)
                    | (7..=8, 11..=12)
            );
            if q_lit {
                Some(WHITE)
            } else if lx == 1 || ly == 1 {
                Some(GOLD_HI)
            } else if lx == 14 || ly == 14 {
                Some(GOLD_DARK)
            } else {
                Some(body)
            }
        }
        Tile::UsedBlock => {
            if lx == 0 || lx == 15 || ly == 0 || ly == 15 {
                Some(BLACK)
            } else if (lx == 2 || lx == 13) && (ly == 2 || ly == 13) {
                Some(Color::rgb(0x42, 0x30, 0x24))
            } else if lx == 1 || ly == 1 {
                Some(Color::rgb(0xA4, 0x80, 0x62))
            } else {
                Some(Color::rgb(0x74, 0x56, 0x40))
            }
        }
        Tile::HardBlock => {
            if lx == 0 || lx == 15 || ly == 0 || ly == 15 {
                Some(BLACK)
            } else if lx <= 2 || ly <= 2 {
                Some(theme.brick_hi)
            } else if lx >= 13 || ly >= 13 {
                Some(theme.brick_dark)
            } else {
                Some(theme.brick_main)
            }
        }
        Tile::PipeTopL | Tile::PipeTopR | Tile::PipeBodyL | Tile::PipeBodyR => {
            let is_top = matches!(tile, Tile::PipeTopL | Tile::PipeTopR);
            let is_left = matches!(tile, Tile::PipeTopL | Tile::PipeBodyL);
            // Body is slightly narrower (1px inset on outer edge).
            if !is_top && ((is_left && lx == 0) || (!is_left && lx == 15)) {
                return None;
            }
            if (is_top && (ly == 0 || ly == 15))
                || (is_left && lx == if is_top { 0 } else { 1 })
                || (!is_left && lx == if is_top { 15 } else { 14 })
            {
                return Some(BLACK);
            }
            // Glossy emerald SNES vertical highlight!
            let pipe_x = if is_left { lx } else { lx + 16 };
            let col = if (5..=9).contains(&pipe_x) {
                Color::rgb(0x98, 0xF8, 0x70)
            } else if (10..=12).contains(&pipe_x) || (3..=4).contains(&pipe_x) {
                Color::rgb(0x38, 0xC8, 0x38)
            } else if pipe_x >= 23 {
                Color::rgb(0x14, 0x64, 0x20)
            } else {
                Color::rgb(0x20, 0x9C, 0x2C)
            };
            Some(col)
        }
        Tile::Coin => {
            // Animated 4-frame spinning golden coin!
            let frame = (tick / 5) % 4;
            let half_w = match frame {
                0 => 4,
                1 | 3 => 3,
                _ => 1,
            };
            let dx = (lx - 8).abs();
            let dy = (ly - 8).abs();
            if dx > half_w || dy > 5 || (dx == half_w && dy == 5) {
                return None;
            }
            if dx == half_w || dy == 5 {
                Some(GOLD_DARK)
            } else if dx == 0 && dy <= 2 {
                Some(GOLD_HI)
            } else {
                Some(GOLD_MID)
            }
        }
        Tile::Bridge => {
            if ly >= 8 {
                return None;
            }
            if ly == 0 || ly == 7 {
                Some(BLACK)
            } else if ly == 1 {
                Some(Color::rgb(0xF8, 0xC4, 0x68))
            } else if lx == 0 || lx == 8 {
                Some(Color::rgb(0x78, 0x42, 0x18))
            } else {
                Some(Color::rgb(0xC8, 0x7C, 0x30))
            }
        }
        Tile::LavaTop => {
            let wave = (((lx + (tick as i32)) / 4) & 1) * 2;
            if ly < wave {
                None
            } else if ly <= wave + 2 {
                Some(Color::rgb(0xFF, 0xF0, 0x48))
            } else if ly <= wave + 5 {
                Some(Color::rgb(0xFF, 0x78, 0x18))
            } else {
                Some(Color::rgb(0xD8, 0x24, 0x10))
            }
        }
        Tile::LavaFill => Some(if ((lx + ly + (tick as i32) / 3) & 7) == 0 {
            Color::rgb(0xFF, 0x78, 0x18)
        } else {
            Color::rgb(0xC8, 0x1E, 0x10)
        }),
        Tile::GoalPost => {
            if (6..=9).contains(&lx) {
                Some(if lx == 6 || lx == 9 {
                    BLACK
                } else if (ly / 4) & 1 == 0 {
                    WHITE
                } else {
                    Color::rgb(0xC0, 0xCC, 0xDC)
                })
            } else {
                None
            }
        }
        Tile::GoalGateTop => {
            if (3..=12).contains(&lx) && (3..=12).contains(&ly) {
                Some(if lx == 3 || lx == 12 || ly == 3 || ly == 12 {
                    BLACK
                } else {
                    GOLD_HI
                })
            } else {
                None
            }
        }
        Tile::Axe => {
            // Gleaming golden castle axe!
            let blade = (2..=11).contains(&lx) && (2..=10).contains(&ly);
            let handle = (7..=9).contains(&lx) && (9..=15).contains(&ly);
            if blade {
                Some(if ((tick / 4) & 1) == 0 {
                    GOLD_HI
                } else {
                    GOLD_MID
                })
            } else if handle {
                Some(Color::rgb(0x98, 0x54, 0x20))
            } else {
                None
            }
        }
        Tile::Checkpoint => {
            // Striped SMW midway gate post + ribbon (ribbon disappears once crossed!).
            if (6..=9).contains(&lx) {
                Some(if lx == 6 || lx == 9 {
                    BLACK
                } else if checkpoint_reached {
                    GOLD_HI
                } else {
                    WHITE
                })
            } else if !checkpoint_reached && (5..=8).contains(&ly) && lx > 9 {
                Some(Color::rgb(0xFF, 0x48, 0x48))
            } else {
                None
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Moving Platform, Power-Up, Enemy, Super Badger, Fireball & Particle Sprites
// ---------------------------------------------------------------------------

fn render_platform_row(
    plat: MovingPlatform,
    cam_x: i32,
    x_start: u32,
    world_y: i32,
    out: &mut [Color],
) {
    let ly = world_y - plat.y_px;
    if !(0..8).contains(&ly) {
        return;
    }
    let sx0 = plat.x_px - cam_x;
    let sx1 = sx0 + plat.width_px;
    let row_x0 = x_start as i32;
    let row_x1 = row_x0 + (out.len() as i32);
    let c0 = sx0.max(row_x0);
    let c1 = sx1.min(row_x1);
    for sx in c0..c1 {
        let lx = sx - sx0;
        let color = if ly == 0 || ly == 7 || lx == 0 || lx == plat.width_px - 1 {
            BLACK
        } else if ly == 1 {
            GOLD_HI
        } else if ly == 6 {
            GOLD_DARK
        } else {
            GOLD_MID
        };
        out[(sx - row_x0) as usize] = color;
    }
}

fn render_powerup_row(
    item: PowerUp,
    cam_x: i32,
    x_start: u32,
    world_y: i32,
    tick: u32,
    out: &mut [Color],
) {
    let ly = world_y - item.y_px();
    if !(0..14).contains(&ly) {
        return;
    }
    let sx0 = item.x_px() - cam_x;
    let row_x0 = x_start as i32;
    let row_x1 = row_x0 + (out.len() as i32);
    let c0 = sx0.max(row_x0);
    let c1 = (sx0 + 14).min(row_x1);
    for sx in c0..c1 {
        if let Some(c) = sample_powerup_pixel(item.kind, sx - sx0, ly, tick) {
            out[(sx - row_x0) as usize] = c;
        }
    }
}

fn sample_powerup_pixel(kind: PowerUpKind, lx: i32, ly: i32, tick: u32) -> Option<Color> {
    if !(0..14).contains(&lx) || !(0..14).contains(&ly) {
        return None;
    }
    match kind {
        PowerUpKind::Mushroom | PowerUpKind::OneUp => {
            let cap_col = if kind == PowerUpKind::OneUp {
                Color::rgb(0x28, 0xC8, 0x40)
            } else {
                Color::rgb(0xE8, 0x24, 0x24)
            };
            // Rounded mushroom cap (ly 0..8)
            if ly < 8 {
                let dx = (lx - 7).abs();
                if dx + (7 - ly) / 2 > 7 {
                    return None;
                }
                if ly == 0 || dx >= 6 {
                    return Some(BLACK);
                }
                // Classic white spots on cap!
                let spot = ((lx - 4).abs() <= 1 && (ly - 3).abs() <= 1)
                    || ((lx - 10).abs() <= 1 && (ly - 4).abs() <= 1);
                return Some(if spot { WHITE } else { cap_col });
            }
            // Creamy stem with two cute SNES eyes!
            if (3..=10).contains(&lx) {
                if lx == 3 || lx == 10 || ly == 13 {
                    return Some(BLACK);
                }
                if (lx == 5 || lx == 8) && (9..=11).contains(&ly) {
                    return Some(BLACK);
                }
                return Some(Color::rgb(0xFF, 0xEC, 0xC0));
            }
            None
        }
        PowerUpKind::FireFlower => {
            // Pulsing fiery petals + green stem/leaves.
            if ly < 8 {
                let dx = (lx - 7).abs();
                let dy = (ly - 4).abs();
                if dx * dx + dy * dy * 2 > 36 {
                    return None;
                }
                let inner = dx * dx + dy * dy * 2 <= 10;
                if inner {
                    return Some(if (lx == 6 || lx == 8) && ly == 4 {
                        BLACK
                    } else {
                        WHITE
                    });
                }
                return Some(if ((tick / 3) & 1) == 0 {
                    Color::rgb(0xFF, 0x58, 0x18)
                } else {
                    GOLD_HI
                });
            }
            if (6..=7).contains(&lx) || (ly >= 10 && (3..=10).contains(&lx)) {
                Some(Color::rgb(0x28, 0xC8, 0x40))
            } else {
                None
            }
        }
        PowerUpKind::SuperStar => {
            let dx = (lx - 7).abs();
            let dy = (ly - 7).abs();
            let in_star = dx + dy <= 6 || (dx <= 2 && dy <= 6) || (dy <= 2 && dx <= 6);
            if !in_star {
                return None;
            }
            if (lx == 5 || lx == 9) && (5..=7).contains(&ly) {
                return Some(BLACK);
            }
            Some(if ((tick / 2) & 1) == 0 {
                GOLD_HI
            } else {
                Color::rgb(0xFF, 0xA8, 0x20)
            })
        }
    }
}

fn render_enemy_row(
    enemy: Enemy,
    cam_x: i32,
    x_start: u32,
    world_y: i32,
    tick: u32,
    out: &mut [Color],
) {
    let h = enemy.height_px();
    let w = enemy.width_px();
    let mut ly = world_y - enemy.y_px();
    if !(0..h).contains(&ly) {
        return;
    }
    if matches!(enemy.state, EnemyState::Flipped { .. }) {
        ly = h - 1 - ly;
    }
    if matches!(enemy.state, EnemyState::Squished { .. }) && ly < h / 2 {
        return;
    }

    let sx0 = enemy.x_px() - cam_x;
    let row_x0 = x_start as i32;
    let row_x1 = row_x0 + (out.len() as i32);
    let c0 = sx0.max(row_x0);
    let c1 = (sx0 + w).min(row_x1);

    for sx in c0..c1 {
        let raw_lx = sx - sx0;
        let lx = if enemy.facing == Facing::Right {
            w - 1 - raw_lx
        } else {
            raw_lx
        };
        if let Some(c) = sample_enemy_pixel(enemy, lx, ly, tick) {
            out[(sx - row_x0) as usize] = c;
        }
    }
}

fn sample_enemy_pixel(enemy: Enemy, lx: i32, ly: i32, tick: u32) -> Option<Color> {
    let step = ((tick / 6) & 1) as i32;
    match enemy.kind {
        EnemySpawnKind::Goomba => {
            // Plump chestnut mushroom-beetle with angry eyes and waddling boots.
            if ly < 9 {
                let dx = (lx - 7).abs();
                if dx + (8 - ly) / 2 > 7 {
                    return None;
                }
                if (lx == 4 || lx == 9) && (4..=6).contains(&ly) {
                    return Some(WHITE);
                }
                if (lx == 5 || lx == 8) && (5..=6).contains(&ly) {
                    return Some(BLACK);
                }
                return Some(if ly <= 1 || dx >= 6 {
                    Color::rgb(0x68, 0x32, 0x10)
                } else {
                    Color::rgb(0xB8, 0x5C, 0x20)
                });
            }
            // Feet
            let left_foot = (2 + step..=5 + step).contains(&lx);
            let right_foot = (8 - step..=11 - step).contains(&lx);
            if ly >= 11 && (left_foot || right_foot) {
                Some(BLACK)
            } else if (4..=9).contains(&lx) && ly < 12 {
                Some(Color::rgb(0xF8, 0xD8, 0xA4))
            } else {
                None
            }
        }
        EnemySpawnKind::GreenKoopa | EnemySpawnKind::RedKoopa => {
            let shell_col = if enemy.kind == EnemySpawnKind::RedKoopa {
                Color::rgb(0xE8, 0x28, 0x28)
            } else {
                Color::rgb(0x28, 0xC0, 0x3C)
            };
            let shell_hi = if enemy.kind == EnemySpawnKind::RedKoopa {
                Color::rgb(0xFF, 0x80, 0x68)
            } else {
                Color::rgb(0x88, 0xF4, 0x70)
            };
            if matches!(
                enemy.state,
                EnemyState::ShellIdle { .. } | EnemyState::ShellSlide
            ) {
                // Compact glossy Koopa Shell!
                let dx = (lx - 7).abs();
                if ly < 2 || dx + (13 - ly).max(0) / 3 > 7 {
                    return None;
                }
                if ly == 2 || ly == 13 || dx >= 6 {
                    return Some(BLACK);
                }
                if ly >= 11 {
                    return Some(WHITE);
                }
                return Some(if ((lx + ly) & 3) == 0 {
                    shell_hi
                } else {
                    shell_col
                });
            }
            // Standing Koopa (14×18): head on left, shell on back, yellow boots!
            if ly < 7 && lx < 7 {
                if (lx == 2 || lx == 3) && (2..=3).contains(&ly) {
                    return Some(WHITE);
                }
                if lx == 2 && ly == 3 {
                    return Some(BLACK);
                }
                return Some(Color::rgb(0xFF, 0xD4, 0x48));
            }
            if (4..=13).contains(&lx) && (5..=14).contains(&ly) {
                if lx == 4 || lx == 13 || ly == 5 || ly == 14 {
                    return Some(BLACK);
                }
                return Some(if ly <= 7 { shell_hi } else { shell_col });
            }
            if ly >= 15
                && ((3 + step..=6 + step).contains(&lx) || (8 - step..=11 - step).contains(&lx))
            {
                return Some(Color::rgb(0xFF, 0x98, 0x20));
            }
            None
        }
        EnemySpawnKind::Piranha => {
            if ly < 9 {
                let dx = (lx - 7).abs();
                if dx > 6 {
                    return None;
                }
                if ly <= 2 && (lx == 5 || lx == 8) {
                    return Some(WHITE); // Teeth!
                }
                if (lx == 4 && ly == 5) || (lx == 10 && ly == 4) {
                    return Some(WHITE); // Polka spots!
                }
                return Some(Color::rgb(0xE8, 0x20, 0x28));
            }
            if (5..=8).contains(&lx) {
                Some(Color::rgb(0x28, 0xB8, 0x38))
            } else {
                None
            }
        }
        EnemySpawnKind::Spiny => {
            // Spiky crimson beetle!
            if ly < 4 {
                if lx == 3 || lx == 7 || lx == 11 {
                    return Some(WHITE);
                }
                return None;
            }
            if ly < 11 {
                let dx = (lx - 7).abs();
                if dx > 6 {
                    return None;
                }
                if lx == 3 && ly == 8 {
                    return Some(WHITE);
                }
                return Some(Color::rgb(0xDC, 0x20, 0x20));
            }
            if (2..=5).contains(&lx) || (8..=11).contains(&lx) {
                Some(Color::rgb(0xFF, 0xC8, 0x40))
            } else {
                None
            }
        }
        EnemySpawnKind::BossSpike => {
            // King Spike (24×24): golden crown, armored spiked shell, glowing red eyes!
            if ly < 5 {
                // Golden crown!
                if (4..=12).contains(&lx) && (ly >= 2 || lx == 4 || lx == 8 || lx == 12) {
                    return Some(GOLD_HI);
                }
                return None;
            }
            if (2..=12).contains(&lx) && (5..=14).contains(&ly) {
                if (lx == 4 || lx == 5) && (8..=9).contains(&ly) {
                    return Some(Color::rgb(0xFF, 0x28, 0x28)); // Glowing eyes!
                }
                return Some(Color::rgb(0x38, 0xA8, 0x38));
            }
            if (10..=22).contains(&lx) && (6..=20).contains(&ly) {
                if lx >= 20 && (ly == 8 || ly == 13 || ly == 18) {
                    return Some(WHITE); // Back spikes!
                }
                return Some(if lx == 10 || ly == 6 || ly == 20 {
                    BLACK
                } else {
                    Color::rgb(0x20, 0x78, 0x28)
                });
            }
            if ly >= 20 && ((4..=9).contains(&lx) || (13..=18).contains(&lx)) {
                return Some(Color::rgb(0xF8, 0xC4, 0x48));
            }
            None
        }
    }
}

fn render_player_row(
    player: Player,
    cam_x: i32,
    x_start: u32,
    world_y: i32,
    tick: u32,
    out: &mut [Color],
) {
    let is_super = player.height_px() >= 20;
    let visual_h = if is_super { 24 } else { 16 };
    // Extend 2px above the hitbox top so the rounded white-tipped badger ears stand proud,
    // while keeping the paws flush on the ground at `player.y_px() + player.height_px()`.
    let ly = world_y - (player.y_px() - 2);
    if !(0..visual_h).contains(&ly) {
        return;
    }
    // 20px visual sprite centered on 12px hitbox (4px tail margin on left, 4px snout margin on right).
    let sx0 = player.x_px() - cam_x - 4;
    let row_x0 = x_start as i32;
    let row_x1 = row_x0 + (out.len() as i32);
    let c0 = sx0.max(row_x0);
    let c1 = (sx0 + 20).min(row_x1);

    // Rainbow palette cycle when Star Power is active!
    let rainbow_palette = if player.star_ticks > 0 {
        Some(match (tick / 2) % 4 {
            0 => Color::rgb(0xFF, 0xE0, 0x30),
            1 => Color::rgb(0x40, 0xF0, 0x78),
            2 => Color::rgb(0x48, 0xC8, 0xFF),
            _ => Color::rgb(0xFF, 0x58, 0xC0),
        })
    } else {
        None
    };

    let (scarf_col, overalls_col) = match (rainbow_palette, player.power) {
        (Some(star), _) => (star, WHITE),
        // Fire Badger: blazing orange-gold hero scarf + crimson overalls (high contrast vs white badger fur!).
        (None, PowerState::Fire) => (Color::rgb(0xFF, 0x88, 0x18), Color::rgb(0xE8, 0x28, 0x28)),
        (None, _) => (Color::rgb(0xE8, 0x28, 0x28), Color::rgb(0x24, 0x58, 0xE0)),
    };

    let flip_x = if player.spinning {
        ((tick / 2) & 1) == 1
    } else {
        player.facing == Facing::Left
    };
    let stride = if !player.on_ground {
        2
    } else if player.vx_q8.abs() > 40 {
        ((player.anim_ticks / 4) % 2) as i32
    } else {
        0
    };

    for sx in c0..c1 {
        let raw_lx = sx - sx0;
        let lx = if flip_x { 19 - raw_lx } else { raw_lx };
        if let Some(c) = sample_badger_hero(lx, ly, is_super, scarf_col, overalls_col, stride) {
            out[(sx - row_x0) as usize] = c;
        }
    }
}

fn sample_badger_palette(ch: u8, scarf_col: Color, overalls_col: Color) -> Option<Color> {
    match ch {
        b'K' => Some(BLACK),
        b'D' => Some(Color::rgb(0x1E, 0x22, 0x2E)), // Charcoal badger eye-mask, ear base, paws
        b'G' => Some(Color::rgb(0x78, 0x82, 0x94)), // Silver-grey grizzled badger fur
        b'L' => Some(Color::rgb(0xB8, 0xC2, 0xD2)), // Light silver fur highlight
        b'W' => Some(WHITE),                        // White badger blaze, cheek, ear tips, tail tip
        b'E' => Some(Color::rgb(0xFF, 0xFF, 0xFF)), // Bright eye glint inside black mask
        b'N' => Some(Color::rgb(0x10, 0x12, 0x18)), // Glossy black button nose
        b'C' => Some(scarf_col),                    // Hero scarf & shirt sleeves
        b'H' => Some(scarf_col.lerp(WHITE, 1, 3)),  // Scarf highlight
        b'O' => Some(overalls_col),                 // Classic hero overalls
        b'S' => Some(overalls_col.lerp(BLACK, 1, 3)), // Overalls shading
        b'Y' => Some(GOLD_HI),                      // Gold overall buttons
        _ => None,
    }
}

fn sample_badger_hero(
    lx: i32,
    ly: i32,
    is_super: bool,
    scarf_col: Color,
    overalls_col: Color,
    stride: i32,
) -> Option<Color> {
    // 20×16 Small Super Badger sprites (facing Right):
    // white-tipped black ears, silver-grey nape, white forehead blaze, bold black eye-mask stripe,
    // tapered white snout with black nose, red hero scarf, blue overalls, fluffy grey-white tail.
    const SMALL_IDLE: [&[u8; 20]; 16] = [
        b"....KK...KK.........",
        b"...KWWK.KWWK........",
        b"...KDDKKKDDKK.......",
        b"..KGGDDWWWWWKK......",
        b".KGGWDDDDDDDWWKK....",
        b".KGGWWDDDDEDWWWWKK..",
        b"..KGWWWWDDDDWWWNKK..",
        b"...KGGWWWWWWWWWKK...",
        b"...KKCCCCCCCCCK.....",
        b"...KCCCOYOYOCCK.....",
        b"....KKCOOOOCKK......",
        b".KKK.KOOOOOOK.......",
        b"KWWGKKOOOOOOK.......",
        b".KKGGKOOOOOK........",
        b"...KKKDDKKDDK.......",
        b".....KKKK.KKKK......",
    ];
    const SMALL_RUN: [&[u8; 20]; 16] = [
        b"....KK...KK.........",
        b"...KWWK.KWWK........",
        b"...KDDKKKDDKK.......",
        b"..KGGDDWWWWWKK......",
        b".KGGWDDDDDDDWWKK....",
        b".KGGWWDDDDEDWWWWKK..",
        b"..KGWWWWDDDDWWWNKK..",
        b"...KGGWWWWWWWWWKK...",
        b"..KKCCCCCCCCCCK.....",
        b".KHHCCCOYOYOCDK.....",
        b".KKK.KCOOOOCKK......",
        b"KWWGKKOOOOOOK.......",
        b".KKGGKOOOOOOK.......",
        b"...KKKOOOKOOOK......",
        b"..KDDKK..KKDDDK.....",
        b"..KKKK....KKKKK.....",
    ];
    const SMALL_JUMP: [&[u8; 20]; 16] = [
        b"....KK...KK.........",
        b"...KWWK.KWWK........",
        b"...KDDKKKDDKK.......",
        b"..KGGDDWWWWWKK......",
        b".KGGWDDDDDDDWWKK....",
        b".KGGWWDDDDEDWWWWKK..",
        b"..KGWWWWDDDDWWWNKK..",
        b"...KGGWWWWWWWWWKK...",
        b"..KKCCCCCCCCCCKK....",
        b".KHHCCCOYOYOCCDK....",
        b"..KK.KCOOOOCKKK.....",
        b".KKK.KOOOOOOK.......",
        b"KWWGKKOOOOOOOK......",
        b".KKGGKOOOKKDDK......",
        b"...KKKDDK.KKKK......",
        b".....KKKK...........",
    ];

    // 20×24 Super / Fire Badger sprites (facing Right):
    const SUPER_IDLE: [&[u8; 20]; 24] = [
        b"....KKK...KKK.......",
        b"...KWWWK.KWWWK......",
        b"...KDDDK.KDDDK......",
        b"..KGGDDKKKDDKKK.....",
        b".KGLGDDDWWWWWKK.....",
        b".KGGWDDDDDDDDWWKK...",
        b".KGGWWDDDDDEDDWWWKK.",
        b".KGGWWWDDDDKDDWWWNK.",
        b"..KGGWWWDDDDDWWWNKK.",
        b"..KGGGWWWWWWWWWWKK..",
        b"...KKGGWWWWWWWWKK...",
        b"..KKCCCCCCCCCCKK....",
        b".KHHCCCOOOOCCCK.....",
        b"..KKKCCOYOYOCDK.....",
        b"....KCCOOOOOCDK.....",
        b"....KCCOOOOOCK......",
        b".KKKK.KOOOOOCK......",
        b"KWWGGKKOOOOOOK......",
        b"KWWGGGKOOOOOOK......",
        b".KKGGKKOOOOOOK......",
        b"...KK.KOOSSOOOK.....",
        b"......KOOOKOOOK.....",
        b".....KDDDK.KDDDK....",
        b".....KKKKK.KKKKK....",
    ];
    const SUPER_RUN: [&[u8; 20]; 24] = [
        b"....KKK...KKK.......",
        b"...KWWWK.KWWWK......",
        b"...KDDDK.KDDDK......",
        b"..KGGDDKKKDDKKK.....",
        b".KGLGDDDWWWWWKK.....",
        b".KGGWDDDDDDDDWWKK...",
        b".KGGWWDDDDDEDDWWWKK.",
        b".KGGWWWDDDDKDDWWWNK.",
        b"..KGGWWWDDDDDWWWNKK.",
        b"..KGGGWWWWWWWWWWKK..",
        b"...KKGGWWWWWWWWKK...",
        b".KKKCCCCCCCCCCKK....",
        b"KHHHCCCOOOOCCCDK....",
        b".KKKKCCOYOYOCCDK....",
        b"....KCCOOOOOCKK.....",
        b".KKKK.KOOOOOCK......",
        b"KWWGGKKOOOOOOK......",
        b"KWWGGGKOOOOOOK......",
        b".KKGGKKOOOOOOK......",
        b"...KK.KOOSSOOOK.....",
        b"....KKOOK..KOOK.....",
        b"....KKOOK..KOOK.....",
        b"...KDDDK....KDDDK...",
        b"...KKKKK....KKKKK...",
    ];
    const SUPER_JUMP: [&[u8; 20]; 24] = [
        b"....KKK...KKK.......",
        b"...KWWWK.KWWWK......",
        b"...KDDDK.KDDDK......",
        b"..KGGDDKKKDDKKK.....",
        b".KGLGDDDWWWWWKK.....",
        b".KGGWDDDDDDDDWWKK...",
        b".KGGWWDDDDDEDDWWWKK.",
        b".KGGWWWDDDDKDDWWWNK.",
        b"..KGGWWWDDDDDWWWNKK.",
        b"..KGGGWWWWWWWWWWKK..",
        b"...KKGGWWWWWWWWKK...",
        b".KKKCCCCCCCCCCKKK...",
        b"KHHHCCCOOOOCCCDDK...",
        b".KKKKCCOYOYOCCKK....",
        b"....KCCOOOOOCK......",
        b"....KCCOOOOOCK......",
        b".KKKK.KOOOOOCK......",
        b"KWWGGKKOOOOOOK......",
        b"KWWGGGKOOOOOOOK.....",
        b".KKGGKKOOSSOOOK.....",
        b"...KK.KOOK.KDDDK....",
        b".....KDDDK.KKKKK....",
        b".....KKKKK..........",
        b"....................",
    ];

    if !(0..20).contains(&lx) {
        return None;
    }
    let ch = if is_super {
        if !(0..24).contains(&ly) {
            return None;
        }
        let sprite = match stride {
            1 => &SUPER_RUN,
            2 => &SUPER_JUMP,
            _ => &SUPER_IDLE,
        };
        sprite[ly as usize][lx as usize]
    } else {
        if !(0..16).contains(&ly) {
            return None;
        }
        let sprite = match stride {
            1 => &SMALL_RUN,
            2 => &SMALL_JUMP,
            _ => &SMALL_IDLE,
        };
        sprite[ly as usize][lx as usize]
    };
    sample_badger_palette(ch, scarf_col, overalls_col)
}

fn render_fireball_row(
    fb: Fireball,
    cam_x: i32,
    x_start: u32,
    world_y: i32,
    tick: u32,
    out: &mut [Color],
) {
    let size = if fb.friendly { 6 } else { 8 };
    let ly = world_y - fb.y_px();
    if !(0..size).contains(&ly) {
        return;
    }
    let sx0 = fb.x_px() - cam_x;
    let row_x0 = x_start as i32;
    let row_x1 = row_x0 + (out.len() as i32);
    let c0 = sx0.max(row_x0);
    let c1 = (sx0 + size).min(row_x1);
    let r = size / 2;
    for sx in c0..c1 {
        let dx = (sx - sx0) - r;
        let dy = ly - r;
        let d2 = dx * dx + dy * dy;
        if d2 <= r * r {
            out[(sx - row_x0) as usize] = if d2 <= 2 {
                WHITE
            } else if ((tick + (sx as u32)) & 1) == 0 {
                GOLD_HI
            } else {
                Color::rgb(0xFF, 0x48, 0x10)
            };
        }
    }
}

fn render_particle_row(
    part: Particle,
    cam_x: i32,
    x_start: u32,
    world_y: i32,
    tick: u32,
    out: &mut [Color],
) {
    let ly = world_y - part.y_px();
    if !(0..8).contains(&ly) {
        return;
    }
    let sx0 = part.x_px() - cam_x;
    let row_x0 = x_start as i32;
    let row_x1 = row_x0 + (out.len() as i32);
    let c0 = sx0.max(row_x0);
    let c1 = (sx0 + 8).min(row_x1);
    let color = match part.kind {
        ParticleKind::CoinPop => {
            if (tick & 1) == 0 {
                GOLD_HI
            } else {
                GOLD_MID
            }
        }
        ParticleKind::BrickShard => Color::rgb(0xD8, 0x70, 0x30),
        ParticleKind::Puff => WHITE,
        ParticleKind::Sparkle => GOLD_HI,
    };
    for sx in c0..c1 {
        let lx = sx - sx0;
        let lit = match part.kind {
            ParticleKind::CoinPop => (2..=5).contains(&lx) && (1..=6).contains(&ly),
            ParticleKind::BrickShard => (1..=5).contains(&lx) && (1..=5).contains(&ly),
            ParticleKind::Puff | ParticleKind::Sparkle => (lx - 4).abs() + (ly - 4).abs() <= 3,
        };
        if lit {
            out[(sx - row_x0) as usize] = color;
        }
    }
}

// ---------------------------------------------------------------------------
// Text & Banner Helpers (Zero-Heap)
// ---------------------------------------------------------------------------

fn render_centered_banner_row(
    x_start: u32,
    y: u32,
    title: &str,
    subtitle: &str,
    out: &mut [Color],
) {
    if !(64..116).contains(&y) {
        return;
    }
    let title_x = (SURFACE_WIDTH.saturating_sub((title.len() as u32) * 6)) / 2;
    let sub_x = (SURFACE_WIDTH.saturating_sub((subtitle.len() as u32) * 6)) / 2;

    for (i, slot) in out.iter_mut().enumerate() {
        let x = x_start + (i as u32);
        if (44..276).contains(&x) {
            let border = x == 44 || x == 275 || y == 64 || y == 115;
            *slot = if border {
                GOLD_MID
            } else {
                Color::rgb(0x0C, 0x12, 0x24)
            };
            if let Some(c) = draw_shadow_text(x, y, title_x, 76, title, GOLD_HI) {
                *slot = c;
            } else if let Some(c) = draw_shadow_text(x, y, sub_x, 96, subtitle, WHITE) {
                *slot = c;
            }
        }
    }
}

fn sample_rainbow_title(
    text: &str,
    x: u32,
    y: u32,
    origin_x: u32,
    origin_y: u32,
    scale: u32,
) -> Option<Color> {
    const SNES_COLORS: [Color; 4] = [
        Color::rgb(0xFF, 0x42, 0x38), // Mario Red
        Color::rgb(0xFF, 0xDC, 0x28), // Coin Gold
        Color::rgb(0x48, 0xE0, 0x58), // Yoshi Green
        Color::rgb(0x48, 0xB8, 0xFF), // Sky Blue
    ];
    let char_w = 6 * scale;
    let h = 7 * scale;
    // Check drop shadow (+2, +2) and foreground.
    if y >= origin_y && y < origin_y + h && x >= origin_x {
        let rx = x - origin_x;
        let idx = (rx / char_w) as usize;
        if let Some(&b) = text.as_bytes().get(idx) {
            let col = (rx % char_w) / scale;
            let row = (y - origin_y) / scale;
            if col < 5
                && UppercaseAsciiGlyphs::new()
                    .glyph(b as char)
                    .is_some_and(|g| g.is_lit(col, row))
            {
                return Some(SNES_COLORS[idx % SNES_COLORS.len()]);
            }
        }
    }
    let sx = origin_x + 2;
    let sy = origin_y + 2;
    if y >= sy && y < sy + h && x >= sx {
        let rx = x - sx;
        let idx = (rx / char_w) as usize;
        if let Some(&b) = text.as_bytes().get(idx) {
            let col = (rx % char_w) / scale;
            let row = (y - sy) / scale;
            if col < 5
                && UppercaseAsciiGlyphs::new()
                    .glyph(b as char)
                    .is_some_and(|g| g.is_lit(col, row))
            {
                return Some(BLACK);
            }
        }
    }
    None
}

fn draw_shadow_text(
    x: u32,
    y: u32,
    origin_x: u32,
    origin_y: u32,
    text: &str,
    color: Color,
) -> Option<Color> {
    if draw_text_pixel(x, y, origin_x, origin_y, text) {
        return Some(color);
    }
    if draw_text_pixel(x, y, origin_x + 1, origin_y + 1, text) {
        return Some(BLACK);
    }
    None
}

fn draw_text_pixel(x: u32, y: u32, origin_x: u32, origin_y: u32, text: &str) -> bool {
    if y < origin_y || y >= origin_y + 7 || x < origin_x {
        return false;
    }
    let rx = x - origin_x;
    let idx = (rx / 6) as usize;
    let col = rx % 6;
    if col >= 5 {
        return false;
    }
    let Some(&byte) = text.as_bytes().get(idx) else {
        return false;
    };
    let row = y - origin_y;
    UppercaseAsciiGlyphs::new()
        .glyph(byte as char)
        .is_some_and(|g| g.is_lit(col, row))
}

fn write_str(buf: &mut [u8], offset: usize, text: &str) {
    for (i, &b) in text.as_bytes().iter().enumerate() {
        if offset + i < buf.len() {
            buf[offset + i] = b;
        }
    }
}

fn write_u32_padded(buf: &mut [u8], offset: usize, mut val: u32, digits: usize) {
    for i in 0..digits {
        let pos = offset + digits - 1 - i;
        if pos < buf.len() {
            buf[pos] = b'0' + (val % 10) as u8;
        }
        val /= 10;
    }
}

fn write_u32(buf: &mut [u8], offset: usize, val: u32) {
    let mut tmp = [b'0'; 10];
    let mut n = val;
    let mut len = 0usize;
    loop {
        tmp[len] = b'0' + (n % 10) as u8;
        len += 1;
        n /= 10;
        if n == 0 || len >= tmp.len() {
            break;
        }
    }
    for i in 0..len {
        if offset + i < buf.len() {
            buf[offset + i] = tmp[len - 1 - i];
        }
    }
}
