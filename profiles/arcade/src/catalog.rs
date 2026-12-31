//! Game catalog, immutable game metadata, procedural zero-heap cover art, and deterministic
//! live gameplay screenshot snapshots for the Badger Arcade TV desktop.

use astro_badger::{
    AstroBadgerSession, ASTRO_BADGER_SURFACE_ID, SURFACE_HEIGHT as ASTRO_BADGER_H,
    SURFACE_WIDTH as ASTRO_BADGER_W,
};
use badger_abi::LanguageTag;
use badger_alpine::{
    BadgerAlpineSession, CourseId as AlpineCourseId, BADGER_ALPINE_SURFACE_ID,
    SURFACE_HEIGHT as BADGER_ALPINE_H, SURFACE_WIDTH as BADGER_ALPINE_W,
};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GlyphMap, MediaSurfaceSource, UppercaseAsciiGlyphs,
};
use badger_cycles::{
    BadgerCyclesSession, BADGER_CYCLES_SURFACE_ID, SURFACE_HEIGHT as BADGER_CYCLES_H,
    SURFACE_WIDTH as BADGER_CYCLES_W,
};
use badger_dig::{
    BadgerDigSession, BADGER_DIG_SURFACE_ID, SURFACE_HEIGHT as BADGER_DIG_H,
    SURFACE_WIDTH as BADGER_DIG_W,
};
use badger_fall::{
    BadgerFallSession, PieceKind, Rotation, BADGER_FALL_SURFACE_ID,
    SURFACE_HEIGHT as BADGER_FALL_H, SURFACE_WIDTH as BADGER_FALL_W,
};
use badger_kart::{
    BadgerKartSession, TrackId, BADGER_KART_SURFACE_ID, STEP_INTERVAL_MS as BADGER_KART_STEP_MS,
    SURFACE_HEIGHT as BADGER_KART_H, SURFACE_WIDTH as BADGER_KART_W,
};
use badger_maze::{
    BadgerMazeSession, BADGER_MAZE_SURFACE_ID, SURFACE_HEIGHT as BADGER_MAZE_H,
    SURFACE_WIDTH as BADGER_MAZE_W,
};
use badger_smash::{
    BadgerSmashSession, BADGER_SMASH_SURFACE_ID, SURFACE_HEIGHT as BADGER_SMASH_H,
    SURFACE_WIDTH as BADGER_SMASH_W,
};
use badger_sunset::{
    BadgerSunsetSession, StageNode as SunsetStageNode, BADGER_SUNSET_SURFACE_ID,
    SURFACE_HEIGHT as BADGER_SUNSET_H, SURFACE_WIDTH as BADGER_SUNSET_W,
};
use badger_zero::{
    BadgerZeroSession, TrackId as ZeroTrackId, BADGER_ZERO_SURFACE_ID,
    SURFACE_HEIGHT as BADGER_ZERO_H, SURFACE_WIDTH as BADGER_ZERO_W,
};
use bomber_badger::{
    BomberBadgerSession, BOMBER_BADGER_SURFACE_ID, SURFACE_HEIGHT as BOMBER_BADGER_H,
    SURFACE_WIDTH as BOMBER_BADGER_W,
};
use burnt_badger::{
    BurntBadgerSession, CampaignProgress, BURNT_BADGER_SURFACE_ID,
    SURFACE_HEIGHT as BURNT_BADGER_H, SURFACE_WIDTH as BURNT_BADGER_W,
};
use super_badger::{
    StageId as SuperBadgerStageId, SuperBadgerSession, SUPER_BADGER_SURFACE_ID,
    SURFACE_HEIGHT as SUPER_BADGER_H, SURFACE_WIDTH as SUPER_BADGER_W,
};
use tomb_badger::{
    ChamberId as TombChamberId, TombBadgerSession, SURFACE_HEIGHT as TOMB_BADGER_H,
    SURFACE_WIDTH as TOMB_BADGER_W, TOMB_BADGER_SURFACE_ID,
};

/// Procedural cover art width in pixels (16:10 box-art ratio).
pub const COVER_WIDTH: u32 = 240;
/// Procedural cover art height in pixels (16:10 box-art ratio).
pub const COVER_HEIGHT: u32 = 150;
/// Number of gameplay preview screenshots shown for the selected game tile.
pub const SCREENSHOT_COUNT: usize = 3;

/// Stable cover art surface ID for Badger Maze (`"BMCV"`).
pub const BADGER_MAZE_COVER_ID: u32 = 0x424D_4356;
/// Stable cover art surface ID for Bomber Badger (`"BCVR"`).
pub const BOMBER_BADGER_COVER_ID: u32 = 0x4243_5652;
/// Stable cover art surface ID for Badger Fall (`"BFCV"`).
pub const BADGER_FALL_COVER_ID: u32 = 0x4246_4356;
/// Stable cover art surface ID for Badger Kart (`"BKCV"`).
pub const BADGER_KART_COVER_ID: u32 = 0x424B_4356;
/// Stable cover art surface ID for Astro Badger (`"ABCV"`).
pub const ASTRO_BADGER_COVER_ID: u32 = 0x4142_4356;
/// Stable cover art surface ID for Badger Dig (`"BDCV"`).
pub const BADGER_DIG_COVER_ID: u32 = 0x4244_4356;
/// Stable cover art surface ID for Badger Cycles (`"BYCV"`).
pub const BADGER_CYCLES_COVER_ID: u32 = 0x4259_4356;
/// Stable cover art surface ID for Badger Smash (`"BSCV"`).
pub const BADGER_SMASH_COVER_ID: u32 = 0x4253_4356;
/// Stable cover art surface ID for Super Badger (`"SBCV"`).
pub const SUPER_BADGER_COVER_ID: u32 = 0x5342_4356;
/// Stable cover art surface ID for Badger Alpine (`"BACV"`).
pub const BADGER_ALPINE_COVER_ID: u32 = 0x4241_4356;
/// Stable cover art surface ID for Burnt Badger (`"BUCV"`).
pub const BURNT_BADGER_COVER_ID: u32 = 0x4255_4356;
/// Stable cover art surface ID for Badger Sunset (`"BSUC"`).
pub const BADGER_SUNSET_COVER_ID: u32 = 0x4253_5543;
/// Stable cover art surface ID for Tomb Badger (`"TBGC"`).
pub const TOMB_BADGER_COVER_ID: u32 = 0x5442_4743;
/// Stable cover art surface ID for Badger Zero (`"BZRC"`).
pub const BADGER_ZERO_COVER_ID: u32 = 0x425A_5243;

/// Unique identifier for a game installed in the console launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GameId {
    /// Classic arcade maze chase (`badger-maze`).
    BadgerMaze,
    /// Classic 2D 16-bit 4-player arena battle (`bomber-badger`).
    BomberBadger,
    /// Falling-block arcade puzzle (`badger-fall`).
    BadgerFall,
    /// SNES Mode-7 4-player splitscreen kart racer (`badger-kart`).
    BadgerKart,
    /// Neon vector space shooter (`astro-badger`).
    AstroBadger,
    /// Subterranean gem & boulder action-puzzle (`badger-dig`).
    BadgerDig,
    /// 4-player neon light-cycle arena (`badger-cycles`).
    BadgerCycles,
    /// High-speed arcade disc & power-smash arena (`badger-smash`).
    BadgerSmash,
    /// SNES 16-bit Super Mario World-style side-scrolling platformer (`super-badger`).
    SuperBadger,
    /// 3D pseudo-3D alpine downhill skiing racer (`badger-alpine`).
    BadgerAlpine,
    /// 1–4 player co-op kitchen chaos with overworld level map (`burnt-badger`).
    BurntBadger,
    /// Super-Scaler 3D coastal sunset arcade racer with branching stages & 80s car radio
    /// (`badger-sunset`).
    BadgerSunset,
    /// Flat-shaded low-poly 3D Tomb Raider 1 inspired temple adventure (`tomb-badger`).
    TombBadger,
    /// SNES Mode-7 4-player splitscreen anti-gravity high-speed racer (`badger-zero`).
    BadgerZero,
}

impl GameId {
    /// Ordered list of all built-in games in the console launcher.
    pub const ALL: [Self; 14] = [
        Self::BadgerMaze,
        Self::BomberBadger,
        Self::BadgerFall,
        Self::BadgerKart,
        Self::AstroBadger,
        Self::BadgerDig,
        Self::BadgerCycles,
        Self::BadgerSmash,
        Self::SuperBadger,
        Self::BadgerAlpine,
        Self::BurntBadger,
        Self::BadgerSunset,
        Self::TombBadger,
        Self::BadgerZero,
    ];

    /// Immutable English display metadata for this game.
    #[must_use]
    pub const fn metadata(self) -> GameMetadata {
        match self {
            Self::BadgerMaze => GameMetadata::new(
                self,
                "BADGER MAZE",
                "ARCADE  ·  1 PLAYER",
                "EAT EVERY PELLET AND OUTSMART THE BUGS",
                Color::rgb(0xFF, 0xD2, 0x1E),
                BADGER_MAZE_COVER_ID,
                BADGER_MAZE_SURFACE_ID,
                BADGER_MAZE_W as u32,
                BADGER_MAZE_H as u32,
            ),
            Self::BomberBadger => GameMetadata::new(
                self,
                "BOMBER BADGER",
                "ACTION  ·  1-4 PLAYERS",
                "DROP BOMBS AND BE THE LAST BADGER STANDING",
                Color::rgb(0xFF, 0x6A, 0x24),
                BOMBER_BADGER_COVER_ID,
                BOMBER_BADGER_SURFACE_ID,
                BOMBER_BADGER_W,
                BOMBER_BADGER_H,
            ),
            Self::BadgerFall => GameMetadata::new(
                self,
                "BADGER FALL",
                "PUZZLE  ·  1 PLAYER",
                "STACK FALLING BLOCKS AND CLEAR COMPLETE ROWS",
                Color::rgb(0x28, 0xD8, 0xFF),
                BADGER_FALL_COVER_ID,
                BADGER_FALL_SURFACE_ID,
                BADGER_FALL_W,
                BADGER_FALL_H,
            ),
            Self::BadgerKart => GameMetadata::new(
                self,
                "BADGER KART",
                "RACING  ·  1-4 PLAYERS",
                "MODE-7 DRIFT RACING AND 4P SPLITSCREEN GRAND PRIX",
                Color::rgb(0xF0, 0x38, 0x38),
                BADGER_KART_COVER_ID,
                BADGER_KART_SURFACE_ID,
                BADGER_KART_W,
                BADGER_KART_H,
            ),
            Self::AstroBadger => GameMetadata::new(
                self,
                "ASTRO BADGER",
                "SHOOTER  ·  1-2 PLAYERS",
                "BLAST NEON ASTEROIDS AND SURVIVE DEEP SPACE WAVES",
                Color::rgb(0x48, 0xE8, 0xFF),
                ASTRO_BADGER_COVER_ID,
                ASTRO_BADGER_SURFACE_ID,
                ASTRO_BADGER_W,
                ASTRO_BADGER_H,
            ),
            Self::BadgerDig => GameMetadata::new(
                self,
                "BADGER DIG",
                "ADVENTURE  ·  1 PLAYER",
                "TUNNEL FOR DIAMONDS AND OUTSMART FALLING BOULDERS",
                Color::rgb(0xE8, 0xA8, 0x38),
                BADGER_DIG_COVER_ID,
                BADGER_DIG_SURFACE_ID,
                BADGER_DIG_W,
                BADGER_DIG_H,
            ),
            Self::BadgerCycles => GameMetadata::new(
                self,
                "BADGER CYCLES",
                "ARENA  ·  1-4 PLAYERS",
                "OUTRIDE NEON LIGHT TRAILS IN A 4-PLAYER CYBER ARENA",
                Color::rgb(0xFF, 0x3C, 0x9E),
                BADGER_CYCLES_COVER_ID,
                BADGER_CYCLES_SURFACE_ID,
                BADGER_CYCLES_W,
                BADGER_CYCLES_H,
            ),
            Self::BadgerSmash => GameMetadata::new(
                self,
                "BADGER SMASH",
                "SPORTS  ·  1-2 PLAYERS",
                "UNLEASH CURVED POWER SMASHES IN A NEON DISC ARENA",
                Color::rgb(0x52, 0xFF, 0x7A),
                BADGER_SMASH_COVER_ID,
                BADGER_SMASH_SURFACE_ID,
                BADGER_SMASH_W,
                BADGER_SMASH_H,
            ),
            Self::SuperBadger => GameMetadata::new(
                self,
                "SUPER BADGER",
                "PLATFORM  ·  1 PLAYER",
                "EXPLORE A BRANCHING 16-BIT WORLD MAP ACROSS 8 COURSES",
                Color::rgb(0x38, 0xD8, 0x58),
                SUPER_BADGER_COVER_ID,
                SUPER_BADGER_SURFACE_ID,
                SUPER_BADGER_W,
                SUPER_BADGER_H,
            ),
            Self::BadgerAlpine => GameMetadata::new(
                self,
                "BADGER ALPINE",
                "SPORTS  ·  1 PLAYER",
                "CARVE 3D ALPINE SLOPES AND RACE TO THE FINISH",
                Color::rgb(0x38, 0xD8, 0xFF),
                BADGER_ALPINE_COVER_ID,
                BADGER_ALPINE_SURFACE_ID,
                BADGER_ALPINE_W,
                BADGER_ALPINE_H,
            ),
            Self::BurntBadger => GameMetadata::new(
                self,
                "BURNT BADGER",
                "CO-OP  ·  1-4 PLAYERS",
                "COOK TOGETHER, PUT OUT FIRES, CONQUER THE MAP",
                Color::rgb(0xFF, 0x74, 0x26),
                BURNT_BADGER_COVER_ID,
                BURNT_BADGER_SURFACE_ID,
                BURNT_BADGER_W,
                BURNT_BADGER_H,
            ),
            Self::BadgerSunset => GameMetadata::new(
                self,
                "BADGER SUNSET",
                "RACING  ·  1-4 PLAYERS",
                "CRUISE COASTAL HIGHWAYS, CHOOSE FORKS, TUNE 80S FM",
                Color::rgb(0xFF, 0x62, 0x78),
                BADGER_SUNSET_COVER_ID,
                BADGER_SUNSET_SURFACE_ID,
                BADGER_SUNSET_W,
                BADGER_SUNSET_H,
            ),
            Self::TombBadger => GameMetadata::new(
                self,
                "TOMB BADGER",
                "3D ADVENTURE  ·  1 PLAYER",
                "CLIMB LOW-POLY 3D TEMPLES, PULL LEVERS, CLAIM RELICS",
                Color::rgb(0xE8, 0xB8, 0x48),
                TOMB_BADGER_COVER_ID,
                TOMB_BADGER_SURFACE_ID,
                TOMB_BADGER_W,
                TOMB_BADGER_H,
            ),
            Self::BadgerZero => GameMetadata::new(
                self,
                "BADGER ZERO",
                "ANTI-GRAV  ·  1-4 PLAYERS",
                "1200 KM/H MODE-7 SPLITSCREEN, 3 CUPS & 12 CIRCUITS",
                Color::rgb(0x38, 0xE8, 0xFF),
                BADGER_ZERO_COVER_ID,
                BADGER_ZERO_SURFACE_ID,
                BADGER_ZERO_W,
                BADGER_ZERO_H,
            ),
        }
    }

    /// Short English caption for each of the 3 preview screenshots.
    #[must_use]
    pub const fn screenshot_caption(self, slot: usize) -> &'static str {
        match (self, slot) {
            (Self::BadgerMaze, 0) => "MAZE START",
            (Self::BadgerMaze, 1) => "BUG CHASE",
            (Self::BadgerMaze, _) => "POWER-PELLET",
            (Self::BomberBadger, 0) => "ARENA START",
            (Self::BomberBadger, 1) => "DROP BOMBS",
            (Self::BomberBadger, _) => "EXPLOSIONS",
            (Self::BadgerFall, 0) => "BLOCK DROP",
            (Self::BadgerFall, 1) => "STACKING",
            (Self::BadgerFall, _) => "LINE CLEAR",
            (Self::BadgerKart, 0) => "MODE-7 CIRCUIT",
            (Self::BadgerKart, 1) => "DUNE DRIFT",
            (Self::BadgerKart, _) => "4P SPLITSCREEN",
            (Self::AstroBadger, 0) => "STARFIELD",
            (Self::AstroBadger, 1) => "LASER VOLLEY",
            (Self::AstroBadger, _) => "CO-OP ACTION",
            (Self::BadgerDig, 0) => "CAVE ENTRY",
            (Self::BadgerDig, 1) => "GEM HUNT",
            (Self::BadgerDig, _) => "BOULDER DROP",
            (Self::BadgerCycles, 0) => "GRID LAUNCH",
            (Self::BadgerCycles, 1) => "LIGHT TRAILS",
            (Self::BadgerCycles, _) => "TURBO DUEL",
            (Self::BadgerSmash, 0) => "SERVE OFF",
            (Self::BadgerSmash, 1) => "HIGH RALLY",
            (Self::BadgerSmash, _) => "POWER SMASH",
            (Self::SuperBadger, 0) => "WORLD MAP",
            (Self::SuperBadger, 1) => "BADGER ISLAND",
            (Self::SuperBadger, _) => "DONUT CAVERN",
            (Self::BadgerAlpine, 0) => "BADGER RIDGE",
            (Self::BadgerAlpine, 1) => "GLACIER RUN",
            (Self::BadgerAlpine, _) => "YETI SUMMIT",
            (Self::BurntBadger, 0) => "CHEF SELECT",
            (Self::BurntBadger, 1) => "OVERWORLD MAP",
            (Self::BurntBadger, _) => "KITCHEN RUSH",
            (Self::BadgerSunset, 0) => "SUNSET BEACH",
            (Self::BadgerSunset, 1) => "RED CANYON",
            (Self::BadgerSunset, _) => "NEON STRIP",
            (Self::TombBadger, 0) => "SUNKEN ATRIUM",
            (Self::TombBadger, 1) => "PILLAR HALL",
            (Self::TombBadger, _) => "SANCTUARY VAULT",
            (Self::BadgerZero, 0) => "NEON CITY",
            (Self::BadgerZero, 1) => "COBALT OCEAN",
            (Self::BadgerZero, _) => "4P SPLITSCREEN",
        }
    }
}

/// Immutable value object describing one game tile in the console launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameMetadata {
    id: GameId,
    title: &'static str,
    subtitle: &'static str,
    tagline: &'static str,
    accent: Color,
    cover_surface_id: u32,
    game_surface_id: u32,
    game_width: u32,
    game_height: u32,
}

impl GameMetadata {
    /// Code-free primary constructor.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub const fn new(
        id: GameId,
        title: &'static str,
        subtitle: &'static str,
        tagline: &'static str,
        accent: Color,
        cover_surface_id: u32,
        game_surface_id: u32,
        game_width: u32,
        game_height: u32,
    ) -> Self {
        Self {
            id,
            title,
            subtitle,
            tagline,
            accent,
            cover_surface_id,
            game_surface_id,
            game_width,
            game_height,
        }
    }

    /// Game identifier.
    #[must_use]
    pub const fn id(self) -> GameId {
        self.id
    }

    /// Display title.
    #[must_use]
    pub const fn title(self) -> &'static str {
        self.title
    }

    /// Short genre & player count subtitle.
    #[must_use]
    pub const fn subtitle(self) -> &'static str {
        self.subtitle
    }

    /// One-line description shown when the tile is selected.
    #[must_use]
    pub const fn tagline(self) -> &'static str {
        self.tagline
    }

    /// Signature accent color for this game's tile glow and badges.
    #[must_use]
    pub const fn accent(self) -> Color {
        self.accent
    }

    /// [`MediaSurfaceSource`] ID for this game's procedural cover art.
    #[must_use]
    pub const fn cover_surface_id(self) -> u32 {
        self.cover_surface_id
    }

    /// [`MediaSurfaceSource`] ID for live gameplay and screenshots.
    #[must_use]
    pub const fn game_surface_id(self) -> u32 {
        self.game_surface_id
    }

    /// Native gameplay surface width in pixels.
    #[must_use]
    pub const fn game_width(self) -> u32 {
        self.game_width
    }

    /// Native gameplay surface height in pixels.
    #[must_use]
    pub const fn game_height(self) -> u32 {
        self.game_height
    }

    /// Returns a copy with overridden gameplay surface dimensions `(width, height)`.
    #[must_use]
    pub const fn with_dimensions(self, width: u32, height: u32) -> Self {
        Self {
            game_width: width,
            game_height: height,
            ..self
        }
    }
}

/// Polymorphic zero-heap cover-art renderer for all built-in console games.
#[derive(Clone, Copy, Debug, Default)]
pub struct BuiltinCoverArt;

impl BuiltinCoverArt {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl MediaSurfaceSource for BuiltinCoverArt {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if x >= COVER_WIDTH || y >= COVER_HEIGHT {
            return Color::rgb(0, 0, 0);
        }
        match surface_id {
            BADGER_MAZE_COVER_ID => sample_badger_maze_cover(x, y),
            BOMBER_BADGER_COVER_ID => sample_bomber_badger_cover(x, y),
            BADGER_FALL_COVER_ID => sample_badger_fall_cover(x, y),
            BADGER_KART_COVER_ID => sample_badger_kart_cover(x, y),
            ASTRO_BADGER_COVER_ID => sample_astro_badger_cover(x, y),
            BADGER_DIG_COVER_ID => sample_badger_dig_cover(x, y),
            BADGER_CYCLES_COVER_ID => sample_badger_cycles_cover(x, y),
            BADGER_SMASH_COVER_ID => sample_badger_smash_cover(x, y),
            SUPER_BADGER_COVER_ID => sample_super_badger_cover(x, y),
            BADGER_ALPINE_COVER_ID => sample_badger_alpine_cover(x, y),
            BURNT_BADGER_COVER_ID => sample_burnt_badger_cover(x, y),
            BADGER_SUNSET_COVER_ID => sample_badger_sunset_cover(x, y),
            TOMB_BADGER_COVER_ID => sample_tomb_badger_cover(x, y),
            BADGER_ZERO_COVER_ID => sample_badger_zero_cover(x, y),
            _ => Color::rgb(0, 0, 0),
        }
    }
}

/// Holds 3 deterministically stepped in-game snapshots for the currently selected game so
/// screenshots render authentic gameplay frames with zero static bitmap storage.
#[allow(clippy::large_enum_variant)]
pub enum GamePreviewReel {
    /// Three live-stepped Badger Maze gameplay snapshots.
    BadgerMaze([BadgerMazeSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Bomber Badger gameplay snapshots.
    BomberBadger([BomberBadgerSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Badger Fall gameplay snapshots.
    BadgerFall([BadgerFallSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Badger Kart gameplay snapshots.
    BadgerKart([BadgerKartSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Astro Badger gameplay snapshots.
    AstroBadger([AstroBadgerSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Badger Dig gameplay snapshots.
    BadgerDig([BadgerDigSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Badger Cycles gameplay snapshots.
    BadgerCycles([BadgerCyclesSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Badger Smash gameplay snapshots.
    BadgerSmash([BadgerSmashSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Super Badger gameplay snapshots.
    SuperBadger([SuperBadgerSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Badger Alpine 3D downhill gameplay snapshots.
    BadgerAlpine([BadgerAlpineSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Burnt Badger co-op kitchen snapshots.
    BurntBadger([BurntBadgerSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Badger Sunset Super-Scaler highway snapshots.
    BadgerSunset([BadgerSunsetSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Tomb Badger flat-shaded 3D temple snapshots.
    TombBadger([TombBadgerSession; SCREENSHOT_COUNT]),
    /// Three live-stepped Badger Zero Mode-7 anti-gravity splitscreen snapshots.
    BadgerZero([BadgerZeroSession; SCREENSHOT_COUNT]),
}

impl GamePreviewReel {
    /// Builds 3 deterministic English gameplay screenshots for `game`.
    #[must_use]
    pub fn for_game(game: GameId) -> Self {
        match game {
            GameId::BadgerMaze => Self::BadgerMaze(build_badger_maze_screenshots()),
            GameId::BomberBadger => Self::BomberBadger(build_bomber_badger_screenshots()),
            GameId::BadgerFall => Self::BadgerFall(build_badger_fall_screenshots()),
            GameId::BadgerKart => Self::BadgerKart(build_badger_kart_screenshots()),
            GameId::AstroBadger => Self::AstroBadger(build_astro_badger_screenshots()),
            GameId::BadgerDig => Self::BadgerDig(build_badger_dig_screenshots()),
            GameId::BadgerCycles => Self::BadgerCycles(build_badger_cycles_screenshots()),
            GameId::BadgerSmash => Self::BadgerSmash(build_badger_smash_screenshots()),
            GameId::SuperBadger => Self::SuperBadger(build_super_badger_screenshots()),
            GameId::BadgerAlpine => Self::BadgerAlpine(build_badger_alpine_screenshots()),
            GameId::BurntBadger => Self::BurntBadger(build_burnt_badger_screenshots()),
            GameId::BadgerSunset => Self::BadgerSunset(build_badger_sunset_screenshots()),
            GameId::TombBadger => Self::TombBadger(build_tomb_badger_screenshots()),
            GameId::BadgerZero => Self::BadgerZero(build_badger_zero_screenshots()),
        }
    }

    /// Which game this preview reel represents.
    #[must_use]
    pub const fn game(&self) -> GameId {
        match self {
            Self::BadgerMaze(_) => GameId::BadgerMaze,
            Self::BomberBadger(_) => GameId::BomberBadger,
            Self::BadgerFall(_) => GameId::BadgerFall,
            Self::BadgerKart(_) => GameId::BadgerKart,
            Self::AstroBadger(_) => GameId::AstroBadger,
            Self::BadgerDig(_) => GameId::BadgerDig,
            Self::BadgerCycles(_) => GameId::BadgerCycles,
            Self::BadgerSmash(_) => GameId::BadgerSmash,
            Self::SuperBadger(_) => GameId::SuperBadger,
            Self::BadgerAlpine(_) => GameId::BadgerAlpine,
            Self::BurntBadger(_) => GameId::BurntBadger,
            Self::BadgerSunset(_) => GameId::BadgerSunset,
            Self::TombBadger(_) => GameId::TombBadger,
            Self::BadgerZero(_) => GameId::BadgerZero,
        }
    }

    /// Native `(surface_id, width, height)` of the screenshots in this reel.
    #[must_use]
    pub const fn surface_spec(&self) -> (u32, u32, u32) {
        match self {
            Self::BadgerMaze(_) => (
                BADGER_MAZE_SURFACE_ID,
                BADGER_MAZE_W as u32,
                BADGER_MAZE_H as u32,
            ),
            Self::BomberBadger(_) => (BOMBER_BADGER_SURFACE_ID, BOMBER_BADGER_W, BOMBER_BADGER_H),
            Self::BadgerFall(_) => (BADGER_FALL_SURFACE_ID, BADGER_FALL_W, BADGER_FALL_H),
            Self::BadgerKart(_) => (BADGER_KART_SURFACE_ID, BADGER_KART_W, BADGER_KART_H),
            Self::AstroBadger(_) => (ASTRO_BADGER_SURFACE_ID, ASTRO_BADGER_W, ASTRO_BADGER_H),
            Self::BadgerDig(_) => (BADGER_DIG_SURFACE_ID, BADGER_DIG_W, BADGER_DIG_H),
            Self::BadgerCycles(_) => (BADGER_CYCLES_SURFACE_ID, BADGER_CYCLES_W, BADGER_CYCLES_H),
            Self::BadgerSmash(_) => (BADGER_SMASH_SURFACE_ID, BADGER_SMASH_W, BADGER_SMASH_H),
            Self::SuperBadger(_) => (SUPER_BADGER_SURFACE_ID, SUPER_BADGER_W, SUPER_BADGER_H),
            Self::BadgerAlpine(_) => (BADGER_ALPINE_SURFACE_ID, BADGER_ALPINE_W, BADGER_ALPINE_H),
            Self::BurntBadger(_) => (BURNT_BADGER_SURFACE_ID, BURNT_BADGER_W, BURNT_BADGER_H),
            Self::BadgerSunset(_) => (BADGER_SUNSET_SURFACE_ID, BADGER_SUNSET_W, BADGER_SUNSET_H),
            Self::TombBadger(_) => (TOMB_BADGER_SURFACE_ID, TOMB_BADGER_W, TOMB_BADGER_H),
            Self::BadgerZero(_) => (BADGER_ZERO_SURFACE_ID, BADGER_ZERO_W, BADGER_ZERO_H),
        }
    }

    /// Returns a `&dyn MediaSurfaceSource` for screenshot slot `0..SCREENSHOT_COUNT`.
    #[must_use]
    pub fn screenshot(&self, index: usize) -> &dyn MediaSurfaceSource {
        let clamped = if index < SCREENSHOT_COUNT {
            index
        } else {
            SCREENSHOT_COUNT - 1
        };
        match self {
            Self::BadgerMaze(shots) => &shots[clamped],
            Self::BomberBadger(shots) => &shots[clamped],
            Self::BadgerFall(shots) => &shots[clamped],
            Self::BadgerKart(shots) => &shots[clamped],
            Self::AstroBadger(shots) => &shots[clamped],
            Self::BadgerDig(shots) => &shots[clamped],
            Self::BadgerCycles(shots) => &shots[clamped],
            Self::BadgerSmash(shots) => &shots[clamped],
            Self::SuperBadger(shots) => &shots[clamped],
            Self::BadgerAlpine(shots) => &shots[clamped],
            Self::BurntBadger(shots) => &shots[clamped],
            Self::BadgerSunset(shots) => &shots[clamped],
            Self::TombBadger(shots) => &shots[clamped],
            Self::BadgerZero(shots) => &shots[clamped],
        }
    }
}

fn build_badger_maze_screenshots() -> [BadgerMazeSession; SCREENSHOT_COUNT] {
    // Shot 1: Opening maze chase with Badger Maze moving left and dots lined up.
    let mut shot0 = BadgerMazeSession::with_language(LanguageTag::EN);
    let _ = shot0.handle_input(AppInput::ArrowLeft);
    for _ in 0..14 {
        let _ = shot0.step_tick();
    }

    // Shot 2: Mid-maze action with Badger Maze turning up/right and ghosts emerging.
    let mut shot1 = BadgerMazeSession::with_language(LanguageTag::EN);
    let _ = shot1.handle_input(AppInput::ArrowRight);
    for _ in 0..24 {
        let _ = shot1.step_tick();
    }
    let _ = shot1.handle_input(AppInput::ArrowUp);
    for _ in 0..28 {
        let _ = shot1.step_tick();
    }

    // Shot 3: Deeper chase toward upper corners / power-pellet corridor.
    let mut shot2 = BadgerMazeSession::with_language(LanguageTag::EN);
    let _ = shot2.handle_input(AppInput::ArrowLeft);
    for _ in 0..26 {
        let _ = shot2.step_tick();
    }
    let _ = shot2.handle_input(AppInput::ArrowUp);
    for _ in 0..42 {
        let _ = shot2.step_tick();
    }
    let _ = shot2.handle_input(AppInput::ArrowLeft);
    for _ in 0..24 {
        let _ = shot2.step_tick();
    }

    [shot0, shot1, shot2]
}

fn build_bomber_badger_screenshots() -> [BomberBadgerSession; SCREENSHOT_COUNT] {
    // Shot 1: Fresh 16-bit arena with all 4 players in their starting corners.
    let mut shot0 = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
    shot0.start_match();
    shot0.step_once();

    // Shot 2: Active movement & bomb placement in the arena.
    let mut shot1 = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
    shot1.start_match();
    let _ = shot1.handle_input(AppInput::ArrowRight);
    for _ in 0..12 {
        shot1.step_once();
    }
    let _ = shot1.handle_input(AppInput::Char(' '));
    let _ = shot1.handle_input(AppInput::ArrowLeft);
    for _ in 0..14 {
        shot1.step_once();
    }

    // Shot 3: Mid-round explosions & flames clearing soft brick blocks.
    let mut shot2 = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
    shot2.start_match();
    let _ = shot2.handle_input(AppInput::ArrowRight);
    for _ in 0..10 {
        shot2.step_once();
    }
    let _ = shot2.handle_input(AppInput::Char(' '));
    let _ = shot2.handle_input(AppInput::ArrowLeft);
    for _ in 0..10 {
        shot2.step_once();
    }
    let _ = shot2.handle_input(AppInput::ArrowDown);
    for _ in 0..56 {
        shot2.step_once();
    }

    [shot0, shot1, shot2]
}

fn build_badger_fall_screenshots() -> [BadgerFallSession; SCREENSHOT_COUNT] {
    // Shot 1: Opening drop with first piece descending mid-well.
    let mut shot0 = BadgerFallSession::with_language(LanguageTag::EN);
    let _ = shot0.handle_input(AppInput::ArrowLeft);
    for _ in 0..4 {
        let _ = shot0.handle_input(AppInput::ArrowDown);
    }

    // Shot 2: Active stacking with several colorful pieces locked at the bottom and Hold used.
    let mut shot1 = BadgerFallSession::with_language(LanguageTag::EN);
    for input in [
        AppInput::ArrowLeft,
        AppInput::ArrowLeft,
        AppInput::Char(' '),
        AppInput::ArrowRight,
        AppInput::ArrowRight,
        AppInput::Char(' '),
        AppInput::ArrowUp,
        AppInput::Char(' '),
        AppInput::Char('c'),
    ] {
        let _ = shot1.handle_input(input);
    }
    for _ in 0..5 {
        let _ = shot1.handle_input(AppInput::ArrowDown);
    }

    // Shot 3: Deeper mid-game stack with active piece rotated & descending into a tight slot.
    let mut shot2 = shot1;
    for input in [
        AppInput::ArrowLeft,
        AppInput::Char(' '),
        AppInput::ArrowRight,
        AppInput::ArrowUp,
        AppInput::Char(' '),
        AppInput::ArrowLeft,
        AppInput::ArrowLeft,
        AppInput::Char(' '),
    ] {
        let _ = shot2.handle_input(input);
    }
    for _ in 0..3 {
        let _ = shot2.handle_input(AppInput::ArrowDown);
    }

    [shot0, shot1, shot2]
}

// ---------------------------------------------------------------------------
// Procedural Cover Art: Badger Maze (240x150)
// ---------------------------------------------------------------------------

fn sample_badger_maze_cover(x: u32, y: u32) -> Color {
    let top_bg = Color::rgb(0x06, 0x0A, 0x20);
    let bot_bg = Color::rgb(0x10, 0x1E, 0x54);
    let mut color = top_bg.lerp(bot_bg, y, COVER_HEIGHT);

    // Subtle arcade neon-blue maze rails top & bottom.
    let wall_glow = Color::rgb(0x28, 0x6C, 0xFF);
    let wall_inner = Color::rgb(0x0C, 0x1B, 0x52);
    if ((10..=16).contains(&y) || (98..=104).contains(&y)) && (12..COVER_WIDTH - 12).contains(&x) {
        color = if y == 10 || y == 16 || y == 98 || y == 104 || x == 12 || x == COVER_WIDTH - 13 {
            wall_glow
        } else {
            wall_inner
        };
    }

    // Golden pellets along the chase corridor.
    let pellet_y = 58u32;
    for px in [94u32, 110, 126] {
        let dx = x.abs_diff(px);
        let dy = y.abs_diff(pellet_y);
        if dx * dx + dy * dy <= 10 {
            color = Color::rgb(0xFF, 0xE6, 0xAE);
        }
    }

    // Large iconic Badger hero on the left (center 56, 58) facing the pellets and bugs.
    if let Some(c) = sample_cover_badger(x as i32 - 56, y as i32 - 58) {
        color = c;
    }

    // Four colorful pixel bugs lined up on the right.
    let bugs: [(i32, i32, Color); 4] = [
        (150, 56, Color::rgb(0xFF, 0x2A, 0x2A)),
        (174, 62, Color::rgb(0xFF, 0x8A, 0xC8)),
        (198, 56, Color::rgb(0x28, 0xE2, 0xF8)),
        (220, 62, Color::rgb(0xFF, 0x9C, 0x24)),
    ];
    for (bx, by, body) in bugs {
        if let Some(c) = sample_cover_bug(x as i32 - bx, y as i32 - by, body) {
            color = c;
        }
    }

    // Bold title banner "BADGER MAZE" at the bottom.
    if let Some(c) = sample_cover_title(
        "BADGER MAZE",
        x,
        y,
        118,
        3,
        Color::rgb(0xFF, 0xDC, 0x16),
        Color::rgb(0x16, 0x28, 0x6E),
    ) {
        color = c;
    }

    color
}

fn sample_cover_badger(dx: i32, dy: i32) -> Option<Color> {
    let adx = dx.abs();
    // Rounded badger ears with dark inner hollows and white tips.
    let ear_dx = adx - 19;
    let ear_dy = dy + 20;
    let ear_dist2 = ear_dx * ear_dx + ear_dy * ear_dy;
    let in_ear = ear_dist2 <= 9 * 9;

    // Wide oval badger head.
    let in_head = dx * dx * 5 + dy * dy * 6 <= 26 * 26 * 5;
    if !in_head && !in_ear {
        return None;
    }
    if in_ear && !in_head {
        return Some(if ear_dist2 <= 5 * 5 {
            Color::rgb(0x24, 0x2A, 0x38)
        } else {
            Color::rgb(0xF6, 0xF8, 0xFC)
        });
    }

    // Cute dark snout & nose at the bottom center.
    let nose_dx = dx - 2;
    let nose_dy = dy - 14;
    if nose_dx * nose_dx + nose_dy * nose_dy <= 6 * 6 {
        if nose_dx == -1 && nose_dy == -2 {
            return Some(Color::rgb(0xB4, 0xBE, 0xCE));
        }
        return Some(Color::rgb(0x12, 0x16, 0x20));
    }

    // Iconic dark charcoal vertical eye-mask stripes flanking the white center blaze.
    let in_stripe = (6..=16).contains(&adx) && (-15..=12).contains(&dy);
    if in_stripe {
        for ex in [-11i32, 11i32] {
            let edx = dx - ex;
            let edy = dy + 3;
            if edx * edx + edy * edy <= 14 {
                let pdx = dx - (ex + 2);
                if pdx * pdx + edy * edy <= 3 {
                    return Some(Color::rgb(0x12, 0x18, 0x28));
                }
                return Some(Color::rgb(0xFF, 0xE0, 0x58));
            }
        }
        return Some(Color::rgb(0x24, 0x2A, 0x38));
    }

    // Subtle silver-grey fur shading along the outer chin/head rim.
    if dx * dx * 5 + dy * dy * 6 > 23 * 23 * 5 {
        return Some(Color::rgb(0xB8, 0xC4, 0xD6));
    }
    Some(Color::rgb(0xF6, 0xF8, 0xFC))
}

fn sample_cover_bug(dx: i32, dy: i32, body: Color) -> Option<Color> {
    if dx.abs() > 12 || !(-13..=11).contains(&dy) {
        return None;
    }
    let adx = dx.abs();
    let trim = body.lerp(Color::rgb(0x06, 0x0A, 0x20), 1, 2);
    let glow = body.lerp(Color::rgb(0xFF, 0xFF, 0xFF), 1, 3);

    // Pair of antennae with glowing tips above the bug's head.
    if (-11..=-8).contains(&dy) && adx == -dy - 5 {
        return Some(trim);
    }
    if (-13..=-12).contains(&dy) && (6..=7).contains(&adx) {
        return Some(glow);
    }

    // Six pixel bug legs (3 per side).
    if (10..=12).contains(&adx) && (dy == -2 || dy == 3 || dy == 8) {
        return Some(trim);
    }

    // Rounded oval bug shell (`adx <= 9`, `dy in -8..=10`).
    let cy = dy - 1;
    let in_shell = adx <= 9 && (-8..=10).contains(&dy) && (dx * dx * 6 + cy * cy * 5 <= 480);
    if !in_shell {
        return None;
    }

    // Two white eyes with blue pupils looking left toward the Badger.
    for ex in [-4i32, 4i32] {
        let edx = dx - ex;
        let edy = dy + 3;
        if edx * edx + edy * edy <= 8 {
            let pdx = dx - (ex - 1);
            if pdx * pdx + edy * edy <= 2 {
                return Some(Color::rgb(0x12, 0x2C, 0xA8));
            }
            return Some(Color::rgb(0xF8, 0xFA, 0xFF));
        }
    }

    // Collar divider, center wing-case seam, and glossy shell shine.
    if (dy == 0 && adx <= 8) || (dx == 0 && (0..=9).contains(&dy)) {
        return Some(trim);
    }
    if (dx == -4 || dx == 4) && dy == 4 {
        return Some(glow);
    }
    Some(body)
}

// ---------------------------------------------------------------------------
// Procedural Cover Art: Bomber Badger (240x150)
// ---------------------------------------------------------------------------

fn sample_bomber_badger_cover(x: u32, y: u32) -> Color {
    // Vibrant 16-bit battle arena grass checkerboard backdrop.
    let tile_x = x / 16;
    let tile_y = y / 16;
    let grass_a = Color::rgb(0x36, 0x8E, 0x3C);
    let grass_b = Color::rgb(0x2D, 0x7A, 0x34);
    let mut color = if (tile_x + tile_y).is_multiple_of(2) {
        grass_a
    } else {
        grass_b
    };

    // Dark vignette along top & bottom for box-art drama.
    if y < 18 {
        color = Color::rgb(0x10, 0x1A, 0x24).lerp(color, y, 18);
    } else if y > 102 {
        color = color.lerp(Color::rgb(0x0E, 0x12, 0x1C), y - 102, COVER_HEIGHT - 102);
    }

    // Stone pillar frame accents in the upper corners.
    if (12..34).contains(&y) && ((12..34).contains(&x) || (206..228).contains(&x)) {
        color = if y < 16 {
            Color::rgb(0xC8, 0xD2, 0xDC)
        } else if y > 30 {
            Color::rgb(0x4E, 0x58, 0x64)
        } else {
            Color::rgb(0x8E, 0x9A, 0xA6)
        };
    }

    // Fiery cross-explosion burst on the right (center 172, 56).
    let ex = x as i32 - 172;
    let ey = y as i32 - 56;
    let edist2 = ex * ex + ey * ey;
    let on_cross = (ex.abs() <= 10 && ey.abs() <= 38) || (ey.abs() <= 10 && ex.abs() <= 38);
    if on_cross || edist2 <= 24 * 24 {
        if edist2 <= 10 * 10
            || (ex.abs() <= 4 && ey.abs() <= 26)
            || (ey.abs() <= 4 && ex.abs() <= 26)
        {
            color = Color::rgb(0xFF, 0xFC, 0xC8);
        } else if edist2 <= 18 * 18
            || (ex.abs() <= 7 && ey.abs() <= 32)
            || (ey.abs() <= 7 && ex.abs() <= 32)
        {
            color = Color::rgb(0xFF, 0xB4, 0x24);
        } else {
            color = Color::rgb(0xE8, 0x3A, 0x18);
        }
    }

    // Round classic bomb at (128, 66), radius 16.
    let bx = x as i32 - 128;
    let by = y as i32 - 66;
    let bdist2 = bx * bx + by * by;
    if bdist2 <= 16 * 16 {
        let shine_dx = bx + 5;
        let shine_dy = by + 5;
        color = if shine_dx * shine_dx + shine_dy * shine_dy <= 14 {
            Color::rgb(0x8A, 0x9E, 0xBE)
        } else if bdist2 > 14 * 14 {
            Color::rgb(0x0B, 0x0E, 0x16)
        } else {
            Color::rgb(0x20, 0x28, 0x3A)
        };
    } else if (126..=131).contains(&x) && (44..=51).contains(&y) {
        // Fuse & glowing spark.
        color = if y <= 46 {
            Color::rgb(0xFF, 0xF0, 0x58)
        } else {
            Color::rgb(0xD4, 0xA4, 0x5A)
        };
    }

    // White Bomber Badger hero on the left (center 68, 58).
    if let Some(c) = sample_cover_bomber_badger(x as i32 - 68, y as i32 - 58) {
        color = c;
    }

    // Bold title banner "BOMBER BADGER" at the bottom.
    if let Some(c) = sample_cover_title(
        "BOMBER BADGER",
        x,
        y,
        118,
        3,
        Color::rgb(0xFF, 0xE2, 0x48),
        Color::rgb(0x8A, 0x20, 0x10),
    ) {
        color = c;
    }

    color
}

fn sample_cover_bomber_badger(dx: i32, dy: i32) -> Option<Color> {
    // Pink antenna pom-pom on top.
    if dx * dx + (dy + 31) * (dy + 31) <= 25 {
        return Some(Color::rgb(0xF0, 0x58, 0x94));
    }
    if dx.abs() <= 2 && (-26..=-20).contains(&dy) {
        return Some(Color::rgb(0xE8, 0xEC, 0xF4));
    }
    // White rounded helmet.
    let head_dy = dy + 8;
    if dx * dx + head_dy * head_dy <= 17 * 17 {
        // Visor face window.
        if dx.abs() <= 10 && (-12..=-2).contains(&dy) {
            if (dx == -4 || dx == 4) && (-10..=-5).contains(&dy) {
                return Some(Color::rgb(0x14, 0x18, 0x24));
            }
            return Some(Color::rgb(0xFF, 0xDC, 0xB8));
        }
        return Some(Color::rgb(0xF6, 0xF8, 0xFC));
    }
    // Classic blue suit torso + pink belt/boots.
    if dx.abs() <= 11 && (9..=24).contains(&dy) {
        if (15..=17).contains(&dy) {
            return Some(Color::rgb(0x18, 0x20, 0x30));
        }
        return Some(Color::rgb(0x32, 0x6C, 0xD8));
    }
    if (dx.abs() >= 3 && dx.abs() <= 10) && (25..=31).contains(&dy) {
        return Some(Color::rgb(0xF0, 0x58, 0x94));
    }
    None
}

// ---------------------------------------------------------------------------
// Procedural Cover Art: Badger Fall (240x150)
// ---------------------------------------------------------------------------

fn sample_badger_fall_cover(x: u32, y: u32) -> Color {
    // Deep arcade indigo-teal vertical gradient backdrop.
    let bg = Color::rgb(
        (8 + y / 18) as u8,
        (14 + y / 10) as u8,
        (34 + y / 5).min(96) as u8,
    );

    // Subtle geometric background grid inside a centered neon playfield silhouette.
    let well_x0 = 42u32;
    let well_x1 = 198u32;
    let well_y0 = 12u32;
    let well_y1 = 138u32;

    // Outer title typography centered in the upper third.
    if let Some(c) = sample_cover_title(
        "BADGER FALL",
        x,
        y,
        22,
        3,
        Color::rgb(0x28, 0xE2, 0xFF),
        Color::rgb(0x0A, 0x26, 0x48),
    ) {
        return c;
    }

    // Neon cyan well rails on left & right.
    if (x == well_x0 || x == well_x0 + 1 || x == well_x1 || x == well_x1 - 1)
        && y >= well_y0
        && y <= well_y1
    {
        return Color::rgb(0x28, 0xD8, 0xFF);
    }

    // Vibrant falling & stacked 14x14 beveled polyominoes using badger-fall's canonical palettes.
    const CELL: u32 = 14;
    const SEAM: Color = Color::rgb(0x0A, 0x10, 0x20);
    const COVER_PIECES: [(PieceKind, Rotation, u32, u32); 6] = [
        (PieceKind::Bar, Rotation::R0, 52, 106),
        (PieceKind::Square, Rotation::R0, 94, 106),
        (PieceKind::HookL, Rotation::R0, 136, 106),
        (PieceKind::Tee, Rotation::R0, 94, 58),
        (PieceKind::StepS, Rotation::R0, 66, 92),
        (PieceKind::StepZ, Rotation::R0, 136, 80),
    ];

    for (kind, rot, ox, oy) in COVER_PIECES {
        for cell in kind.cells(rot) {
            let bx = ox + (cell.col() as u32) * CELL;
            let by = oy + (cell.row() as u32) * CELL;
            if x >= bx && x < bx + CELL && y >= by && y < by + CELL {
                return kind.palette().bevel_pixel(x - bx, y - by, CELL, SEAM);
            }
        }
    }

    // Subtle well gridlines inside the rail bounds.
    if x > well_x0 + 1 && x < well_x1 - 1 && y >= well_y0 && y <= well_y1 {
        if (x - well_x0).is_multiple_of(CELL) || (y - well_y0).is_multiple_of(CELL) {
            return Color::rgb(0x16, 0x24, 0x42);
        }
        return Color::rgb(0x0E, 0x16, 0x2C);
    }

    bg
}

/// Renders centered uppercase pixel text with a 1-step drop shadow for procedural box art.
fn sample_cover_title(
    text: &str,
    x: u32,
    y: u32,
    top_y: u32,
    scale: u32,
    fg: Color,
    shadow: Color,
) -> Option<Color> {
    let chars = text.len() as u32;
    if chars == 0 || scale == 0 {
        return None;
    }
    let step = 6 * scale;
    let total_w = chars * step - scale;
    let left_x = COVER_WIDTH.saturating_sub(total_w) / 2;
    let glyphs = UppercaseAsciiGlyphs::new();

    if sample_text_hit(&glyphs, text, x, y, left_x, top_y, scale) {
        return Some(fg);
    }
    if x >= scale
        && y >= scale
        && sample_text_hit(&glyphs, text, x - scale, y - scale, left_x, top_y, scale)
    {
        return Some(shadow);
    }
    None
}

fn sample_text_hit(
    glyphs: &UppercaseAsciiGlyphs,
    text: &str,
    x: u32,
    y: u32,
    left_x: u32,
    top_y: u32,
    scale: u32,
) -> bool {
    let step = 6 * scale;
    if x < left_x || y < top_y {
        return false;
    }
    let rel_x = x - left_x;
    let rel_y = y - top_y;
    let row = rel_y / scale;
    if row >= 7 {
        return false;
    }
    let char_idx = (rel_x / step) as usize;
    let local_x = rel_x % step;
    if local_x >= 5 * scale {
        return false;
    }
    let Some(ch) = text.as_bytes().get(char_idx).copied().map(char::from) else {
        return false;
    };
    let Some(glyph) = glyphs.glyph(ch) else {
        return false;
    };
    glyph.is_lit(local_x / scale, row)
}

fn build_badger_kart_screenshots() -> [BadgerKartSession; SCREENSHOT_COUNT] {
    use badger_compositor::ArcadeGame;

    // Shot 0: Badger Circuit Mode-7 start sprint.
    let mut shot0 = BadgerKartSession::with_language_and_gamepads(LanguageTag::EN, 0);
    shot0.start_racing_now();
    for step in 0..18u64 {
        let _ = shot0.tick_effect(step * BADGER_KART_STEP_MS);
    }

    // Shot 1: Dune Drift sweeping corner.
    let mut shot1 = BadgerKartSession::with_language_and_gamepads(LanguageTag::EN, 0);
    shot1.select_track(TrackId::DuneDrift);
    shot1.start_racing_now();
    for step in 0..24u64 {
        let _ = shot1.tick_effect(step * BADGER_KART_STEP_MS);
    }

    // Shot 2: 4-Player 2x2 Splitscreen on Starlight Raceway!
    let mut shot2 = BadgerKartSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
    shot2.select_track(TrackId::StarlightRaceway);
    shot2.start_racing_now();
    for step in 0..16u64 {
        let _ = shot2.tick_effect(step * BADGER_KART_STEP_MS);
    }

    [shot0, shot1, shot2]
}

fn sample_badger_kart_cover(x: u32, y: u32) -> Color {
    let glyphs = UppercaseAsciiGlyphs::new();

    // Checkered racing flag top border (6px).
    if y < 6 {
        let chk = (((x / 6) ^ (y / 3)) & 1) == 0;
        return if chk {
            Color::rgb(248, 248, 250)
        } else {
            Color::rgb(20, 22, 30)
        };
    }

    // Title text "BADGER KART" in crisp retro gold/red shadow.
    if sample_text_hit(&glyphs, "BADGER KART", x, y, 22, 16, 3) {
        return Color::rgb(255, 220, 48);
    }
    if sample_text_hit(&glyphs, "BADGER KART", x, y, 24, 18, 3) {
        return Color::rgb(180, 32, 32);
    }

    // Horizon at y = 66: blue sky above, Mode-7 perspective road vanishing below!
    let horizon = 66u32;
    if y < horizon {
        let t = ((y.saturating_sub(6)) * 255) / (horizon - 6);
        let r = (36 + (t * 116) / 255) as u8;
        let g = (112 + (t * 108) / 255) as u8;
        let b = (228 + (t * 24) / 255) as u8;
        return Color::rgb(r, g, b);
    }

    // Mode-7 vanishing road + red/white curbs + green grass.
    let dy = (y - horizon) as i32 + 1;
    let road_half = 14 + (dy * 115) / 84;
    let curb_half = road_half + 6 + dy / 10;
    let dx = (x as i32) - (COVER_WIDTH as i32 / 2);

    // Foreground racing kart silhouette centered near bottom.
    if (106..=138).contains(&y) && dx.abs() <= 26 {
        let ky = (y - 106) as i32;
        if ky >= 18 && dx.abs() >= 16 && dx.abs() <= 24 {
            return Color::rgb(24, 26, 34); // chunky tires
        }
        if ky >= 14 && dx.abs() <= 18 {
            return Color::rgb(232, 42, 42); // red kart body
        }
        if ky < 14 && dx.abs() <= 10 {
            return if dx.abs() <= 3 {
                Color::rgb(248, 250, 254) // white badger stripe
            } else {
                Color::rgb(32, 34, 42)
            };
        }
    }

    if dx.abs() <= road_half {
        // Dashed center stripe.
        if dx.abs() <= 2 + dy / 28 && ((dy / 9) & 1) == 0 {
            Color::rgb(246, 246, 248)
        } else {
            Color::rgb(78, 82, 96)
        }
    } else if dx.abs() <= curb_half {
        if ((dy / 8) & 1) == 0 {
            Color::rgb(232, 44, 44)
        } else {
            Color::rgb(248, 248, 250)
        }
    } else if ((dy / 10) & 1) == 0 {
        Color::rgb(46, 152, 54)
    } else {
        Color::rgb(38, 134, 46)
    }
}

// ---------------------------------------------------------------------------
// Screenshots & Procedural Cover Art: Astro Badger (240x150)
// ---------------------------------------------------------------------------

fn build_astro_badger_screenshots() -> [AstroBadgerSession; SCREENSHOT_COUNT] {
    // Shot 0: Opening starfield with asteroids drifting around the fighter.
    let mut shot0 = AstroBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
    for _ in 0..8 {
        shot0.step_tick();
    }

    // Shot 1: Active rotation, thrust, and laser volley across space.
    let mut shot1 = AstroBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
    let _ = shot1.handle_input(AppInput::ArrowRight);
    let _ = shot1.handle_input(AppInput::ArrowUp);
    let _ = shot1.handle_input(AppInput::Char(' '));
    for _ in 0..14 {
        shot1.step_tick();
    }
    let _ = shot1.handle_input(AppInput::Char(' '));
    for _ in 0..6 {
        shot1.step_tick();
    }

    // Shot 2: 2-Player co-op space battle with both fighters active.
    let mut shot2 = AstroBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b0011);
    let _ = shot2.handle_input(AppInput::ArrowLeft);
    let _ = shot2.handle_input(AppInput::Char(' '));
    for _ in 0..22 {
        shot2.step_tick();
    }

    [shot0, shot1, shot2]
}

fn sample_astro_badger_cover(x: u32, y: u32) -> Color {
    // Deep space gradient backdrop.
    let mut color =
        Color::rgb(0x04, 0x06, 0x16).lerp(Color::rgb(0x0C, 0x12, 0x34), y, COVER_HEIGHT);

    // Deterministic twinkling starfield.
    let hash = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    if (hash & 0xFF) == 0x2A {
        color = if (hash & 0x300) == 0 {
            Color::rgb(0xFF, 0xEC, 0x9C)
        } else {
            Color::rgb(0xB8, 0xDC, 0xFF)
        };
    }

    // Faceted neon asteroids on the right half.
    for (ax, ay, rad, rim) in [
        (178i32, 48i32, 22i32, Color::rgb(0x6C, 0x98, 0xFF)),
        (206, 86, 15, Color::rgb(0xFF, 0x8A, 0x4C)),
        (146, 92, 12, Color::rgb(0x88, 0xE6, 0xFF)),
    ] {
        let dx = x as i32 - ax;
        let dy = y as i32 - ay;
        let d2 = dx * dx + dy * dy;
        let r2 = rad * rad;
        if d2 <= r2 {
            color = if d2 >= (rad - 3) * (rad - 3) {
                rim
            } else {
                Color::rgb(0x16, 0x22, 0x46)
            };
        }
    }

    // Glowing cyan laser beam shooting right from the ship nose.
    if (92..=156).contains(&x) && (56..=60).contains(&y) {
        color = if y == 58 {
            Color::rgb(0xF4, 0xFF, 0xFF)
        } else {
            Color::rgb(0x28, 0xE6, 0xFF)
        };
    }

    // Sleek cyan delta-wing fighter on the left (pointing right, nose at 88, 58).
    let sx = x as i32 - 58;
    let sy = y as i32 - 58;
    if (-18..=28).contains(&sx) {
        let half_h = (28 - sx) * 20 / 46;
        if sy.abs() <= half_h && !(sx < -10 && sy.abs() < 6) {
            color = if sy.abs() + 3 >= half_h {
                Color::rgb(0x38, 0xEC, 0xFF)
            } else if (-2..=10).contains(&sx) && sy.abs() <= 4 {
                Color::rgb(0xFF, 0xE2, 0x58)
            } else {
                Color::rgb(0x18, 0x44, 0x7A)
            };
        }
    }
    // Thruster flame behind ship.
    if (26..=42).contains(&x) && (52..=64).contains(&y) {
        let dy = (y as i32 - 58).abs();
        let len = (x as i32 - 26) / 2;
        if dy <= len {
            color = if dy <= 2 {
                Color::rgb(0xFF, 0xFC, 0xB8)
            } else {
                Color::rgb(0xFF, 0x6A, 0x18)
            };
        }
    }

    if let Some(c) = sample_cover_title(
        "ASTRO BADGER",
        x,
        y,
        118,
        3,
        Color::rgb(0x48, 0xEE, 0xFF),
        Color::rgb(0x12, 0x26, 0x66),
    ) {
        color = c;
    }

    color
}

// ---------------------------------------------------------------------------
// Screenshots & Procedural Cover Art: Badger Dig (240x150)
// ---------------------------------------------------------------------------

fn build_badger_dig_screenshots() -> [BadgerDigSession; SCREENSHOT_COUNT] {
    // Shot 0: Fresh subterranean cave with diamonds & boulders.
    let mut shot0 = BadgerDigSession::with_language(LanguageTag::EN);
    shot0.step_tick();

    // Shot 1: Badger tunneling right & down toward sparkling diamonds.
    let mut shot1 = BadgerDigSession::with_language(LanguageTag::EN);
    for input in [
        AppInput::ArrowRight,
        AppInput::ArrowRight,
        AppInput::ArrowRight,
        AppInput::ArrowDown,
        AppInput::ArrowDown,
        AppInput::ArrowRight,
    ] {
        let _ = shot1.handle_input(input);
        shot1.step_tick();
    }

    // Shot 2: Deeper excavation with falling boulders settled.
    let mut shot2 = shot1;
    for input in [
        AppInput::ArrowRight,
        AppInput::ArrowDown,
        AppInput::ArrowLeft,
        AppInput::ArrowDown,
    ] {
        let _ = shot2.handle_input(input);
        shot2.step_tick();
        shot2.step_tick();
    }

    [shot0, shot1, shot2]
}

fn sample_badger_dig_cover(x: u32, y: u32) -> Color {
    // Earthy subterranean dirt layers with pebbles.
    let mut color = if y < 22 {
        Color::rgb(0x48, 0x52, 0x64) // riveted rock ceiling
    } else {
        Color::rgb(0x5E, 0x3A, 0x1E).lerp(Color::rgb(0x38, 0x20, 0x10), y, COVER_HEIGHT)
    };
    if y >= 22 && ((x * 17 + y * 31) & 0x1F) == 0 {
        color = Color::rgb(0x7C, 0x50, 0x2C);
    }

    // Dug dark tunnel corridor across the center.
    if (36..=92).contains(&y) && (22..=218).contains(&x) {
        color = Color::rgb(0x14, 0x10, 0x18);
    }

    // Shaded round boulders on the left & top.
    for (bx, by, rad) in [(54i32, 66i32, 18i32), (186, 62, 16)] {
        let dx = x as i32 - bx;
        let dy = y as i32 - by;
        let d2 = dx * dx + dy * dy;
        if d2 <= rad * rad {
            let hi = (dx + 6) * (dx + 6) + (dy + 6) * (dy + 6);
            color = if hi <= 42 {
                Color::rgb(0xBC, 0xC4, 0xD0)
            } else if d2 > (rad - 3) * (rad - 3) {
                Color::rgb(0x3E, 0x44, 0x50)
            } else {
                Color::rgb(0x7A, 0x82, 0x90)
            };
        }
    }

    // Sparkling cyan diamond in the center-right.
    let dx = (x as i32 - 140).abs();
    let dy = (y as i32 - 64).abs();
    if dx + dy <= 18 {
        color = if dx + dy <= 7 {
            Color::rgb(0xEE, 0xFF, 0xFF)
        } else if (x as i32) < 140 {
            Color::rgb(0x48, 0xF0, 0xFF)
        } else {
            Color::rgb(0x18, 0xA8, 0xE8)
        };
    }

    // Cute badger hero head peering in the tunnel on the left-center.
    if let Some(c) = sample_cover_badger(x as i32 - 96, y as i32 - 64) {
        color = c;
    }

    if let Some(c) = sample_cover_title(
        "BADGER DIG",
        x,
        y,
        118,
        3,
        Color::rgb(0xFF, 0xCC, 0x38),
        Color::rgb(0x3A, 0x1E, 0x0A),
    ) {
        color = c;
    }

    color
}

// ---------------------------------------------------------------------------
// Screenshots & Procedural Cover Art: Badger Cycles (240x150)
// ---------------------------------------------------------------------------

fn build_badger_cycles_screenshots() -> [BadgerCyclesSession; SCREENSHOT_COUNT] {
    // Shot 0: Opening 4-cycle launch on the neon grid.
    let mut shot0 = BadgerCyclesSession::with_language_and_gamepads(LanguageTag::EN, 0);
    for _ in 0..8 {
        shot0.step_tick();
    }

    // Shot 1: Mid-round criss-crossing neon light trails.
    let mut shot1 = BadgerCyclesSession::with_language_and_gamepads(LanguageTag::EN, 0);
    for _ in 0..10 {
        shot1.step_tick();
    }
    let _ = shot1.handle_input(AppInput::ArrowDown);
    for _ in 0..12 {
        shot1.step_tick();
    }
    let _ = shot1.handle_input(AppInput::ArrowRight);
    for _ in 0..8 {
        shot1.step_tick();
    }

    // Shot 2: Turbo duel with long trails across the arena.
    let mut shot2 = shot1;
    let _ = shot2.handle_input(AppInput::Char(' '));
    for _ in 0..14 {
        shot2.step_tick();
    }

    [shot0, shot1, shot2]
}

fn sample_badger_cycles_cover(x: u32, y: u32) -> Color {
    // Dark synthwave indigo grid backdrop.
    let mut color =
        Color::rgb(0x06, 0x08, 0x1C).lerp(Color::rgb(0x14, 0x0A, 0x2E), y, COVER_HEIGHT);
    if x.is_multiple_of(16) || y.is_multiple_of(16) {
        color = Color::rgb(0x1C, 0x24, 0x52);
    }

    // Cyan light ribbon (left -> turn down -> right).
    let on_cyan = ((24..=104).contains(&x) && (36..=44).contains(&y))
        || ((96..=104).contains(&x) && (36..=78).contains(&y))
        || ((96..=156).contains(&x) && (70..=78).contains(&y));
    if on_cyan {
        let core = ((24..=104).contains(&x) && (39..=41).contains(&y))
            || ((99..=101).contains(&x) && (39..=75).contains(&y))
            || ((99..=156).contains(&x) && (73..=75).contains(&y));
        color = if core {
            Color::rgb(0xE8, 0xFF, 0xFF)
        } else {
            Color::rgb(0x28, 0xE6, 0xFF)
        };
    }

    // Magenta light ribbon (right -> turn up -> left).
    let on_magenta = ((136..=216).contains(&x) && (86..=94).contains(&y))
        || ((136..=144).contains(&x) && (46..=94).contains(&y))
        || ((124..=144).contains(&x) && (46..=54).contains(&y));
    if on_magenta {
        let core = ((136..=216).contains(&x) && (89..=91).contains(&y))
            || ((139..=141).contains(&x) && (49..=91).contains(&y))
            || ((124..=141).contains(&x) && (49..=51).contains(&y));
        color = if core {
            Color::rgb(0xFF, 0xE4, 0xF4)
        } else {
            Color::rgb(0xFF, 0x3C, 0x9E)
        };
    }

    // Bright cycle headlights at the leading tips.
    if (154..=164).contains(&x) && (70..=78).contains(&y) {
        color = Color::rgb(0xFF, 0xFF, 0xFF);
    }
    if (116..=126).contains(&x) && (46..=54).contains(&y) {
        color = Color::rgb(0xFF, 0xFF, 0xFF);
    }

    if let Some(c) = sample_cover_title(
        "BADGER CYCLES",
        x,
        y,
        118,
        3,
        Color::rgb(0xFF, 0x4E, 0xB0),
        Color::rgb(0x16, 0x10, 0x42),
    ) {
        color = c;
    }

    color
}

// ---------------------------------------------------------------------------
// Screenshots & Procedural Cover Art: Badger Smash (240x150)
// ---------------------------------------------------------------------------

fn build_badger_smash_screenshots() -> [BadgerSmashSession; SCREENSHOT_COUNT] {
    // Shot 0: Opening serve on the neon court.
    let mut shot0 = BadgerSmashSession::with_language_and_gamepads(LanguageTag::EN, 0);
    for _ in 0..35 {
        shot0.step_tick();
    }

    // Shot 1: Mid-rally disc flying across the center net.
    let mut shot1 = BadgerSmashSession::with_language_and_gamepads(LanguageTag::EN, 0);
    for _ in 0..55 {
        shot1.step_tick();
    }

    // Shot 2: Deeper rally with P1 moving & power smash primed.
    let mut shot2 = shot1;
    let _ = shot2.handle_input(AppInput::ArrowUp);
    let _ = shot2.handle_input(AppInput::Char(' '));
    for _ in 0..24 {
        shot2.step_tick();
    }

    [shot0, shot1, shot2]
}

fn sample_badger_smash_cover(x: u32, y: u32) -> Color {
    // Vibrant retro-arcade teal court floor.
    let mut color =
        Color::rgb(0x0A, 0x26, 0x3E).lerp(Color::rgb(0x0E, 0x38, 0x52), y, COVER_HEIGHT);

    // Top & bottom neon rails.
    if (12..=15).contains(&y) || (102..=105).contains(&y) {
        color = Color::rgb(0x48, 0xF0, 0xFF);
    }

    // Left & right goal zone stripes (3-PT yellow outer, 5-PT red center).
    if (16..=101).contains(&y) && !(14..COVER_WIDTH - 14).contains(&x) {
        color = if (44..=74).contains(&y) {
            Color::rgb(0xFF, 0x3C, 0x3C)
        } else {
            Color::rgb(0xFF, 0xD2, 0x1E)
        };
    }

    // Dashed white center net line.
    if (118..=121).contains(&x) && (16..=101).contains(&y) && ((y / 6) & 1) == 0 {
        color = Color::rgb(0xE8, 0xF4, 0xFF);
    }

    // Blazing gold Power-Smash disc comet trail flying right-to-left/left-to-right.
    if (76..=164).contains(&x) && (48..=68).contains(&y) {
        let dy = (y as i32 - 58).abs();
        let spread = (x as i32 - 76) / 9;
        if dy <= spread.max(2) {
            color = if dy <= 3 {
                Color::rgb(0xFF, 0xF8, 0xB8)
            } else {
                Color::rgb(0xFF, 0x7A, 0x1C)
            };
        }
    }

    // Glowing disc at (164, 58).
    let ddx = x as i32 - 164;
    let ddy = y as i32 - 58;
    let dd2 = ddx * ddx + ddy * ddy;
    if dd2 <= 13 * 13 {
        color = if dd2 <= 6 * 6 {
            Color::rgb(0xFF, 0xFF, 0xFF)
        } else if dd2 <= 10 * 10 {
            Color::rgb(0xFF, 0xD8, 0x38)
        } else {
            Color::rgb(0xFF, 0x54, 0x18)
        };
    }

    // P1 Cyan Badger athlete on the left (52, 60).
    let p1x = x as i32 - 52;
    let p1y = y as i32 - 60;
    if p1x * p1x + p1y * p1y <= 14 * 14 {
        color = if p1y < -4 {
            Color::rgb(0x28, 0xE6, 0xFF) // cyan headband
        } else if p1x.abs() <= 3 {
            Color::rgb(0xF6, 0xF8, 0xFC) // white badger stripe
        } else {
            Color::rgb(0x20, 0x28, 0x38)
        };
    }

    // P2 Crimson Badger athlete on the right (196, 62).
    let p2x = x as i32 - 196;
    let p2y = y as i32 - 62;
    if p2x * p2x + p2y * p2y <= 14 * 14 {
        color = if p2y < -4 {
            Color::rgb(0xFF, 0x42, 0x42) // red headband
        } else if p2x.abs() <= 3 {
            Color::rgb(0xF6, 0xF8, 0xFC)
        } else {
            Color::rgb(0x20, 0x28, 0x38)
        };
    }

    if let Some(c) = sample_cover_title(
        "BADGER SMASH",
        x,
        y,
        118,
        3,
        Color::rgb(0x52, 0xFF, 0x7A),
        Color::rgb(0x0A, 0x2A, 0x1A),
    ) {
        color = c;
    }

    color
}

// ---------------------------------------------------------------------------
// Super Badger Screenshots & Procedural SNES Cover Art (240x150)
// ---------------------------------------------------------------------------

fn build_super_badger_screenshots() -> [SuperBadgerSession; SCREENSHOT_COUNT] {
    // Shot 0: SNES Badger Land Overworld Map with first branching fork unlocked!
    let mut shot0 = SuperBadgerSession::with_language(LanguageTag::EN);
    shot0.open_world_map();
    shot0
        .world_map_mut()
        .mark_stage_cleared(SuperBadgerStageId::BadgerIsland);
    shot0.step_once();

    // Shot 1: World 1-1 Badger Island sunny sprint & jump toward opening '?' blocks.
    let mut shot1 = SuperBadgerSession::with_language(LanguageTag::EN);
    shot1.start_stage_immediately(SuperBadgerStageId::BadgerIsland);
    for _ in 0..18 {
        let _ = shot1.handle_input(AppInput::ArrowRight);
        shot1.step_once();
    }
    let _ = shot1.handle_input(AppInput::Char(' '));
    for _ in 0..7 {
        shot1.step_once();
    }

    // Shot 2: World 1-2B Donut Cavern underground crystal ledges.
    let mut shot2 = SuperBadgerSession::with_language(LanguageTag::EN);
    shot2.start_stage_immediately(SuperBadgerStageId::DonutCavern);
    for _ in 0..22 {
        let _ = shot2.handle_input(AppInput::ArrowRight);
        shot2.step_once();
    }

    [shot0, shot1, shot2]
}

fn sample_super_badger_cover(x: u32, y: u32) -> Color {
    // Vibrant SNES Super Mario World cerulean sky gradient.
    let mut color =
        Color::rgb(0x38, 0x90, 0xF8).lerp(Color::rgb(0xA4, 0xDE, 0xFF), y, COVER_HEIGHT);

    let xi = x as i32;
    let yi = y as i32;

    // Fluffy white SNES clouds in the upper sky.
    for (cx, cy) in [(48i32, 34i32), (186i32, 28i32)] {
        let d1 = (xi - cx) * (xi - cx) + (yi - cy) * (yi - cy) * 2;
        let d2 = (xi - (cx + 14)) * (xi - (cx + 14)) + (yi - (cy - 3)) * (yi - (cy - 3)) * 2;
        let d3 = (xi - (cx + 28)) * (xi - (cx + 28)) + (yi - cy) * (yi - cy) * 2;
        if d1 <= 160 || d2 <= 210 || d3 <= 150 {
            color = Color::rgb(0xFC, 0xFC, 0xFC);
        }
    }

    // Iconic tall rounded SMW spotted hills in the midground.
    let hx = xi - 56;
    let hill_top = 56 + (hx * hx) / 26;
    if yi >= hill_top && yi < 118 {
        let spot = (hx + 10) * (hx + 10) + (yi - 86) * (yi - 86) / 2 <= 24;
        color = if yi <= hill_top + 1 {
            Color::rgb(0x0A, 0x10, 0x14)
        } else if spot {
            Color::rgb(0x64, 0xD8, 0x84)
        } else {
            Color::rgb(0x2A, 0xA8, 0x54)
        };
    }

    // Glossy green SNES warp pipe on the right (x = 186..218, y = 76..118).
    if (184..220).contains(&xi) && (76..90).contains(&yi) {
        color = if xi == 184 || xi == 219 || yi == 76 || yi == 89 {
            Color::rgb(0x08, 0x0C, 0x10)
        } else if (190..198).contains(&xi) {
            Color::rgb(0x98, 0xF8, 0x70)
        } else if xi >= 210 {
            Color::rgb(0x14, 0x64, 0x20)
        } else {
            Color::rgb(0x24, 0xA8, 0x30)
        };
    } else if (188..216).contains(&xi) && (90..118).contains(&yi) {
        color = if xi == 188 || xi == 215 {
            Color::rgb(0x08, 0x0C, 0x10)
        } else if (193..199).contains(&xi) {
            Color::rgb(0x98, 0xF8, 0x70)
        } else if xi >= 208 {
            Color::rgb(0x14, 0x64, 0x20)
        } else {
            Color::rgb(0x24, 0xA8, 0x30)
        };
    }

    // Floating golden '?' block at (120..144, 44..68).
    if (120..144).contains(&xi) && (44..68).contains(&yi) {
        let bx = xi - 120;
        let by = yi - 44;
        if bx == 0 || bx == 23 || by == 0 || by == 23 {
            color = Color::rgb(0x08, 0x0A, 0x10);
        } else if (bx == 3 || bx == 20) && (by == 3 || by == 20) {
            color = Color::rgb(0xA4, 0x5C, 0x10);
        } else {
            let q = matches!(
                (bx / 2, by / 2),
                (4..=7, 2) | (3, 3) | (7..=8, 3..=4) | (6, 5) | (5, 6..=7) | (5, 9)
            );
            color = if q {
                Color::rgb(0xFC, 0xFC, 0xFC)
            } else {
                Color::rgb(0xFF, 0xC8, 0x20)
            };
        }
    }

    // Super Badger hero mid-jump at (76..108, 56..96) with red cap, badger stripes & blue overalls!
    if (76..108).contains(&xi) && (56..96).contains(&yi) {
        let lx = (xi - 76) / 2;
        let ly = (yi - 56) / 2;
        if ly <= 2 && (3..=13).contains(&lx) {
            color = Color::rgb(0xE8, 0x28, 0x28); // Mario red cap!
        } else if (3..=7).contains(&ly) && (3..=12).contains(&lx) {
            color = if (7..=9).contains(&lx) {
                Color::rgb(0x20, 0x24, 0x30) // Badger eye stripe!
            } else {
                Color::rgb(0xFC, 0xFC, 0xFC)
            };
        } else if (8..=15).contains(&ly) && (3..=12).contains(&lx) {
            color = if (lx == 6 || lx == 10) && ly == 10 {
                Color::rgb(0xFF, 0xEC, 0x58) // Gold overall buttons!
            } else {
                Color::rgb(0x24, 0x58, 0xE0) // Royal blue overalls!
            };
        } else if (16..=19).contains(&ly) && ((3..=7).contains(&lx) || (9..=13).contains(&lx)) {
            color = Color::rgb(0x78, 0x38, 0x14); // Boots!
        }
    }

    // Grassy SNES ground band (y = 114..150).
    if yi >= 114 {
        color = if yi == 114 {
            Color::rgb(0x08, 0x0A, 0x10)
        } else if yi <= 116 {
            Color::rgb(0x88, 0xF0, 0x68)
        } else if yi <= 122 {
            Color::rgb(0x38, 0xC0, 0x40)
        } else if yi == 123 {
            Color::rgb(0x08, 0x0A, 0x10)
        } else {
            Color::rgb(0xC8, 0x84, 0x44)
        };
    }

    // Bold SNES title banner "SUPER BADGER" at bottom.
    if let Some(c) = sample_cover_title(
        "SUPER BADGER",
        x,
        y,
        122,
        3,
        Color::rgb(0xFF, 0xE4, 0x38),
        Color::rgb(0x98, 0x1C, 0x1C),
    ) {
        color = c;
    }

    color
}

// ---------------------------------------------------------------------------
// Badger Alpine Preview Reel & Procedural Cover Art (240x150)
// ---------------------------------------------------------------------------

fn build_badger_alpine_screenshots() -> [BadgerAlpineSession; SCREENSHOT_COUNT] {
    // Shot 1: Sunlit Badger Ridge carving right past alpine pines.
    let mut shot0 =
        BadgerAlpineSession::with_course(LanguageTag::EN, AlpineCourseId::BadgerRidge, 0, 0, 0);
    let _ = shot0.handle_input(AppInput::ArrowRight);
    for _ in 0..32 {
        let _ = shot0.step_tick();
    }

    // Shot 2: Glacier Run high-speed aero tuck down the steep glacier slope.
    let mut shot1 = BadgerAlpineSession::with_course(
        LanguageTag::EN,
        AlpineCourseId::GlacierRun,
        1_250,
        1_250,
        0,
    );
    let _ = shot1.handle_input(AppInput::ArrowDown);
    for _ in 0..48 {
        let _ = shot1.step_tick();
    }

    // Shot 3: Yeti Summit dusk alpine jump over the black-diamond ridge.
    let mut shot2 = BadgerAlpineSession::with_course(
        LanguageTag::EN,
        AlpineCourseId::YetiSummit,
        3_400,
        3_400,
        0,
    );
    let _ = shot2.handle_input(AppInput::ArrowLeft);
    for _ in 0..36 {
        let _ = shot2.step_tick();
    }
    let _ = shot2.handle_input(AppInput::Char(' '));
    for _ in 0..6 {
        let _ = shot2.step_tick();
    }

    [shot0, shot1, shot2]
}

fn sample_badger_alpine_cover(x: u32, y: u32) -> Color {
    let xi = x as i32;
    let yi = y as i32;

    // Crisp alpine zenith-to-horizon sky gradient.
    let sky_top = Color::rgb(0x10, 0x3E, 0x9C);
    let sky_bot = Color::rgb(0x8E, 0xD0, 0xFA);
    let mut color = sky_top.lerp(sky_bot, y.min(72), 72);

    // Bright alpine sun in upper right.
    let sdx = xi - 196;
    let sdy = yi - 24;
    if sdx * sdx + sdy * sdy <= 81 {
        color = Color::rgb(0xFF, 0xFA, 0xD2);
    }

    // Snow-capped alpine mountain range silhouette across the upper horizon.
    let peak_a = 56 - (xi - 68).abs() * 2 / 3;
    let peak_b = 52 - (xi - 148).abs() * 3 / 4;
    let peak_c = 60 - (xi - 216).abs() * 2 / 3;
    let ridge_y = peak_a.min(peak_b).min(peak_c);
    if yi >= ridge_y && yi < 74 {
        let depth = yi - ridge_y;
        color = if depth < 10 {
            Color::rgb(0xF6, 0xFA, 0xFF)
        } else {
            Color::rgb(0x62, 0x86, 0xB8)
        };
    }

    // 3D perspective snow slope below y = 66 with alternating corduroy bands & red/blue piste edges.
    if yi >= 66 {
        let dy = (yi - 65).max(1);
        let half_piste = (dy * 105) / 84 + 18;
        let dx = (xi - 120).abs();
        let band = ((dy / 9) & 1) == 0;
        if (dx - half_piste).abs() <= 2 {
            color = if band {
                Color::rgb(0xE8, 0x2C, 0x38)
            } else {
                Color::rgb(0x1E, 0x72, 0xE8)
            };
        } else if dx < half_piste {
            color = if band {
                Color::rgb(0xF4, 0xF9, 0xFF)
            } else {
                Color::rgb(0xDE, 0xEC, 0xFC)
            };
        } else {
            color = if band {
                Color::rgb(0xB8, 0xD2, 0xEE)
            } else {
                Color::rgb(0xA4, 0xC0, 0xE2)
            };
        }
    }

    // Flanking snow-dusted alpine pine trees.
    for (tx, ty, h) in [(36i32, 102i32, 34i32), (204, 106, 36)] {
        let dx = (xi - tx).abs();
        let dy = ty - yi;
        if dy >= 0 && dy <= h {
            let half = ((h - dy) * 14) / h.max(1);
            if dx <= half {
                color = if dy > (h * 7) / 10 {
                    Color::rgb(0xF2, 0xF8, 0xFF)
                } else {
                    Color::rgb(0x16, 0x56, 0x32)
                };
            }
        }
    }

    // Red & blue slalom gate poles flanking the carving Badger skier.
    if (68..=104).contains(&yi) {
        if (xi - 78).abs() <= 1 {
            color = Color::rgb(0xE8, 0x2C, 0x38);
        } else if (xi - 162).abs() <= 1 {
            color = Color::rgb(0x1E, 0x72, 0xE8);
        }
    }

    // Foreground carving Badger skier in red/gold alpine suit centered at (120, 96).
    let sx = xi - 120;
    let sy = yi - 96;
    if (-16..=18).contains(&sx) && (-26..=16).contains(&sy) {
        if (8..=15).contains(&sy) && ((sx + 5).abs() <= 1 || (sx - 5).abs() <= 1) {
            color = Color::rgb(0x1A, 0x22, 0x34); // twin skis
        } else if (-8..=7).contains(&sy) && sx.abs() <= 7 {
            color = if sx.abs() <= 2 {
                Color::rgb(0xF8, 0xFA, 0xFF)
            } else {
                Color::rgb(0xE8, 0x2C, 0x38)
            };
        } else if (-20..=-9).contains(&sy) && sx * sx + (sy + 14) * (sy + 14) <= 36 {
            color = if sx.abs() <= 2 {
                Color::rgb(0xF8, 0xFA, 0xFF)
            } else {
                Color::rgb(0x1E, 0x24, 0x32)
            };
        }
    }

    // Bold title banner "BADGER ALPINE" at the bottom.
    if let Some(c) = sample_cover_title(
        "BADGER ALPINE",
        x,
        y,
        122,
        3,
        Color::rgb(0x38, 0xE8, 0xFF),
        Color::rgb(0x0E, 0x28, 0x5E),
    ) {
        color = c;
    }

    color
}

fn build_burnt_badger_screenshots() -> [BurntBadgerSession; SCREENSHOT_COUNT] {
    // Shot 0: 4-player Character Select lobby with 4 Badger Chefs joined.
    let mut shot0 = BurntBadgerSession::with_language(LanguageTag::EN);
    shot0.set_connected_gamepads(0b1111);

    // Shot 1: Overworld Level Map with stars unlocked & Foodtruck on Harbor Pier.
    let mut prog = CampaignProgress::new();
    let _ = prog.record_result(0, 3, 250);
    let _ = prog.record_result(1, 2, 180);
    let _ = prog.record_result(2, 2, 210);
    let shot1 = BurntBadgerSession::preview_world_map(LanguageTag::EN, prog, 3);

    // Shot 2: Live 4-player kitchen rush inside Burger Barn.
    let mut shot2 = BurntBadgerSession::preview_in_kitchen(LanguageTag::EN, 2, 4);
    for _ in 0..8 {
        shot2.step_tick();
    }

    [shot0, shot1, shot2]
}

fn sample_burnt_badger_cover(x: u32, y: u32) -> Color {
    let xi = x as i32;
    let yi = y as i32;

    // Warm dark bistro gradient with subtle checkerboard kitchen tiles in the lower half.
    let mut color = if yi >= 94 {
        if ((xi / 14) + (yi / 10)) % 2 == 0 {
            Color::rgb(0x46, 0x2A, 0x20)
        } else {
            Color::rgb(0x36, 0x20, 0x1A)
        }
    } else {
        let r = (0x54 + (yi * 90) / 94).clamp(0, 255) as u8;
        let g = (0x1C + (yi * 38) / 94).clamp(0, 255) as u8;
        let b = (0x16 + (yi * 10) / 94).clamp(0, 255) as u8;
        Color::rgb(r, g, b)
    };

    // Roaring stylized flames rising behind the Badger Chef.
    for (fx, fh, fw) in [(62i32, 68i32, 28i32), (120, 82, 36), (178, 66, 28)] {
        let dx = (xi - fx).abs();
        let dy = 104 - yi;
        if dy >= 0 && dy <= fh {
            let half = ((fh - dy) * fw) / fh.max(1);
            if dx <= half {
                color = if dy < fh / 3 && dx <= half / 2 {
                    Color::rgb(0xFF, 0xF2, 0x78)
                } else if dy < (fh * 2) / 3 {
                    Color::rgb(0xFF, 0x8E, 0x1E)
                } else {
                    Color::rgb(0xE8, 0x32, 0x1E)
                };
            }
        }
    }

    // Proud Badger Chef centered at (120, 74) with tall white toque & crimson apron.
    let cx = xi - 120;
    let cy = yi - 74;
    if (-30..=30).contains(&cx) && (-48..=36).contains(&cy) {
        // Tall puffy white chef toque (cy = -46..-20)
        if (-46..=-20).contains(&cy) && cx.abs() <= 20 {
            let puff = (cx + 10) * (cx + 10) + (cy + 36) * (cy + 36) <= 144
                || (cx - 10) * (cx - 10) + (cy + 36) * (cy + 36) <= 144
                || cx * cx + (cy + 40) * (cy + 40) <= 169
                || (-30..=-20).contains(&cy) && cx.abs() <= 16;
            if puff {
                color = if cy >= -23 {
                    Color::rgb(0xFF, 0xCC, 0x32)
                } else {
                    Color::rgb(0xF8, 0xFA, 0xFF)
                };
            }
        } else if (-19..=6).contains(&cy) && cx * cx + (cy + 7) * (cy + 7) <= 324 {
            // Badger head with iconic black-white-black stripes
            color = if (-10..=-6).contains(&cy) && (cx.abs() >= 6 && cx.abs() <= 9) {
                Color::rgb(0xFF, 0xD6, 0x2E) // bright eyes
            } else if (-1..=3).contains(&cy) && cx.abs() <= 3 {
                Color::rgb(0x12, 0x14, 0x1C) // nose
            } else if cx.abs() >= 5 && cx.abs() <= 11 {
                Color::rgb(0x1C, 0x20, 0x2C)
            } else {
                Color::rgb(0xF0, 0xF4, 0xFA)
            };
        } else if (7..=34).contains(&cy) && cx.abs() <= 22 {
            // Crimson chef apron with gold neckerchief
            color = if (7..=13).contains(&cy) && cx.abs() <= 9 {
                Color::rgb(0xFF, 0xCC, 0x32)
            } else {
                Color::rgb(0xDC, 0x2E, 0x34)
            };
        }
    }

    // Bold title banner "BURNT BADGER" at the bottom.
    if let Some(c) = sample_cover_title(
        "BURNT BADGER",
        x,
        y,
        122,
        3,
        Color::rgb(0xFF, 0xD6, 0x32),
        Color::rgb(0x5A, 0x16, 0x0E),
    ) {
        color = c;
    }

    color
}

fn build_badger_sunset_screenshots() -> [BadgerSunsetSession; SCREENSHOT_COUNT] {
    // Shot 0: Coastal Sunset Beach opening sprint at high speed.
    let mut shot0 = BadgerSunsetSession::with_language(LanguageTag::EN);
    for _ in 0..38 {
        shot0.step_tick();
    }

    // Shot 1: Terracotta Red Canyon highway sweeping curves.
    let mut shot1 = BadgerSunsetSession::with_language(LanguageTag::EN);
    shot1.jump_to_stage(SunsetStageNode::new(1, 1));
    for _ in 0..42 {
        shot1.step_tick();
    }

    // Shot 2: 4-player 2x2 splitscreen showcase on Midnight Synthwave Neon Strip!
    let mut shot2 = BadgerSunsetSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
    shot2.jump_to_stage(SunsetStageNode::new(3, 2));
    for _ in 0..44 {
        shot2.step_tick();
    }

    [shot0, shot1, shot2]
}

fn sample_badger_sunset_cover(x: u32, y: u32) -> Color {
    let xi = x as i32;
    let yi = y as i32;

    // Vivid 80s sunset gradient sky above horizon (`y = 78`), coastal highway below.
    let mut color = if yi < 78 {
        if yi < 38 {
            Color::rgb(0x16, 0x0A, 0x34).lerp(Color::rgb(0xB8, 0x2C, 0x6A), yi as u32, 38)
        } else {
            Color::rgb(0xB8, 0x2C, 0x6A).lerp(Color::rgb(0xFF, 0xB4, 0x44), (yi - 38) as u32, 40)
        }
    } else {
        // Perspective sunset highway converging toward (120, 78)
        let dy = (yi - 78).max(1);
        let half_road = 8 + (dy * 110) / 72;
        let dx = (xi - 120).abs();
        let stripe = ((dy / 5) & 1) == 0;
        if dx <= half_road {
            if dx <= 2 && ((dy / 7) & 1) == 0 {
                Color::rgb(0xFF, 0xE6, 0x8C)
            } else if stripe {
                Color::rgb(0x4E, 0x4A, 0x5C)
            } else {
                Color::rgb(0x3E, 0x3A, 0x4C)
            }
        } else if dx <= half_road + 6 {
            if stripe {
                Color::rgb(0xF0, 0x32, 0x42)
            } else {
                Color::rgb(0xFA, 0xF6, 0xF0)
            }
        } else if stripe {
            Color::rgb(0xE8, 0xBA, 0x6E)
        } else {
            Color::rgb(0xD4, 0xA2, 0x58)
        }
    };

    // Giant striped OutRun sunset sun centered at (120, 56).
    let sdx = xi - 120;
    let sdy = yi - 56;
    if sdx * sdx + sdy * sdy <= 32 * 32 && yi < 78 {
        let gap = sdy > 3 && ((sdy % 6) == 0 || (sdy > 14 && (sdy % 6) == 1));
        if !gap {
            color = Color::rgb(0xFF, 0xF2, 0x68).lerp(
                Color::rgb(0xFF, 0x34, 0x68),
                ((sdy + 32) as u32).min(64),
                64,
            );
        }
    }

    // Twin palm tree silhouettes framing the left and right edges.
    for &(px, dir) in &[(34i32, 1i32), (206i32, -1i32)] {
        let trunk_x = px + ((92 - yi).max(0) * dir) / 14;
        if (40..=104).contains(&yi) && (xi - trunk_x).abs() <= 3 {
            color = Color::rgb(0x20, 0x10, 0x2E);
        }
        let fdx = xi - (px + dir * 4);
        let fdy = yi - 40;
        if (-14..=14).contains(&fdy) && fdx.abs() <= 28 {
            let arch = (fdx * fdx) / 48;
            if (fdy - arch + 4).abs() <= 3 {
                color = Color::rgb(0x1C, 0x0E, 0x2A);
            }
        }
    }

    // Cherry-red convertible silhouette roaring down the center (`y = 84..116`).
    let cx = xi - 120;
    let cy = yi - 102;
    if (-14..=12).contains(&cy) && cx.abs() <= 34 {
        if (2..=11).contains(&cy) && (18..=30).contains(&cx.abs()) {
            color = Color::rgb(0x12, 0x12, 0x1C); // Wide rear tires
        } else if (-4..=6).contains(&cy) && cx.abs() <= 30 {
            if (0..=2).contains(&cy) && (14..=26).contains(&cx.abs()) {
                color = Color::rgb(0xFF, 0x38, 0x38); // Glowing taillights
            } else {
                color = Color::rgb(0xDE, 0x1E, 0x32); // Cherry-red roadster body
            }
        } else if (-12..=-5).contains(&cy) && cx.abs() <= 20 {
            color = Color::rgb(0x28, 0x3C, 0x62); // Tinted windshield
        }
    }

    // Bold 80s title banner "BADGER SUNSET" at the bottom.
    if let Some(c) = sample_cover_title(
        "BADGER SUNSET",
        x,
        y,
        122,
        2,
        Color::rgb(0xFF, 0xF0, 0x66),
        Color::rgb(0x4C, 0x10, 0x3C),
    ) {
        color = c;
    }

    color
}

fn build_tomb_badger_screenshots() -> [TombBadgerSession; SCREENSHOT_COUNT] {
    // Shot 0: Chamber 1 — Sunken Atrium opening sandstone hall.
    let mut shot0 =
        TombBadgerSession::with_chamber(LanguageTag::EN, TombChamberId::SunkenAtrium, 0);
    for _ in 0..8 {
        shot0.step_tick();
    }

    // Shot 1: Chamber 2 — Pillar Hall mossy chasm platforms.
    let mut shot1 =
        TombBadgerSession::with_chamber(LanguageTag::EN, TombChamberId::PillarHall, 750);
    for _ in 0..12 {
        shot1.step_tick();
    }

    // Shot 2: Chamber 3 — Sanctuary Vault obsidian & gold stepped pyramid.
    let mut shot2 =
        TombBadgerSession::with_chamber(LanguageTag::EN, TombChamberId::SanctuaryVault, 2_250);
    for _ in 0..16 {
        shot2.step_tick();
    }

    [shot0, shot1, shot2]
}

fn sample_tomb_badger_cover(x: u32, y: u32) -> Color {
    let xi = x as i32;
    let yi = y as i32;

    // Deep twilight temple sky above, warm torchlit stone terrace below (`y = 92`).
    let mut color = if yi < 92 {
        Color::rgb(0x0E, 0x12, 0x24).lerp(Color::rgb(0x3E, 0x24, 0x34), yi as u32, 92)
    } else {
        let tile = (((xi / 18) + (yi / 10)) & 1) == 0;
        if tile {
            Color::rgb(0x88, 0x68, 0x48)
        } else {
            Color::rgb(0x6E, 0x52, 0x38)
        }
    };

    // Faceted low-poly golden-sandstone temple pyramid centered at x = 120.
    if (24..94).contains(&yi) {
        let half = ((yi - 24) * 78) / 70;
        let dx = xi - 120;
        if dx.abs() <= half {
            // Left face catches warm torchlight, right face in cool shadow!
            let tier = ((yi - 24) / 14) & 1;
            color = if dx < 0 {
                if tier == 0 {
                    Color::rgb(0xD8, 0xA8, 0x5E)
                } else {
                    Color::rgb(0xC2, 0x92, 0x4C)
                }
            } else if tier == 0 {
                Color::rgb(0x8C, 0x66, 0x3A)
            } else {
                Color::rgb(0x74, 0x52, 0x30)
            };
            // Glowing golden temple doorway at the pyramid base.
            if yi >= 66 && dx.abs() <= 14 {
                color = Color::rgb(0xFF, 0xD2, 0x44);
            }
        }
    }

    // Twin flickering temple braziers framing the foreground.
    for &tx in &[42i32, 198i32] {
        let fdx = (xi - tx).abs();
        if (60..=82).contains(&yi) && fdx <= ((yi - 60) / 2).min(9) {
            color = if yi < 70 {
                Color::rgb(0xFF, 0xE2, 0x52)
            } else {
                Color::rgb(0xFF, 0x7A, 0x20)
            };
        } else if (83..=114).contains(&yi) && fdx <= 7 {
            color = Color::rgb(0x5A, 0x4A, 0x3E);
        }
    }

    // Heroic low-poly Badger explorer silhouette in the foreground.
    let bx = xi - 120;
    let by = yi - 92;
    if (-18..=16).contains(&by) {
        if (-18..=-8).contains(&by) && bx.abs() <= 7 {
            color = if bx.abs() <= 2 {
                Color::rgb(0xF4, 0xF6, 0xFA)
            } else {
                Color::rgb(0x22, 0x26, 0x32)
            };
        } else if (-7..=6).contains(&by) && bx.abs() <= 10 {
            color = Color::rgb(0x2A, 0x8A, 0x86); // Explorer teal vest
        } else if (7..=16).contains(&by) && (2..=8).contains(&bx.abs()) {
            color = Color::rgb(0x38, 0x2E, 0x28); // Boots
        }
    }

    // Bold title banner "TOMB BADGER" at the bottom.
    if let Some(c) = sample_cover_title(
        "TOMB BADGER",
        x,
        y,
        122,
        2,
        Color::rgb(0xFF, 0xD6, 0x52),
        Color::rgb(0x28, 0x16, 0x18),
    ) {
        color = c;
    }

    color
}

fn build_badger_zero_screenshots() -> [BadgerZeroSession; SCREENSHOT_COUNT] {
    // Shot 0: Neon City high-speed Mode-7 run.
    let shot0 = BadgerZeroSession::preview_racing(ZeroTrackId::NeonCity, 28);
    // Shot 1: Cobalt Ocean coastal anti-grav highway.
    let shot1 = BadgerZeroSession::preview_racing(ZeroTrackId::CobaltOcean, 36);
    // Shot 2: 4-player 2x2 splitscreen showcase on Magma Core.
    let mut shot2 = BadgerZeroSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
    shot2.start_race();
    for _ in 0..84 {
        shot2.step_once();
    }
    [shot0, shot1, shot2]
}

fn sample_badger_zero_cover(x: u32, y: u32) -> Color {
    let xi = x as i32;
    let yi = y as i32;

    // Deep synthwave night sky above, neon Mode-7 speedway receding to horizon (`y = 66`).
    let mut color = if yi < 66 {
        let bldg_h = 8 + (((xi / 14) * 19 + 5) & 15);
        if yi >= 66 - bldg_h {
            if (xi % 6 == 2) && (yi % 5 == 1) {
                Color::rgb(0x38, 0xF0, 0xFF)
            } else {
                Color::rgb(0x16, 0x1A, 0x3E)
            }
        } else {
            Color::rgb(0x0A, 0x0C, 0x26).lerp(Color::rgb(0x3E, 0x16, 0x68), yi as u32, 66)
        }
    } else {
        let dy = (yi - 65).max(1);
        let road_half = 18 + (dy * 115) / 85;
        let dx = (xi - 120).abs();
        if dx <= road_half {
            if dx >= road_half - 5 {
                // Glowing magenta/cyan energy guardrails!
                if ((yi >> 2) & 1) == 0 {
                    Color::rgb(0xFF, 0x42, 0xB8)
                } else {
                    Color::rgb(0x38, 0xF0, 0xFF)
                }
            } else if dx <= 2 && ((yi >> 3) & 1) == 0 {
                Color::rgb(0xFF, 0xE6, 0x4A) // Center speed line
            } else {
                Color::rgb(0x2E, 0x36, 0x4E)
            }
        } else {
            Color::rgb(0x0E, 0x12, 0x28)
        }
    };

    // Sleek Blue Badger hover-craft surging forward at center (`(120, 94)`).
    let cx = xi - 120;
    let cy = yi - 94;
    let ax = cx.abs();
    if (-14..=14).contains(&cy) {
        let half_w = if cy < -4 {
            (cy + 16) * 2
        } else {
            24 + (cy + 4)
        };
        if ax <= half_w {
            if cy >= 10 && (6..=15).contains(&ax) {
                color = Color::rgb(0xFF, 0xB8, 0x38); // Twin afterburner glow
            } else if (-6..=3).contains(&cy) && ax <= 6 {
                color = Color::rgb(0x78, 0xF2, 0xFF); // Cockpit canopy
            } else if ax >= half_w - 4 || ax <= 2 {
                color = Color::rgb(0xFF, 0xDC, 0x42); // Gold racing trim
            } else {
                color = Color::rgb(0x2A, 0x82, 0xFF); // Blue Badger hull
            }
        }
    }

    // Bold title banner "BADGER ZERO" at the bottom.
    if let Some(c) = sample_cover_title(
        "BADGER ZERO",
        x,
        y,
        122,
        2,
        Color::rgb(0x38, 0xF0, 0xFF),
        Color::rgb(0x16, 0x10, 0x38),
    ) {
        color = c;
    }

    color
}
