//! Immutable domain value objects for **Burnt Badger** (`#![no_std]`, `#![forbid(unsafe_code)]`):
//! - 8 playable Badger Chefs ([`ChefCharacter`]) with distinct palettes.
//! - Ingredients, plated dishes, tools ([`CarryItem`], [`DishKind`]), and [`OrderTicket`].
//! - Persistent [`CampaignProgress`] with versioned binary wire codec for `badger-store`.

use badger_compositor::Color;

/// Maximum simultaneous local players (`P1..P4`).
pub const MAX_PLAYERS: usize = 4;

/// Total number of handcrafted kitchens on the overworld level map.
pub const LEVEL_COUNT: usize = 8;

/// Maximum simultaneously active customer order tickets.
pub const MAX_ORDERS: usize = 4;

/// 8-byte wire magic identifying a serialized [`CampaignProgress`] record (`v1`).
const PROGRESS_MAGIC: [u8; 8] = *b"BRNTBG01";
/// Supported binary wire format version for [`CampaignProgress`].
const PROGRESS_VERSION: u16 = 1;
/// Exact encoded byte length of one [`CampaignProgress`] record:
/// `8 (magic) + 2 (version) + 8 (stars) + 16 (best_scores) = 34` bytes.
pub const PROGRESS_WIRE_BYTES: usize = 34;

/// Cardinal facing direction for chefs and conveyor belts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Facing {
    Up = 0,
    #[default]
    Down = 1,
    Left = 2,
    Right = 3,
}

impl Facing {
    /// Unit tile offset `(dx, dy)` in this direction.
    #[must_use]
    pub const fn delta(self) -> (i32, i32) {
        match self {
            Self::Up => (0, -1),
            Self::Down => (0, 1),
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
        }
    }
}

/// Visual color palette for one playable Badger Chef.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChefPalette {
    pub hat: Color,
    pub apron: Color,
    pub accent: Color,
}

/// Playable Badger Chef roster (8 distinct characters selectable by `P1..P4`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ChefCharacter {
    #[default]
    Bruno = 0,
    Marta = 1,
    Otto = 2,
    Luna = 3,
    Pippin = 4,
    Rex = 5,
    Zara = 6,
    Barnaby = 7,
}

impl ChefCharacter {
    /// Total selectable chef count.
    pub const COUNT: usize = 8;

    /// Ordered roster for cycling in character select.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Bruno,
        Self::Marta,
        Self::Otto,
        Self::Luna,
        Self::Pippin,
        Self::Rex,
        Self::Zara,
        Self::Barnaby,
    ];

    /// Converts an index `0..COUNT` into a [`ChefCharacter`] (wrapping modulo `COUNT`).
    #[must_use]
    pub const fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::COUNT]
    }

    /// Zero-based roster index (`0..8`).
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Next character in roster order.
    #[must_use]
    pub const fn next(self) -> Self {
        Self::from_index(self.index() + 1)
    }

    /// Previous character in roster order.
    #[must_use]
    pub const fn prev(self) -> Self {
        Self::from_index((self.index() + Self::COUNT - 1) % Self::COUNT)
    }

    /// Short uppercase display name for character cards and HUD.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bruno => "BRUNO",
            Self::Marta => "MARTA",
            Self::Otto => "OTTO",
            Self::Luna => "LUNA",
            Self::Pippin => "PIPPIN",
            Self::Rex => "REX",
            Self::Zara => "ZARA",
            Self::Barnaby => "BARNABY",
        }
    }

    /// Short chef specialty tagline.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Bruno => "HEAD CHEF",
            Self::Marta => "PASTRY PRO",
            Self::Otto => "GRILL ACE",
            Self::Luna => "SOUS CHEF",
            Self::Pippin => "SOUP WHIZ",
            Self::Rex => "BURGER BOSS",
            Self::Zara => "SPICE QUEEN",
            Self::Barnaby => "BBQ BADGER",
        }
    }

    /// Distinct hat, apron, and accent colors so all 4 chefs stand out in hectic kitchens.
    #[must_use]
    pub const fn palette(self) -> ChefPalette {
        match self {
            Self::Bruno => ChefPalette {
                hat: Color::rgb(0xF6, 0xF8, 0xFC),
                apron: Color::rgb(0xE0, 0x34, 0x3E),
                accent: Color::rgb(0xFF, 0xD2, 0x3F),
            },
            Self::Marta => ChefPalette {
                hat: Color::rgb(0xFF, 0xB8, 0xD4),
                apron: Color::rgb(0xD8, 0x2E, 0x7A),
                accent: Color::rgb(0xFF, 0xE6, 0x6D),
            },
            Self::Otto => ChefPalette {
                hat: Color::rgb(0xFF, 0x78, 0x22),
                apron: Color::rgb(0x2E, 0x34, 0x42),
                accent: Color::rgb(0xFF, 0xB8, 0x24),
            },
            Self::Luna => ChefPalette {
                hat: Color::rgb(0x36, 0xE2, 0xF8),
                apron: Color::rgb(0x1E, 0x4E, 0x9C),
                accent: Color::rgb(0xA6, 0xF4, 0xFF),
            },
            Self::Pippin => ChefPalette {
                hat: Color::rgb(0x64, 0xE8, 0x78),
                apron: Color::rgb(0x1E, 0x7C, 0x44),
                accent: Color::rgb(0xD8, 0xFF, 0x76),
            },
            Self::Rex => ChefPalette {
                hat: Color::rgb(0xFF, 0x44, 0x44),
                apron: Color::rgb(0xF2, 0xE2, 0xB8),
                accent: Color::rgb(0x38, 0xB0, 0x4A),
            },
            Self::Zara => ChefPalette {
                hat: Color::rgb(0xC2, 0x6C, 0xFF),
                apron: Color::rgb(0x6A, 0x22, 0x9E),
                accent: Color::rgb(0xFF, 0x84, 0xD8),
            },
            Self::Barnaby => ChefPalette {
                hat: Color::rgb(0xF6, 0xB8, 0x36),
                apron: Color::rgb(0x2E, 0x68, 0xA8),
                accent: Color::rgb(0xFF, 0x6E, 0x30),
            },
        }
    }
}

/// Raw ingredient supplied by kitchen crates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Ingredient {
    Lettuce = 0,
    Tomato = 1,
    Onion = 2,
    Meat = 3,
    Bun = 4,
    Cheese = 5,
}

impl Ingredient {
    /// Whether this ingredient must be chopped on a cutting board before plating or cooking.
    #[must_use]
    pub const fn needs_chopping(self) -> bool {
        matches!(
            self,
            Self::Lettuce | Self::Tomato | Self::Onion | Self::Meat
        )
    }

    /// Primary color used for crate icons and sprites.
    #[must_use]
    pub const fn color(self) -> Color {
        match self {
            Self::Lettuce => Color::rgb(0x48, 0xCE, 0x52),
            Self::Tomato => Color::rgb(0xE8, 0x36, 0x36),
            Self::Onion => Color::rgb(0xE4, 0xB2, 0x58),
            Self::Meat => Color::rgb(0xC8, 0x4E, 0x48),
            Self::Bun => Color::rgb(0xE6, 0xA8, 0x56),
            Self::Cheese => Color::rgb(0xFF, 0xD8, 0x2E),
        }
    }
}

// Plate bitmask flags (fits in a single `u8`).
pub const MASK_LETTUCE: u8 = 1 << 0;
pub const MASK_TOMATO: u8 = 1 << 1;
pub const MASK_BUN: u8 = 1 << 2;
pub const MASK_PATTY: u8 = 1 << 3;
pub const MASK_CHEESE: u8 = 1 << 4;
pub const MASK_TOMATO_SOUP: u8 = 1 << 5;
pub const MASK_ONION_SOUP: u8 = 1 << 6;

/// Complete recipe requested on a customer [`OrderTicket`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DishKind {
    /// Chopped Lettuce + Chopped Tomato.
    GardenSalad = 0,
    /// Boiled Tomato Soup.
    TomatoSoup = 1,
    /// Boiled Onion Soup.
    OnionSoup = 2,
    /// Bun + Cooked Patty.
    ClassicBurger = 3,
    /// Bun + Cooked Patty + Cheese.
    CheeseBurger = 4,
    /// Bun + Cooked Patty + Lettuce + Tomato.
    DeluxeBurger = 5,
}

impl DishKind {
    /// Exact plate bitmask required to fulfill this dish.
    #[must_use]
    pub const fn required_mask(self) -> u8 {
        match self {
            Self::GardenSalad => MASK_LETTUCE | MASK_TOMATO,
            Self::TomatoSoup => MASK_TOMATO_SOUP,
            Self::OnionSoup => MASK_ONION_SOUP,
            Self::ClassicBurger => MASK_BUN | MASK_PATTY,
            Self::CheeseBurger => MASK_BUN | MASK_PATTY | MASK_CHEESE,
            Self::DeluxeBurger => MASK_BUN | MASK_PATTY | MASK_LETTUCE | MASK_TOMATO,
        }
    }

    /// Base points awarded when this dish is served before time expires.
    #[must_use]
    pub const fn base_points(self) -> u16 {
        match self {
            Self::GardenSalad => 40,
            Self::TomatoSoup | Self::OnionSoup => 50,
            Self::ClassicBurger => 60,
            Self::CheeseBurger => 75,
            Self::DeluxeBurger => 95,
        }
    }

    /// Patience window (in simulation ticks at 20 Hz) before the customer walks out.
    #[must_use]
    pub const fn patience_ticks(self) -> u16 {
        match self {
            Self::GardenSalad => 700,                  // 35s
            Self::TomatoSoup | Self::OnionSoup => 800, // 40s
            Self::ClassicBurger => 840,                // 42s
            Self::CheeseBurger => 900,                 // 45s
            Self::DeluxeBurger => 1000,                // 50s
        }
    }

    /// Short uppercase label shown on order tickets and level cards.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::GardenSalad => "SALAD",
            Self::TomatoSoup => "T-SOUP",
            Self::OnionSoup => "O-SOUP",
            Self::ClassicBurger => "BURGER",
            Self::CheeseBurger => "CHZ-BG",
            Self::DeluxeBurger => "DLX-BG",
        }
    }

    /// Accent color for the top stripe of this order ticket.
    #[must_use]
    pub const fn accent(self) -> Color {
        match self {
            Self::GardenSalad => Color::rgb(0x48, 0xCE, 0x52),
            Self::TomatoSoup => Color::rgb(0xF0, 0x48, 0x3A),
            Self::OnionSoup => Color::rgb(0xE8, 0xB8, 0x4A),
            Self::ClassicBurger => Color::rgb(0xD8, 0x84, 0x38),
            Self::CheeseBurger => Color::rgb(0xFF, 0xD4, 0x2E),
            Self::DeluxeBurger => Color::rgb(0xFF, 0x5E, 0x88),
        }
    }

    /// Raw ingredients displayed as recipe icons on customer order tickets.
    #[must_use]
    pub const fn ingredients(self) -> &'static [Ingredient] {
        match self {
            Self::GardenSalad => &[Ingredient::Lettuce, Ingredient::Tomato],
            Self::TomatoSoup => &[Ingredient::Tomato],
            Self::OnionSoup => &[Ingredient::Onion],
            Self::ClassicBurger => &[Ingredient::Bun, Ingredient::Meat],
            Self::CheeseBurger => &[Ingredient::Bun, Ingredient::Meat, Ingredient::Cheese],
            Self::DeluxeBurger => &[
                Ingredient::Bun,
                Ingredient::Meat,
                Ingredient::Lettuce,
                Ingredient::Tomato,
            ],
        }
    }
}

/// Compact 2-byte item that can be held by a chef or placed on a counter/station tile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CarryItem {
    #[default]
    None,
    Raw(Ingredient),
    Chopped(Ingredient),
    CookedPatty,
    TomatoSoup,
    OnionSoup,
    BurntMess,
    DirtyPlate,
    /// Clean plate (`mask == 0`) or plated dish (`mask != 0`).
    Plate(u8),
    /// Handheld fire extinguisher used to put out stove fires.
    Extinguisher,
}

impl CarryItem {
    /// Returns the bitmask flag if this item can be plated directly onto a clean/partial plate.
    #[must_use]
    pub const fn plate_bit(self) -> Option<u8> {
        match self {
            Self::Chopped(Ingredient::Lettuce) => Some(MASK_LETTUCE),
            Self::Chopped(Ingredient::Tomato) => Some(MASK_TOMATO),
            Self::Raw(Ingredient::Bun) => Some(MASK_BUN),
            Self::Raw(Ingredient::Cheese) => Some(MASK_CHEESE),
            Self::CookedPatty => Some(MASK_PATTY),
            Self::TomatoSoup => Some(MASK_TOMATO_SOUP),
            Self::OnionSoup => Some(MASK_ONION_SOUP),
            _ => None,
        }
    }

    /// Whether this item can be placed onto a stove to cook.
    #[must_use]
    pub const fn is_cookable(self) -> bool {
        matches!(
            self,
            Self::Chopped(Ingredient::Meat)
                | Self::Chopped(Ingredient::Tomato)
                | Self::Chopped(Ingredient::Onion)
        )
    }

    /// Resulting cooked item once stove cooking finishes.
    #[must_use]
    pub const fn cooked_result(self) -> Option<Self> {
        match self {
            Self::Chopped(Ingredient::Meat) => Some(Self::CookedPatty),
            Self::Chopped(Ingredient::Tomato) => Some(Self::TomatoSoup),
            Self::Chopped(Ingredient::Onion) => Some(Self::OnionSoup),
            _ => None,
        }
    }

    /// Whether this item is already cooked food that will burn if left on a hot stove.
    #[must_use]
    pub const fn is_burnable_on_stove(self) -> bool {
        matches!(self, Self::CookedPatty | Self::TomatoSoup | Self::OnionSoup)
    }

    /// Attempts to combine `other` onto `self` (either `self` or `other` being a [`CarryItem::Plate`]).
    /// Returns `Some(combined_plate)` when the ingredients form a valid partial or complete dish.
    #[must_use]
    pub const fn try_combine(self, other: Self) -> Option<Self> {
        let (base_mask, added_bit) = match (self, other) {
            (Self::Plate(mask), item) => match item.plate_bit() {
                Some(bit) => (mask, bit),
                None => return None,
            },
            (item, Self::Plate(mask)) => match item.plate_bit() {
                Some(bit) => (mask, bit),
                None => return None,
            },
            _ => return None,
        };

        if (base_mask & added_bit) != 0 {
            return None;
        }
        let next = base_mask | added_bit;
        // Soups cannot be mixed with solid ingredients.
        let has_soup = (next & (MASK_TOMATO_SOUP | MASK_ONION_SOUP)) != 0;
        let has_solid =
            (next & (MASK_LETTUCE | MASK_TOMATO | MASK_BUN | MASK_PATTY | MASK_CHEESE)) != 0;
        if has_soup && has_solid {
            return None;
        }
        if (next & MASK_TOMATO_SOUP) != 0 && (next & MASK_ONION_SOUP) != 0 {
            return None;
        }
        Some(Self::Plate(next))
    }
}

/// Active customer order displayed along the top HUD bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrderTicket {
    pub dish: DishKind,
    pub remaining_ticks: u16,
    pub max_ticks: u16,
}

impl OrderTicket {
    /// Creates a fresh order ticket for `dish`.
    #[must_use]
    pub const fn new(dish: DishKind) -> Self {
        let max_ticks = dish.patience_ticks();
        Self {
            dish,
            remaining_ticks: max_ticks,
            max_ticks,
        }
    }

    /// Remaining patience percentage (`0..=100`).
    #[must_use]
    pub const fn patience_percent(self) -> u8 {
        if self.max_ticks == 0 {
            return 0;
        }
        ((self.remaining_ticks as u32 * 100) / self.max_ticks as u32) as u8
    }
}

/// High-level screen phase of [`crate::BurntBadgerSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// 1–4 player Badger Chef character selection lobby.
    CharacterSelect,
    /// Interactive overworld level map with drivable foodtruck & star progression.
    WorldMap,
    /// Live co-op kitchen shift.
    Kitchen,
    /// Kitchen paused (`Start` / `P`).
    Paused,
    /// Post-shift score & star summary (`0..3` stars earned).
    RoundSummary,
}

/// Persistent campaign progression across all 8 kitchens on the overworld map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CampaignProgress {
    stars: [u8; LEVEL_COUNT],
    best_scores: [u16; LEVEL_COUNT],
}

impl CampaignProgress {
    /// Empty starting campaign (0 stars; Level 1-1 unlocked by default).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            stars: [0; LEVEL_COUNT],
            best_scores: [0; LEVEL_COUNT],
        }
    }

    /// Stars earned (`0..=3`) for `level_index`.
    #[must_use]
    pub const fn stars_for(self, level_index: usize) -> u8 {
        if level_index < LEVEL_COUNT {
            self.stars[level_index]
        } else {
            0
        }
    }

    /// Best score recorded for `level_index`.
    #[must_use]
    pub const fn best_score_for(self, level_index: usize) -> u16 {
        if level_index < LEVEL_COUNT {
            self.best_scores[level_index]
        } else {
            0
        }
    }

    /// Total campaign stars earned across all 8 levels (`0..=24`).
    #[must_use]
    pub const fn total_stars(self) -> u8 {
        let mut sum = 0u8;
        let mut i = 0;
        while i < LEVEL_COUNT {
            sum = sum.saturating_add(self.stars[i]);
            i += 1;
        }
        sum
    }

    /// Records a completed shift result, keeping the highest star rating and best score.
    /// Returns `true` if either stars or best score improved.
    pub fn record_result(&mut self, level_index: usize, stars: u8, score: u16) -> bool {
        if level_index >= LEVEL_COUNT {
            return false;
        }
        let clamped_stars = if stars > 3 { 3 } else { stars };
        let mut changed = false;
        if clamped_stars > self.stars[level_index] {
            self.stars[level_index] = clamped_stars;
            changed = true;
        }
        if score > self.best_scores[level_index] {
            self.best_scores[level_index] = score;
            changed = true;
        }
        changed
    }

    /// Encodes progress into the versioned `34`-byte wire format for `badger-store`.
    #[must_use]
    pub fn encode(self) -> [u8; PROGRESS_WIRE_BYTES] {
        let mut out = [0u8; PROGRESS_WIRE_BYTES];
        out[..8].copy_from_slice(&PROGRESS_MAGIC);
        out[8..10].copy_from_slice(&PROGRESS_VERSION.to_le_bytes());
        out[10..18].copy_from_slice(&self.stars);
        let mut i = 0;
        while i < LEVEL_COUNT {
            let bytes = self.best_scores[i].to_le_bytes();
            out[18 + i * 2] = bytes[0];
            out[18 + i * 2 + 1] = bytes[1];
            i += 1;
        }
        out
    }

    /// Decodes a persisted [`CampaignProgress`] blob, returning `None` on invalid header/data.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != PROGRESS_WIRE_BYTES || bytes[..8] != PROGRESS_MAGIC {
            return None;
        }
        if u16::from_le_bytes([bytes[8], bytes[9]]) != PROGRESS_VERSION {
            return None;
        }
        let mut stars = [0u8; LEVEL_COUNT];
        let mut i = 0;
        while i < LEVEL_COUNT {
            if bytes[10 + i] > 3 {
                return None;
            }
            stars[i] = bytes[10 + i];
            i += 1;
        }
        let mut best_scores = [0u16; LEVEL_COUNT];
        i = 0;
        while i < LEVEL_COUNT {
            best_scores[i] = u16::from_le_bytes([bytes[18 + i * 2], bytes[18 + i * 2 + 1]]);
            i += 1;
        }
        Some(Self { stars, best_scores })
    }
}
