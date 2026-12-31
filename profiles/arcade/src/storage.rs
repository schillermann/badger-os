//! Per-game crash-safe `badger-store` persistence (`R12`, `R15`).
//!
//! Every game installed in Badger OS owns its own isolated [`RootId`] in the content-addressed
//! `badger-store` catalog so Badger Maze, Bomber Badger, and future games can each persist
//! arbitrary save data (high scores, settings, progress) atomically with A/B superblock commits,
//! SHA-256 integrity verification, and automatic copy-forward garbage collection.

use badger_abi::AudioVolume;
use badger_maze::{HighScoreTable, HIGH_SCORE_WIRE_BYTES};
use badger_store::{CommitReceipt, ObjectStore, RootId, StoreFault};
use burnt_badger::{CampaignProgress, PROGRESS_WIRE_BYTES};

use crate::catalog::GameId;

/// Reserved `badger-store` [`RootId`] for console-wide Badger Arcade settings (e.g. HDMI master
/// audio volume).
pub const CONSOLE_SETTINGS_ROOT: RootId = RootId::new(0x0003_0000);
/// Reserved `badger-store` [`RootId`] for Badger Maze persistent save data (Hall of Fame).
pub const BADGER_MAZE_DATA_ROOT: RootId = RootId::new(0x0003_0001);
/// Reserved `badger-store` [`RootId`] for Bomber Badger persistent save data.
pub const BOMBER_BADGER_DATA_ROOT: RootId = RootId::new(0x0003_0002);
/// Reserved `badger-store` [`RootId`] for Badger Fall persistent save data.
pub const BADGER_FALL_DATA_ROOT: RootId = RootId::new(0x0003_0003);
/// Reserved `badger-store` [`RootId`] for Badger Kart persistent save data.
pub const BADGER_KART_DATA_ROOT: RootId = RootId::new(0x0003_0004);
/// Reserved `badger-store` [`RootId`] for Super Badger persistent save data.
pub const SUPER_BADGER_DATA_ROOT: RootId = RootId::new(0x0003_0005);
/// Reserved `badger-store` [`RootId`] for Astro Badger persistent save data.
pub const ASTRO_BADGER_DATA_ROOT: RootId = RootId::new(0x0003_0007);
/// Reserved `badger-store` [`RootId`] for Badger Dig persistent save data.
pub const BADGER_DIG_DATA_ROOT: RootId = RootId::new(0x0003_0008);
/// Reserved `badger-store` [`RootId`] for Badger Cycles persistent save data.
pub const BADGER_CYCLES_DATA_ROOT: RootId = RootId::new(0x0003_0009);
/// Reserved `badger-store` [`RootId`] for Badger Smash persistent save data.
pub const BADGER_SMASH_DATA_ROOT: RootId = RootId::new(0x0003_000A);
/// Reserved `badger-store` [`RootId`] for Badger Alpine persistent save data.
pub const BADGER_ALPINE_DATA_ROOT: RootId = RootId::new(0x0003_000B);
/// Reserved `badger-store` [`RootId`] for Burnt Badger campaign progress & stars.
pub const BURNT_BADGER_DATA_ROOT: RootId = RootId::new(0x0003_000C);
/// Reserved `badger-store` [`RootId`] for Badger Sunset persistent save data.
pub const BADGER_SUNSET_DATA_ROOT: RootId = RootId::new(0x0003_000D);
/// Reserved `badger-store` [`RootId`] for Tomb Badger persistent save data.
pub const TOMB_BADGER_DATA_ROOT: RootId = RootId::new(0x0003_000E);
/// Reserved `badger-store` [`RootId`] for Badger Zero persistent save data.
pub const BADGER_ZERO_DATA_ROOT: RootId = RootId::new(0x0003_000F);

/// 8-byte wire magic identifying a serialized [`ConsoleSettings`] record (`v1`).
const SETTINGS_MAGIC: [u8; 8] = *b"BDGRCS01";
/// Supported binary wire format version for persisted [`ConsoleSettings`].
const SETTINGS_VERSION: u16 = 1;
/// Exact encoded byte length of one [`ConsoleSettings`] record (`8 + 2 + 1 + 1 = 12` bytes).
const SETTINGS_WIRE_BYTES: usize = 12;

/// Immutable console-wide Badger Arcade settings persisted under [`CONSOLE_SETTINGS_ROOT`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleSettings {
    audio_volume: AudioVolume,
}

impl ConsoleSettings {
    /// Code-free primary constructor binding `audio_volume`.
    #[must_use]
    pub const fn new(audio_volume: AudioVolume) -> Self {
        Self { audio_volume }
    }

    /// Persisted master console [`AudioVolume`] (`0%..=100%`).
    #[must_use]
    pub const fn audio_volume(self) -> AudioVolume {
        self.audio_volume
    }

    /// Serializes these settings into the versioned `12`-byte wire format.
    #[must_use]
    pub fn encode(self) -> [u8; SETTINGS_WIRE_BYTES] {
        let mut buf = [0u8; SETTINGS_WIRE_BYTES];
        buf[..8].copy_from_slice(&SETTINGS_MAGIC);
        buf[8..10].copy_from_slice(&SETTINGS_VERSION.to_le_bytes());
        buf[10] = self.audio_volume.percent();
        buf
    }

    /// Decodes a persisted [`ConsoleSettings`] record, returning `None` on magic, version, or
    /// range mismatch.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != SETTINGS_WIRE_BYTES || bytes[..8] != SETTINGS_MAGIC {
            return None;
        }
        if u16::from_le_bytes([bytes[8], bytes[9]]) != SETTINGS_VERSION
            || bytes[10] > AudioVolume::FULL.percent()
        {
            return None;
        }
        Some(Self::new(AudioVolume::clamped(bytes[10])))
    }
}

impl Default for ConsoleSettings {
    fn default() -> Self {
        Self::new(AudioVolume::DEFAULT)
    }
}

impl GameId {
    /// Stable, per-game [`RootId`] inside `badger-store` isolating each game's persistent data.
    #[must_use]
    pub const fn data_root_id(self) -> RootId {
        match self {
            Self::BadgerMaze => BADGER_MAZE_DATA_ROOT,
            Self::BomberBadger => BOMBER_BADGER_DATA_ROOT,
            Self::BadgerFall => BADGER_FALL_DATA_ROOT,
            Self::BadgerKart => BADGER_KART_DATA_ROOT,
            Self::AstroBadger => ASTRO_BADGER_DATA_ROOT,
            Self::BadgerDig => BADGER_DIG_DATA_ROOT,
            Self::BadgerCycles => BADGER_CYCLES_DATA_ROOT,
            Self::BadgerSmash => BADGER_SMASH_DATA_ROOT,
            Self::SuperBadger => SUPER_BADGER_DATA_ROOT,
            Self::BadgerAlpine => BADGER_ALPINE_DATA_ROOT,
            Self::BurntBadger => BURNT_BADGER_DATA_ROOT,
            Self::BadgerSunset => BADGER_SUNSET_DATA_ROOT,
            Self::TombBadger => TOMB_BADGER_DATA_ROOT,
            Self::BadgerZero => BADGER_ZERO_DATA_ROOT,
        }
    }
}

/// Hardware-blind per-game save-data adapter over `&mut dyn ObjectStore` (`R15`, zero-heap).
pub struct ConsoleGameStore<'a> {
    store: &'a mut dyn ObjectStore,
}

impl<'a> ConsoleGameStore<'a> {
    /// Code-free primary constructor binding `store`.
    #[must_use]
    pub fn new(store: &'a mut dyn ObjectStore) -> Self {
        Self { store }
    }

    /// Loads `game`'s persisted opaque save blob into `out`, returning `Ok(None)` when `game`
    /// has not saved any data yet.
    pub fn load_game_data(
        &mut self,
        game: GameId,
        out: &mut [u8],
    ) -> Result<Option<usize>, StoreFault> {
        self.load_root_data(game.data_root_id(), out)
    }

    /// Atomically persists `game`'s save blob under its dedicated [`RootId`], running crash-safe
    /// garbage collection automatically if the append-only log reaches its free-space reserve.
    pub fn save_game_data(
        &mut self,
        game: GameId,
        data: &[u8],
    ) -> Result<CommitReceipt, StoreFault> {
        self.save_root_data(game.data_root_id(), data)
    }

    fn load_root_data(
        &mut self,
        root_id: RootId,
        out: &mut [u8],
    ) -> Result<Option<usize>, StoreFault> {
        let Some(root) = self.store.resolve_root(root_id) else {
            return Ok(None);
        };
        let len = self.store.read_object(root, out)?;
        Ok(Some(len))
    }

    fn save_root_data(
        &mut self,
        root_id: RootId,
        data: &[u8],
    ) -> Result<CommitReceipt, StoreFault> {
        match self.stage_and_commit(root_id, data) {
            Err(StoreFault::ReserveExhausted) => {
                self.store.discard_batch();
                let _ = self.store.collect_garbage()?;
                self.stage_and_commit(root_id, data)
            }
            other => other,
        }
    }

    fn stage_and_commit(
        &mut self,
        root_id: RootId,
        data: &[u8],
    ) -> Result<CommitReceipt, StoreFault> {
        let hash = self.store.put_object(data)?;
        self.store.set_root(root_id, hash)?;
        self.store.commit()
    }

    /// Loads console-wide [`ConsoleSettings`] from `badger-store` (returns defaults if absent or
    /// unrecognized).
    pub fn load_console_settings(&mut self) -> Result<ConsoleSettings, StoreFault> {
        let mut buf = [0u8; SETTINGS_WIRE_BYTES];
        Ok(self
            .load_root_data(CONSOLE_SETTINGS_ROOT, &mut buf)?
            .and_then(|len| ConsoleSettings::decode(&buf[..len]))
            .unwrap_or_default())
    }

    /// Atomically commits console-wide [`ConsoleSettings`] into `badger-store`.
    pub fn save_console_settings(
        &mut self,
        settings: ConsoleSettings,
    ) -> Result<CommitReceipt, StoreFault> {
        let wire = settings.encode();
        self.save_root_data(CONSOLE_SETTINGS_ROOT, &wire)
    }

    /// Loads Badger Maze's Top-10 Hall of Fame from `badger-store` (returns empty table if absent).
    pub fn load_badger_maze_scores(&mut self) -> Result<HighScoreTable, StoreFault> {
        let mut buf = [0u8; HIGH_SCORE_WIRE_BYTES];
        Ok(self
            .load_game_data(GameId::BadgerMaze, &mut buf)?
            .and_then(|len| HighScoreTable::decode(&buf[..len]))
            .unwrap_or_default())
    }

    /// Atomically commits Badger Maze's Top-10 Hall of Fame into `badger-store`.
    pub fn save_badger_maze_scores(
        &mut self,
        table: HighScoreTable,
    ) -> Result<CommitReceipt, StoreFault> {
        let wire = table.encode();
        self.save_game_data(GameId::BadgerMaze, &wire)
    }

    /// Loads Burnt Badger's overworld campaign stars & best scores from `badger-store`.
    pub fn load_burnt_badger_progress(&mut self) -> Result<CampaignProgress, StoreFault> {
        let mut buf = [0u8; PROGRESS_WIRE_BYTES];
        Ok(self
            .load_game_data(GameId::BurntBadger, &mut buf)?
            .and_then(|len| CampaignProgress::decode(&buf[..len]))
            .unwrap_or_default())
    }

    /// Atomically commits Burnt Badger's overworld campaign progress into `badger-store`.
    pub fn save_burnt_badger_progress(
        &mut self,
        progress: CampaignProgress,
    ) -> Result<CommitReceipt, StoreFault> {
        let wire = progress.encode();
        self.save_game_data(GameId::BurntBadger, &wire)
    }
}
