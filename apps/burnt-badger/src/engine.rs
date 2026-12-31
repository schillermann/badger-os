//! Core 1–4 player co-op kitchen simulation, character selection, and overworld level map
//! (`BurntBadgerSession`) implementing [`ArcadeGame`] and [`AudioSource`]
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{AppInput, ArcadeGame, GamepadState, TickEffect, MAX_GAMEPADS};

use crate::levels::{level_def, LevelDef, TileKind, GRID_H, GRID_TILES, GRID_W, TILE_PX};
use crate::model::{
    CampaignProgress, CarryItem, ChefCharacter, Facing, GamePhase, OrderTicket, LEVEL_COUNT,
    MAX_ORDERS, MAX_PLAYERS,
};
use crate::sound::{BurntBadgerSynth, KitchenSfx, SoundToggle};

/// Fixed simulation step duration in milliseconds (`20 Hz`).
pub const STEP_INTERVAL_MS: u64 = 50;

/// Fixed-point shift (`1 px = 16` subpixels; `1 tile = 256` subpixels).
pub const FP_SHIFT: i32 = 4;
/// One pixel in fixed-point units.
pub const FP_ONE: i32 = 1 << FP_SHIFT;

/// Normal chef walk speed (`1.5 px/tick`).
const CHEF_SPEED_FP: i16 = 24;
/// Dash burst speed (`4.0 px/tick`).
const CHEF_DASH_SPEED_FP: i16 = 64;
/// Chef collision half-width in fixed-point units (`5 px`).
const CHEF_RADIUS_FP: i32 = 5 * FP_ONE;

/// Tile progress value when chopping/cooking/washing finishes.
pub const PROGRESS_DONE: u8 = 100;
/// Tile progress value where stove overcook warning starts flashing.
pub const PROGRESS_WARN: u8 = 145;
/// Tile progress value where food burns and catches fire.
pub const PROGRESS_FIRE: u8 = 200;
/// Active fire intensity when ignited.
pub const FIRE_FULL: u8 = 250;

// Gamepad button bitmasks (1-indexed HID buttons `1..=16`).
const BTN_1: u16 = 1 << 0; // Curse (Kitchen) / Confirm (Menus)
const BTN_2: u16 = 1 << 1; // Dash (Kitchen) / Back (Menus)
const BTN_3: u16 = 1 << 2; // Pick up / Drop (Kitchen) / Confirm (Menus)
const BTN_4: u16 = 1 << 3; // Chop / Wash / Extinguish / Throw
const BTN_START: u16 = 1 << 9; // Pause / Start

/// Per-player slot inside Character Select.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerSlot {
    pub joined: bool,
    pub ready: bool,
    pub character: ChefCharacter,
}

impl PlayerSlot {
    const fn new(joined: bool, character: ChefCharacter) -> Self {
        Self {
            joined,
            ready: false,
            character,
        }
    }
}

/// Live chef entity inside a kitchen shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chef {
    pub active: bool,
    pub character: ChefCharacter,
    /// Fixed-point position inside the kitchen grid (`0..GRID_W*16`, `0..GRID_H*16`).
    pub x_fp: i16,
    pub y_fp: i16,
    pub facing: Facing,
    pub held: CarryItem,
    pub dash_ticks: u8,
    pub dash_cooldown: u8,
    pub anim_step: u8,
    pub spraying: bool,
    pub work_ticks: u8,
    pub curse_ticks: u8,
}

impl Chef {
    const fn inactive(character: ChefCharacter) -> Self {
        Self {
            active: false,
            character,
            x_fp: 0,
            y_fp: 0,
            facing: Facing::Down,
            held: CarryItem::None,
            dash_ticks: 0,
            dash_cooldown: 0,
            anim_step: 0,
            spraying: false,
            work_ticks: 0,
            curse_ticks: 0,
        }
    }

    /// Chef center X in kitchen-local pixels (`0..320`).
    #[must_use]
    pub const fn px_x(self) -> i32 {
        (self.x_fp as i32) >> FP_SHIFT
    }

    /// Chef center Y in kitchen-local pixels (`0..160`).
    #[must_use]
    pub const fn px_y(self) -> i32 {
        (self.y_fp as i32) >> FP_SHIFT
    }

    /// Tile coordinates `(tx, ty)` directly in front of this chef for station interaction.
    #[must_use]
    pub const fn interact_tile(self) -> (i32, i32) {
        let (dx, dy) = self.facing.delta();
        let target_x = self.px_x() + dx * 12;
        let target_y = self.px_y() + dy * 12;
        (target_x / TILE_PX as i32, target_y / TILE_PX as i32)
    }
}

/// Interactive hardware-blind **Burnt Badger** session (`#![no_std]`, zero-heap).
#[derive(Clone, Copy, Debug)]
pub struct BurntBadgerSession {
    language: LanguageTag,
    phase: GamePhase,
    /// Player lobby slots (`P1..P4`).
    slots: [PlayerSlot; MAX_PLAYERS],
    /// Persistent campaign stars and best scores across all 8 kitchens.
    progress: CampaignProgress,
    progress_dirty: bool,
    /// Selected level index (`0..LEVEL_COUNT`) on the overworld map.
    selected_level: usize,
    /// Smoothly interpolated foodtruck coordinates on the overworld map.
    truck_x: i16,
    truck_y: i16,
    /// Active kitchen chefs (`P1..P4`).
    chefs: [Chef; MAX_PLAYERS],
    /// Loose items resting on kitchen tiles (`GRID_W * GRID_H = 200`).
    tile_items: [CarryItem; GRID_TILES],
    /// Station progress (`0..=100` chop/cook/wash, `101..=199` overcook, `200..=255` fire).
    tile_progress: [u8; GRID_TILES],
    /// Active customer order tickets.
    orders: [Option<OrderTicket>; MAX_ORDERS],
    /// Ticks remaining until next customer order spawns.
    order_spawn_cd: u16,
    /// Remaining shift ticks (`shift_seconds * 20`).
    shift_ticks_left: u16,
    /// Current shift score, combo streak, served/failed counters.
    score: u16,
    combo: u8,
    orders_served: u8,
    orders_failed: u8,
    last_earned_stars: u8,
    summary_retry_selected: bool,
    /// Visual feedback banner countdown & last award.
    feedback_ticks: u8,
    feedback_positive: bool,
    /// Dirty plates queued to return to plate stacks (on `dirty_plates` levels).
    pending_dirty_plates: u8,
    /// Monotonic simulation tick counter & RNG seed.
    tick_count: u32,
    rng_state: u32,
    /// Connected USB gamepad bitmask (`bits 0..4`).
    connected_pads: u8,
    /// Current and previous gamepad snapshots for edge-triggered actions.
    pads: [GamepadState; MAX_GAMEPADS],
    prev_pads: [GamepadState; MAX_GAMEPADS],
    /// Keyboard direction/action latches for P1.
    kb_dirs: u8,
    /// Monotonic clock anchor for [`ArcadeGame::tick_effect`].
    last_tick_ms: Option<u64>,
    accum_ms: u64,
    /// Procedural 3-voice chiptune synthesizer.
    synth: BurntBadgerSynth,
}

impl Default for BurntBadgerSession {
    fn default() -> Self {
        Self::new()
    }
}

impl BurntBadgerSession {
    /// Creates a new English **Burnt Badger** session starting on Character Select.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_language(LanguageTag::EN)
    }

    /// Creates a new **Burnt Badger** session with explicit UI language.
    #[must_use]
    pub const fn with_language(language: LanguageTag) -> Self {
        let start_node = level_def(0);
        Self {
            language,
            phase: GamePhase::CharacterSelect,
            slots: [
                PlayerSlot::new(true, ChefCharacter::Bruno),
                PlayerSlot::new(false, ChefCharacter::Marta),
                PlayerSlot::new(false, ChefCharacter::Otto),
                PlayerSlot::new(false, ChefCharacter::Luna),
            ],
            progress: CampaignProgress::new(),
            progress_dirty: false,
            selected_level: 0,
            truck_x: start_node.map_x as i16,
            truck_y: start_node.map_y as i16,
            chefs: [
                Chef::inactive(ChefCharacter::Bruno),
                Chef::inactive(ChefCharacter::Marta),
                Chef::inactive(ChefCharacter::Otto),
                Chef::inactive(ChefCharacter::Luna),
            ],
            tile_items: [CarryItem::None; GRID_TILES],
            tile_progress: [0; GRID_TILES],
            orders: [None; MAX_ORDERS],
            order_spawn_cd: 0,
            shift_ticks_left: 0,
            score: 0,
            combo: 0,
            orders_served: 0,
            orders_failed: 0,
            last_earned_stars: 0,
            summary_retry_selected: false,
            feedback_ticks: 0,
            feedback_positive: true,
            pending_dirty_plates: 0,
            tick_count: 0,
            rng_state: 0xBAAD_F00D,
            connected_pads: 0,
            pads: [
                GamepadState::new(0, 0, 0),
                GamepadState::new(1, 0, 0),
                GamepadState::new(2, 0, 0),
                GamepadState::new(3, 0, 0),
            ],
            prev_pads: [
                GamepadState::new(0, 0, 0),
                GamepadState::new(1, 0, 0),
                GamepadState::new(2, 0, 0),
                GamepadState::new(3, 0, 0),
            ],
            kb_dirs: 0,
            last_tick_ms: None,
            accum_ms: 0,
            synth: BurntBadgerSynth::new(),
        }
    }

    /// Creates a session pre-loaded with persisted [`CampaignProgress`].
    #[must_use]
    pub fn with_progress(language: LanguageTag, progress: CampaignProgress) -> Self {
        let mut s = Self::with_language(language);
        s.progress = progress;
        s
    }

    /// Creates a deterministic preview session positioned directly in a specific phase/level
    /// (used for launcher screenshots and unit tests).
    #[must_use]
    pub fn preview_in_kitchen(
        language: LanguageTag,
        level_index: usize,
        player_count: usize,
    ) -> Self {
        let mut s = Self::with_language(language);
        let count = player_count.clamp(1, MAX_PLAYERS);
        for slot in s.slots.iter_mut().take(count) {
            slot.joined = true;
            slot.ready = true;
        }
        s.selected_level = level_index.min(LEVEL_COUNT - 1);
        let def = level_def(s.selected_level);
        s.truck_x = def.map_x as i16;
        s.truck_y = def.map_y as i16;
        s.start_kitchen(s.selected_level);
        s
    }

    /// Creates a deterministic preview session positioned on the overworld level map.
    #[must_use]
    pub fn preview_world_map(
        language: LanguageTag,
        progress: CampaignProgress,
        selected_level: usize,
    ) -> Self {
        let mut s = Self::with_progress(language, progress);
        s.slots[0].ready = true;
        s.slots[1].joined = true;
        s.slots[1].ready = true;
        s.phase = GamePhase::WorldMap;
        s.selected_level = selected_level.min(LEVEL_COUNT - 1);
        let def = level_def(s.selected_level);
        s.truck_x = def.map_x as i16;
        s.truck_y = def.map_y as i16;
        s
    }

    /// Current UI language.
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }

    /// Current screen phase.
    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.phase
    }

    /// Player character-select slots (`P1..P4`).
    #[must_use]
    pub const fn slots(&self) -> &[PlayerSlot; MAX_PLAYERS] {
        &self.slots
    }

    /// Number of currently joined players (`1..=4`).
    #[must_use]
    pub const fn player_count(&self) -> usize {
        let mut count = 0;
        let mut i = 0;
        while i < MAX_PLAYERS {
            if self.slots[i].joined {
                count += 1;
            }
            i += 1;
        }
        if count == 0 {
            1
        } else {
            count
        }
    }

    /// Persistent campaign progression.
    #[must_use]
    pub const fn progress(&self) -> CampaignProgress {
        self.progress
    }

    /// Returns `Some(progress)` once after a shift updates stars/best score so the host can save
    /// it to `badger-store`.
    pub fn take_dirty_progress(&mut self) -> Option<CampaignProgress> {
        if self.progress_dirty {
            self.progress_dirty = false;
            Some(self.progress)
        } else {
            None
        }
    }

    /// Replaces the in-memory campaign progress (e.g. loaded from `badger-store` on launch).
    pub fn set_progress(&mut self, progress: CampaignProgress) {
        self.progress = progress;
        self.progress_dirty = false;
    }

    /// Currently highlighted level index on the overworld map (`0..LEVEL_COUNT`).
    #[must_use]
    pub const fn selected_level(&self) -> usize {
        self.selected_level
    }

    /// Whether `level_index` is unlocked given current total campaign stars.
    #[must_use]
    pub const fn is_level_unlocked(&self, level_index: usize) -> bool {
        if level_index >= LEVEL_COUNT {
            return false;
        }
        self.progress.total_stars() >= level_def(level_index).stars_required
    }

    /// Current foodtruck position `(x, y)` on the overworld map.
    #[must_use]
    pub const fn truck_pos(&self) -> (i32, i32) {
        (self.truck_x as i32, self.truck_y as i32)
    }

    /// Active level definition.
    #[must_use]
    pub const fn current_level(&self) -> &'static LevelDef {
        level_def(self.selected_level)
    }

    /// Live chef array (`P1..P4`).
    #[must_use]
    pub const fn chefs(&self) -> &[Chef; MAX_PLAYERS] {
        &self.chefs
    }

    /// Item currently resting on tile `(tx, ty)`.
    #[must_use]
    pub const fn tile_item(&self, tx: usize, ty: usize) -> CarryItem {
        if tx < GRID_W && ty < GRID_H {
            self.tile_items[ty * GRID_W + tx]
        } else {
            CarryItem::None
        }
    }

    /// Progress value (`0..=255`) on tile `(tx, ty)`.
    #[must_use]
    pub const fn tile_progress(&self, tx: usize, ty: usize) -> u8 {
        if tx < GRID_W && ty < GRID_H {
            self.tile_progress[ty * GRID_W + tx]
        } else {
            0
        }
    }

    /// Active customer order tickets.
    #[must_use]
    pub const fn orders(&self) -> &[Option<OrderTicket>; MAX_ORDERS] {
        &self.orders
    }

    /// Remaining shift time in whole seconds.
    #[must_use]
    pub const fn shift_seconds_left(&self) -> u16 {
        self.shift_ticks_left.div_ceil(20)
    }

    /// Current shift score.
    #[must_use]
    pub const fn score(&self) -> u16 {
        self.score
    }

    /// Current consecutive-order combo count.
    #[must_use]
    pub const fn combo(&self) -> u8 {
        self.combo
    }

    /// Total orders delivered in the current shift.
    #[must_use]
    pub const fn orders_served(&self) -> u8 {
        self.orders_served
    }

    /// Total orders expired/botched in the current shift.
    #[must_use]
    pub const fn orders_failed(&self) -> u8 {
        self.orders_failed
    }

    /// Stars earned (`0..=3`) in the most recently finished shift.
    #[must_use]
    pub const fn last_earned_stars(&self) -> u8 {
        self.last_earned_stars
    }

    /// Whether `RETRY` (instead of `WORLD MAP`) is highlighted on Round Summary.
    #[must_use]
    pub const fn summary_retry_selected(&self) -> bool {
        self.summary_retry_selected
    }

    /// Monotonic simulation tick count (used for animations).
    #[must_use]
    pub const fn tick_count(&self) -> u32 {
        self.tick_count
    }

    /// Recent score feedback flash `(ticks_left, is_positive)`.
    #[must_use]
    pub const fn feedback_flash(&self) -> (u8, bool) {
        (self.feedback_ticks, self.feedback_positive)
    }

    /// Local sound mute toggle.
    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.synth.sound_toggle()
    }

    /// Advances the simulation by one deterministic `50 ms` tick.
    pub fn step_tick(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(1);
        if self.feedback_ticks > 0 {
            self.feedback_ticks -= 1;
        }

        match self.phase {
            GamePhase::CharacterSelect => {
                self.synth.set_bgm(false, false);
            }
            GamePhase::WorldMap => {
                self.synth.set_bgm(false, false);
                self.step_world_map();
            }
            GamePhase::Kitchen => {
                let rush = self.shift_ticks_left <= 500; // final 25s
                self.synth.set_bgm(true, rush);
                self.step_kitchen();
            }
            GamePhase::Paused | GamePhase::RoundSummary => {
                self.synth.set_bgm(false, false);
            }
        }
    }

    fn step_world_map(&mut self) {
        let target = level_def(self.selected_level);
        let dx = target.map_x - self.truck_x as i32;
        let dy = target.map_y - self.truck_y as i32;
        let step_x = dx.clamp(-4, 4);
        let step_y = dy.clamp(-4, 4);
        self.truck_x = (self.truck_x as i32 + step_x) as i16;
        self.truck_y = (self.truck_y as i32 + step_y) as i16;
    }

    /// Initializes and enters kitchen `level_index`.
    pub fn start_kitchen(&mut self, level_index: usize) {
        let idx = level_index.min(LEVEL_COUNT - 1);
        self.selected_level = idx;
        let def = level_def(idx);

        self.phase = GamePhase::Kitchen;
        self.tile_items = [CarryItem::None; GRID_TILES];
        self.tile_progress = [0; GRID_TILES];
        self.orders = [None; MAX_ORDERS];
        self.order_spawn_cd = 10;
        self.shift_ticks_left = def.shift_seconds.saturating_mul(20);
        self.score = 0;
        self.combo = 0;
        self.orders_served = 0;
        self.orders_failed = 0;
        self.last_earned_stars = 0;
        self.summary_retry_selected = false;
        self.pending_dirty_plates = 0;
        self.kb_dirs = 0;

        // Place fire extinguishers on all ExtinguisherStand tiles.
        for i in 0..GRID_TILES {
            if def.grid[i] == TileKind::ExtinguisherStand {
                self.tile_items[i] = CarryItem::Extinguisher;
            }
        }

        // Spawn joined chefs at level spawn tiles.
        for i in 0..MAX_PLAYERS {
            let slot = self.slots[i];
            let (sx, sy) = def.spawns[i];
            self.chefs[i] = Chef {
                active: slot.joined,
                character: slot.character,
                x_fp: ((sx as i32 * TILE_PX as i32 + 8) << FP_SHIFT) as i16,
                y_fp: ((sy as i32 * TILE_PX as i32 + 8) << FP_SHIFT) as i16,
                facing: Facing::Down,
                held: CarryItem::None,
                dash_ticks: 0,
                dash_cooldown: 0,
                anim_step: 0,
                spraying: false,
                work_ticks: 0,
                curse_ticks: 0,
            };
        }

        // Spawn two immediate opening orders so chefs can start cooking right away.
        self.spawn_order();
        self.spawn_order();
        self.order_spawn_cd = 140;
    }

    fn step_kitchen(&mut self) {
        // 1. Shift countdown.
        if self.shift_ticks_left > 0 {
            self.shift_ticks_left -= 1;
        }
        if self.shift_ticks_left == 0 {
            self.finish_shift();
            return;
        }

        // 2. Move chefs using live gamepad + keyboard state, and handle held work button.
        let level = level_def(self.selected_level);
        for i in 0..MAX_PLAYERS {
            if !self.chefs[i].active {
                continue;
            }
            let pad = self.pads[i];
            let dirs = if i == 0 {
                pad.dirs() | self.kb_dirs
            } else {
                pad.dirs()
            };
            self.move_chef(i, dirs, level);

            // Continuous hold on B4 works cutting board / sink / extinguisher.
            if (pad.buttons() & BTN_4) != 0 {
                self.perform_work(i, false);
            } else {
                self.chefs[i].spraying = false;
            }
        }
        // Decay one-shot keyboard movement latch after applying it for one tick.
        self.kb_dirs = 0;

        // 3. Stoves: cooking -> overcook warning -> fire!
        self.step_stoves(level);

        // 4. Conveyor belts shift loose items every 12 ticks.
        if self.tick_count % 12 == 0 {
            self.step_conveyors(level);
        }

        // 5. Return dirty plates to an empty counter or sink-adjacent tile if queued.
        if self.pending_dirty_plates > 0 && self.tick_count % 20 == 0 {
            self.try_spawn_dirty_plate(level);
        }

        // 6. Order ticket timers & new order spawning.
        self.step_orders();
    }

    fn move_chef(&mut self, idx: usize, dirs: u8, level: &LevelDef) {
        let mut chef = self.chefs[idx];
        if chef.dash_cooldown > 0 {
            chef.dash_cooldown -= 1;
        }
        if chef.work_ticks > 0 {
            chef.work_ticks -= 1;
        }
        if chef.curse_ticks > 0 {
            chef.curse_ticks -= 1;
        }
        let speed = if chef.dash_ticks > 0 {
            chef.dash_ticks -= 1;
            CHEF_DASH_SPEED_FP
        } else {
            CHEF_SPEED_FP
        };

        let mut vx = 0i16;
        let mut vy = 0i16;
        if (dirs & GamepadState::DIR_LEFT) != 0 {
            vx -= speed;
            chef.facing = Facing::Left;
        } else if (dirs & GamepadState::DIR_RIGHT) != 0 {
            vx += speed;
            chef.facing = Facing::Right;
        }
        if (dirs & GamepadState::DIR_UP) != 0 {
            vy -= speed;
            chef.facing = Facing::Up;
        } else if (dirs & GamepadState::DIR_DOWN) != 0 {
            vy += speed;
            chef.facing = Facing::Down;
        }

        // If dashing without directional input, dash along current facing.
        if chef.dash_ticks > 0 && vx == 0 && vy == 0 {
            let (dx, dy) = chef.facing.delta();
            vx = dx as i16 * speed;
            vy = dy as i16 * speed;
        }

        if vx != 0 || vy != 0 {
            chef.anim_step = chef.anim_step.wrapping_add(1);
            // Axis-separated collision for smooth corner sliding.
            let next_x = chef.x_fp.saturating_add(vx);
            if Self::can_stand_at(next_x as i32, chef.y_fp as i32, level) {
                chef.x_fp = next_x;
            }
            let next_y = chef.y_fp.saturating_add(vy);
            if Self::can_stand_at(chef.x_fp as i32, next_y as i32, level) {
                chef.y_fp = next_y;
            }
        }
        self.chefs[idx] = chef;
    }

    fn can_stand_at(x_fp: i32, y_fp: i32, level: &LevelDef) -> bool {
        let min_x = (x_fp - CHEF_RADIUS_FP) >> FP_SHIFT;
        let max_x = (x_fp + CHEF_RADIUS_FP) >> FP_SHIFT;
        let min_y = (y_fp - CHEF_RADIUS_FP) >> FP_SHIFT;
        let max_y = (y_fp + CHEF_RADIUS_FP) >> FP_SHIFT;
        if min_x < 0 || min_y < 0 {
            return false;
        }
        let corners = [
            (min_x / TILE_PX as i32, min_y / TILE_PX as i32),
            (max_x / TILE_PX as i32, min_y / TILE_PX as i32),
            (min_x / TILE_PX as i32, max_y / TILE_PX as i32),
            (max_x / TILE_PX as i32, max_y / TILE_PX as i32),
        ];
        for (tx, ty) in corners {
            if !level.tile_at(tx, ty).is_walkable() {
                return false;
            }
        }
        true
    }

    fn step_stoves(&mut self, level: &LevelDef) {
        for i in 0..GRID_TILES {
            if level.grid[i] != TileKind::Stove {
                continue;
            }
            let item = self.tile_items[i];
            let prog = self.tile_progress[i];

            if prog >= PROGRESS_FIRE {
                // Active kitchen fire! Periodic warning alarm.
                if self.tick_count % 30 == 0 {
                    self.synth.play_sfx(KitchenSfx::FireAlarm);
                }
                continue;
            }

            if item.is_cookable() {
                let next = prog.saturating_add(2);
                if next >= PROGRESS_DONE {
                    if let Some(cooked) = item.cooked_result() {
                        self.tile_items[i] = cooked;
                        self.tile_progress[i] = PROGRESS_DONE;
                        self.synth.play_sfx(KitchenSfx::CookDone);
                    }
                } else {
                    self.tile_progress[i] = next;
                }
            } else if item.is_burnable_on_stove() {
                let next = prog.saturating_add(level.burn_rate.max(1));
                if next >= PROGRESS_FIRE {
                    self.tile_items[i] = CarryItem::BurntMess;
                    self.tile_progress[i] = FIRE_FULL;
                    self.synth.play_sfx(KitchenSfx::FireAlarm);
                } else {
                    self.tile_progress[i] = next;
                    if next >= PROGRESS_WARN && self.tick_count % 14 == 0 {
                        self.synth.play_sfx(KitchenSfx::FireAlarm);
                    }
                }
            }
        }
    }

    fn step_conveyors(&mut self, level: &LevelDef) {
        let mut moved = [false; GRID_TILES];
        for y in 0..GRID_H {
            for x in 0..GRID_W {
                let idx = y * GRID_W + x;
                if moved[idx] || self.tile_items[idx] == CarryItem::None {
                    continue;
                }
                let TileKind::Conveyor(dir) = level.grid[idx] else {
                    continue;
                };
                let (dx, dy) = dir.delta();
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx < 0 || ny < 0 || nx >= GRID_W as i32 || ny >= GRID_H as i32 {
                    continue;
                }
                let nidx = ny as usize * GRID_W + nx as usize;
                if level.grid[nidx].holds_items() && self.tile_items[nidx] == CarryItem::None {
                    self.tile_items[nidx] = self.tile_items[idx];
                    self.tile_progress[nidx] = self.tile_progress[idx];
                    self.tile_items[idx] = CarryItem::None;
                    self.tile_progress[idx] = 0;
                    moved[nidx] = true;
                }
            }
        }
    }

    fn try_spawn_dirty_plate(&mut self, level: &LevelDef) {
        // Place returning dirty plate on the first empty Counter next to ServingWindow or PlateStack.
        for i in 0..GRID_TILES {
            if level.grid[i] == TileKind::Counter && self.tile_items[i] == CarryItem::None {
                self.tile_items[i] = CarryItem::DirtyPlate;
                self.tile_progress[i] = 0;
                self.pending_dirty_plates = self.pending_dirty_plates.saturating_sub(1);
                return;
            }
        }
    }

    fn step_orders(&mut self) {
        let mut active_count = 0usize;
        for slot in &mut self.orders {
            if let Some(ticket) = slot {
                if ticket.remaining_ticks > 0 {
                    ticket.remaining_ticks -= 1;
                    active_count += 1;
                } else {
                    // Order expired!
                    *slot = None;
                    self.orders_failed = self.orders_failed.saturating_add(1);
                    self.combo = 0;
                    self.score = self.score.saturating_sub(15);
                    self.feedback_ticks = 20;
                    self.feedback_positive = false;
                    self.synth.play_sfx(KitchenSfx::OrderFail);
                }
            }
        }

        if self.order_spawn_cd > 0 {
            self.order_spawn_cd -= 1;
        }
        if active_count == 0 || (active_count < MAX_ORDERS && self.order_spawn_cd == 0) {
            self.spawn_order();
            // Slightly faster order cadence with more players.
            let base_cd = match self.player_count() {
                1 => 220,
                2 => 170,
                3 => 140,
                _ => 120,
            };
            self.order_spawn_cd = base_cd;
        }
    }

    fn spawn_order(&mut self) {
        let menu = level_def(self.selected_level).menu;
        if menu.is_empty() {
            return;
        }
        for i in 0..MAX_ORDERS {
            if self.orders[i].is_none() {
                let dish = menu[(self.next_rng() as usize) % menu.len()];
                self.orders[i] = Some(OrderTicket::new(dish));
                return;
            }
        }
    }

    fn finish_shift(&mut self) {
        let def = level_def(self.selected_level);
        let stars = def.stars_for_score(self.score, self.player_count());
        self.last_earned_stars = stars;
        if self
            .progress
            .record_result(self.selected_level, stars, self.score)
        {
            self.progress_dirty = true;
        }
        self.phase = GamePhase::RoundSummary;
        self.summary_retry_selected = stars == 0;
        self.synth.set_bgm(false, false);
        self.synth.play_sfx(if stars > 0 {
            KitchenSfx::StarFanfare
        } else {
            KitchenSfx::OrderFail
        });
    }

    /// Primary interact action (Pick up / Place / Combine / Serve) for chef `idx`.
    pub fn perform_interact(&mut self, idx: usize) {
        if idx >= MAX_PLAYERS || !self.chefs[idx].active {
            return;
        }
        let (tx, ty) = self.chefs[idx].interact_tile();
        if tx < 0 || ty < 0 || tx >= GRID_W as i32 || ty >= GRID_H as i32 {
            return;
        }
        let tidx = ty as usize * GRID_W + tx as usize;
        let level = level_def(self.selected_level);
        let kind = level.grid[tidx];
        let held = self.chefs[idx].held;

        match kind {
            TileKind::Crate(ing) => {
                if held == CarryItem::None {
                    self.chefs[idx].held = CarryItem::Raw(ing);
                    self.synth.play_sfx(KitchenSfx::Pickup);
                } else if let Some(combined) = held.try_combine(CarryItem::Raw(ing)) {
                    self.chefs[idx].held = combined;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                }
            }
            TileKind::PlateStack => {
                let on_tile = self.tile_items[tidx];
                if held == CarryItem::None {
                    if on_tile != CarryItem::None {
                        self.chefs[idx].held = on_tile;
                        self.tile_items[tidx] = CarryItem::None;
                    } else {
                        self.chefs[idx].held = CarryItem::Plate(0);
                    }
                    self.synth.play_sfx(KitchenSfx::Pickup);
                } else if on_tile != CarryItem::None {
                    if let Some(combined) = on_tile.try_combine(held) {
                        self.tile_items[tidx] = combined;
                        self.chefs[idx].held = CarryItem::None;
                        self.synth.play_sfx(KitchenSfx::Pickup);
                    }
                } else if held == CarryItem::Plate(0) {
                    self.chefs[idx].held = CarryItem::None;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                } else if matches!(held, CarryItem::Plate(_)) {
                    self.tile_items[tidx] = held;
                    self.chefs[idx].held = CarryItem::None;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                } else if let Some(combined) = CarryItem::Plate(0).try_combine(held) {
                    self.tile_items[tidx] = combined;
                    self.chefs[idx].held = CarryItem::None;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                }
            }
            TileKind::ServingWindow => {
                if let CarryItem::Plate(mask) = held {
                    if mask != 0 {
                        self.serve_dish(idx, mask, level.dirty_plates);
                    }
                }
            }
            TileKind::TrashCan => match held {
                CarryItem::None | CarryItem::Extinguisher => {}
                CarryItem::Plate(mask) if mask != 0 => {
                    self.chefs[idx].held = CarryItem::Plate(0);
                    self.synth.play_sfx(KitchenSfx::Pickup);
                }
                CarryItem::Plate(0) | CarryItem::DirtyPlate => {}
                _ => {
                    self.chefs[idx].held = CarryItem::None;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                }
            },
            TileKind::Sink => {
                let on_sink = self.tile_items[tidx];
                if on_sink == CarryItem::None && held == CarryItem::DirtyPlate {
                    self.tile_items[tidx] = CarryItem::DirtyPlate;
                    self.tile_progress[tidx] = 0;
                    self.chefs[idx].held = CarryItem::None;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                } else if on_sink == CarryItem::Plate(0) && held == CarryItem::None {
                    self.chefs[idx].held = CarryItem::Plate(0);
                    self.tile_items[tidx] = CarryItem::None;
                    self.tile_progress[tidx] = 0;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                }
            }
            TileKind::ExtinguisherStand => {
                let on_tile = self.tile_items[tidx];
                if held == CarryItem::None && on_tile == CarryItem::Extinguisher {
                    self.chefs[idx].held = CarryItem::Extinguisher;
                    self.tile_items[tidx] = CarryItem::None;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                } else if held == CarryItem::Extinguisher && on_tile == CarryItem::None {
                    self.tile_items[tidx] = CarryItem::Extinguisher;
                    self.chefs[idx].held = CarryItem::None;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                }
            }
            TileKind::Counter
            | TileKind::CuttingBoard
            | TileKind::Stove
            | TileKind::Conveyor(_) => {
                // Burning tile cannot be picked up or placed onto until extinguished.
                if self.tile_progress[tidx] >= PROGRESS_FIRE {
                    return;
                }
                let on_tile = self.tile_items[tidx];
                if held == CarryItem::None && on_tile != CarryItem::None {
                    self.chefs[idx].held = on_tile;
                    self.tile_items[tidx] = CarryItem::None;
                    self.tile_progress[tidx] = 0;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                } else if held != CarryItem::None && on_tile == CarryItem::None {
                    if kind == TileKind::Stove
                        && !held.is_cookable()
                        && !held.is_burnable_on_stove()
                    {
                        return;
                    }
                    self.tile_items[tidx] = held;
                    self.tile_progress[tidx] =
                        if kind == TileKind::Stove && held.is_burnable_on_stove() {
                            PROGRESS_DONE
                        } else {
                            0
                        };
                    self.chefs[idx].held = CarryItem::None;
                    self.synth.play_sfx(KitchenSfx::Pickup);
                } else if held != CarryItem::None && on_tile != CarryItem::None {
                    if let Some(combined) = on_tile.try_combine(held) {
                        self.tile_items[tidx] = combined;
                        self.tile_progress[tidx] = 0;
                        self.chefs[idx].held = CarryItem::None;
                        self.synth.play_sfx(KitchenSfx::Pickup);
                    }
                }
            }
            TileKind::Floor | TileKind::Wall => {}
        }
    }

    fn serve_dish(&mut self, chef_idx: usize, plate_mask: u8, dirty_plates: bool) {
        self.chefs[chef_idx].held = CarryItem::None;
        if dirty_plates {
            self.pending_dirty_plates = self.pending_dirty_plates.saturating_add(1);
        }

        // Find the oldest (lowest remaining ticks) matching order ticket.
        let mut best_slot: Option<usize> = None;
        let mut lowest_ticks = u16::MAX;
        for (i, slot) in self.orders.iter().enumerate() {
            if let Some(ticket) = slot {
                if ticket.dish.required_mask() == plate_mask
                    && ticket.remaining_ticks < lowest_ticks
                {
                    lowest_ticks = ticket.remaining_ticks;
                    best_slot = Some(i);
                }
            }
        }

        if let Some(slot_idx) = best_slot {
            if let Some(ticket) = self.orders[slot_idx].take() {
                self.combo = self.combo.saturating_add(1).min(5);
                let tip = (ticket.patience_percent() as u16 / 10).saturating_mul(2);
                let combo_bonus = (self.combo.saturating_sub(1) as u16).saturating_mul(8);
                let gained = ticket
                    .dish
                    .base_points()
                    .saturating_add(tip)
                    .saturating_add(combo_bonus);
                self.score = self.score.saturating_add(gained);
                self.orders_served = self.orders_served.saturating_add(1);
                self.feedback_ticks = 22;
                self.feedback_positive = true;
                self.synth.play_sfx(KitchenSfx::ServeSuccess);
            }
        } else {
            self.combo = 0;
            self.score = self.score.saturating_sub(10);
            self.feedback_ticks = 22;
            self.feedback_positive = false;
            self.synth.play_sfx(KitchenSfx::OrderFail);
        }
    }

    /// Work action (Chop on cutting board, Wash in sink, Extinguish fire) for chef `idx`.
    /// `tap` is `true` for a fresh button press (faster progress) and `false` for continuous hold.
    pub fn perform_work(&mut self, idx: usize, tap: bool) {
        if idx >= MAX_PLAYERS || !self.chefs[idx].active {
            return;
        }
        let (tx, ty) = self.chefs[idx].interact_tile();
        if tx < 0 || ty < 0 || tx >= GRID_W as i32 || ty >= GRID_H as i32 {
            self.chefs[idx].spraying = false;
            return;
        }
        let tidx = ty as usize * GRID_W + tx as usize;
        let level = level_def(self.selected_level);
        let kind = level.grid[tidx];

        // 1. Fire extinguisher spray!
        if self.chefs[idx].held == CarryItem::Extinguisher {
            self.chefs[idx].spraying = true;
            if self.tile_progress[tidx] >= PROGRESS_FIRE {
                let delta = if tap { 25 } else { 10 };
                if self.tile_progress[tidx].saturating_sub(delta) < PROGRESS_FIRE {
                    self.tile_progress[tidx] = 0;
                    self.synth.play_sfx(KitchenSfx::Extinguish);
                } else {
                    self.tile_progress[tidx] -= delta;
                    if tap || self.tick_count % 5 == 0 {
                        self.synth.play_sfx(KitchenSfx::Extinguish);
                    }
                }
            }
            return;
        }
        self.chefs[idx].spraying = false;

        // 2. Chop raw ingredient on a cutting board.
        if kind == TileKind::CuttingBoard {
            if let CarryItem::Raw(ing) = self.tile_items[tidx] {
                if ing.needs_chopping() {
                    let delta = if tap { 28 } else { 7 };
                    let next = self.tile_progress[tidx].saturating_add(delta);
                    if next >= PROGRESS_DONE {
                        self.tile_items[tidx] = CarryItem::Chopped(ing);
                        self.tile_progress[tidx] = 0;
                        self.chefs[idx].work_ticks = 0;
                        self.synth.play_sfx(KitchenSfx::CookDone);
                    } else {
                        self.tile_progress[tidx] = next;
                        self.chefs[idx].work_ticks = 4;
                        if tap || self.tick_count % 4 == 0 {
                            self.synth.play_sfx(KitchenSfx::Chop);
                        }
                    }
                }
            }
            return;
        }

        // 3. Wash dirty plate in sink.
        if kind == TileKind::Sink && self.tile_items[tidx] == CarryItem::DirtyPlate {
            let delta = if tap { 28 } else { 7 };
            let next = self.tile_progress[tidx].saturating_add(delta);
            if next >= PROGRESS_DONE {
                self.tile_items[tidx] = CarryItem::Plate(0);
                self.tile_progress[tidx] = 0;
                self.chefs[idx].work_ticks = 0;
                self.synth.play_sfx(KitchenSfx::CookDone);
            } else {
                self.tile_progress[tidx] = next;
                self.chefs[idx].work_ticks = 4;
                if tap || self.tick_count % 5 == 0 {
                    self.synth.play_sfx(KitchenSfx::Extinguish);
                }
            }
            return;
        }

        // 4. Throw a held raw/chopped ingredient forward (1..=4 tiles) on tap.
        if tap {
            let held = self.chefs[idx].held;
            if matches!(held, CarryItem::Raw(_) | CarryItem::Chopped(_)) {
                self.try_throw_held(idx, held, level);
            }
        }
    }

    fn try_throw_held(&mut self, idx: usize, held: CarryItem, level: &LevelDef) {
        let chef = self.chefs[idx];
        let (dx, dy) = chef.facing.delta();
        let start_tx = chef.px_x() / TILE_PX as i32;
        let start_ty = chef.px_y() / TILE_PX as i32;

        for step in 1..=4 {
            let nx = start_tx + dx * step;
            let ny = start_ty + dy * step;
            if nx < 0 || ny < 0 || nx >= GRID_W as i32 || ny >= GRID_H as i32 {
                break;
            }
            // Teammate catch along throw path.
            for other in 0..MAX_PLAYERS {
                if other != idx
                    && self.chefs[other].active
                    && self.chefs[other].held == CarryItem::None
                {
                    let otx = self.chefs[other].px_x() / TILE_PX as i32;
                    let oty = self.chefs[other].px_y() / TILE_PX as i32;
                    if otx == nx && oty == ny {
                        self.chefs[other].held = held;
                        self.chefs[idx].held = CarryItem::None;
                        self.synth.play_sfx(KitchenSfx::Dash);
                        return;
                    }
                }
            }
            let nidx = ny as usize * GRID_W + nx as usize;
            let nkind = level.grid[nidx];
            match nkind {
                TileKind::Floor => continue,
                TileKind::TrashCan => {
                    self.chefs[idx].held = CarryItem::None;
                    self.synth.play_sfx(KitchenSfx::Dash);
                    return;
                }
                TileKind::PlateStack => {
                    let on_tile = self.tile_items[nidx];
                    let target = if on_tile != CarryItem::None {
                        on_tile.try_combine(held)
                    } else {
                        CarryItem::Plate(0).try_combine(held)
                    };
                    if let Some(combined) = target {
                        self.tile_items[nidx] = combined;
                        self.chefs[idx].held = CarryItem::None;
                        self.synth.play_sfx(KitchenSfx::Dash);
                    }
                    return;
                }
                TileKind::Counter
                | TileKind::CuttingBoard
                | TileKind::Stove
                | TileKind::Conveyor(_) => {
                    if self.tile_progress[nidx] >= PROGRESS_FIRE {
                        return;
                    }
                    let on_tile = self.tile_items[nidx];
                    if on_tile == CarryItem::None {
                        if nkind == TileKind::Stove && !held.is_cookable() {
                            return;
                        }
                        self.tile_items[nidx] = held;
                        self.tile_progress[nidx] = 0;
                        self.chefs[idx].held = CarryItem::None;
                        self.synth.play_sfx(KitchenSfx::Dash);
                    } else if let Some(combined) = on_tile.try_combine(held) {
                        self.tile_items[nidx] = combined;
                        self.tile_progress[nidx] = 0;
                        self.chefs[idx].held = CarryItem::None;
                        self.synth.play_sfx(KitchenSfx::Dash);
                    }
                    return;
                }
                _ => return,
            }
        }
    }

    /// Triggers a comic kitchen curse (`@#!*` rising above chef's head + grumble SFX).
    pub fn perform_curse(&mut self, idx: usize) {
        if idx >= MAX_PLAYERS || !self.chefs[idx].active {
            return;
        }
        self.chefs[idx].curse_ticks = 24;
        self.synth.play_sfx(KitchenSfx::Curse);
    }

    /// Triggers a short speed-burst dash for chef `idx`.
    pub fn perform_dash(&mut self, idx: usize) {
        if idx >= MAX_PLAYERS || !self.chefs[idx].active {
            return;
        }
        if self.chefs[idx].dash_cooldown == 0 {
            self.chefs[idx].dash_ticks = 4;
            self.chefs[idx].dash_cooldown = 18;
            self.synth.play_sfx(KitchenSfx::Dash);
        }
    }

    fn handle_select_move(&mut self, pad_idx: usize, dir: i32) {
        if pad_idx >= MAX_PLAYERS || !self.slots[pad_idx].joined || self.slots[pad_idx].ready {
            return;
        }
        let mut ch = self.slots[pad_idx].character;
        for _ in 0..ChefCharacter::COUNT {
            ch = if dir > 0 { ch.next() } else { ch.prev() };
            if !self.is_character_locked_by_other(pad_idx, ch) {
                break;
            }
        }
        self.slots[pad_idx].character = ch;
        self.synth.play_sfx(KitchenSfx::MenuMove);
    }

    fn is_character_locked_by_other(&self, my_slot: usize, ch: ChefCharacter) -> bool {
        for (i, slot) in self.slots.iter().enumerate() {
            if i != my_slot && slot.joined && slot.ready && slot.character == ch {
                return true;
            }
        }
        false
    }

    fn handle_select_confirm(&mut self, pad_idx: usize) {
        if pad_idx >= MAX_PLAYERS {
            return;
        }
        if !self.slots[pad_idx].joined {
            self.slots[pad_idx].joined = true;
            self.slots[pad_idx].ready = false;
            // Ensure distinct initial character if someone locked it.
            if self.is_character_locked_by_other(pad_idx, self.slots[pad_idx].character) {
                self.handle_select_move(pad_idx, 1);
            }
            self.synth.play_sfx(KitchenSfx::MenuConfirm);
            return;
        }
        if !self.slots[pad_idx].ready {
            if self.is_character_locked_by_other(pad_idx, self.slots[pad_idx].character) {
                self.handle_select_move(pad_idx, 1);
            }
            self.slots[pad_idx].ready = true;
            self.synth.play_sfx(KitchenSfx::MenuConfirm);
            self.maybe_enter_world_map();
        } else {
            self.maybe_enter_world_map();
        }
    }

    fn handle_select_back(&mut self, pad_idx: usize) {
        if pad_idx >= MAX_PLAYERS || !self.slots[pad_idx].joined {
            return;
        }
        if self.slots[pad_idx].ready {
            self.slots[pad_idx].ready = false;
            self.synth.play_sfx(KitchenSfx::MenuMove);
        } else if pad_idx > 0 {
            self.slots[pad_idx].joined = false;
            self.synth.play_sfx(KitchenSfx::MenuMove);
        }
    }

    fn maybe_enter_world_map(&mut self) {
        let mut any_joined = false;
        for slot in &self.slots {
            if slot.joined {
                any_joined = true;
                if !slot.ready {
                    return;
                }
            }
        }
        if any_joined {
            self.phase = GamePhase::WorldMap;
            self.synth.play_sfx(KitchenSfx::StarFanfare);
        }
    }

    fn move_world_map_selection(&mut self, dir: i32) {
        let cur = self.selected_level as i32;
        let next = cur + dir;
        if next >= 0 && (next as usize) < LEVEL_COUNT && self.is_level_unlocked(next as usize) {
            self.selected_level = next as usize;
            self.synth.play_sfx(KitchenSfx::MenuMove);
        }
    }

    fn handle_gamepad(&mut self, state: GamepadState) -> bool {
        let idx = state.pad_id() as usize;
        if idx >= MAX_GAMEPADS {
            return false;
        }
        let prev = self.pads[idx];
        self.prev_pads[idx] = prev;
        self.pads[idx] = state;

        let new_dirs = state.dirs() & !prev.dirs();
        let new_btns = state.buttons() & !prev.buttons();
        let confirm = (new_btns & (BTN_1 | BTN_3)) != 0;
        let grab = (new_btns & BTN_3) != 0;
        let curse = (new_btns & BTN_1) != 0;
        let back = (new_btns & BTN_2) != 0;
        let work = (new_btns & BTN_4) != 0;
        let start = (new_btns & BTN_START) != 0;

        match self.phase {
            GamePhase::CharacterSelect => {
                if (new_dirs & GamepadState::DIR_LEFT) != 0 {
                    self.handle_select_move(idx, -1);
                    return true;
                }
                if (new_dirs & GamepadState::DIR_RIGHT) != 0 {
                    self.handle_select_move(idx, 1);
                    return true;
                }
                if confirm || start {
                    self.handle_select_confirm(idx);
                    return true;
                }
                if back {
                    self.handle_select_back(idx);
                    return true;
                }
                false
            }
            GamePhase::WorldMap => {
                if (new_dirs & (GamepadState::DIR_LEFT | GamepadState::DIR_DOWN)) != 0 {
                    self.move_world_map_selection(-1);
                    return true;
                }
                if (new_dirs & (GamepadState::DIR_RIGHT | GamepadState::DIR_UP)) != 0 {
                    self.move_world_map_selection(1);
                    return true;
                }
                if (confirm || start) && self.is_level_unlocked(self.selected_level) {
                    self.start_kitchen(self.selected_level);
                    self.synth.play_sfx(KitchenSfx::MenuConfirm);
                    return true;
                }
                if back {
                    for slot in &mut self.slots {
                        slot.ready = false;
                    }
                    self.phase = GamePhase::CharacterSelect;
                    self.synth.play_sfx(KitchenSfx::MenuMove);
                    return true;
                }
                false
            }
            GamePhase::Kitchen => {
                if start {
                    self.phase = GamePhase::Paused;
                    return true;
                }
                let mut changed = state.dirs() != prev.dirs();
                if grab {
                    self.perform_interact(idx);
                    changed = true;
                }
                if work {
                    self.perform_work(idx, true);
                    changed = true;
                }
                if curse {
                    self.perform_curse(idx);
                    changed = true;
                }
                if back {
                    self.perform_dash(idx);
                    changed = true;
                }
                changed
            }
            GamePhase::Paused => {
                if start || confirm {
                    self.phase = GamePhase::Kitchen;
                    return true;
                }
                if back {
                    self.phase = GamePhase::WorldMap;
                    return true;
                }
                false
            }
            GamePhase::RoundSummary => {
                if (new_dirs & (GamepadState::DIR_LEFT | GamepadState::DIR_RIGHT)) != 0 {
                    self.summary_retry_selected = !self.summary_retry_selected;
                    self.synth.play_sfx(KitchenSfx::MenuMove);
                    return true;
                }
                if confirm || start {
                    if self.summary_retry_selected {
                        self.start_kitchen(self.selected_level);
                    } else {
                        self.phase = GamePhase::WorldMap;
                        // Auto-highlight next newly unlocked kitchen if available!
                        if self.selected_level + 1 < LEVEL_COUNT
                            && self.is_level_unlocked(self.selected_level + 1)
                        {
                            self.selected_level += 1;
                        }
                    }
                    self.synth.play_sfx(KitchenSfx::MenuConfirm);
                    return true;
                }
                if back {
                    self.phase = GamePhase::WorldMap;
                    self.synth.play_sfx(KitchenSfx::MenuMove);
                    return true;
                }
                false
            }
        }
    }

    #[inline]
    fn next_rng(&mut self) -> u32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        x
    }
}

impl AudioSource for BurntBadgerSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BurntBadgerSession {
    fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        let Some(prev) = self.last_tick_ms else {
            self.last_tick_ms = Some(now_ms);
            return TickEffect::Idle;
        };
        let delta = now_ms.saturating_sub(prev).min(250);
        self.last_tick_ms = Some(now_ms);
        self.accum_ms = self.accum_ms.saturating_add(delta);

        let mut stepped = false;
        while self.accum_ms >= STEP_INTERVAL_MS {
            self.accum_ms -= STEP_INTERVAL_MS;
            self.step_tick();
            stepped = true;
        }
        if stepped {
            TickEffect::MediaOnly
        } else {
            TickEffect::Idle
        }
    }

    fn handle_input(&mut self, input: AppInput) -> bool {
        match input {
            AppInput::Gamepad(state) => self.handle_gamepad(state),
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => match self.phase {
                GamePhase::CharacterSelect => {
                    self.handle_select_move(0, -1);
                    true
                }
                GamePhase::WorldMap => {
                    self.move_world_map_selection(-1);
                    true
                }
                GamePhase::Kitchen => {
                    self.kb_dirs |= GamepadState::DIR_LEFT;
                    true
                }
                GamePhase::RoundSummary => {
                    self.summary_retry_selected = !self.summary_retry_selected;
                    self.synth.play_sfx(KitchenSfx::MenuMove);
                    true
                }
                GamePhase::Paused => false,
            },
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => match self.phase {
                GamePhase::CharacterSelect => {
                    self.handle_select_move(0, 1);
                    true
                }
                GamePhase::WorldMap => {
                    self.move_world_map_selection(1);
                    true
                }
                GamePhase::Kitchen => {
                    self.kb_dirs |= GamepadState::DIR_RIGHT;
                    true
                }
                GamePhase::RoundSummary => {
                    self.summary_retry_selected = !self.summary_retry_selected;
                    self.synth.play_sfx(KitchenSfx::MenuMove);
                    true
                }
                GamePhase::Paused => false,
            },
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => match self.phase {
                GamePhase::WorldMap => {
                    self.move_world_map_selection(1);
                    true
                }
                GamePhase::Kitchen => {
                    self.kb_dirs |= GamepadState::DIR_UP;
                    true
                }
                _ => false,
            },
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => match self.phase {
                GamePhase::WorldMap => {
                    self.move_world_map_selection(-1);
                    true
                }
                GamePhase::Kitchen => {
                    self.kb_dirs |= GamepadState::DIR_DOWN;
                    true
                }
                _ => false,
            },
            AppInput::Char(' ') | AppInput::Enter => match self.phase {
                GamePhase::CharacterSelect => {
                    self.handle_select_confirm(0);
                    true
                }
                GamePhase::WorldMap => {
                    if self.is_level_unlocked(self.selected_level) {
                        self.start_kitchen(self.selected_level);
                        self.synth.play_sfx(KitchenSfx::MenuConfirm);
                        true
                    } else {
                        false
                    }
                }
                GamePhase::Kitchen => {
                    self.perform_interact(0);
                    true
                }
                GamePhase::Paused => {
                    self.phase = GamePhase::Kitchen;
                    true
                }
                GamePhase::RoundSummary => {
                    if self.summary_retry_selected {
                        self.start_kitchen(self.selected_level);
                    } else {
                        self.phase = GamePhase::WorldMap;
                        if self.selected_level + 1 < LEVEL_COUNT
                            && self.is_level_unlocked(self.selected_level + 1)
                        {
                            self.selected_level += 1;
                        }
                    }
                    self.synth.play_sfx(KitchenSfx::MenuConfirm);
                    true
                }
            },
            AppInput::Char('e' | 'E' | 'c' | 'C') => {
                if self.phase == GamePhase::Kitchen {
                    self.perform_work(0, true);
                    true
                } else {
                    false
                }
            }
            AppInput::Char('x' | 'X') => {
                if self.phase == GamePhase::Kitchen {
                    self.perform_dash(0);
                    true
                } else {
                    false
                }
            }
            AppInput::Char('p' | 'P') => match self.phase {
                GamePhase::Kitchen => {
                    self.phase = GamePhase::Paused;
                    true
                }
                GamePhase::Paused => {
                    self.phase = GamePhase::Kitchen;
                    true
                }
                _ => false,
            },
            AppInput::Char('m' | 'M') => {
                self.synth.toggle_sound();
                true
            }
            AppInput::Escape | AppInput::Backspace => match self.phase {
                GamePhase::WorldMap => {
                    for slot in &mut self.slots {
                        slot.ready = false;
                    }
                    self.phase = GamePhase::CharacterSelect;
                    self.synth.play_sfx(KitchenSfx::MenuMove);
                    true
                }
                GamePhase::Paused | GamePhase::RoundSummary => {
                    self.phase = GamePhase::WorldMap;
                    self.synth.play_sfx(KitchenSfx::MenuMove);
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn suspend_clock(&mut self) {
        self.last_tick_ms = None;
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        self.connected_pads = mask;
        // Auto-join connected gamepads P2..P4 while on Character Select.
        if self.phase == GamePhase::CharacterSelect {
            for (i, slot) in self.slots.iter_mut().enumerate().skip(1) {
                if (mask & (1 << i)) != 0 {
                    slot.joined = true;
                }
            }
        }
    }
}
