//! Plain-text Markdown formatting toggles modeled via a small polymorphic [`FormatRule`]
//! contract and composable [`ProseOnlyFormat`] / [`RecordedFormat`] decorators.

use crate::buffer::{EditRecord, RingHistory, Selection, TextBuffer, TextFault, TextPos};
use crate::mode::{DocumentKind, InlineFormat};

/// Small polymorphic contract applying one formatting transformation to a [`TextBuffer`].
pub trait FormatRule {
    /// Applies formatting to `buf` at `sel`, returning the updated [`Selection`].
    fn apply<const CAP: usize>(
        &mut self,
        buf: &mut TextBuffer<CAP>,
        sel: Selection,
    ) -> Result<Selection, TextFault>;
}

/// Concrete [`FormatRule`] toggling a symmetric inline marker (`**` or `*`) around `sel`.
#[derive(Clone, Copy, Debug)]
pub struct WrapToggle {
    marker: &'static str,
}

impl WrapToggle {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(marker: &'static str) -> Self {
        Self { marker }
    }
}

impl FormatRule for WrapToggle {
    fn apply<const CAP: usize>(
        &mut self,
        buf: &mut TextBuffer<CAP>,
        sel: Selection,
    ) -> Result<Selection, TextFault> {
        let cur = sel.clamped_in(buf.as_str());
        let s = cur.start().offset();
        let e = cur.end().offset();
        let m_len = self.marker.len();

        let wrapped_inside = {
            let slice = &buf.as_str()[s..e];
            slice.len() >= m_len * 2
                && slice.starts_with(self.marker)
                && slice.ends_with(self.marker)
        };
        if wrapped_inside {
            buf.delete_range(TextPos::new(e - m_len), TextPos::new(e))?;
            buf.delete_range(TextPos::new(s), TextPos::new(s + m_len))?;
            return Ok(Selection::span(s, e - m_len * 2));
        }

        let wrapped_outside = s >= m_len
            && e + m_len <= buf.len()
            && &buf.as_str()[s - m_len..s] == self.marker
            && &buf.as_str()[e..e + m_len] == self.marker;
        if wrapped_outside {
            buf.delete_range(TextPos::new(e), TextPos::new(e + m_len))?;
            buf.delete_range(TextPos::new(s - m_len), TextPos::new(s))?;
            return Ok(Selection::span(s - m_len, e - m_len));
        }

        buf.insert_str(TextPos::new(e), self.marker)?;
        buf.insert_str(TextPos::new(s), self.marker)?;
        Ok(Selection::span(s + m_len, e + m_len))
    }
}

/// Concrete [`FormatRule`] cycling `# ` -> `## ` -> `### ` -> plain on the active line.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeadingCycleRule;

impl HeadingCycleRule {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl FormatRule for HeadingCycleRule {
    fn apply<const CAP: usize>(
        &mut self,
        buf: &mut TextBuffer<CAP>,
        sel: Selection,
    ) -> Result<Selection, TextFault> {
        let cur = sel.clamped_in(buf.as_str());
        let (line_idx, _) = buf.line_col(cur.start());
        let (line_start, line_end) = buf.line_range(line_idx).ok_or(TextFault::OutOfBounds)?;
        let line = &buf.as_str()[line_start..line_end];

        let (remove_len, next_prefix): (usize, &str) = if line.starts_with("### ") {
            (4, "")
        } else if line.starts_with("## ") {
            (3, "### ")
        } else if line.starts_with("# ") {
            (2, "## ")
        } else {
            (0, "# ")
        };

        buf.replace_range(
            TextPos::new(line_start),
            TextPos::new(line_start + remove_len),
            next_prefix,
        )?;
        let delta = next_prefix.len() as isize - remove_len as isize;
        let shift = |pos: usize| -> usize {
            if pos >= line_start + remove_len {
                (pos as isize + delta).max(line_start as isize) as usize
            } else {
                line_start + next_prefix.len()
            }
        };
        Ok(Selection::span(
            shift(cur.start().offset()),
            shift(cur.end().offset()),
        ))
    }
}

/// Concrete [`FormatRule`] toggling a `- ` Markdown list prefix on the active line.
#[derive(Clone, Copy, Debug, Default)]
pub struct ListToggleRule;

impl ListToggleRule {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl FormatRule for ListToggleRule {
    fn apply<const CAP: usize>(
        &mut self,
        buf: &mut TextBuffer<CAP>,
        sel: Selection,
    ) -> Result<Selection, TextFault> {
        let cur = sel.clamped_in(buf.as_str());
        let (line_idx, _) = buf.line_col(cur.start());
        let (line_start, line_end) = buf.line_range(line_idx).ok_or(TextFault::OutOfBounds)?;
        let has_prefix = buf.as_str()[line_start..line_end].starts_with("- ");

        if has_prefix {
            buf.delete_range(TextPos::new(line_start), TextPos::new(line_start + 2))?;
            Ok(Selection::span(
                cur.start().offset().saturating_sub(2).max(line_start),
                cur.end().offset().saturating_sub(2).max(line_start),
            ))
        } else {
            buf.insert_str(TextPos::new(line_start), "- ")?;
            Ok(Selection::span(
                cur.start().offset() + 2,
                cur.end().offset() + 2,
            ))
        }
    }
}

/// Concrete [`FormatRule`] dispatching an [`InlineFormat`] to its Markdown rule.
#[derive(Clone, Copy, Debug)]
pub struct MarkdownFormat {
    kind: InlineFormat,
}

impl MarkdownFormat {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(kind: InlineFormat) -> Self {
        Self { kind }
    }
}

impl FormatRule for MarkdownFormat {
    fn apply<const CAP: usize>(
        &mut self,
        buf: &mut TextBuffer<CAP>,
        sel: Selection,
    ) -> Result<Selection, TextFault> {
        match self.kind {
            InlineFormat::Bold => WrapToggle::new("**").apply(buf, sel),
            InlineFormat::Italic => WrapToggle::new("*").apply(buf, sel),
            InlineFormat::HeadingCycle => HeadingCycleRule::new().apply(buf, sel),
            InlineFormat::ListToggle => ListToggleRule::new().apply(buf, sel),
        }
    }
}

/// Decorator guarding any [`FormatRule`] so Markdown toggles only execute on
/// [`DocumentKind::Prose`] documents (leaving [`DocumentKind::Code`] untouched).
#[derive(Clone, Copy, Debug)]
pub struct ProseOnlyFormat<F> {
    origin: F,
    doc_kind: DocumentKind,
}

impl<F> ProseOnlyFormat<F> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: F, doc_kind: DocumentKind) -> Self {
        Self { origin, doc_kind }
    }
}

impl<F: FormatRule> FormatRule for ProseOnlyFormat<F> {
    fn apply<const CAP: usize>(
        &mut self,
        buf: &mut TextBuffer<CAP>,
        sel: Selection,
    ) -> Result<Selection, TextFault> {
        match self.doc_kind {
            DocumentKind::Prose => self.origin.apply(buf, sel),
            DocumentKind::Code => Ok(sel),
        }
    }
}

/// Decorator recording the line-scoped diff of any [`FormatRule`] into a [`RingHistory`]
/// so Markdown formatting toggles are seamlessly undoable.
#[derive(Debug)]
pub struct RecordedFormat<'a, F, const HIST_CAP: usize> {
    origin: F,
    history: &'a mut RingHistory<HIST_CAP>,
}

impl<'a, F, const HIST_CAP: usize> RecordedFormat<'a, F, HIST_CAP> {
    /// Code-free primary constructor wrapping `origin` and `history`.
    #[must_use]
    pub fn new(origin: F, history: &'a mut RingHistory<HIST_CAP>) -> Self {
        Self { origin, history }
    }
}

impl<F: FormatRule, const HIST_CAP: usize> FormatRule for RecordedFormat<'_, F, HIST_CAP> {
    fn apply<const CAP: usize>(
        &mut self,
        buf: &mut TextBuffer<CAP>,
        sel: Selection,
    ) -> Result<Selection, TextFault> {
        let cur = sel.clamped_in(buf.as_str());
        let (first_line, _) = buf.line_col(cur.start());
        let (last_line, _) = buf.line_col(cur.end());
        let (span_start, _) = buf.line_range(first_line).ok_or(TextFault::OutOfBounds)?;
        let (_, before_end) = buf.line_range(last_line).ok_or(TextFault::OutOfBounds)?;
        let before_len = before_end - span_start;

        let mut before_copy = [0u8; crate::buffer::MAX_PATCH_BYTES];
        let can_record = before_len <= crate::buffer::MAX_PATCH_BYTES;
        if can_record {
            before_copy[..before_len]
                .copy_from_slice(&buf.as_str().as_bytes()[span_start..before_end]);
        }

        let next_sel = self.origin.apply(buf, sel)?;

        if can_record {
            if let Some((_, after_end)) = buf.line_range(last_line) {
                let before_str = core::str::from_utf8(&before_copy[..before_len]).unwrap_or("");
                let after_str = &buf.as_str()[span_start..after_end];
                if before_str != after_str {
                    if let Some(rec) =
                        EditRecord::capture(span_start, before_str, after_str, cur, next_sel)
                    {
                        self.history.push(rec);
                    }
                }
            }
        }
        Ok(next_sel)
    }
}
