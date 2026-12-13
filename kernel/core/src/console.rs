use core::fmt;
use core::str::{self, Utf8Error};

/// Single-method character sink representing a byte output medium.
///
/// Concrete hardware peripherals (such as a UART), composable decorators,
/// and envelopes all implement this contract.
pub trait Console {
    /// Emits a single byte to the underlying medium.
    fn put(&mut self, byte: u8);
}

impl<C: Console + ?Sized> Console for &mut C {
    fn put(&mut self, byte: u8) {
        (**self).put(byte);
    }
}

/// Decorator translating bare `LF` (`\n`) into `CRLF` (`\r\n`) for serial lines.
///
/// Idempotent when `\r\n` is already present in the stream.
pub struct CrLfConsole<C> {
    origin: C,
    previous_was_cr: bool,
}

impl<C> CrLfConsole<C> {
    /// Wraps `origin` with `LF` -> `CRLF` translation.
    pub const fn new(origin: C) -> Self {
        Self {
            origin,
            previous_was_cr: false,
        }
    }
}

impl<C: Console> Console for CrLfConsole<C> {
    fn put(&mut self, byte: u8) {
        if byte == b'\n' && !self.previous_was_cr {
            self.origin.put(b'\r');
        }
        self.previous_was_cr = byte == b'\r';
        self.origin.put(byte);
    }
}

/// Decorator neutralizing non-printable control bytes (such as ANSI `ESC` sequences)
/// before they reach an attached developer terminal.
pub struct SanitizedConsole<C> {
    origin: C,
}

impl<C> SanitizedConsole<C> {
    /// Wraps `origin` with printable-ASCII sanitization.
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: Console> Console for SanitizedConsole<C> {
    fn put(&mut self, byte: u8) {
        let safe = match byte {
            b'\n' | b'\r' | b'\t' | 0x20..=0x7e => byte,
            _ => b'?',
        };
        self.origin.put(safe);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LinePosition {
    AtLineStart,
    InLine,
}

/// Decorator prepending a fixed tag (for example `"[BOOT] "`) at the start of each non-empty line.
pub struct TaggedConsole<'a, C> {
    origin: C,
    tag: &'a [u8],
    position: LinePosition,
}

impl<'a, C> TaggedConsole<'a, C> {
    const fn from_parts(origin: C, tag: &'a [u8], position: LinePosition) -> Self {
        Self {
            origin,
            tag,
            position,
        }
    }

    /// Secondary constructor wrapping `origin` so every non-empty line starts with `tag`.
    pub const fn new(origin: C, tag: &'a str) -> Self {
        Self::from_parts(origin, tag.as_bytes(), LinePosition::AtLineStart)
    }
}

impl<C: Console> Console for TaggedConsole<'_, C> {
    fn put(&mut self, byte: u8) {
        if self.position == LinePosition::AtLineStart && byte != b'\n' && byte != b'\r' {
            for &prefix_byte in self.tag {
                self.origin.put(prefix_byte);
            }
            self.position = LinePosition::InLine;
        }
        if byte == b'\n' {
            self.position = LinePosition::AtLineStart;
        }
        self.origin.put(byte);
    }
}

/// Decorator enforcing an explicit byte budget on output forwarded to `origin`.
pub struct CappedConsole<C> {
    origin: C,
    remaining: usize,
}

impl<C> CappedConsole<C> {
    /// Wraps `origin` so at most `budget` bytes are forwarded.
    pub const fn new(origin: C, budget: usize) -> Self {
        Self {
            origin,
            remaining: budget,
        }
    }
}

impl<C: Console> Console for CappedConsole<C> {
    fn put(&mut self, byte: u8) {
        if self.remaining > 0 {
            self.remaining -= 1;
            self.origin.put(byte);
        }
    }
}

/// Decorator broadcasting every emitted byte simultaneously to `primary` and `secondary` sinks.
///
/// Enables flight-recorder diagnostics (e.g. mirroring live UART output into an [`FakeConsole`]).
pub struct MirroredConsole<A, B> {
    primary: A,
    secondary: B,
}

impl<A, B> MirroredConsole<A, B> {
    /// Binds two [`Console`] destinations into a single mirrored output medium.
    pub const fn new(primary: A, secondary: B) -> Self {
        Self { primary, secondary }
    }
}

impl<A: Console, B: Console> Console for MirroredConsole<A, B> {
    fn put(&mut self, byte: u8) {
        self.primary.put(byte);
        self.secondary.put(byte);
    }
}

/// Envelope encapsulating the standard terminal decorator stack (`CrLfConsole` + `SanitizedConsole`).
///
/// Eliminates repeated multi-decorator nesting without resorting to procedural factory functions.
pub struct SafeSerialConsole<C> {
    inner: CrLfConsole<SanitizedConsole<C>>,
}

impl<C> SafeSerialConsole<C> {
    const fn from_inner(inner: CrLfConsole<SanitizedConsole<C>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping a raw byte medium `raw` with sanitization and `CRLF`.
    pub const fn new(raw: C) -> Self {
        Self::from_inner(CrLfConsole::new(SanitizedConsole::new(raw)))
    }
}

impl<C: Console> Console for SafeSerialConsole<C> {
    fn put(&mut self, byte: u8) {
        self.inner.put(byte);
    }
}

/// Decorator bridging any [`Console`] to text inscription and [`core::fmt::Write`].
pub struct Scribe<C> {
    console: C,
}

impl<C> Scribe<C> {
    /// Wraps `console` so text slices and `format_args!` can be inscribed onto it.
    pub const fn new(console: C) -> Self {
        Self { console }
    }
}

impl<C: Console> Console for Scribe<C> {
    fn put(&mut self, byte: u8) {
        self.console.put(byte);
    }
}

impl<C: Console> Scribe<C> {
    /// Emits `text` byte-for-byte into the underlying [`Console`].
    pub fn print(&mut self, text: &str) {
        for byte in text.bytes() {
            self.console.put(byte);
        }
    }

    /// Emits `text` followed by `'\n'` into the underlying [`Console`].
    pub fn println(&mut self, text: &str) {
        self.print(text);
        self.console.put(b'\n');
    }

    /// Fail-fast formatted inscription without swallowing `fmt::Result`.
    pub fn inscribe(&mut self, args: fmt::Arguments<'_>) {
        fmt::write(self, args).expect("infallible Scribe inscription failed");
    }

    /// Fail-fast formatted inscription terminated by `'\n'`.
    pub fn inscribe_line(&mut self, args: fmt::Arguments<'_>) {
        self.inscribe(args);
        self.console.put(b'\n');
    }
}

impl<C: Console> fmt::Write for Scribe<C> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.print(text);
        Ok(())
    }
}

/// First-class fake [`Console`] (`FakeConsole`) with strict fail-fast capacity enforcement.
///
/// Shipped alongside [`Console`] for deterministic `no_std` unit tests and host simulation.
pub struct FakeConsole<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> FakeConsole<N> {
    /// Creates an empty fixed-capacity fake console.
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    /// Returns the captured byte slice.
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Interprets the captured bytes as UTF-8 text.
    pub fn text(&self) -> Result<&str, Utf8Error> {
        str::from_utf8(self.bytes())
    }
}

impl<const N: usize> Default for FakeConsole<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Console for FakeConsole<N> {
    fn put(&mut self, byte: u8) {
        assert!(
            self.len < N,
            "FakeConsole capacity ({N} bytes) exhausted: fail-fast overflow"
        );
        self.buf[self.len] = byte;
        self.len += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_decorator_expands_lf_and_preserves_existing_crlf() {
        let mut mem = FakeConsole::<64>::new();
        Scribe::new(CrLfConsole::new(&mut mem)).print("alpha\nbeta\r\ngamma\n");
        assert_eq!(mem.text().unwrap(), "alpha\r\nbeta\r\ngamma\r\n");
    }

    #[test]
    fn sanitized_decorator_blocks_ansi_escape_injection() {
        let mut mem = FakeConsole::<64>::new();
        Scribe::new(SanitizedConsole::new(&mut mem)).print("ok\x1b[31mred\x07\n");
        assert_eq!(mem.text().unwrap(), "ok?[31mred?\n");
    }

    #[test]
    fn tagged_decorator_prefixes_every_non_empty_line() {
        let mut mem = FakeConsole::<128>::new();
        {
            let mut scribe = Scribe::new(TaggedConsole::new(&mut mem, "[BOOT] "));
            scribe.inscribe_line(format_args!("first\n\nsecond"));
        }
        assert_eq!(mem.text().unwrap(), "[BOOT] first\n\n[BOOT] second\n");
    }

    #[test]
    fn safe_serial_envelope_and_tagged_decorator_compose() {
        let mut mem = FakeConsole::<128>::new();
        {
            let mut scribe = Scribe::new(TaggedConsole::new(
                SafeSerialConsole::new(&mut mem),
                "[SAFE] ",
            ));
            scribe.println("clean\x1b[2J\nnext");
        }
        assert_eq!(mem.text().unwrap(), "[SAFE] clean?[2J\r\n[SAFE] next\r\n");
    }

    #[test]
    fn capped_decorator_enforces_explicit_byte_budget() {
        let mut mem = FakeConsole::<16>::new();
        Scribe::new(CappedConsole::new(&mut mem, 5)).print("hello world");
        assert_eq!(mem.text().unwrap(), "hello");
    }

    #[test]
    fn mirrored_decorator_broadcasts_output_to_both_sinks() {
        let mut left = FakeConsole::<32>::new();
        let mut right = FakeConsole::<32>::new();
        Scribe::new(MirroredConsole::new(&mut left, &mut right)).println("echo");
        assert_eq!(left.text().unwrap(), "echo\n");
        assert_eq!(right.text().unwrap(), "echo\n");
    }

    #[test]
    #[should_panic(expected = "FakeConsole capacity")]
    fn fk_console_fails_fast_when_capacity_overflows() {
        let mut mem = FakeConsole::<4>::new();
        Scribe::new(&mut mem).print("12345");
    }
}
