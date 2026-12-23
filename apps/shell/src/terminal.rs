//! Zero-heap terminal I/O contracts ([`LineInput`], [`LineOutput`], [`Terminal`]),
//! deterministic [`BufferedTerminal`], and composable Elegant Objects decorators
//! ([`PromptedTerminal`], [`TranscriptTerminal`]).

use core::fmt;

/// Default maximum line width in [`BufferedTerminal`] and [`TranscriptTerminal`].
pub const DEFAULT_LINE_WIDTH: usize = 128;

/// Default line capacity in [`BufferedTerminal`] and [`TranscriptTerminal`].
pub const DEFAULT_TERMINAL_LINES: usize = 32;

/// Typed failure returned by [`LineInput`] / [`LineOutput`] implementations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalFault {
    /// Input or output line exceeded the terminal's fixed line buffer capacity.
    LineTooLong,
    /// Output line ring/buffer is full.
    OutputFull,
    /// Input line bytes were not valid UTF-8.
    InvalidUtf8,
}

impl fmt::Display for TerminalFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LineTooLong => f.write_str("terminal line exceeds fixed buffer capacity"),
            Self::OutputFull => f.write_str("terminal output buffer is full"),
            Self::InvalidUtf8 => f.write_str("terminal input was not valid UTF-8"),
        }
    }
}

/// Sink contract for writing complete text lines to an interactive terminal.
pub trait LineOutput {
    /// Writes one line (without trailing newline) to the terminal.
    fn write_line(&mut self, line: &str) -> Result<(), TerminalFault>;
}

impl<T: LineOutput + ?Sized> LineOutput for &mut T {
    fn write_line(&mut self, line: &str) -> Result<(), TerminalFault> {
        (**self).write_line(line)
    }
}

/// Source contract for reading complete command lines from an interactive terminal.
pub trait LineInput {
    /// Reads the next input line into `buf`, returning `Ok(None)` at EOF.
    fn read_line<'a>(&mut self, buf: &'a mut [u8]) -> Result<Option<&'a str>, TerminalFault>;
}

impl<T: LineInput + ?Sized> LineInput for &mut T {
    fn read_line<'a>(&mut self, buf: &'a mut [u8]) -> Result<Option<&'a str>, TerminalFault> {
        (**self).read_line(buf)
    }
}

/// Combined interactive terminal contract.
pub trait Terminal: LineInput + LineOutput {}

impl<T: LineInput + LineOutput + ?Sized> Terminal for T {}

/// Fixed-capacity stack-resident UTF-8 line value object.
#[derive(Clone, Copy, Debug)]
struct FixedLine<const WIDTH: usize> {
    bytes: [u8; WIDTH],
    len: usize,
}

impl<const WIDTH: usize> FixedLine<WIDTH> {
    const fn empty() -> Self {
        Self {
            bytes: [0u8; WIDTH],
            len: 0,
        }
    }

    fn from_str(text: &str) -> Result<Self, TerminalFault> {
        let raw = text.as_bytes();
        if raw.len() > WIDTH {
            return Err(TerminalFault::LineTooLong);
        }
        let mut bytes = [0u8; WIDTH];
        bytes[..raw.len()].copy_from_slice(raw);
        Ok(Self {
            bytes,
            len: raw.len(),
        })
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

/// Deterministic zero-heap [`Terminal`] backed by fixed-capacity input and output line queues.
pub struct BufferedTerminal<
    const LINES: usize = DEFAULT_TERMINAL_LINES,
    const WIDTH: usize = DEFAULT_LINE_WIDTH,
> {
    inputs: [FixedLine<WIDTH>; LINES],
    in_head: usize,
    in_tail: usize,
    outputs: [FixedLine<WIDTH>; LINES],
    out_len: usize,
}

impl<const LINES: usize, const WIDTH: usize> BufferedTerminal<LINES, WIDTH> {
    /// Code-free primary constructor initializing empty input and output buffers.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inputs: [FixedLine::empty(); LINES],
            in_head: 0,
            in_tail: 0,
            outputs: [FixedLine::empty(); LINES],
            out_len: 0,
        }
    }

    /// Enqueues a scripted input line to be read by the shell.
    pub fn push_input(&mut self, line: &str) -> Result<(), TerminalFault> {
        if self.in_tail >= LINES {
            return Err(TerminalFault::OutputFull);
        }
        self.inputs[self.in_tail] = FixedLine::from_str(line)?;
        self.in_tail += 1;
        Ok(())
    }

    /// Number of output lines emitted so far.
    #[must_use]
    pub const fn output_count(&self) -> usize {
        self.out_len
    }

    /// Reads the `index`-th emitted output line.
    #[must_use]
    pub fn output_line(&self, index: usize) -> Option<&str> {
        if index < self.out_len {
            Some(self.outputs[index].as_str())
        } else {
            None
        }
    }
}

impl<const LINES: usize, const WIDTH: usize> Default for BufferedTerminal<LINES, WIDTH> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const LINES: usize, const WIDTH: usize> LineInput for BufferedTerminal<LINES, WIDTH> {
    fn read_line<'a>(&mut self, buf: &'a mut [u8]) -> Result<Option<&'a str>, TerminalFault> {
        if self.in_head >= self.in_tail {
            return Ok(None);
        }
        let line = &self.inputs[self.in_head];
        if line.len > buf.len() {
            return Err(TerminalFault::LineTooLong);
        }
        buf[..line.len].copy_from_slice(&line.bytes[..line.len]);
        self.in_head += 1;
        let text =
            core::str::from_utf8(&buf[..line.len]).map_err(|_| TerminalFault::InvalidUtf8)?;
        Ok(Some(text))
    }
}

impl<const LINES: usize, const WIDTH: usize> LineOutput for BufferedTerminal<LINES, WIDTH> {
    fn write_line(&mut self, line: &str) -> Result<(), TerminalFault> {
        if self.out_len >= LINES {
            return Err(TerminalFault::OutputFull);
        }
        self.outputs[self.out_len] = FixedLine::from_str(line)?;
        self.out_len += 1;
        Ok(())
    }
}

/// Decorator emitting a configurable prompt prefix whenever a command line is read.
pub struct PromptedTerminal<'p, T> {
    origin: T,
    prompt: &'p str,
}

impl<'p, T> PromptedTerminal<'p, T> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: T, prompt: &'p str) -> Self {
        Self { origin, prompt }
    }

    /// Borrows the wrapped terminal.
    #[must_use]
    pub const fn origin(&self) -> &T {
        &self.origin
    }

    /// Mutably borrows the wrapped terminal.
    pub fn origin_mut(&mut self) -> &mut T {
        &mut self.origin
    }
}

impl<T: Terminal> LineInput for PromptedTerminal<'_, T> {
    fn read_line<'a>(&mut self, buf: &'a mut [u8]) -> Result<Option<&'a str>, TerminalFault> {
        let maybe_line = self.origin.read_line(buf)?;
        if let Some(line) = maybe_line {
            let mut rendered = [0u8; DEFAULT_LINE_WIDTH];
            let p_bytes = self.prompt.as_bytes();
            let l_bytes = line.as_bytes();
            let total = p_bytes.len().saturating_add(l_bytes.len());
            if total <= rendered.len() {
                rendered[..p_bytes.len()].copy_from_slice(p_bytes);
                rendered[p_bytes.len()..total].copy_from_slice(l_bytes);
                if let Ok(text) = core::str::from_utf8(&rendered[..total]) {
                    self.origin.write_line(text)?;
                }
            }
        }
        Ok(maybe_line)
    }
}

impl<T: LineOutput> LineOutput for PromptedTerminal<'_, T> {
    fn write_line(&mut self, line: &str) -> Result<(), TerminalFault> {
        self.origin.write_line(line)
    }
}

/// Decorator recording a deterministic fixed-capacity transcript of every output line written.
pub struct TranscriptTerminal<
    T,
    const LINES: usize = DEFAULT_TERMINAL_LINES,
    const WIDTH: usize = DEFAULT_LINE_WIDTH,
> {
    origin: T,
    lines: [FixedLine<WIDTH>; LINES],
    len: usize,
    total_written: u64,
}

impl<T, const LINES: usize, const WIDTH: usize> TranscriptTerminal<T, LINES, WIDTH> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: T) -> Self {
        Self {
            origin,
            lines: [FixedLine::empty(); LINES],
            len: 0,
            total_written: 0,
        }
    }

    /// Borrows the wrapped terminal.
    #[must_use]
    pub const fn origin(&self) -> &T {
        &self.origin
    }

    /// Mutably borrows the wrapped terminal.
    pub fn origin_mut(&mut self) -> &mut T {
        &mut self.origin
    }

    /// Number of captured transcript lines.
    #[must_use]
    pub const fn recorded_len(&self) -> usize {
        self.len
    }

    /// Total output lines ever observed (even if transcript capacity filled).
    #[must_use]
    pub const fn total_written(&self) -> u64 {
        self.total_written
    }

    /// Reads the `index`-th captured transcript line.
    #[must_use]
    pub fn line(&self, index: usize) -> Option<&str> {
        if index < self.len {
            Some(self.lines[index].as_str())
        } else {
            None
        }
    }
}

impl<T: LineInput, const LINES: usize, const WIDTH: usize> LineInput
    for TranscriptTerminal<T, LINES, WIDTH>
{
    fn read_line<'a>(&mut self, buf: &'a mut [u8]) -> Result<Option<&'a str>, TerminalFault> {
        self.origin.read_line(buf)
    }
}

impl<T: LineOutput, const LINES: usize, const WIDTH: usize> LineOutput
    for TranscriptTerminal<T, LINES, WIDTH>
{
    fn write_line(&mut self, line: &str) -> Result<(), TerminalFault> {
        self.origin.write_line(line)?;
        self.total_written = self.total_written.wrapping_add(1);
        if self.len < LINES {
            if let Ok(fixed) = FixedLine::from_str(line) {
                self.lines[self.len] = fixed;
                self.len += 1;
            }
        }
        Ok(())
    }
}

/// Sink contract for writing inline text (such as live prompts) without a trailing newline.
pub trait InlineOutput {
    /// Writes `text` directly to the output stream and flushes it immediately.
    fn write_inline(&mut self, text: &str) -> Result<(), TerminalFault>;
}

impl<T: InlineOutput + ?Sized> InlineOutput for &mut T {
    fn write_inline(&mut self, text: &str) -> Result<(), TerminalFault> {
        (**self).write_inline(text)
    }
}

/// Combined interactive terminal supporting both line I/O and inline prompt writes (`R15`).
pub trait InlineTerminal: Terminal + InlineOutput {}

impl<T: Terminal + InlineOutput + ?Sized> InlineTerminal for T {}

/// Byte-oriented input source driving an interactive [`SerialTerminal`].
pub trait ByteSource {
    /// Reads the next raw byte, returning `None` at end-of-stream (EOF).
    fn read_byte(&mut self) -> Option<u8>;
}

/// Byte-oriented output sink driven by an interactive [`SerialTerminal`].
pub trait ByteSink {
    /// Emits a single raw byte to the underlying stream.
    fn write_byte(&mut self, byte: u8);

    /// Flushes any buffered output bytes to the peer terminal.
    fn flush(&mut self);
}

impl<S: ByteSink + ?Sized> ByteSink for &mut S {
    fn write_byte(&mut self, byte: u8) {
        (**self).write_byte(byte);
    }

    fn flush(&mut self) {
        (**self).flush();
    }
}

/// Composable Decorator around any [`ByteSink`] translating `\n` into `\r\n` for raw serial UARTs.
pub struct CrLfByteSink<W> {
    origin: W,
    prev_cr: CarriageReturnState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CarriageReturnState {
    Normal,
    SawCr,
}

impl<W> CrLfByteSink<W> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: W) -> Self {
        Self {
            origin,
            prev_cr: CarriageReturnState::Normal,
        }
    }

    /// Borrows the wrapped sink.
    #[must_use]
    pub const fn origin(&self) -> &W {
        &self.origin
    }
}

impl<W: ByteSink> ByteSink for CrLfByteSink<W> {
    fn write_byte(&mut self, byte: u8) {
        if byte == b'\n' && self.prev_cr == CarriageReturnState::Normal {
            self.origin.write_byte(b'\r');
        }
        self.origin.write_byte(byte);
        self.prev_cr = if byte == b'\r' {
            CarriageReturnState::SawCr
        } else {
            CarriageReturnState::Normal
        };
    }

    fn flush(&mut self) {
        self.origin.flush();
    }
}

/// Strategy contract controlling interactive keystroke echo inside [`SerialTerminal`].
pub trait KeystrokeEcho {
    /// Echoes an accepted printable byte.
    fn echo_char<W: ByteSink>(&self, sink: &mut W, byte: u8);

    /// Echoes a destructive backspace sequence when a character is erased.
    fn echo_backspace<W: ByteSink>(&self, sink: &mut W);

    /// Echoes end-of-line confirmation when Enter is pressed.
    fn echo_newline<W: ByteSink>(&self, sink: &mut W);

    /// Echoes line cancellation (`^C`) when Ctrl+C is pressed.
    fn echo_cancel<W: ByteSink>(&self, sink: &mut W);
}

/// Zero-sized [`KeystrokeEcho`] strategy for cooked host TTYs that already echo input locally.
#[derive(Clone, Copy, Debug, Default)]
pub struct SilentEcho;

impl SilentEcho {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl KeystrokeEcho for SilentEcho {
    fn echo_char<W: ByteSink>(&self, _sink: &mut W, _byte: u8) {}

    fn echo_backspace<W: ByteSink>(&self, _sink: &mut W) {}

    fn echo_newline<W: ByteSink>(&self, _sink: &mut W) {}

    fn echo_cancel<W: ByteSink>(&self, _sink: &mut W) {}
}

/// Zero-sized [`KeystrokeEcho`] strategy for raw serial UARTs (e.g., QEMU PL011) requiring local
/// VT100 echo, backspace erasure (`\x08 \x08`), and newline emission.
#[derive(Clone, Copy, Debug, Default)]
pub struct Vt100Echo;

impl Vt100Echo {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl KeystrokeEcho for Vt100Echo {
    fn echo_char<W: ByteSink>(&self, sink: &mut W, byte: u8) {
        sink.write_byte(byte);
        sink.flush();
    }

    fn echo_backspace<W: ByteSink>(&self, sink: &mut W) {
        sink.write_byte(0x08);
        sink.write_byte(b' ');
        sink.write_byte(0x08);
        sink.flush();
    }

    fn echo_newline<W: ByteSink>(&self, sink: &mut W) {
        sink.write_byte(b'\n');
        sink.flush();
    }

    fn echo_cancel<W: ByteSink>(&self, sink: &mut W) {
        sink.write_byte(b'^');
        sink.write_byte(b'C');
        sink.write_byte(b'\n');
        sink.flush();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineBreakState {
    Normal,
    SkipNextLf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineCapacity {
    Fitting,
    Overflowed,
}

/// Zero-heap interactive [`Terminal`] bridging any [`ByteSource`] and [`ByteSink`] with pluggable
/// [`KeystrokeEcho`] policy.
pub struct SerialTerminal<R, W, E = SilentEcho> {
    reader: R,
    writer: W,
    echo: E,
    line_break: LineBreakState,
}

impl<R, W, E> SerialTerminal<R, W, E> {
    /// Code-free primary constructor binding `reader`, `writer`, and `echo`.
    #[must_use]
    pub const fn with_echo(reader: R, writer: W, echo: E) -> Self {
        Self {
            reader,
            writer,
            echo,
            line_break: LineBreakState::Normal,
        }
    }

    /// Borrows the underlying byte sink.
    #[must_use]
    pub const fn writer(&self) -> &W {
        &self.writer
    }
}

impl<R, W> SerialTerminal<R, W, SilentEcho> {
    /// Secondary constructor for cooked host terminals (`stdin`/`stdout`) using [`SilentEcho`].
    #[must_use]
    pub const fn new(reader: R, writer: W) -> Self {
        Self::with_echo(reader, writer, SilentEcho::new())
    }
}

impl<R, W> SerialTerminal<R, W, Vt100Echo> {
    /// Secondary constructor for raw serial UART consoles using [`Vt100Echo`].
    #[must_use]
    pub const fn echoing(reader: R, writer: W) -> Self {
        Self::with_echo(reader, writer, Vt100Echo::new())
    }
}

impl<R: ByteSource, W: ByteSink, E: KeystrokeEcho> LineInput for SerialTerminal<R, W, E> {
    fn read_line<'a>(&mut self, buf: &'a mut [u8]) -> Result<Option<&'a str>, TerminalFault> {
        let mut len = 0usize;
        let mut capacity = LineCapacity::Fitting;

        loop {
            let Some(byte) = self.reader.read_byte() else {
                if len == 0 {
                    return Ok(None);
                }
                break;
            };

            if self.line_break == LineBreakState::SkipNextLf {
                self.line_break = LineBreakState::Normal;
                if byte == b'\n' {
                    continue;
                }
            }

            match byte {
                b'\r' => {
                    self.line_break = LineBreakState::SkipNextLf;
                    self.echo.echo_newline(&mut self.writer);
                    break;
                }
                b'\n' => {
                    self.echo.echo_newline(&mut self.writer);
                    break;
                }
                0x04 if len == 0 => {
                    self.echo.echo_newline(&mut self.writer);
                    return Ok(None);
                }
                0x03 => {
                    self.echo.echo_cancel(&mut self.writer);
                    return Ok(Some(""));
                }
                0x08 | 0x7F => {
                    if len > 0 {
                        len -= 1;
                        self.echo.echo_backspace(&mut self.writer);
                    }
                }
                b if (0x20..=0x7E).contains(&b) || b == b'\t' => {
                    if len < buf.len() {
                        buf[len] = b;
                        len += 1;
                        self.echo.echo_char(&mut self.writer, b);
                    } else {
                        capacity = LineCapacity::Overflowed;
                    }
                }
                _ => {}
            }
        }

        if capacity == LineCapacity::Overflowed {
            return Err(TerminalFault::LineTooLong);
        }

        let line = core::str::from_utf8(&buf[..len]).map_err(|_| TerminalFault::InvalidUtf8)?;
        Ok(Some(line))
    }
}

impl<R, W: ByteSink, E> LineOutput for SerialTerminal<R, W, E> {
    fn write_line(&mut self, line: &str) -> Result<(), TerminalFault> {
        for &byte in line.as_bytes() {
            self.writer.write_byte(byte);
        }
        self.writer.write_byte(b'\n');
        self.writer.flush();
        Ok(())
    }
}

impl<R, W: ByteSink, E> InlineOutput for SerialTerminal<R, W, E> {
    fn write_inline(&mut self, text: &str) -> Result<(), TerminalFault> {
        for &byte in text.as_bytes() {
            self.writer.write_byte(byte);
        }
        self.writer.flush();
        Ok(())
    }
}

/// Decorator emitting a live inline prompt *before* reading each command line.
pub struct LivePromptTerminal<'p, T> {
    origin: T,
    prompt: &'p str,
}

impl<'p, T> LivePromptTerminal<'p, T> {
    /// Code-free primary constructor wrapping `origin` with `prompt`.
    #[must_use]
    pub const fn new(origin: T, prompt: &'p str) -> Self {
        Self { origin, prompt }
    }

    /// Borrows the wrapped terminal.
    #[must_use]
    pub const fn origin(&self) -> &T {
        &self.origin
    }
}

impl<T: Terminal + InlineOutput> LineInput for LivePromptTerminal<'_, T> {
    fn read_line<'a>(&mut self, buf: &'a mut [u8]) -> Result<Option<&'a str>, TerminalFault> {
        self.origin.write_inline(self.prompt)?;
        self.origin.read_line(buf)
    }
}

impl<T: LineOutput> LineOutput for LivePromptTerminal<'_, T> {
    fn write_line(&mut self, line: &str) -> Result<(), TerminalFault> {
        self.origin.write_line(line)
    }
}

impl<T: InlineOutput> InlineOutput for LivePromptTerminal<'_, T> {
    fn write_inline(&mut self, text: &str) -> Result<(), TerminalFault> {
        self.origin.write_inline(text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BannerState {
    Pending,
    Shown,
}

/// Decorator emitting a multi-line welcome banner once before the first interactive prompt.
pub struct BannerTerminal<'b, T> {
    origin: T,
    lines: &'b [&'b str],
    state: BannerState,
}

impl<'b, T> BannerTerminal<'b, T> {
    /// Code-free primary constructor wrapping `origin` with welcome `lines`.
    #[must_use]
    pub const fn new(origin: T, lines: &'b [&'b str]) -> Self {
        Self {
            origin,
            lines,
            state: BannerState::Pending,
        }
    }

    /// Borrows the wrapped terminal.
    #[must_use]
    pub const fn origin(&self) -> &T {
        &self.origin
    }
}

impl<T: Terminal> LineInput for BannerTerminal<'_, T> {
    fn read_line<'a>(&mut self, buf: &'a mut [u8]) -> Result<Option<&'a str>, TerminalFault> {
        if self.state == BannerState::Pending {
            self.state = BannerState::Shown;
            for line in self.lines {
                self.origin.write_line(line)?;
            }
        }
        self.origin.read_line(buf)
    }
}

impl<T: LineOutput> LineOutput for BannerTerminal<'_, T> {
    fn write_line(&mut self, line: &str) -> Result<(), TerminalFault> {
        self.origin.write_line(line)
    }
}

impl<T: InlineOutput> InlineOutput for BannerTerminal<'_, T> {
    fn write_inline(&mut self, text: &str) -> Result<(), TerminalFault> {
        self.origin.write_inline(text)
    }
}

/// Deterministic zero-heap fake [`ByteSource`] for unit testing serial terminal decorators.
pub struct FakeByteSource<const CAP: usize = 256> {
    bytes: [u8; CAP],
    len: usize,
    cursor: usize,
}

impl<const CAP: usize> FakeByteSource<CAP> {
    /// Code-free primary constructor creating an empty fake input stream.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: [0u8; CAP],
            len: 0,
            cursor: 0,
        }
    }

    /// Secondary constructor preloaded with `input` bytes (truncated to `CAP`).
    #[must_use]
    pub fn from_bytes(input: &[u8]) -> Self {
        let mut src = Self::new();
        let count = input.len().min(CAP);
        src.bytes[..count].copy_from_slice(&input[..count]);
        src.len = count;
        src
    }
}

impl<const CAP: usize> Default for FakeByteSource<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize> ByteSource for FakeByteSource<CAP> {
    fn read_byte(&mut self) -> Option<u8> {
        if self.cursor < self.len {
            let b = self.bytes[self.cursor];
            self.cursor += 1;
            Some(b)
        } else {
            None
        }
    }
}

/// Deterministic zero-heap fake [`ByteSink`] capturing emitted bytes for assertions.
pub struct FakeByteSink<const CAP: usize = 512> {
    bytes: [u8; CAP],
    len: usize,
    flushes: usize,
}

impl<const CAP: usize> FakeByteSink<CAP> {
    /// Code-free primary constructor creating an empty capture sink.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: [0u8; CAP],
            len: 0,
            flushes: 0,
        }
    }

    /// Captured output interpreted as UTF-8.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }

    /// Number of explicit [`ByteSink::flush`] calls observed.
    #[must_use]
    pub const fn flushes(&self) -> usize {
        self.flushes
    }
}

impl<const CAP: usize> Default for FakeByteSink<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize> ByteSink for FakeByteSink<CAP> {
    fn write_byte(&mut self, byte: u8) {
        if self.len < CAP {
            self.bytes[self.len] = byte;
            self.len += 1;
        }
    }

    fn flush(&mut self) {
        self.flushes = self.flushes.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompted_and_transcript_terminal_decorators_compose_cleanly() {
        let mut mem = BufferedTerminal::<8, 64>::new();
        mem.push_input("whoami").expect("push");
        let prompted = PromptedTerminal::new(mem, "badger> ");
        let mut term = TranscriptTerminal::<_, 8, 64>::new(prompted);

        let mut buf = [0u8; 64];
        let cmd = term.read_line(&mut buf).expect("read").expect("line");
        assert_eq!(cmd, "whoami");
        term.write_line("user=1 realm=1").expect("write");

        assert_eq!(term.recorded_len(), 1);
        assert_eq!(term.line(0), Some("user=1 realm=1"));
        assert_eq!(
            term.origin().origin().output_line(0),
            Some("badger> whoami")
        );
        assert_eq!(
            term.origin().origin().output_line(1),
            Some("user=1 realm=1")
        );
    }

    #[test]
    fn serial_terminal_with_banner_live_prompt_and_crlf_echo_composes() {
        let src = FakeByteSource::<64>::from_bytes(b"helx\x7fp\r\n\x04");
        let mut raw_sink = FakeByteSink::<256>::new();
        {
            let sink = CrLfByteSink::new(&mut raw_sink as &mut dyn ByteSink);
            let mut serial = SerialTerminal::echoing(src, sink);
            let mut prompted =
                LivePromptTerminal::new(&mut serial as &mut dyn InlineTerminal, "badger> ");
            let mut term = BannerTerminal::new(
                &mut prompted as &mut dyn Terminal,
                &["Welcome to Badger OS"],
            );

            let mut buf = [0u8; 64];
            let first = term.read_line(&mut buf).expect("read").expect("line");
            assert_eq!(first, "help");
            term.write_line("ok").expect("write");

            // Ctrl+D on empty line signals clean EOF
            assert_eq!(term.read_line(&mut buf).expect("eof"), None);
        }

        let captured = raw_sink.as_str();
        assert!(captured.starts_with("Welcome to Badger OS\r\nbadger> "));
        assert!(captured.contains("helx\x08 \x08p\r\nok\r\nbadger> "));
        assert!(raw_sink.flushes() > 0);
    }

    #[test]
    fn serial_terminal_silent_echo_handles_ctrl_c_and_overflow() {
        let src = FakeByteSource::<64>::from_bytes(b"abc\x03toolongline\n");
        let sink = FakeByteSink::<64>::new();
        let mut term = SerialTerminal::new(src, sink);

        let mut small = [0u8; 4];
        assert_eq!(term.read_line(&mut small).expect("ctrl-c"), Some(""));
        assert_eq!(term.read_line(&mut small), Err(TerminalFault::LineTooLong));
        assert_eq!(term.writer().as_str(), "");
    }
}
