//! Zero-heap, `#![no_std]` arcade High Score table, compact `badger-store` object codec,
//! and Gamepad + Keyboard name-entry picker for Badger Maze.

/// Maximum number of characters in a player's arcade Hall-of-Fame name.
pub const MAX_PLAYER_NAME_LEN: usize = 6;
/// Number of ranked entries stored in [`HighScoreTable`].
pub const HIGH_SCORE_SLOTS: usize = 10;
/// Maximum number of rows shown in a live in-game ranking (capped at Top-10).
pub const LIVE_SCORE_SLOTS: usize = HIGH_SCORE_SLOTS;
/// Compact serialized byte length of a persisted high-score table (`176` bytes — fits in a single
/// `badger-store` SHA-256 Merkle leaf chunk).
pub const HIGH_SCORE_WIRE_BYTES: usize = 16 + HIGH_SCORE_SLOTS * ENTRY_WIRE_BYTES;

const WIRE_MAGIC: [u8; 8] = *b"BMHS0001";
const WIRE_VERSION: u32 = 1;
const ENTRY_WIRE_BYTES: usize = 16;
const ENTRIES_OFFSET: usize = 16;

/// Ordered arcade glyph alphabet cycled by D-pad Up/Down during name entry.
const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789- ";

/// Immutable, validated uppercase ASCII arcade player name (`1..=6` bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerName {
    bytes: [u8; MAX_PLAYER_NAME_LEN],
    len: u8,
}

impl PlayerName {
    /// Default fallback name when the player confirms an empty name.
    pub const DEFAULT: Self = Self {
        bytes: *b"PLAYER",
        len: 6,
    };

    /// Sanitizes and trims `raw` into a valid uppercase arcade [`PlayerName`].
    #[must_use]
    pub const fn from_bytes(raw: &[u8]) -> Self {
        let mut buf = [b' '; MAX_PLAYER_NAME_LEN];
        let mut len = 0usize;
        let mut i = 0usize;
        while i < raw.len() && len < MAX_PLAYER_NAME_LEN {
            if let Some(ch) = sanitize_arcade_byte(raw[i]) {
                if len > 0 || ch != b' ' {
                    buf[len] = ch;
                    len += 1;
                }
            }
            i += 1;
        }
        while len > 0 && buf[len - 1] == b' ' {
            len -= 1;
        }
        if len == 0 {
            return Self::DEFAULT;
        }
        Self {
            bytes: buf,
            len: len as u8,
        }
    }

    /// Parses a valid uppercase arcade [`PlayerName`] from a string slice.
    #[must_use]
    pub const fn from_str_lossy(s: &str) -> Self {
        Self::from_bytes(s.as_bytes())
    }

    /// Active byte length (`1..=MAX_PLAYER_NAME_LEN`).
    #[must_use]
    pub const fn len(self) -> usize {
        self.len as usize
    }

    /// Always `false` because [`PlayerName`] guarantees at least 1 character.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    /// Validated uppercase ASCII string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len as usize]).unwrap_or("PLAYER")
    }

    /// Raw fixed-width storage bytes (trailing unused bytes are spaces).
    #[must_use]
    pub const fn raw_bytes(&self) -> &[u8; MAX_PLAYER_NAME_LEN] {
        &self.bytes
    }
}

/// Immutable Hall-of-Fame entry pairing player name, achieved score, and reached level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HighScoreEntry {
    name: PlayerName,
    score: u32,
    level: u16,
}

impl HighScoreEntry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(name: PlayerName, score: u32, level: u16) -> Self {
        Self { name, score, level }
    }

    /// Player's immortalized arcade name.
    #[must_use]
    pub const fn name(self) -> PlayerName {
        self.name
    }

    /// Final score achieved in the run.
    #[must_use]
    pub const fn score(self) -> u32 {
        self.score
    }

    /// Maze level reached in the run.
    #[must_use]
    pub const fn level(self) -> u16 {
        self.level
    }
}

/// Fixed-capacity, descending-sorted Top-10 arcade high-score table (`#![no_std]`, zero-heap).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HighScoreTable {
    entries: [Option<HighScoreEntry>; HIGH_SCORE_SLOTS],
}

impl HighScoreTable {
    /// Empty high-score table with no recorded entries.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            entries: [None; HIGH_SCORE_SLOTS],
        }
    }

    /// All Top-10 slots in descending score order.
    #[must_use]
    pub const fn entries(&self) -> &[Option<HighScoreEntry>; HIGH_SCORE_SLOTS] {
        &self.entries
    }

    /// Number of populated entries (`0..=HIGH_SCORE_SLOTS`).
    #[must_use]
    pub const fn count(&self) -> usize {
        let mut n = 0usize;
        while n < HIGH_SCORE_SLOTS {
            if self.entries[n].is_some() {
                n += 1;
            } else {
                break;
            }
        }
        n
    }

    /// Highest-ranked entry, if any.
    #[must_use]
    pub const fn top_entry(&self) -> Option<HighScoreEntry> {
        self.entries[0]
    }

    /// Highest recorded score (`0` when the table is empty).
    #[must_use]
    pub const fn top_score(&self) -> u32 {
        match self.entries[0] {
            Some(entry) => entry.score,
            None => 0,
        }
    }

    /// Returns `true` when `score` qualifies to enter the Top-10 Hall of Fame.
    #[must_use]
    pub const fn qualifies(&self, score: u32) -> bool {
        if score == 0 {
            return false;
        }
        match self.entries[HIGH_SCORE_SLOTS - 1] {
            None => true,
            Some(lowest) => score > lowest.score,
        }
    }

    /// Inserts `entry` into its sorted rank (`0..HIGH_SCORE_SLOTS`), returning the assigned rank
    /// index or `None` if `entry.score()` does not qualify.
    pub fn insert(&mut self, entry: HighScoreEntry) -> Option<usize> {
        if !self.qualifies(entry.score) {
            return None;
        }
        let mut pos = HIGH_SCORE_SLOTS;
        for (idx, slot) in self.entries.iter().enumerate() {
            match slot {
                None => {
                    pos = idx;
                    break;
                }
                Some(existing) if entry.score > existing.score => {
                    pos = idx;
                    break;
                }
                Some(_) => {}
            }
        }
        if pos >= HIGH_SCORE_SLOTS {
            return None;
        }
        for idx in (pos + 1..HIGH_SCORE_SLOTS).rev() {
            self.entries[idx] = self.entries[idx - 1];
        }
        self.entries[pos] = Some(entry);
        Some(pos)
    }

    /// Builds a live in-game ranking merging the current player's score with the saved Top-10
    /// Hall-of-Fame entries (capped at [`LIVE_SCORE_SLOTS`]) so the player can see their exact
    /// rank and anyone pushed past rank 10 drops off the list.
    ///
    /// When `committed_rank` is `Some(rank)`, the player's finished run is already present in
    /// `self` at index `rank`, so no duplicate live row is inserted.
    #[must_use]
    pub fn live_ranking(
        &self,
        current_label: PlayerName,
        score: u32,
        level: u16,
        committed_rank: Option<usize>,
    ) -> LiveLeaderboard {
        let mut rows = [None; LIVE_SCORE_SLOTS];
        let mut len = 0usize;
        let mut push = |name: PlayerName, row_score: u32, row_level: u16, is_current: bool| {
            if len < LIVE_SCORE_SLOTS {
                rows[len] = Some(LiveScoreRow::new(
                    (len + 1) as u8,
                    name,
                    row_score,
                    row_level,
                    is_current,
                ));
                len += 1;
            }
        };

        if let Some(rank) = committed_rank {
            for (idx, entry) in self.entries.iter().flatten().enumerate() {
                push(entry.name, entry.score, entry.level, idx == rank);
            }
            return LiveLeaderboard { rows };
        }

        let mut inserted_player = false;
        for entry in self.entries.iter().flatten() {
            if !inserted_player && score > entry.score {
                push(current_label, score, level, true);
                inserted_player = true;
            }
            push(entry.name, entry.score, entry.level, false);
        }
        if !inserted_player {
            push(current_label, score, level, true);
        }
        LiveLeaderboard { rows }
    }

    /// Serializes this table into a compact `176`-byte `badger-store` object payload.
    #[must_use]
    pub fn encode(&self) -> [u8; HIGH_SCORE_WIRE_BYTES] {
        let mut out = [0u8; HIGH_SCORE_WIRE_BYTES];
        out[0..8].copy_from_slice(&WIRE_MAGIC);
        out[8..12].copy_from_slice(&WIRE_VERSION.to_le_bytes());
        out[12..16].copy_from_slice(&(self.count() as u32).to_le_bytes());

        for (idx, slot) in self.entries.iter().enumerate() {
            let Some(entry) = slot else {
                break;
            };
            let base = ENTRIES_OFFSET + idx * ENTRY_WIRE_BYTES;
            out[base..base + MAX_PLAYER_NAME_LEN].copy_from_slice(entry.name.raw_bytes());
            out[base + 6] = entry.name.len() as u8;
            out[base + 7] = 0;
            out[base + 8..base + 12].copy_from_slice(&entry.score.to_le_bytes());
            out[base + 12..base + 14].copy_from_slice(&entry.level.to_le_bytes());
        }
        out
    }

    /// Decodes a `badger-store` object payload into a validated [`HighScoreTable`], returning `None`
    /// if length, magic, version, or entry count are invalid. Also accepts legacy 96-byte Top-5
    /// `BMHS0001` payloads seamlessly.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < ENTRIES_OFFSET {
            return None;
        }
        if bytes[0..8] != WIRE_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        if version != WIRE_VERSION {
            return None;
        }
        let count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        if count > HIGH_SCORE_SLOTS || bytes.len() < ENTRIES_OFFSET + count * ENTRY_WIRE_BYTES {
            return None;
        }

        let mut table = Self::empty();
        for idx in 0..count {
            let base = ENTRIES_OFFSET + idx * ENTRY_WIRE_BYTES;
            let raw_len = usize::from(bytes[base + 6]).min(MAX_PLAYER_NAME_LEN);
            let name = PlayerName::from_bytes(&bytes[base..base + raw_len]);
            let score = u32::from_le_bytes([
                bytes[base + 8],
                bytes[base + 9],
                bytes[base + 10],
                bytes[base + 11],
            ]);
            let level = u16::from_le_bytes([bytes[base + 12], bytes[base + 13]]).max(1);
            if score > 0 {
                let _ = table.insert(HighScoreEntry::new(name, score, level));
            }
        }
        Some(table)
    }
}

impl Default for HighScoreTable {
    fn default() -> Self {
        Self::empty()
    }
}

/// One immutable row inside [`LiveLeaderboard`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveScoreRow {
    rank: u8,
    name: PlayerName,
    score: u32,
    level: u16,
    is_current_player: bool,
}

impl LiveScoreRow {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        rank: u8,
        name: PlayerName,
        score: u32,
        level: u16,
        is_current_player: bool,
    ) -> Self {
        Self {
            rank,
            name,
            score,
            level,
            is_current_player,
        }
    }

    /// One-based live rank (`1..=LIVE_SCORE_SLOTS`).
    #[must_use]
    pub const fn rank(self) -> u8 {
        self.rank
    }

    /// Player name (or localized `"YOU"` / `"DU"` for the live player).
    #[must_use]
    pub const fn name(self) -> PlayerName {
        self.name
    }

    /// Score for this entry.
    #[must_use]
    pub const fn score(self) -> u32 {
        self.score
    }

    /// Level reached for this entry.
    #[must_use]
    pub const fn level(self) -> u16 {
        self.level
    }

    /// Returns `true` when this row represents the current player's live or just-committed run.
    #[must_use]
    pub const fn is_current_player(self) -> bool {
        self.is_current_player
    }
}

/// Immutable live high-score ranking combining saved Hall-of-Fame entries with the active player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveLeaderboard {
    rows: [Option<LiveScoreRow>; LIVE_SCORE_SLOTS],
}

impl LiveLeaderboard {
    /// Ranked rows in descending score order.
    #[must_use]
    pub const fn rows(&self) -> &[Option<LiveScoreRow>; LIVE_SCORE_SLOTS] {
        &self.rows
    }

    /// One-based live rank of the current player, if present.
    #[must_use]
    pub fn player_rank(&self) -> Option<u8> {
        self.rows
            .iter()
            .flatten()
            .find(|row| row.is_current_player)
            .map(|row| row.rank())
    }
}

/// Interactive zero-heap arcade name-entry picker supporting both Gamepad D-pad cycling and
/// direct Keyboard typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameEntryState {
    chars: [u8; MAX_PLAYER_NAME_LEN],
    cursor: usize,
}

impl NameEntryState {
    /// Starts a fresh name entry with `'A'` ready at slot `0`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            chars: *b"A     ",
            cursor: 0,
        }
    }

    /// Starts a name entry pre-filled with a previously entered [`PlayerName`], placing the cursor
    /// at the end so confirming immediately reuses the name and Backspace trims from the right.
    #[must_use]
    pub const fn from_player_name(name: PlayerName) -> Self {
        let cursor = if name.len() < MAX_PLAYER_NAME_LEN {
            name.len()
        } else {
            MAX_PLAYER_NAME_LEN - 1
        };
        Self {
            chars: *name.raw_bytes(),
            cursor,
        }
    }

    /// Fixed-width 6-slot character buffer (`b'A'..=b'Z'`, `b'0'..=b'9'`, `b'-'`, `b' '`).
    #[must_use]
    pub const fn chars(&self) -> &[u8; MAX_PLAYER_NAME_LEN] {
        &self.chars
    }

    /// Currently focused character slot (`0..MAX_PLAYER_NAME_LEN`).
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// Cycles the active slot through [`ALPHABET`] (`delta > 0` = next, `delta < 0` = previous).
    pub fn step_char(&mut self, delta: i8) -> bool {
        if delta == 0 {
            return false;
        }
        let cur = self.chars[self.cursor];
        let next = if cur == b' ' {
            if delta > 0 {
                b'A'
            } else {
                b'Z'
            }
        } else {
            let pos = ALPHABET.iter().position(|&b| b == cur).unwrap_or(0);
            let len = ALPHABET.len();
            let next_pos = if delta > 0 {
                (pos + 1) % len
            } else if pos == 0 {
                len - 1
            } else {
                pos - 1
            };
            ALPHABET[next_pos]
        };
        self.chars[self.cursor] = next;
        true
    }

    /// Moves the active character cursor left (`delta < 0`) or right (`delta > 0`).
    pub fn move_cursor(&mut self, delta: isize) -> bool {
        let next = if delta < 0 {
            self.cursor.saturating_sub(1)
        } else if delta > 0 {
            (self.cursor + 1).min(MAX_PLAYER_NAME_LEN - 1)
        } else {
            self.cursor
        };
        if next == self.cursor {
            return false;
        }
        self.cursor = next;
        true
    }

    /// Directly types one ASCII character at the active slot and advances the cursor.
    pub fn type_char(&mut self, ch: char) -> bool {
        if !ch.is_ascii() {
            return false;
        }
        let Some(byte) = sanitize_arcade_byte(ch as u8) else {
            return false;
        };
        self.chars[self.cursor] = byte;
        if self.cursor + 1 < MAX_PLAYER_NAME_LEN {
            self.cursor += 1;
        }
        true
    }

    /// Deletes the active slot's character (or steps back and clears the previous slot).
    pub fn backspace(&mut self) -> bool {
        if self.chars[self.cursor] != b' ' {
            self.chars[self.cursor] = b' ';
            return true;
        }
        if self.cursor > 0 {
            self.cursor -= 1;
            self.chars[self.cursor] = b' ';
            return true;
        }
        false
    }

    /// Finalizes the entered characters into a trimmed [`PlayerName`].
    #[must_use]
    pub const fn to_player_name(&self) -> PlayerName {
        PlayerName::from_bytes(&self.chars)
    }
}

impl Default for NameEntryState {
    fn default() -> Self {
        Self::new()
    }
}

const fn sanitize_arcade_byte(raw: u8) -> Option<u8> {
    let upper = if raw >= b'a' && raw <= b'z' {
        raw - 32
    } else {
        raw
    };
    match upper {
        b'A'..=b'Z' | b'0'..=b'9' | b'-' | b' ' => Some(upper),
        _ => None,
    }
}
