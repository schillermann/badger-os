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

/// Decorator prepending a fixed tag (for example `"[BOOT] "`) at the start of each non-empty line.
pub struct TaggedConsole<'a, C> {
    origin: C,
    tag: &'a [u8],
    line_pending: bool,
}

impl<'a, C> TaggedConsole<'a, C> {
    /// Wraps `origin` so every non-empty line starts with `tag`.
    pub const fn new(origin: C, tag: &'a str) -> Self {
        Self {
            origin,
            tag: tag.as_bytes(),
            line_pending: true,
        }
    }
}

impl<C: Console> Console for TaggedConsole<'_, C> {
    fn put(&mut self, byte: u8) {
        if self.line_pending && byte != b'\n' && byte != b'\r' {
            for &prefix_byte in self.tag {
                self.origin.put(prefix_byte);
            }
            self.line_pending = false;
        }
        if byte == b'\n' {
            self.line_pending = true;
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

/// Envelope encapsulating the standard terminal decorator stack (`CrLfConsole` + `SanitizedConsole`).
///
/// Eliminates repeated multi-decorator nesting without resorting to procedural factory functions.
pub struct SafeSerialConsole<C> {
    inner: CrLfConsole<SanitizedConsole<C>>,
}

impl<C> SafeSerialConsole<C> {
    /// Wraps a raw byte medium `raw` with terminal sanitization and `CRLF` line endings.
    pub const fn new(raw: C) -> Self {
        Self {
            inner: CrLfConsole::new(SanitizedConsole::new(raw)),
        }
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

/// First-class fake [`Console`] (`FkConsole`) with strict fail-fast capacity enforcement.
///
/// Shipped alongside [`Console`] for deterministic `no_std` unit tests and host simulation.
pub struct FkConsole<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> FkConsole<N> {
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

impl<const N: usize> Default for FkConsole<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Console for FkConsole<N> {
    fn put(&mut self, byte: u8) {
        assert!(
            self.len < N,
            "FkConsole capacity ({N} bytes) exhausted: fail-fast overflow"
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
        let mut mem = FkConsole::<64>::new();
        Scribe::new(CrLfConsole::new(&mut mem)).print("alpha\nbeta\r\ngamma\n");
        assert_eq!(mem.text().unwrap(), "alpha\r\nbeta\r\ngamma\r\n");
    }

    #[test]
    fn sanitized_decorator_blocks_ansi_escape_injection() {
        let mut mem = FkConsole::<64>::new();
        Scribe::new(SanitizedConsole::new(&mut mem)).print("ok\x1b[31mred\x07\n");
        assert_eq!(mem.text().unwrap(), "ok?[31mred?\n");
    }

    #[test]
    fn tagged_decorator_prefixes_every_non_empty_line() {
        let mut mem = FkConsole::<128>::new();
        {
            let mut scribe = Scribe::new(TaggedConsole::new(&mut mem, "[BOOT] "));
            scribe.inscribe_line(format_args!("first\n\nsecond"));
        }
        assert_eq!(mem.text().unwrap(), "[BOOT] first\n\n[BOOT] second\n");
    }

    #[test]
    fn safe_serial_envelope_and_tagged_decorator_compose() {
        let mut mem = FkConsole::<128>::new();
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
        let mut mem = FkConsole::<16>::new();
        Scribe::new(CappedConsole::new(&mut mem, 5)).print("hello world");
        assert_eq!(mem.text().unwrap(), "hello");
    }

    #[test]
    #[should_panic(expected = "FkConsole capacity")]
    fn fk_console_fails_fast_when_capacity_overflows() {
        let mut mem = FkConsole::<4>::new();
        Scribe::new(&mut mem).print("12345");
    }
}
