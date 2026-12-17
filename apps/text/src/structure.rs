//! Polymorphic [`StructureLens`] contract for selection-first expansion and semantic zoom
//! without heavy AST parsers, plus [`FakeStructureLens`] and composable decorators.

use crate::buffer::{Selection, TextPos};
use crate::mode::ZoomLevel;

/// Default scan byte window enforced by [`BoundedLens`].
pub const DEFAULT_LENS_WINDOW: usize = 2048;

/// Small polymorphic contract defining semantic selection expansion and line zoom depth.
pub trait StructureLens {
    /// Expands `sel` by one semantic unit inside `text`.
    fn expand(&self, text: &str, sel: Selection) -> Selection;

    /// Shrinks `sel` by one semantic unit inside `text`.
    fn shrink(&self, text: &str, sel: Selection) -> Selection;

    /// Classifies the structural depth of `line` (with `prev_blank` indicating a preceding blank
    /// line or start of document): `0` = top-level outline, `1` = block lead, `2` = detail.
    fn line_depth(&self, line: &str, prev_blank: bool) -> ZoomLevel;
}

/// Prose / Markdown [`StructureLens`]:
/// - Expansion: `char -> word -> sentence (.!?) -> paragraph (blank lines) -> section (# heading)`.
/// - Zoom: `#`/`##`/`###` headings at depth `0`, paragraph lead lines at depth `1`, body at `2`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProseLens;

impl ProseLens {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl StructureLens for ProseLens {
    fn expand(&self, text: &str, sel: Selection) -> Selection {
        if text.is_empty() {
            return Selection::caret(TextPos::new(0));
        }
        let cur = sel.clamped_in(text);
        let candidates = [
            char_span(text, cur.start()),
            word_span(text, cur.start()),
            sentence_span(text, cur.start()),
            paragraph_span(text, cur.start()),
            section_span(text, cur.start()),
            Selection::span(0, text.len()),
        ];
        first_strictly_larger(cur, &candidates)
    }

    fn shrink(&self, text: &str, sel: Selection) -> Selection {
        if text.is_empty() {
            return Selection::caret(TextPos::new(0));
        }
        let cur = sel.clamped_in(text);
        let candidates = [
            section_span(text, cur.start()),
            paragraph_span(text, cur.start()),
            sentence_span(text, cur.start()),
            word_span(text, cur.start()),
            char_span(text, cur.start()),
            Selection::caret(cur.start()),
        ];
        first_strictly_smaller(cur, &candidates)
    }

    fn line_depth(&self, line: &str, prev_blank: bool) -> ZoomLevel {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            ZoomLevel::new(0)
        } else if prev_blank && !trimmed.is_empty() {
            ZoomLevel::new(1)
        } else {
            ZoomLevel::new(2)
        }
    }
}

/// Language-agnostic source-code [`StructureLens`]:
/// - Expansion: `char -> word -> bracket pair (() [] {}) -> line -> indentation block -> document`.
/// - Zoom: indentation `0` (functions/types/imports) at depth `0`, indent `1` at `1`, deeper at `2`.
#[derive(Clone, Copy, Debug)]
pub struct CodeLens {
    indent_width: usize,
}

impl Default for CodeLens {
    fn default() -> Self {
        Self::new(4)
    }
}

impl CodeLens {
    /// Code-free primary constructor specifying spaces per indentation level.
    #[must_use]
    pub const fn new(indent_width: usize) -> Self {
        Self { indent_width }
    }

    fn indent_level(&self, line: &str) -> usize {
        let width = if self.indent_width == 0 {
            4
        } else {
            self.indent_width
        };
        let mut spaces = 0usize;
        for b in line.bytes() {
            match b {
                b' ' => spaces += 1,
                b'\t' => spaces += width,
                _ => break,
            }
        }
        spaces / width
    }
}

impl StructureLens for CodeLens {
    fn expand(&self, text: &str, sel: Selection) -> Selection {
        if text.is_empty() {
            return Selection::caret(TextPos::new(0));
        }
        let cur = sel.clamped_in(text);
        let candidates = [
            char_span(text, cur.start()),
            word_span(text, cur.start()),
            bracket_span(text, cur.start()),
            line_span(text, cur.start()),
            indent_block_span(text, cur.start()),
            Selection::span(0, text.len()),
        ];
        first_strictly_larger(cur, &candidates)
    }

    fn shrink(&self, text: &str, sel: Selection) -> Selection {
        if text.is_empty() {
            return Selection::caret(TextPos::new(0));
        }
        let cur = sel.clamped_in(text);
        let candidates = [
            indent_block_span(text, cur.start()),
            line_span(text, cur.start()),
            bracket_span(text, cur.start()),
            word_span(text, cur.start()),
            char_span(text, cur.start()),
            Selection::caret(cur.start()),
        ];
        first_strictly_smaller(cur, &candidates)
    }

    fn line_depth(&self, line: &str, _prev_blank: bool) -> ZoomLevel {
        if line.trim().is_empty() {
            return ZoomLevel::new(2);
        }
        match self.indent_level(line) {
            0 => ZoomLevel::new(0),
            1 => ZoomLevel::new(1),
            _ => ZoomLevel::new(2),
        }
    }
}

/// Deterministic fake [`StructureLens`] for unit tests (Elegant Objects style).
#[derive(Clone, Copy, Debug)]
pub struct FakeStructureLens {
    expanded: Selection,
    shrunk: Selection,
    depth: ZoomLevel,
}

impl FakeStructureLens {
    /// Code-free primary constructor returning fixed selections and line depth.
    #[must_use]
    pub const fn new(expanded: Selection, shrunk: Selection, depth: ZoomLevel) -> Self {
        Self {
            expanded,
            shrunk,
            depth,
        }
    }
}

impl StructureLens for FakeStructureLens {
    fn expand(&self, _text: &str, _sel: Selection) -> Selection {
        self.expanded
    }

    fn shrink(&self, _text: &str, _sel: Selection) -> Selection {
        self.shrunk
    }

    fn line_depth(&self, _line: &str, _prev_blank: bool) -> ZoomLevel {
        self.depth
    }
}

/// Decorator guaranteeing every returned [`Selection`] is clamped to valid UTF-8 boundaries
/// inside `text` — even when wrapping a buggy or external [`StructureLens`].
#[derive(Clone, Copy, Debug)]
pub struct ClampedLens<L> {
    origin: L,
}

impl<L> ClampedLens<L> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: StructureLens> StructureLens for ClampedLens<L> {
    fn expand(&self, text: &str, sel: Selection) -> Selection {
        self.origin
            .expand(text, sel.clamped_in(text))
            .clamped_in(text)
    }

    fn shrink(&self, text: &str, sel: Selection) -> Selection {
        self.origin
            .shrink(text, sel.clamped_in(text))
            .clamped_in(text)
    }

    fn line_depth(&self, line: &str, prev_blank: bool) -> ZoomLevel {
        self.origin.line_depth(line, prev_blank)
    }
}

/// Decorator bounding the byte window inspected by `origin` around the selection to guarantee
/// O(1) worst-case latency regardless of document size.
#[derive(Clone, Copy, Debug)]
pub struct BoundedLens<L> {
    origin: L,
    max_window: usize,
}

impl<L> BoundedLens<L> {
    /// Code-free primary constructor wrapping `origin` with a fixed byte `max_window`.
    #[must_use]
    pub const fn new(origin: L, max_window: usize) -> Self {
        Self { origin, max_window }
    }

    fn window_bounds(&self, text: &str, sel: Selection) -> (usize, usize) {
        if self.max_window == 0 || text.len() <= self.max_window {
            return (0, text.len());
        }
        let half = self.max_window / 2;
        let center = sel.start().offset();
        let raw_start = center.saturating_sub(half);
        let raw_end = center.saturating_add(half).min(text.len());
        let start = TextPos::clamped_in(text, raw_start).offset();
        let end = TextPos::clamped_in(text, raw_end).offset();
        (start, end.max(start))
    }
}

impl<L: StructureLens> StructureLens for BoundedLens<L> {
    fn expand(&self, text: &str, sel: Selection) -> Selection {
        let clamped = sel.clamped_in(text);
        let (w_start, w_end) = self.window_bounds(text, clamped);
        if clamped.start().offset() < w_start || clamped.end().offset() > w_end {
            return self.origin.expand(text, clamped);
        }
        let local_sel = Selection::new(
            TextPos::new(clamped.anchor().offset() - w_start),
            TextPos::new(clamped.head().offset() - w_start),
        );
        let res = self.origin.expand(&text[w_start..w_end], local_sel);
        Selection::new(
            TextPos::new(res.anchor().offset() + w_start),
            TextPos::new(res.head().offset() + w_start),
        )
    }

    fn shrink(&self, text: &str, sel: Selection) -> Selection {
        let clamped = sel.clamped_in(text);
        let (w_start, w_end) = self.window_bounds(text, clamped);
        if clamped.start().offset() < w_start || clamped.end().offset() > w_end {
            return self.origin.shrink(text, clamped);
        }
        let local_sel = Selection::new(
            TextPos::new(clamped.anchor().offset() - w_start),
            TextPos::new(clamped.head().offset() - w_start),
        );
        let res = self.origin.shrink(&text[w_start..w_end], local_sel);
        Selection::new(
            TextPos::new(res.anchor().offset() + w_start),
            TextPos::new(res.head().offset() + w_start),
        )
    }

    fn line_depth(&self, line: &str, prev_blank: bool) -> ZoomLevel {
        self.origin.line_depth(line, prev_blank)
    }
}

fn first_strictly_larger(cur: Selection, candidates: &[Selection]) -> Selection {
    for &cand in candidates {
        let covers = cand.start().offset() <= cur.start().offset()
            && cand.end().offset() >= cur.end().offset();
        if covers && cand.len() > cur.len() {
            return cand;
        }
    }
    cur
}

fn first_strictly_smaller(cur: Selection, candidates: &[Selection]) -> Selection {
    for &cand in candidates {
        let inside = cand.start().offset() >= cur.start().offset()
            && cand.end().offset() <= cur.end().offset();
        if inside && cand.len() < cur.len() {
            return cand;
        }
    }
    Selection::caret(cur.start())
}

fn char_span(text: &str, pos: TextPos) -> Selection {
    let start = TextPos::clamped_in(text, pos.offset());
    let end = start.next_char_in(text);
    Selection::new(start, end)
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn word_span(text: &str, pos: TextPos) -> Selection {
    let idx = TextPos::clamped_in(text, pos.offset()).offset();
    let mut start = idx;
    for (b, ch) in text[..idx].char_indices().rev() {
        if is_word_char(ch) {
            start = b;
        } else {
            break;
        }
    }
    let mut end = idx;
    for (b, ch) in text[idx..].char_indices() {
        if is_word_char(ch) {
            end = idx + b + ch.len_utf8();
        } else {
            break;
        }
    }
    if start == end {
        char_span(text, pos)
    } else {
        Selection::span(start, end)
    }
}

fn sentence_span(text: &str, pos: TextPos) -> Selection {
    let idx = TextPos::clamped_in(text, pos.offset()).offset();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut i = idx;
    while i > 0 {
        i -= 1;
        if bytes[i] == b'\n' || matches!(bytes[i], b'.' | b'!' | b'?') {
            start = i + 1;
            break;
        }
    }
    while start < idx && bytes[start] == b' ' {
        start += 1;
    }
    let mut end = bytes.len();
    let mut j = idx;
    while j < bytes.len() {
        if matches!(bytes[j], b'.' | b'!' | b'?') {
            end = j + 1;
            break;
        }
        if bytes[j] == b'\n' {
            end = j;
            break;
        }
        j += 1;
    }
    Selection::span(start, end.max(start))
}

fn paragraph_span(text: &str, pos: TextPos) -> Selection {
    let idx = TextPos::clamped_in(text, pos.offset()).offset();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    if idx >= 2 {
        let mut i = idx;
        while i >= 2 {
            if bytes[i - 1] == b'\n' && bytes[i - 2] == b'\n' {
                start = i;
                break;
            }
            i -= 1;
        }
    }
    let mut end = bytes.len();
    let mut j = idx;
    while j + 1 < bytes.len() {
        if bytes[j] == b'\n' && bytes[j + 1] == b'\n' {
            end = j;
            break;
        }
        j += 1;
    }
    Selection::span(start, end.max(start))
}

fn section_span(text: &str, pos: TextPos) -> Selection {
    let idx = TextPos::clamped_in(text, pos.offset()).offset();
    let mut start = 0usize;
    let mut end = text.len();
    let mut offset = 0usize;
    for line in text.split('\n') {
        let line_end = offset + line.len();
        let is_heading = line.trim_start().starts_with('#');
        if is_heading && offset <= idx {
            start = offset;
        } else if is_heading && offset > idx {
            end = offset.saturating_sub(1);
            break;
        }
        offset = line_end + 1;
    }
    Selection::span(start, end.max(start))
}

fn line_span(text: &str, pos: TextPos) -> Selection {
    let idx = TextPos::clamped_in(text, pos.offset()).offset();
    let bytes = text.as_bytes();
    let mut start = idx;
    while start > 0 && bytes[start - 1] != b'\n' {
        start -= 1;
    }
    let mut end = idx;
    while end < bytes.len() && bytes[end] != b'\n' {
        end += 1;
    }
    Selection::span(start, end)
}

fn bracket_span(text: &str, pos: TextPos) -> Selection {
    let idx = TextPos::clamped_in(text, pos.offset()).offset();
    let bytes = text.as_bytes();
    let pairs = [(b'(', b')'), (b'[', b']'), (b'{', b'}')];
    let mut best: Option<(usize, usize)> = None;
    for (open, close) in pairs {
        let mut depth = 0usize;
        let mut found_open = None;
        let mut i = idx;
        while i > 0 {
            i -= 1;
            if bytes[i] == close {
                depth += 1;
            } else if bytes[i] == open {
                if depth == 0 {
                    found_open = Some(i);
                    break;
                }
                depth -= 1;
            }
        }
        if let Some(o) = found_open {
            let mut d = 0usize;
            let mut j = o + 1;
            while j < bytes.len() {
                if bytes[j] == open {
                    d += 1;
                } else if bytes[j] == close {
                    if d == 0 {
                        let span = (o, j + 1);
                        let is_tighter = match best {
                            None => true,
                            Some((bo, bc)) => (span.1 - span.0) < (bc - bo),
                        };
                        if is_tighter {
                            best = Some(span);
                        }
                        break;
                    }
                    d -= 1;
                }
                j += 1;
            }
        }
    }
    match best {
        Some((s, e)) => Selection::span(s, e),
        None => line_span(text, pos),
    }
}

fn leading_indent(line: &str) -> usize {
    line.bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count()
}

fn indent_block_span(text: &str, pos: TextPos) -> Selection {
    let cur_line = line_span(text, pos);
    let cur_indent = leading_indent(&text[cur_line.start().offset()..cur_line.end().offset()]);
    let mut start = cur_line.start().offset();
    let mut end = cur_line.end().offset();

    // Expand upward while previous non-empty lines have >= current indent.
    let bytes = text.as_bytes();
    while start > 0 {
        let prev_end = start - 1;
        let mut prev_start = prev_end;
        while prev_start > 0 && bytes[prev_start - 1] != b'\n' {
            prev_start -= 1;
        }
        let prev_line = &text[prev_start..prev_end];
        if prev_line.trim().is_empty() {
            break;
        }
        if leading_indent(prev_line) < cur_indent {
            // Include the header line of an indented block (e.g., `fn foo() {` or `def foo():`).
            start = prev_start;
            break;
        }
        start = prev_start;
    }

    // Expand downward while subsequent lines are indented deeper than the block header.
    let header_end = text[start..].find('\n').map_or(text.len(), |n| start + n);
    let header_indent = leading_indent(&text[start..header_end]);
    while end < bytes.len() {
        let next_start = end + 1;
        let mut next_end = next_start;
        while next_end < bytes.len() && bytes[next_end] != b'\n' {
            next_end += 1;
        }
        let next_line = &text[next_start..next_end];
        if next_line.trim().is_empty() {
            break;
        }
        let next_indent = leading_indent(next_line);
        let is_closing_brace = next_line.trim() == "}" && next_indent == header_indent;
        if next_indent > header_indent {
            end = next_end;
        } else if is_closing_brace {
            end = next_end;
            break;
        } else {
            break;
        }
    }

    Selection::span(start, end)
}
