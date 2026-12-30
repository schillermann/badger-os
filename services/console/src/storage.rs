//! Per-game crash-safe `badger-store` persistence (`R12`, `R15`).
//!
//! Every game installed in Badger OS owns its own isolated [`RootId`] in the content-addressed
//! `badger-store` catalog so Badger Maze, Bomber Badger, and future games can each persist
//! arbitrary save data (high scores, settings, progress) atomically with A/B superblock commits,
//! SHA-256 integrity verification, and automatic copy-forward garbage collection.

use badger_maze::{HighScoreTable, HIGH_SCORE_WIRE_BYTES};
use badger_store::{CommitReceipt, ObjectStore, RootId, StoreFault};

use crate::catalog::GameId;

/// Reserved `badger-store` [`RootId`] for Badger Maze persistent save data (Hall of Fame).
pub const BADGER_MAZE_DATA_ROOT: RootId = RootId::new(0x0003_0001);
/// Reserved `badger-store` [`RootId`] for Bomber Badger persistent save data.
pub const BOMBER_BADGER_DATA_ROOT: RootId = RootId::new(0x0003_0002);

impl GameId {
    /// Stable, per-game [`RootId`] inside `badger-store` isolating each game's persistent data.
    #[must_use]
    pub const fn data_root_id(self) -> RootId {
        match self {
            Self::BadgerMaze => BADGER_MAZE_DATA_ROOT,
            Self::BomberBadger => BOMBER_BADGER_DATA_ROOT,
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
        let Some(root) = self.store.resolve_root(game.data_root_id()) else {
            return Ok(None);
        };
        let len = self.store.read_object(root, out)?;
        Ok(Some(len))
    }

    /// Atomically persists `game`'s save blob under its dedicated [`RootId`], running crash-safe
    /// garbage collection automatically if the append-only log reaches its free-space reserve.
    pub fn save_game_data(
        &mut self,
        game: GameId,
        data: &[u8],
    ) -> Result<CommitReceipt, StoreFault> {
        let root_id = game.data_root_id();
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

    /// Loads Badger Maze's Top-5 Hall of Fame from `badger-store` (returns empty table if absent).
    pub fn load_badger_maze_scores(&mut self) -> Result<HighScoreTable, StoreFault> {
        let mut buf = [0u8; HIGH_SCORE_WIRE_BYTES];
        match self.load_game_data(GameId::BadgerMaze, &mut buf)? {
            Some(len) => {
                Ok(HighScoreTable::decode(&buf[..len]).unwrap_or_else(HighScoreTable::empty))
            }
            None => Ok(HighScoreTable::empty()),
        }
    }

    /// Atomically commits Badger Maze's Top-5 Hall of Fame into `badger-store`.
    pub fn save_badger_maze_scores(
        &mut self,
        table: HighScoreTable,
    ) -> Result<CommitReceipt, StoreFault> {
        let wire = table.encode();
        self.save_game_data(GameId::BadgerMaze, &wire)
    }
}
