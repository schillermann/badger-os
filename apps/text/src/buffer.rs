//! Zero-heap UTF-8 text buffer, value-object positions/selections, and bounded undo history.

/// Default fixed UTF-8 byte capacity of a [`TextBuffer`].
pub const DEFAULT_DOC_BYTES: usize = 4096;

/// Default maximum number of undo records retained by [`RingHistory`].
pub const DEFAULT_HISTORY_CAP: usize = 16;

/// Maximum bytes captured per reversible [`EditRecord`].
pub const MAX_PATCH_BYTES: usize = 128;

/// Typed failure produced by [`TextBuffer`] or [`RingHistory`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFault {
    /// Operation would exceed the fixed buffer capacity.
    CapacityExceeded,
    /// Byte offset or range lay outside the buffer.
    OutOfBounds,
    /// Byte offset did not fall on a UTF-8 character boundary.
    InvalidCharBoundary,
    /// Undo or redo stack had no record to replay.
    EmptyHistory,
    /// Clipboard held no text to paste.
    EmptyClipboard,
}

/// Immutable UTF-8 byte offset inside a document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPos {
    offset: usize,
}

impl TextPos {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(offset: usize) -> Self {
        Self { offset }
    }

    /// Secondary constructor clamping `raw` onto a valid UTF-8 boundary inside `text`.
    #[must_use]
    pub fn clamped_in(text: &str, raw: usize) -> Self {
        let mut idx = if raw > text.len() { text.len() } else { raw };
        while idx > 0 && !text.is_char_boundary(idx) {
            idx -= 1;
        }
        Self::new(idx)
    }

    /// Byte offset from the start of the document.
    #[must_use]
    pub const fn offset(self) -> usize {
        self.offset
    }

    /// Moves one UTF-8 scalar backward inside `text`, clamping at `0`.
    #[must_use]
    pub fn prev_char_in(self, text: &str) -> Self {
        let clamped = Self::clamped_in(text, self.offset);
        let mut idx = clamped.offset;
        if idx == 0 {
            return clamped;
        }
        idx -= 1;
        while idx > 0 && !text.is_char_boundary(idx) {
            idx -= 1;
        }
        Self::new(idx)
    }

    /// Moves one UTF-8 scalar forward inside `text`, clamping at `text.len()`.
    #[must_use]
    pub fn next_char_in(self, text: &str) -> Self {
        let clamped = Self::clamped_in(text, self.offset);
        let mut idx = clamped.offset;
        if idx >= text.len() {
            return clamped;
        }
        idx += 1;
        while idx < text.len() && !text.is_char_boundary(idx) {
            idx += 1;
        }
        Self::new(idx)
    }
}

/// Immutable selection-first range (`anchor` to `head`) inside a document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    anchor: TextPos,
    head: TextPos,
}

impl Selection {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(anchor: TextPos, head: TextPos) -> Self {
        Self { anchor, head }
    }

    /// Secondary constructor creating an empty caret at `pos`.
    #[must_use]
    pub const fn caret(pos: TextPos) -> Self {
        Self::new(pos, pos)
    }

    /// Secondary constructor creating a normalized span from `start` to `end`.
    #[must_use]
    pub const fn span(start: usize, end: usize) -> Self {
        Self::new(TextPos::new(start), TextPos::new(end))
    }

    /// Selection anchor position.
    #[must_use]
    pub const fn anchor(self) -> TextPos {
        self.anchor
    }

    /// Selection active head position.
    #[must_use]
    pub const fn head(self) -> TextPos {
        self.head
    }

    /// Lower byte bound of the selection.
    #[must_use]
    pub const fn start(self) -> TextPos {
        if self.anchor.offset() <= self.head.offset() {
            self.anchor
        } else {
            self.head
        }
    }

    /// Upper byte bound of the selection.
    #[must_use]
    pub const fn end(self) -> TextPos {
        if self.anchor.offset() >= self.head.offset() {
            self.anchor
        } else {
            self.head
        }
    }

    /// Returns `true` when `anchor == head`.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.anchor.offset() == self.head.offset()
    }

    /// Selected UTF-8 byte length.
    #[must_use]
    pub const fn len(self) -> usize {
        self.end().offset() - self.start().offset()
    }

    /// Clamps both endpoints onto valid UTF-8 boundaries inside `text`.
    #[must_use]
    pub fn clamped_in(self, text: &str) -> Self {
        Self::new(
            TextPos::clamped_in(text, self.anchor.offset()),
            TextPos::clamped_in(text, self.head.offset()),
        )
    }

    /// Extracts the selected UTF-8 slice from `text`.
    #[must_use]
    pub fn slice_in(self, text: &str) -> &str {
        let clamped = self.clamped_in(text);
        &text[clamped.start().offset()..clamped.end().offset()]
    }
}

/// Zero-heap UTF-8 plain-text buffer backed by a fixed byte array.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextBuffer<const CAP: usize = DEFAULT_DOC_BYTES> {
    bytes: [u8; CAP],
    len: usize,
}

impl<const CAP: usize> Default for TextBuffer<CAP> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<const CAP: usize> TextBuffer<CAP> {
    /// Code-free primary constructor from pre-validated storage.
    #[must_use]
    const fn new(bytes: [u8; CAP], len: usize) -> Self {
        Self { bytes, len }
    }

    /// Secondary constructor creating an empty buffer.
    #[must_use]
    pub const fn empty() -> Self {
        Self::new([0u8; CAP], 0)
    }

    /// Secondary constructor copying valid UTF-8 `text` into the buffer.
    pub fn parse(text: &str) -> Result<Self, TextFault> {
        let src = text.as_bytes();
        if src.len() > CAP {
            return Err(TextFault::CapacityExceeded);
        }
        let mut bytes = [0u8; CAP];
        bytes[..src.len()].copy_from_slice(src);
        Ok(Self::new(bytes, src.len()))
    }

    /// Current UTF-8 document slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }

    /// Byte length of the document.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when the document has zero bytes.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Total number of logical lines (at least 1, even for an empty document).
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.as_str().bytes().filter(|&b| b == b'\n').count() + 1
    }

    /// Returns `(start, end)` byte range (excluding trailing `'\n'`) for zero-based `line_idx`.
    #[must_use]
    pub fn line_range(&self, line_idx: usize) -> Option<(usize, usize)> {
        let text = self.as_str();
        let bytes = text.as_bytes();
        let mut current_line = 0usize;
        let mut start = 0usize;
        let mut i = 0usize;
        while i <= bytes.len() {
            let at_end = i == bytes.len();
            let at_nl = !at_end && bytes[i] == b'\n';
            if at_end || at_nl {
                if current_line == line_idx {
                    return Some((start, i));
                }
                current_line += 1;
                start = i + 1;
            }
            i += 1;
        }
        None
    }

    /// Zero-based `(line, char_col)` for `pos`.
    #[must_use]
    pub fn line_col(&self, pos: TextPos) -> (usize, usize) {
        let text = self.as_str();
        let clamped = TextPos::clamped_in(text, pos.offset()).offset();
        let prefix = &text[..clamped];
        let mut line = 0usize;
        let mut last_nl = 0usize;
        for (i, b) in prefix.bytes().enumerate() {
            if b == b'\n' {
                line += 1;
                last_nl = i + 1;
            }
        }
        let col = prefix[last_nl..].chars().count();
        (line, col)
    }

    /// Resolves `(line, char_col)` back to a clamped [`TextPos`].
    #[must_use]
    pub fn pos_at_line_col(&self, line: usize, col: usize) -> TextPos {
        let count = self.line_count();
        let target_line = if line >= count { count - 1 } else { line };
        let Some((start, end)) = self.line_range(target_line) else {
            return TextPos::new(0);
        };
        let slice = &self.as_str()[start..end];
        let mut byte_in_line = slice.len();
        for (idx, (b_idx, _)) in slice.char_indices().enumerate() {
            if idx == col {
                byte_in_line = b_idx;
                break;
            }
        }
        TextPos::new(start + byte_in_line)
    }

    /// Inserts valid UTF-8 `text` at `pos`, returning the new position after the inserted bytes.
    pub fn insert_str(&mut self, pos: TextPos, text: &str) -> Result<TextPos, TextFault> {
        let offset = pos.offset();
        if offset > self.len {
            return Err(TextFault::OutOfBounds);
        }
        if !self.as_str().is_char_boundary(offset) {
            return Err(TextFault::InvalidCharBoundary);
        }
        let add = text.as_bytes();
        if self.len + add.len() > CAP {
            return Err(TextFault::CapacityExceeded);
        }
        self.bytes.copy_within(offset..self.len, offset + add.len());
        self.bytes[offset..offset + add.len()].copy_from_slice(add);
        self.len += add.len();
        Ok(TextPos::new(offset + add.len()))
    }

    /// Deletes bytes in `start..end`, returning the collapsed [`TextPos`].
    pub fn delete_range(&mut self, start: TextPos, end: TextPos) -> Result<TextPos, TextFault> {
        let s = start.offset();
        let e = end.offset();
        if s > e || e > self.len {
            return Err(TextFault::OutOfBounds);
        }
        let cur = self.as_str();
        if !cur.is_char_boundary(s) || !cur.is_char_boundary(e) {
            return Err(TextFault::InvalidCharBoundary);
        }
        self.bytes.copy_within(e..self.len, s);
        self.len -= e - s;
        Ok(TextPos::new(s))
    }

    /// Atomically replaces `start..end` with `replacement`.
    pub fn replace_range(
        &mut self,
        start: TextPos,
        end: TextPos,
        replacement: &str,
    ) -> Result<TextPos, TextFault> {
        let s = start.offset();
        let e = end.offset();
        if s > e || e > self.len {
            return Err(TextFault::OutOfBounds);
        }
        let cur = self.as_str();
        if !cur.is_char_boundary(s) || !cur.is_char_boundary(e) {
            return Err(TextFault::InvalidCharBoundary);
        }
        let removed = e - s;
        let added = replacement.len();
        if self.len - removed + added > CAP {
            return Err(TextFault::CapacityExceeded);
        }
        self.bytes.copy_within(e..self.len, s + added);
        self.bytes[s..s + added].copy_from_slice(replacement.as_bytes());
        self.len = self.len - removed + added;
        Ok(TextPos::new(s + added))
    }

    /// Moves the full lines covered by `sel` one line upward, returning the updated [`Selection`].
    pub fn move_lines_up(&mut self, sel: Selection) -> Result<Selection, TextFault> {
        let (first_line, _) = self.line_col(sel.start());
        let (last_line, _) = self.line_col(sel.end());
        if first_line == 0 {
            return Ok(sel);
        }
        let (prev_start, prev_end) = self
            .line_range(first_line - 1)
            .ok_or(TextFault::OutOfBounds)?;
        let (block_start, _) = self.line_range(first_line).ok_or(TextFault::OutOfBounds)?;
        let (_, block_end) = self.line_range(last_line).ok_or(TextFault::OutOfBounds)?;

        let prev_len = prev_end - prev_start;
        let block_len = block_end - block_start;
        let total = prev_len + 1 + block_len;

        let mut scratch = [0u8; CAP];
        scratch[..block_len].copy_from_slice(&self.bytes[block_start..block_end]);
        scratch[block_len] = b'\n';
        scratch[block_len + 1..total].copy_from_slice(&self.bytes[prev_start..prev_end]);
        self.bytes[prev_start..prev_start + total].copy_from_slice(&scratch[..total]);

        let shift = prev_len + 1;
        Ok(Selection::new(
            TextPos::new(sel.anchor().offset().saturating_sub(shift)),
            TextPos::new(sel.head().offset().saturating_sub(shift)),
        ))
    }

    /// Moves the full lines covered by `sel` one line downward, returning the updated [`Selection`].
    pub fn move_lines_down(&mut self, sel: Selection) -> Result<Selection, TextFault> {
        let (first_line, _) = self.line_col(sel.start());
        let (last_line, _) = self.line_col(sel.end());
        if last_line + 1 >= self.line_count() {
            return Ok(sel);
        }
        let (block_start, _) = self.line_range(first_line).ok_or(TextFault::OutOfBounds)?;
        let (_, block_end) = self.line_range(last_line).ok_or(TextFault::OutOfBounds)?;
        let (next_start, next_end) = self
            .line_range(last_line + 1)
            .ok_or(TextFault::OutOfBounds)?;

        let block_len = block_end - block_start;
        let next_len = next_end - next_start;
        let total = next_len + 1 + block_len;

        let mut scratch = [0u8; CAP];
        scratch[..next_len].copy_from_slice(&self.bytes[next_start..next_end]);
        scratch[next_len] = b'\n';
        scratch[next_len + 1..total].copy_from_slice(&self.bytes[block_start..block_end]);
        self.bytes[block_start..block_start + total].copy_from_slice(&scratch[..total]);

        let shift = next_len + 1;
        Ok(Selection::new(
            TextPos::new(sel.anchor().offset() + shift),
            TextPos::new(sel.head().offset() + shift),
        ))
    }
}

/// Immutable reversible patch stored in [`RingHistory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditRecord {
    offset: usize,
    before: [u8; MAX_PATCH_BYTES],
    before_len: u8,
    after: [u8; MAX_PATCH_BYTES],
    after_len: u8,
    prev_sel: Selection,
    next_sel: Selection,
}

impl EditRecord {
    /// Code-free primary constructor.
    #[must_use]
    const fn new(
        offset: usize,
        before: [u8; MAX_PATCH_BYTES],
        before_len: u8,
        after: [u8; MAX_PATCH_BYTES],
        after_len: u8,
        prev_sel: Selection,
        next_sel: Selection,
    ) -> Self {
        Self {
            offset,
            before,
            before_len,
            after,
            after_len,
            prev_sel,
            next_sel,
        }
    }

    /// Secondary constructor capturing a bounded `before -> after` replacement.
    #[must_use]
    pub fn capture(
        offset: usize,
        before_str: &str,
        after_str: &str,
        prev_sel: Selection,
        next_sel: Selection,
    ) -> Option<Self> {
        if before_str.len() > MAX_PATCH_BYTES || after_str.len() > MAX_PATCH_BYTES {
            return None;
        }
        let mut before = [0u8; MAX_PATCH_BYTES];
        before[..before_str.len()].copy_from_slice(before_str.as_bytes());
        let mut after = [0u8; MAX_PATCH_BYTES];
        after[..after_str.len()].copy_from_slice(after_str.as_bytes());
        Some(Self::new(
            offset,
            before,
            before_str.len() as u8,
            after,
            after_str.len() as u8,
            prev_sel,
            next_sel,
        ))
    }

    /// Applies the inverse edit (undo) to `buf` and returns the restored [`Selection`].
    pub fn undo<const CAP: usize>(
        &self,
        buf: &mut TextBuffer<CAP>,
    ) -> Result<Selection, TextFault> {
        let before = core::str::from_utf8(&self.before[..self.before_len as usize])
            .map_err(|_| TextFault::InvalidCharBoundary)?;
        let start = TextPos::new(self.offset);
        let end = TextPos::new(self.offset + self.after_len as usize);
        buf.replace_range(start, end, before)?;
        Ok(self.prev_sel)
    }

    /// Re-applies the forward edit (redo) to `buf` and returns the restored [`Selection`].
    pub fn redo<const CAP: usize>(
        &self,
        buf: &mut TextBuffer<CAP>,
    ) -> Result<Selection, TextFault> {
        let after = core::str::from_utf8(&self.after[..self.after_len as usize])
            .map_err(|_| TextFault::InvalidCharBoundary)?;
        let start = TextPos::new(self.offset);
        let end = TextPos::new(self.offset + self.before_len as usize);
        buf.replace_range(start, end, after)?;
        Ok(self.next_sel)
    }
}

/// Bounded zero-heap undo/redo history ring.
#[derive(Clone, Copy, Debug)]
pub struct RingHistory<const CAP: usize = DEFAULT_HISTORY_CAP> {
    slots: [Option<EditRecord>; CAP],
    len: usize,
    cursor: usize,
}

impl<const CAP: usize> Default for RingHistory<CAP> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<const CAP: usize> RingHistory<CAP> {
    /// Code-free primary constructor.
    #[must_use]
    const fn new(slots: [Option<EditRecord>; CAP], len: usize, cursor: usize) -> Self {
        Self { slots, len, cursor }
    }

    /// Secondary constructor creating an empty history.
    #[must_use]
    pub const fn empty() -> Self {
        Self::new([None; CAP], 0, 0)
    }

    /// Appends `record`, truncating any redo tail and evicting the oldest entry if full.
    pub fn push(&mut self, record: EditRecord) {
        if CAP == 0 {
            return;
        }
        self.len = self.cursor;
        if self.len == CAP {
            let mut i = 1;
            while i < CAP {
                self.slots[i - 1] = self.slots[i];
                i += 1;
            }
            self.slots[CAP - 1] = Some(record);
            self.len = CAP;
            self.cursor = CAP;
        } else {
            self.slots[self.cursor] = Some(record);
            self.cursor += 1;
            self.len = self.cursor;
        }
    }

    /// Steps backward one record for undo.
    pub fn pop_undo(&mut self) -> Result<EditRecord, TextFault> {
        if self.cursor == 0 {
            return Err(TextFault::EmptyHistory);
        }
        self.cursor -= 1;
        self.slots[self.cursor].ok_or(TextFault::EmptyHistory)
    }

    /// Steps forward one record for redo.
    pub fn pop_redo(&mut self) -> Result<EditRecord, TextFault> {
        if self.cursor >= self.len {
            return Err(TextFault::EmptyHistory);
        }
        let rec = self.slots[self.cursor].ok_or(TextFault::EmptyHistory)?;
        self.cursor += 1;
        Ok(rec)
    }

    /// Number of available undo steps.
    #[must_use]
    pub const fn undo_depth(&self) -> usize {
        self.cursor
    }

    /// Number of available redo steps.
    #[must_use]
    pub const fn redo_depth(&self) -> usize {
        self.len - self.cursor
    }
}
