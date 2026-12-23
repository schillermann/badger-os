//! Universal zero-heap diagnostic contract for code errors and prose/spelling notices,
//! with concrete sources, deterministic [`FakeDiagnostics`], and composable decorators.

use crate::buffer::{Selection, TextPos};

/// Maximum UTF-8 byte length of a single [`Diagnostic`] message.
pub const MAX_DIAG_MSG_BYTES: usize = 48;

/// Maximum number of diagnostics carried in a [`DiagnosticList`].
pub const MAX_DIAGNOSTICS: usize = 16;

/// Default capacity of [`RingDiagnosticLog`].
pub const DEFAULT_DIAG_LOG_CAP: usize = 16;

/// Severity level of a [`Diagnostic`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Hint = 0,
    Warning = 1,
    Error = 2,
}

/// Immutable diagnostic anchored to a [`Selection`] inside a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    range: Selection,
    severity: Severity,
    message: [u8; MAX_DIAG_MSG_BYTES],
    message_len: u8,
}

impl Diagnostic {
    /// Code-free primary constructor.
    #[must_use]
    const fn new(
        range: Selection,
        severity: Severity,
        message: [u8; MAX_DIAG_MSG_BYTES],
        message_len: u8,
    ) -> Self {
        Self {
            range,
            severity,
            message,
            message_len,
        }
    }

    /// Secondary constructor copying `text` (truncating cleanly at a UTF-8 boundary if needed).
    #[must_use]
    pub fn from_message(range: Selection, severity: Severity, text: &str) -> Self {
        let mut message = [0u8; MAX_DIAG_MSG_BYTES];
        let mut take = text.len().min(MAX_DIAG_MSG_BYTES);
        while take > 0 && !text.is_char_boundary(take) {
            take -= 1;
        }
        message[..take].copy_from_slice(&text.as_bytes()[..take]);
        Self::new(range, severity, message, take as u8)
    }

    /// Document span covered by this diagnostic.
    #[must_use]
    pub const fn range(&self) -> Selection {
        self.range
    }

    /// Diagnostic severity.
    #[must_use]
    pub const fn severity(&self) -> Severity {
        self.severity
    }

    /// Human-readable message slice.
    #[must_use]
    pub fn message(&self) -> &str {
        core::str::from_utf8(&self.message[..self.message_len as usize]).unwrap_or("")
    }

    /// Returns `true` when `pos` lies inside (or touches the start of) this diagnostic's span.
    #[must_use]
    pub const fn covers(&self, pos: TextPos) -> bool {
        let off = pos.offset();
        let s = self.range.start().offset();
        let e = self.range.end().offset();
        if s == e {
            off == s
        } else {
            off >= s && off < e
        }
    }
}

/// Immutable fixed-capacity collection of [`Diagnostic`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiagnosticList {
    items: [Option<Diagnostic>; MAX_DIAGNOSTICS],
    len: usize,
}

impl Default for DiagnosticList {
    fn default() -> Self {
        Self::empty()
    }
}

impl DiagnosticList {
    /// Code-free primary constructor.
    #[must_use]
    const fn new(items: [Option<Diagnostic>; MAX_DIAGNOSTICS], len: usize) -> Self {
        Self { items, len }
    }

    /// Secondary constructor creating an empty list.
    #[must_use]
    pub const fn empty() -> Self {
        Self::new([None; MAX_DIAGNOSTICS], 0)
    }

    /// Returns a new [`DiagnosticList`] with `diag` appended (ignoring if already full).
    #[must_use]
    pub fn with(mut self, diag: Diagnostic) -> Self {
        if self.len < MAX_DIAGNOSTICS {
            self.items[self.len] = Some(diag);
            self.len += 1;
        }
        self
    }

    /// Number of diagnostics stored.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no diagnostics are stored.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Fetches the diagnostic at `index`.
    #[must_use]
    pub const fn get(&self, index: usize) -> Option<Diagnostic> {
        if index < self.len {
            self.items[index]
        } else {
            None
        }
    }

    /// Finds the first diagnostic covering `pos`.
    #[must_use]
    pub fn at(&self, pos: TextPos) -> Option<Diagnostic> {
        let mut i = 0;
        while i < self.len {
            if let Some(d) = self.items[i] {
                if d.covers(pos) {
                    return Some(d);
                }
            }
            i += 1;
        }
        None
    }

    /// Finds the next diagnostic strictly after `pos`, wrapping around to the first if needed.
    #[must_use]
    pub fn next_after(&self, pos: TextPos) -> Option<Diagnostic> {
        if self.len == 0 {
            return None;
        }
        let mut i = 0;
        while i < self.len {
            if let Some(d) = self.items[i] {
                if d.range().start().offset() > pos.offset() {
                    return Some(d);
                }
            }
            i += 1;
        }
        self.items[0]
    }
}

/// Small polymorphic contract producing diagnostics for a UTF-8 document.
pub trait DiagnosticSource {
    /// Inspects `text` and returns bounded diagnostics.
    fn diagnose(&mut self, text: &str) -> DiagnosticList;
}

impl<D: DiagnosticSource + ?Sized> DiagnosticSource for &mut D {
    fn diagnose(&mut self, text: &str) -> DiagnosticList {
        (**self).diagnose(text)
    }
}

/// Concrete [`DiagnosticSource`] reporting zero diagnostics (e.g. offline pure writing).
#[derive(Clone, Copy, Debug, Default)]
pub struct NullDiagnostics;

impl NullDiagnostics {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl DiagnosticSource for NullDiagnostics {
    fn diagnose(&mut self, _text: &str) -> DiagnosticList {
        DiagnosticList::empty()
    }
}

/// Concrete zero-heap [`DiagnosticSource`] checking balanced `()`, `[]`, and `{}` brackets.
#[derive(Clone, Copy, Debug, Default)]
pub struct BracketDiagnostics;

impl BracketDiagnostics {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl DiagnosticSource for BracketDiagnostics {
    fn diagnose(&mut self, text: &str) -> DiagnosticList {
        const STACK_CAP: usize = 64;
        let mut stack = [(0u8, 0usize); STACK_CAP];
        let mut depth = 0usize;
        let mut list = DiagnosticList::empty();

        for (i, b) in text.bytes().enumerate() {
            match b {
                b'(' | b'[' | b'{' => {
                    if depth < STACK_CAP {
                        stack[depth] = (b, i);
                        depth += 1;
                    }
                }
                b')' | b']' | b'}' => {
                    let expected = match b {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    if depth > 0 && stack[depth - 1].0 == expected {
                        depth -= 1;
                    } else {
                        list = list.with(Diagnostic::from_message(
                            Selection::span(i, i + 1),
                            Severity::Error,
                            "unmatched closing bracket",
                        ));
                    }
                }
                _ => {}
            }
        }
        let mut j = 0;
        while j < depth {
            let (_, open_pos) = stack[j];
            list = list.with(Diagnostic::from_message(
                Selection::span(open_pos, open_pos + 1),
                Severity::Error,
                "unclosed opening bracket",
            ));
            j += 1;
        }
        list
    }
}

/// Deterministic fake [`DiagnosticSource`] for unit tests (Elegant Objects style).
#[derive(Clone, Copy, Debug)]
pub struct FakeDiagnostics {
    fixed: DiagnosticList,
}

impl FakeDiagnostics {
    /// Code-free primary constructor returning `fixed` for every call.
    #[must_use]
    pub const fn new(fixed: DiagnosticList) -> Self {
        Self { fixed }
    }
}

impl DiagnosticSource for FakeDiagnostics {
    fn diagnose(&mut self, _text: &str) -> DiagnosticList {
        self.fixed
    }
}

/// Decorator capping the number of diagnostics returned by `origin`.
#[derive(Clone, Copy, Debug)]
pub struct BoundedDiagnostics<S> {
    origin: S,
    limit: usize,
}

impl<S> BoundedDiagnostics<S> {
    /// Code-free primary constructor wrapping `origin` with a fixed `limit`.
    #[must_use]
    pub const fn new(origin: S, limit: usize) -> Self {
        Self { origin, limit }
    }
}

impl<S: DiagnosticSource> DiagnosticSource for BoundedDiagnostics<S> {
    fn diagnose(&mut self, text: &str) -> DiagnosticList {
        let raw = self.origin.diagnose(text);
        let mut out = DiagnosticList::empty();
        let cap = raw.len().min(self.limit);
        let mut i = 0;
        while i < cap {
            if let Some(d) = raw.get(i) {
                out = out.with(d);
            }
            i += 1;
        }
        out
    }
}

/// Decorator filtering diagnostics below `min_severity`.
#[derive(Clone, Copy, Debug)]
pub struct SeverityFilteredDiagnostics<S> {
    origin: S,
    min_severity: Severity,
}

impl<S> SeverityFilteredDiagnostics<S> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: S, min_severity: Severity) -> Self {
        Self {
            origin,
            min_severity,
        }
    }
}

impl<S: DiagnosticSource> DiagnosticSource for SeverityFilteredDiagnostics<S> {
    fn diagnose(&mut self, text: &str) -> DiagnosticList {
        let raw = self.origin.diagnose(text);
        let mut out = DiagnosticList::empty();
        let mut i = 0;
        while i < raw.len() {
            if let Some(d) = raw.get(i) {
                if d.severity() >= self.min_severity {
                    out = out.with(d);
                }
            }
            i += 1;
        }
        out
    }
}

/// Immutable audit record emitted by [`AuditedDiagnostics`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiagnosticAuditEvent {
    text_bytes: usize,
    reported_count: usize,
}

impl DiagnosticAuditEvent {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(text_bytes: usize, reported_count: usize) -> Self {
        Self {
            text_bytes,
            reported_count,
        }
    }

    /// Document length inspected in bytes.
    #[must_use]
    pub const fn text_bytes(self) -> usize {
        self.text_bytes
    }

    /// Number of diagnostics produced.
    #[must_use]
    pub const fn reported_count(self) -> usize {
        self.reported_count
    }
}

/// Small polymorphic sink recording diagnostic runs.
pub trait DiagnosticLog {
    /// Records one [`DiagnosticAuditEvent`].
    fn record(&mut self, event: DiagnosticAuditEvent);
}

/// Bounded zero-heap ring log implementing [`DiagnosticLog`].
#[derive(Clone, Debug)]
pub struct RingDiagnosticLog<const CAP: usize = DEFAULT_DIAG_LOG_CAP> {
    slots: [Option<DiagnosticAuditEvent>; CAP],
    head: usize,
    len: usize,
}

impl<const CAP: usize> Default for RingDiagnosticLog<CAP> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<const CAP: usize> RingDiagnosticLog<CAP> {
    /// Code-free primary constructor.
    #[must_use]
    const fn new(slots: [Option<DiagnosticAuditEvent>; CAP], head: usize, len: usize) -> Self {
        Self { slots, head, len }
    }

    /// Secondary constructor creating an empty log.
    #[must_use]
    pub const fn empty() -> Self {
        Self::new([None; CAP], 0, 0)
    }

    /// Number of recorded events.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no events have been recorded.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Fetches the `index`-th oldest recorded event.
    #[must_use]
    pub const fn get(&self, index: usize) -> Option<DiagnosticAuditEvent> {
        if index >= self.len || CAP == 0 {
            return None;
        }
        let start = if self.len == CAP { self.head } else { 0 };
        self.slots[(start + index) % CAP]
    }
}

impl<const CAP: usize> DiagnosticLog for RingDiagnosticLog<CAP> {
    fn record(&mut self, event: DiagnosticAuditEvent) {
        if CAP == 0 {
            return;
        }
        self.slots[self.head] = Some(event);
        self.head = (self.head + 1) % CAP;
        if self.len < CAP {
            self.len += 1;
        }
    }
}

/// Decorator auditing every [`DiagnosticSource::diagnose`] run into a [`DiagnosticLog`].
#[derive(Clone, Debug)]
pub struct AuditedDiagnostics<S, L> {
    origin: S,
    log: L,
}

impl<S, L> AuditedDiagnostics<S, L> {
    /// Code-free primary constructor wrapping `origin` and `log`.
    #[must_use]
    pub const fn new(origin: S, log: L) -> Self {
        Self { origin, log }
    }

    /// Borrowed access to the audit log.
    #[must_use]
    pub const fn log(&self) -> &L {
        &self.log
    }
}

impl<S: DiagnosticSource, L: DiagnosticLog> DiagnosticSource for AuditedDiagnostics<S, L> {
    fn diagnose(&mut self, text: &str) -> DiagnosticList {
        let list = self.origin.diagnose(text);
        self.log
            .record(DiagnosticAuditEvent::new(text.len(), list.len()));
        list
    }
}
