//! Per-player Character & Kart selection state and zero-heap `320×180` scanline UI renderer
//! (`#![no_std]`, `#![forbid(unsafe_code)]`).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GlyphMap, PunctuationGlyphs, UppercaseAsciiGlyphs};

use crate::entity::{ControllerKind, KartVariant, RacerCharacter, RacerLoadout, MAX_PLAYERS};
use crate::track::{SURFACE_HEIGHT, SURFACE_WIDTH};

const BG_DARK: Color = Color::rgb(18, 27, 43);
const BG_GRID: Color = Color::rgb(25, 38, 58);
const CARD_BG: Color = Color::rgb(26, 39, 59);
const CARD_BORDER: Color = Color::rgb(58, 82, 114);
const CARD_READY_BORDER: Color = Color::rgb(52, 214, 108);
const PREVIEW_BG: Color = Color::rgb(20, 31, 48);
const ROW_BG: Color = Color::rgb(34, 49, 72);
const ROW_FOCUS_BG: Color = Color::rgb(46, 76, 118);
const ROW_FOCUS_BORDER: Color = Color::rgb(104, 214, 255);
const READY_BG: Color = Color::rgb(34, 148, 76);
const READY_BORDER: Color = Color::rgb(96, 242, 146);
const TEXT_WHITE: Color = Color::rgb(242, 246, 252);
const TEXT_MUTED: Color = Color::rgb(148, 168, 196);
const TEXT_CYAN: Color = Color::rgb(98, 208, 255);
const TEXT_GOLD: Color = Color::rgb(255, 214, 72);
const STAT_EMPTY: Color = Color::rgb(44, 58, 82);

/// Focused row inside one player's character/kart selection area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectRow {
    Character,
    Kart,
    Ready,
}

impl SelectRow {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Character => Self::Kart,
            Self::Kart => Self::Ready,
            Self::Ready => Self::Character,
        }
    }

    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::Character => Self::Ready,
            Self::Kart => Self::Character,
            Self::Ready => Self::Kart,
        }
    }
}

/// Independent pre-race selection state for one player slot (`P1..P4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerSelectSlot {
    slot: u8,
    controller: ControllerKind,
    loadout: RacerLoadout,
    focus: SelectRow,
    ready: bool,
}

impl PlayerSelectSlot {
    /// Creates a selection slot with its default character/kart pairing.
    /// CPU slots are automatically marked ready.
    #[must_use]
    pub const fn new(slot: u8, controller: ControllerKind, loadout: RacerLoadout) -> Self {
        Self {
            slot,
            controller,
            loadout,
            focus: SelectRow::Character,
            ready: !controller.is_human(),
        }
    }

    #[must_use]
    pub const fn slot(self) -> u8 {
        self.slot
    }

    #[must_use]
    pub const fn controller(self) -> ControllerKind {
        self.controller
    }

    #[must_use]
    pub const fn loadout(self) -> RacerLoadout {
        self.loadout
    }

    #[must_use]
    pub const fn focus(self) -> SelectRow {
        self.focus
    }

    #[must_use]
    pub const fn is_ready(self) -> bool {
        self.ready || !self.controller.is_human()
    }

    /// Resets ready status for human players when entering Character Select while keeping picks.
    pub fn reset_for_selection(&mut self) {
        self.focus = SelectRow::Character;
        self.ready = !self.controller.is_human();
    }

    /// Updates controller assignment (e.g. USB gamepad hotplug).
    pub fn sync_controller(&mut self, controller: ControllerKind) {
        let was_human = self.controller.is_human();
        self.controller = controller;
        if !controller.is_human() {
            self.ready = true;
        } else if !was_human {
            self.focus = SelectRow::Character;
            self.ready = false;
        }
    }

    /// Moves focus vertically if the player has not locked in yet.
    pub fn move_focus(&mut self, down: bool) -> bool {
        if !self.controller.is_human() || self.ready {
            return false;
        }
        self.focus = if down {
            self.focus.next()
        } else {
            self.focus.prev()
        };
        true
    }

    /// Cycles the currently focused row's character or kart variant.
    pub fn cycle_focused(&mut self, forward: bool) -> bool {
        if !self.controller.is_human() || self.ready {
            return false;
        }
        match self.focus {
            SelectRow::Character => {
                let next = if forward {
                    self.loadout.character().next()
                } else {
                    self.loadout.character().prev()
                };
                self.loadout = self.loadout.with_character(next);
                true
            }
            SelectRow::Kart => {
                let next = if forward {
                    self.loadout.kart().next()
                } else {
                    self.loadout.kart().prev()
                };
                self.loadout = self.loadout.with_kart(next);
                true
            }
            SelectRow::Ready => false,
        }
    }

    /// Confirms the focused row: advances `Character -> Kart -> Ready`, and locks in on `Ready`.
    pub fn confirm(&mut self) -> bool {
        if !self.controller.is_human() || self.ready {
            return false;
        }
        match self.focus {
            SelectRow::Character => self.focus = SelectRow::Kart,
            SelectRow::Kart => self.focus = SelectRow::Ready,
            SelectRow::Ready => self.ready = true,
        }
        true
    }

    /// Immediately locks in this player's current loadout (`Start` / `B10`).
    pub fn lock_ready(&mut self) -> bool {
        if !self.controller.is_human() || self.ready {
            return false;
        }
        self.focus = SelectRow::Ready;
        self.ready = true;
        true
    }

    /// Unlocks a ready player so they can edit again; returns `true` if unlocked, `false` if already
    /// unlocked (caller may then return to Setup).
    pub fn unlock_ready(&mut self) -> bool {
        if self.controller.is_human() && self.ready {
            self.ready = false;
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Copy)]
struct PanelRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    slot_idx: usize,
    compact: bool,
}

impl PanelRect {
    const fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Immutable scanline renderer for the Badger Kart Character & Kart Selection screen.
#[derive(Clone, Copy)]
pub struct CharacterSelectScene<'a> {
    slots: &'a [PlayerSelectSlot; MAX_PLAYERS],
    human_count: u8,
    language: LanguageTag,
}

impl<'a> CharacterSelectScene<'a> {
    #[must_use]
    pub const fn new(
        slots: &'a [PlayerSelectSlot; MAX_PLAYERS],
        human_count: u8,
        language: LanguageTag,
    ) -> Self {
        Self {
            slots,
            human_count,
            language,
        }
    }

    pub fn sample_row(&self, x_start: u32, y: u32, out: &mut [Color]) {
        for (i, dst) in out.iter_mut().enumerate() {
            *dst = self.sample_pixel(x_start.saturating_add(i as u32), y);
        }
    }

    #[must_use]
    pub fn sample_pixel(&self, x: u32, y: u32) -> Color {
        let px = x as i32;
        let py = y as i32;
        if x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return BG_DARK;
        }

        let mut color = if (px & 15) == 0 || (py & 15) == 0 {
            BG_GRID
        } else {
            BG_DARK
        };

        // Top title bar (y: 0..16).
        if py < 16 {
            color = Color::rgb(14, 21, 34);
            if py == 15 {
                return if (96..224).contains(&px) {
                    TEXT_CYAN
                } else {
                    CARD_BORDER
                };
            }
            let title = match self.language {
                LanguageTag::DE => "BADGER KART - FAHRER & KART",
                _ => "BADGER KART - RACER & KART",
            };
            if let Some(c) =
                draw_centered_text(title, 0, SURFACE_WIDTH as i32, 4, px, py, TEXT_WHITE)
            {
                return c;
            }
            return color;
        }

        // Bottom control hint bar (y: 166..180).
        if py >= 166 {
            color = Color::rgb(14, 21, 34);
            if py == 166 {
                return CARD_BORDER;
            }
            let hint = match self.language {
                LanguageTag::DE => "KREUZ:WAHL  B3/ENTER:OK  B2:ZURUECK",
                _ => "D-PAD:PICK  B3/ENTER:OK  B2:BACK",
            };
            if let Some(c) =
                draw_centered_text(hint, 0, SURFACE_WIDTH as i32, 169, px, py, TEXT_MUTED)
            {
                return c;
            }
            return color;
        }

        let (panels, count) = self.panels();
        for panel in &panels[..count] {
            if panel.contains(px, py) {
                return self.render_panel(*panel, px - panel.x, py - panel.y);
            }
        }
        color
    }

    fn panels(&self) -> ([PanelRect; MAX_PLAYERS], usize) {
        let dummy = PanelRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            slot_idx: 0,
            compact: false,
        };
        match self.human_count {
            0 | 1 => (
                [
                    PanelRect {
                        x: 20,
                        y: 20,
                        w: 280,
                        h: 142,
                        slot_idx: 0,
                        compact: false,
                    },
                    dummy,
                    dummy,
                    dummy,
                ],
                1,
            ),
            2 => (
                [
                    PanelRect {
                        x: 8,
                        y: 20,
                        w: 149,
                        h: 142,
                        slot_idx: 0,
                        compact: false,
                    },
                    PanelRect {
                        x: 163,
                        y: 20,
                        w: 149,
                        h: 142,
                        slot_idx: 1,
                        compact: false,
                    },
                    dummy,
                    dummy,
                ],
                2,
            ),
            _ => (
                [
                    PanelRect {
                        x: 6,
                        y: 18,
                        w: 151,
                        h: 71,
                        slot_idx: 0,
                        compact: true,
                    },
                    PanelRect {
                        x: 163,
                        y: 18,
                        w: 151,
                        h: 71,
                        slot_idx: 1,
                        compact: true,
                    },
                    PanelRect {
                        x: 6,
                        y: 92,
                        w: 151,
                        h: 71,
                        slot_idx: 2,
                        compact: true,
                    },
                    PanelRect {
                        x: 163,
                        y: 92,
                        w: 151,
                        h: 71,
                        slot_idx: 3,
                        compact: true,
                    },
                ],
                4,
            ),
        }
    }

    fn render_panel(&self, panel: PanelRect, lx: i32, ly: i32) -> Color {
        let slot = self.slots[panel.slot_idx];
        let ready = slot.is_ready();
        let border = if ready && slot.controller().is_human() {
            CARD_READY_BORDER
        } else {
            CARD_BORDER
        };

        // Rounded outer border (1px corner cut).
        let is_corner = (lx == 0 || lx == panel.w - 1) && (ly == 0 || ly == panel.h - 1);
        if is_corner {
            return BG_DARK;
        }
        if lx == 0 || lx == panel.w - 1 || ly == 0 || ly == panel.h - 1 {
            return border;
        }

        if panel.compact {
            self.render_compact_panel(panel, slot, lx, ly)
        } else if panel.w >= 240 {
            self.render_single_panel(panel, slot, lx, ly)
        } else {
            self.render_dual_panel(panel, slot, lx, ly)
        }
    }

    /// Spacious 1P panel (`280×142`).
    fn render_single_panel(
        &self,
        panel: PanelRect,
        slot: PlayerSelectSlot,
        lx: i32,
        ly: i32,
    ) -> Color {
        let loadout = slot.loadout();
        let (char_suit, char_accent, _, _) = loadout.character().palette();
        let (kart_body, _) = loadout.kart().colors();

        // Header strip (y: 1..18).
        if ly < 18 {
            let header_bg = Color::rgb(20, 30, 48);
            if ly == 17 {
                return CARD_BORDER;
            }
            if let Some(c) = draw_badge(6, 4, 22, 10, char_suit, "P1", lx, ly, TEXT_WHITE) {
                return c;
            }
            let status = self.status_text(slot);
            let status_color = if slot.is_ready() {
                READY_BORDER
            } else {
                TEXT_CYAN
            };
            if let Some(c) = draw_text(status, 34, 5, lx, ly, status_color) {
                return c;
            }
            return header_bg;
        }

        // Left preview box (x: 10..136, y: 24..134).
        if (10..136).contains(&lx) && (24..134).contains(&ly) {
            if lx == 10 || lx == 135 || ly == 24 || ly == 133 {
                return CARD_BORDER;
            }
            // Character portrait (2x scaled 16x18 -> 32x36) at (22, 34).
            if let Some(c) = sample_character_icon(loadout.character(), lx - 22, ly - 34, 2) {
                return c;
            }
            // Kart preview (2x scaled 22x14 -> 44x28) at (76, 42).
            if let Some(c) = sample_kart_icon(loadout.kart(), lx - 76, ly - 42, 2) {
                return c;
            }
            // Role badges below icons.
            let c_role = loadout.character().role_label(self.language);
            if let Some(c) = draw_centered_text(c_role, 12, 72, 78, lx, ly, char_accent) {
                return c;
            }
            let k_role = loadout.kart().role_label(self.language);
            if let Some(c) = draw_centered_text(k_role, 72, 134, 78, lx, ly, kart_body) {
                return c;
            }
            // Combined stat bars inside preview footer (y: 94..128).
            if let Some(c) = draw_stat_bars(loadout, 18, 94, 110, lx, ly, self.language) {
                return c;
            }
            return PREVIEW_BG;
        }

        // Right selector column (x: 146..270).
        let char_label = match self.language {
            LanguageTag::DE => "FAHRER",
            _ => "CHARACTER",
        };
        if let Some(c) = draw_text(char_label, 148, 25, lx, ly, TEXT_MUTED) {
            return c;
        }
        if let Some(c) = draw_selector_box(
            146,
            36,
            124,
            18,
            loadout.character().name(),
            slot.focus() == SelectRow::Character && !slot.is_ready(),
            lx,
            ly,
        ) {
            return c;
        }

        let kart_label = match self.language {
            LanguageTag::DE => "FAHRZEUG",
            _ => "VEHICLE",
        };
        if let Some(c) = draw_text(kart_label, 148, 62, lx, ly, TEXT_MUTED) {
            return c;
        }
        if let Some(c) = draw_selector_box(
            146,
            73,
            124,
            18,
            loadout.kart().name(),
            slot.focus() == SelectRow::Kart && !slot.is_ready(),
            lx,
            ly,
        ) {
            return c;
        }

        // Ready button (x: 146..270, y: 108..130).
        let ready_text = self.ready_button_text(slot);
        if let Some(c) = draw_ready_button(
            146,
            108,
            124,
            22,
            ready_text,
            slot.focus() == SelectRow::Ready && !slot.is_ready(),
            slot.is_ready(),
            lx,
            ly,
        ) {
            return c;
        }

        let _ = panel;
        CARD_BG
    }

    /// 2P side-by-side panel (`149×142`).
    fn render_dual_panel(
        &self,
        panel: PanelRect,
        slot: PlayerSelectSlot,
        lx: i32,
        ly: i32,
    ) -> Color {
        let loadout = slot.loadout();
        let (char_suit, _, _, _) = loadout.character().palette();

        // Header strip (y: 1..16).
        if ly < 16 {
            if ly == 15 {
                return CARD_BORDER;
            }
            let p_tag = player_tag(panel.slot_idx);
            if let Some(c) = draw_badge(5, 3, 20, 10, char_suit, p_tag, lx, ly, TEXT_WHITE) {
                return c;
            }
            let status = self.status_text(slot);
            let status_color = if slot.is_ready() {
                READY_BORDER
            } else {
                TEXT_CYAN
            };
            if let Some(c) = draw_text(status, 30, 4, lx, ly, status_color) {
                return c;
            }
            return Color::rgb(20, 30, 48);
        }

        // Preview strip (x: 8..141, y: 20..62).
        if (8..141).contains(&lx) && (20..62).contains(&ly) {
            if lx == 8 || lx == 140 || ly == 20 || ly == 61 {
                return CARD_BORDER;
            }
            // 2x character (32x36) at (22, 23) + 2x kart (44x28) at (78, 28).
            if let Some(c) = sample_character_icon(loadout.character(), lx - 22, ly - 23, 2) {
                return c;
            }
            if let Some(c) = sample_kart_icon(loadout.kart(), lx - 78, ly - 28, 2) {
                return c;
            }
            return PREVIEW_BG;
        }

        // Character selector (y: 66..81).
        if let Some(c) = draw_selector_box(
            8,
            66,
            133,
            15,
            loadout.character().name(),
            slot.focus() == SelectRow::Character && !slot.is_ready(),
            lx,
            ly,
        ) {
            return c;
        }

        // Kart selector (y: 84..99).
        if let Some(c) = draw_selector_box(
            8,
            84,
            133,
            15,
            loadout.kart().name(),
            slot.focus() == SelectRow::Kart && !slot.is_ready(),
            lx,
            ly,
        ) {
            return c;
        }

        // Compact stat bars (y: 103..117).
        if let Some(c) = draw_compact_stats(loadout, 10, 103, 129, lx, ly) {
            return c;
        }

        // Ready button (y: 118..136).
        let ready_text = self.ready_button_text(slot);
        if let Some(c) = draw_ready_button(
            8,
            118,
            133,
            18,
            ready_text,
            slot.focus() == SelectRow::Ready && !slot.is_ready(),
            slot.is_ready(),
            lx,
            ly,
        ) {
            return c;
        }

        CARD_BG
    }

    /// 3P–4P quadrant panel (`151×71`).
    fn render_compact_panel(
        &self,
        panel: PanelRect,
        slot: PlayerSelectSlot,
        lx: i32,
        ly: i32,
    ) -> Color {
        let loadout = slot.loadout();
        let (char_suit, _, _, _) = loadout.character().palette();

        // Top header bar (y: 1..13).
        if ly < 13 {
            if ly == 12 {
                return CARD_BORDER;
            }
            let p_tag = player_tag(panel.slot_idx);
            if let Some(c) = draw_badge(4, 2, 18, 9, char_suit, p_tag, lx, ly, TEXT_WHITE) {
                return c;
            }
            let status = self.status_text(slot);
            let status_color = if !slot.controller().is_human() {
                TEXT_MUTED
            } else if slot.is_ready() {
                READY_BORDER
            } else {
                TEXT_CYAN
            };
            if let Some(c) = draw_text(status, 27, 3, lx, ly, status_color) {
                return c;
            }
            return Color::rgb(20, 30, 48);
        }

        // Left preview box (x: 5..54, y: 16..66).
        if (5..54).contains(&lx) && (16..66).contains(&ly) {
            if lx == 5 || lx == 53 || ly == 16 || ly == 65 {
                return CARD_BORDER;
            }
            // 1x character (16x18) at (21, 19) + 1x kart (22x14) at (18, 41).
            if let Some(c) = sample_character_icon(loadout.character(), lx - 21, ly - 19, 1) {
                return c;
            }
            if let Some(c) = sample_kart_icon(loadout.kart(), lx - 18, ly - 41, 1) {
                return c;
            }
            return PREVIEW_BG;
        }

        // Right controls (x: 58..146).
        if let Some(c) = draw_selector_box(
            58,
            16,
            88,
            13,
            loadout.character().name(),
            slot.controller().is_human()
                && slot.focus() == SelectRow::Character
                && !slot.is_ready(),
            lx,
            ly,
        ) {
            return c;
        }

        if let Some(c) = draw_selector_box(
            58,
            31,
            88,
            13,
            loadout.kart().short_name(),
            slot.controller().is_human() && slot.focus() == SelectRow::Kart && !slot.is_ready(),
            lx,
            ly,
        ) {
            return c;
        }

        // Tiny inline stat bar strip (y: 46..51).
        if let Some(c) = draw_mini_stat_strip(loadout, 58, 46, 88, lx, ly) {
            return c;
        }

        // Ready button (y: 53..66).
        let ready_text = if !slot.controller().is_human() {
            "CPU"
        } else {
            self.ready_button_text(slot)
        };
        if let Some(c) = draw_ready_button(
            58,
            53,
            88,
            13,
            ready_text,
            slot.controller().is_human() && slot.focus() == SelectRow::Ready && !slot.is_ready(),
            slot.is_ready() && slot.controller().is_human(),
            lx,
            ly,
        ) {
            return c;
        }

        CARD_BG
    }

    fn status_text(&self, slot: PlayerSelectSlot) -> &'static str {
        if !slot.controller().is_human() {
            return "CPU";
        }
        if slot.is_ready() {
            match self.language {
                LanguageTag::DE => "BEREIT!",
                _ => "READY!",
            }
        } else {
            match self.language {
                LanguageTag::DE => "WAEHLEN",
                _ => "PICKING",
            }
        }
    }

    fn ready_button_text(&self, slot: PlayerSelectSlot) -> &'static str {
        if slot.is_ready() {
            match self.language {
                LanguageTag::DE => "BEREIT!",
                _ => "READY!",
            }
        } else {
            match self.language {
                LanguageTag::DE => "BEREIT",
                _ => "READY",
            }
        }
    }
}

const fn player_tag(slot_idx: usize) -> &'static str {
    match slot_idx {
        0 => "P1",
        1 => "P2",
        2 => "P3",
        _ => "P4",
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_badge(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    bg: Color,
    text: &str,
    lx: i32,
    ly: i32,
    fg: Color,
) -> Option<Color> {
    if lx < x || lx >= x + w || ly < y || ly >= y + h {
        return None;
    }
    let ty = y + (h - 7).max(0) / 2;
    if let Some(c) = draw_centered_text(text, x, x + w, ty, lx, ly, fg) {
        return Some(c);
    }
    Some(bg)
}

#[allow(clippy::too_many_arguments)]
fn draw_selector_box(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    label: &str,
    focused: bool,
    lx: i32,
    ly: i32,
) -> Option<Color> {
    if lx < x || lx >= x + w || ly < y || ly >= y + h {
        return None;
    }
    let border = if focused {
        ROW_FOCUS_BORDER
    } else {
        CARD_BORDER
    };
    if lx == x || lx == x + w - 1 || ly == y || ly == y + h - 1 {
        return Some(border);
    }
    let ty = y + (h - 7).max(0) / 2;
    let arrow_color = if focused { TEXT_GOLD } else { TEXT_MUTED };
    if let Some(c) = draw_text("<", x + 3, ty, lx, ly, arrow_color) {
        return Some(c);
    }
    if let Some(c) = draw_text(">", x + w - 8, ty, lx, ly, arrow_color) {
        return Some(c);
    }
    let fg = if focused {
        TEXT_WHITE
    } else {
        Color::rgb(212, 224, 240)
    };
    if let Some(c) = draw_centered_text(label, x + 9, x + w - 9, ty, lx, ly, fg) {
        return Some(c);
    }
    Some(if focused { ROW_FOCUS_BG } else { ROW_BG })
}

#[allow(clippy::too_many_arguments)]
fn draw_ready_button(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    label: &str,
    focused: bool,
    ready: bool,
    lx: i32,
    ly: i32,
) -> Option<Color> {
    if lx < x || lx >= x + w || ly < y || ly >= y + h {
        return None;
    }
    let (bg, border, fg) = if ready {
        (READY_BG, READY_BORDER, TEXT_WHITE)
    } else if focused {
        (ROW_FOCUS_BG, TEXT_GOLD, TEXT_GOLD)
    } else {
        (ROW_BG, CARD_BORDER, TEXT_MUTED)
    };
    if lx == x || lx == x + w - 1 || ly == y || ly == y + h - 1 {
        return Some(border);
    }
    let ty = y + (h - 7).max(0) / 2;
    if let Some(c) = draw_centered_text(label, x + 2, x + w - 2, ty, lx, ly, fg) {
        return Some(c);
    }
    Some(bg)
}

fn draw_stat_bars(
    loadout: RacerLoadout,
    x: i32,
    y: i32,
    w: i32,
    lx: i32,
    ly: i32,
    language: LanguageTag,
) -> Option<Color> {
    if lx < x || lx >= x + w || ly < y || ly >= y + 32 {
        return None;
    }
    let stats = loadout.stats();
    let rows: [(&str, u8, Color); 3] = match language {
        LanguageTag::DE => [
            ("TMP", stats.speed_bars(), Color::rgb(78, 198, 255)),
            ("BES", stats.accel_bars(), Color::rgb(255, 206, 62)),
            ("DRF", stats.handling_bars(), Color::rgb(72, 224, 118)),
        ],
        _ => [
            ("SPD", stats.speed_bars(), Color::rgb(78, 198, 255)),
            ("ACC", stats.accel_bars(), Color::rgb(255, 206, 62)),
            ("DRF", stats.handling_bars(), Color::rgb(72, 224, 118)),
        ],
    };
    for (idx, (name, bars, fill)) in rows.iter().enumerate() {
        let ry = y + (idx as i32) * 11;
        if let Some(c) = draw_text(name, x, ry, lx, ly, TEXT_MUTED) {
            return Some(c);
        }
        let bar_x = x + 24;
        if ly > ry && ly < ry + 6 && lx >= bar_x {
            let rel = lx - bar_x;
            let seg = rel / 16;
            let in_seg = rel % 16;
            if seg < 5 && in_seg < 13 {
                return Some(if (seg as u8) < *bars {
                    *fill
                } else {
                    STAT_EMPTY
                });
            }
        }
    }
    None
}

fn draw_compact_stats(
    loadout: RacerLoadout,
    x: i32,
    y: i32,
    w: i32,
    lx: i32,
    ly: i32,
) -> Option<Color> {
    if lx < x || lx >= x + w || ly < y || ly >= y + 12 {
        return None;
    }
    let stats = loadout.stats();
    let cols = [
        ("S", stats.speed_bars(), Color::rgb(78, 198, 255)),
        ("A", stats.accel_bars(), Color::rgb(255, 206, 62)),
        ("D", stats.handling_bars(), Color::rgb(72, 224, 118)),
    ];
    for (idx, (tag, bars, fill)) in cols.iter().enumerate() {
        let cx = x + (idx as i32) * 44;
        if let Some(c) = draw_text(tag, cx, y + 2, lx, ly, TEXT_MUTED) {
            return Some(c);
        }
        let bx = cx + 8;
        if ly >= y + 3 && ly < y + 8 && lx >= bx {
            let rel = lx - bx;
            let seg = rel / 6;
            let in_seg = rel % 6;
            if seg < 5 && in_seg < 4 {
                return Some(if (seg as u8) < *bars {
                    *fill
                } else {
                    STAT_EMPTY
                });
            }
        }
    }
    None
}

fn draw_mini_stat_strip(
    loadout: RacerLoadout,
    x: i32,
    y: i32,
    w: i32,
    lx: i32,
    ly: i32,
) -> Option<Color> {
    if lx < x || lx >= x + w || ly < y || ly >= y + 4 {
        return None;
    }
    let stats = loadout.stats();
    let cols = [
        (stats.speed_bars(), Color::rgb(78, 198, 255)),
        (stats.accel_bars(), Color::rgb(255, 206, 62)),
        (stats.handling_bars(), Color::rgb(72, 224, 118)),
    ];
    for (idx, (bars, fill)) in cols.iter().enumerate() {
        let bx = x + (idx as i32) * 30;
        let rel = lx - bx;
        if (0..25).contains(&rel) {
            let seg = rel / 5;
            let in_seg = rel % 5;
            if seg < 5 && in_seg < 4 {
                return Some(if (seg as u8) < *bars {
                    *fill
                } else {
                    STAT_EMPTY
                });
            }
        }
    }
    None
}

fn draw_centered_text(
    text: &str,
    x0: i32,
    x1: i32,
    y: i32,
    lx: i32,
    ly: i32,
    color: Color,
) -> Option<Color> {
    let char_count = text.chars().count() as i32;
    let text_w = (char_count * 6 - 1).max(0);
    let tx = x0 + ((x1 - x0) - text_w) / 2;
    draw_text(text, tx, y, lx, ly, color)
}

fn draw_text(text: &str, x: i32, y: i32, lx: i32, ly: i32, color: Color) -> Option<Color> {
    let gy = ly - y;
    if !(0..7).contains(&gy) {
        return None;
    }
    let rel_x = lx - x;
    if rel_x < 0 {
        return None;
    }
    let idx = (rel_x / 6) as usize;
    let gx = (rel_x % 6) as u32;
    if gx >= 5 {
        return None;
    }
    let ch = text.chars().nth(idx)?;
    let glyph = PunctuationGlyphs::new(UppercaseAsciiGlyphs::new()).glyph(ch)?;
    if glyph.is_lit(gx, gy as u32) {
        Some(color)
    } else {
        None
    }
}

/// Crisp `16×18` pixel-art chibi badger portrait for each [`RacerCharacter`].
fn sample_character_icon(character: RacerCharacter, dx: i32, dy: i32, scale: i32) -> Option<Color> {
    if dx < 0 || dy < 0 {
        return None;
    }
    let u = dx / scale;
    let v = dy / scale;
    if !(0..16).contains(&u) || !(0..18).contains(&v) {
        return None;
    }
    let (suit, accent, fur_dark, fur_light) = character.palette();
    let outline = Color::rgb(18, 22, 32);
    let leather = Color::rgb(138, 84, 48);

    // Ears (v: 1..3)
    if (1..=3).contains(&v) && ((3..=5).contains(&u) || (10..=12).contains(&u)) {
        let is_edge = v == 1 || u == 3 || u == 12;
        return Some(if is_edge { outline } else { fur_dark });
    }

    // Head (v: 2..10, u: 3..12)
    if (2..=10).contains(&v) && (3..=12).contains(&u) {
        if (v == 2 || v == 10) && (u == 3 || u == 12) {
            return None;
        }
        if v == 2 || v == 10 || u == 3 || u == 12 {
            return Some(outline);
        }
        // Character-specific headgear!
        match character {
            RacerCharacter::Blitz => {
                // Aviator goggles on forehead (v: 3..4)
                if (3..=4).contains(&v) && ((4..=6).contains(&u) || (9..=11).contains(&u)) {
                    let lens = (u == 5 || u == 10) && v == 4;
                    return Some(if lens {
                        Color::rgb(154, 224, 255)
                    } else {
                        accent
                    });
                }
            }
            RacerCharacter::Frost => {
                // Glowing cyan cyber visor across eyes (v: 5..7)
                if (5..=7).contains(&v) && (4..=11).contains(&u) {
                    return Some(if v == 5 || v == 7 {
                        suit
                    } else if u == 6 || u == 9 {
                        Color::rgb(220, 252, 255)
                    } else {
                        accent
                    });
                }
            }
            RacerCharacter::Bramble => {
                // Retro leather pilot cap (v: 3..4)
                if (3..=4).contains(&v) && (4..=11).contains(&u) {
                    return Some(if v == 3 {
                        leather
                    } else {
                        Color::rgb(168, 108, 64)
                    });
                }
            }
            RacerCharacter::Tank => {
                // Full purple/gold racing helmet (v: 3..5) + dark shades (v: 6..7)
                if (3..=5).contains(&v) && (4..=11).contains(&u) {
                    return Some(if (7..=8).contains(&u) { accent } else { suit });
                }
                if (6..=7).contains(&v) && (5..=10).contains(&u) {
                    return Some(if v == 6 {
                        Color::rgb(52, 56, 68)
                    } else {
                        Color::rgb(32, 36, 46)
                    });
                }
            }
        }
        // Classic badger facial stripes + eyes + nose.
        if v == 6 && (u == 5 || u == 10) {
            return Some(outline);
        }
        if v == 8 && (u == 7 || u == 8) {
            return Some(outline);
        }
        let stripe = (4..=6).contains(&u) || (9..=11).contains(&u);
        return Some(if stripe && v <= 7 {
            fur_dark
        } else {
            fur_light
        });
    }

    // Scarf for Bramble (v: 10..11)
    if character == RacerCharacter::Bramble && v == 11 && (4..=11).contains(&u) {
        return Some(accent);
    }

    // Torso / racing jacket (v: 11..15, u: 4..11)
    if (11..=15).contains(&v) && (4..=11).contains(&u) {
        if u == 4 || u == 11 || v == 15 {
            return Some(outline);
        }
        if (7..=8).contains(&u) {
            return Some(accent);
        }
        return Some(suit);
    }

    // Boots (v: 16..17)
    if (16..=17).contains(&v) && ((4..=6).contains(&u) || (9..=11).contains(&u)) {
        return Some(if v == 17 { accent } else { fur_dark });
    }

    None
}

/// Crisp `22×14` pixel-art 3/4 kart icon for each [`KartVariant`].
fn sample_kart_icon(variant: KartVariant, dx: i32, dy: i32, scale: i32) -> Option<Color> {
    if dx < 0 || dy < 0 {
        return None;
    }
    let u = dx / scale;
    let v = dy / scale;
    if !(0..22).contains(&u) || !(0..14).contains(&v) {
        return None;
    }
    let (body, trim) = variant.colors();
    let outline = Color::rgb(16, 20, 30);
    let tire = Color::rgb(34, 38, 48);
    let rim = Color::rgb(212, 220, 232);
    let seat = Color::rgb(46, 52, 66);

    // Wheels (front-left and rear-right in 3/4 view).
    let front_wheel = (8..=12).contains(&v) && (2..=6).contains(&u);
    let rear_wheel = (7..=12).contains(&v) && (15..=20).contains(&u);
    if front_wheel || rear_wheel {
        let is_rim = ((9..=11).contains(&v) && (3..=5).contains(&u))
            || ((8..=11).contains(&v) && (16..=19).contains(&u));
        return Some(if is_rim {
            if variant == KartVariant::IronBadger || variant == KartVariant::ClassicPipe {
                trim
            } else {
                rim
            }
        } else {
            tire
        });
    }

    match variant {
        KartVariant::ClassicPipe => {
            // Exposed rear chrome engine + exhaust (u: 14..18, v: 4..6)
            if (4..=6).contains(&v) && (14..=18).contains(&u) {
                return Some(if v == 4 {
                    rim
                } else {
                    Color::rgb(122, 132, 148)
                });
            }
            // Seat back (u: 10..13, v: 3..7)
            if (3..=7).contains(&v) && (10..=13).contains(&u) {
                return Some(seat);
            }
            // Open tubular red/gold chassis (u: 3..17, v: 6..10)
            if (6..=10).contains(&v) && (3..=17).contains(&u) {
                if v == 6 || v == 10 || u == 3 || u == 17 {
                    return Some(outline);
                }
                if (6..=10).contains(&u) && v == 8 {
                    return Some(trim);
                }
                return Some(body);
            }
        }
        KartVariant::AeroBolt => {
            // Rear Formula wing (u: 15..20, v: 2..5)
            if (2..=4).contains(&v) && (15..=20).contains(&u) {
                return Some(if v == 2 { trim } else { body });
            }
            // Cockpit seat (u: 10..13, v: 4..7)
            if (4..=7).contains(&v) && (10..=13).contains(&u) {
                return Some(seat);
            }
            // Sleek pointed Formula nose + low body (u: 1..18, v: 6..10)
            if (6..=10).contains(&v) && (1..=18).contains(&u) {
                if v == 6 && u < 6 {
                    return None;
                }
                if v == 7 && u < 3 {
                    return None;
                }
                if v == 10 || u == 18 {
                    return Some(outline);
                }
                if v == 8 && (4..=15).contains(&u) {
                    return Some(trim);
                }
                return Some(body);
            }
        }
        KartVariant::TrailBuggy => {
            // Off-road roll cage arch (u: 8..16, v: 2..6)
            if (2..=6).contains(&v) && (8..=16).contains(&u) {
                let cage = v == 2 || u == 8 || u == 16;
                if cage {
                    return Some(Color::rgb(138, 152, 168));
                }
                if (10..=13).contains(&u) && v >= 4 {
                    return Some(seat);
                }
            }
            // Twin fog lights (u: 3..4, v: 6..7)
            if (6..=7).contains(&v) && (3..=4).contains(&u) {
                return Some(trim);
            }
            // Compact high-clearance buggy body (u: 4..17, v: 6..10)
            if (6..=10).contains(&v) && (4..=17).contains(&u) {
                if v == 6 || v == 10 || u == 4 || u == 17 {
                    return Some(outline);
                }
                if v == 8 && (6..=14).contains(&u) {
                    return Some(trim);
                }
                return Some(body);
            }
        }
        KartVariant::IronBadger => {
            // Dual chrome exhaust stacks (u: 16..18, v: 2..5)
            if (2..=5).contains(&v) && (16..=18).contains(&u) {
                return Some(rim);
            }
            // Heavy seat & windshield bar (u: 9..14, v: 3..6)
            if (3..=6).contains(&v) && (9..=14).contains(&u) {
                return Some(if v == 3 { trim } else { seat });
            }
            // Front armored bumper grille (u: 1..4, v: 7..10)
            if (7..=10).contains(&v) && (1..=4).contains(&u) {
                return Some(if (v & 1) == 0 {
                    rim
                } else {
                    Color::rgb(98, 106, 122)
                });
            }
            // Wide purple/gold muscle chassis (u: 4..18, v: 5..10)
            if (5..=10).contains(&v) && (4..=18).contains(&u) {
                if v == 5 || v == 10 || u == 18 {
                    return Some(outline);
                }
                if (v == 6 && (6..=10).contains(&u)) || (v == 8 && (5..=15).contains(&u)) {
                    return Some(trim);
                }
                return Some(body);
            }
        }
    }

    None
}
