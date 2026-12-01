//! Zero-heap terminal I/O contracts ([`LineReader`], [`LineWriter`], [`Terminal`]),
//! deterministic [`MemoryTerminal`], and composable Elegant Objects decorators
//! ([`PromptedTerminal`], [`TranscriptTerminal`]).

use core::fmt;

/// Default maximum line width in [`MemoryTerminal`] and [`TranscriptTerminal`].
pub const DEFAULT_LINE_WIDTH: usize = 128;

/// Default line capacity in [`MemoryTerminal`] and [`TranscriptTerminal`].
pub const DEFAULT_TERMINAL_LINES: usize = 32;

/// Typed failure returned by [`LineReader`] / [`LineWriter`] implementations.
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
pub trait LineWriter {
    /// Writes one line (without trailing newline) to the terminal.
    fn write_line(&mut self, line: &str) -> Result<(), TerminalFault>;
}

/// Source contract for reading complete command lines from an interactive terminal.
pub trait LineReader {
    /// Reads the next input line into `buf`, returning `Ok(None)` at EOF.
    fn read_line<'a>(&mut self, buf: &'a mut [u8]) -> Result<Option<&'a str>, TerminalFault>;
}

/// Combined interactive terminal contract.
pub trait Terminal: LineReader + LineWriter {}

impl<T: LineReader + LineWriter> Terminal for T {}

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
pub struct MemoryTerminal<
    const LINES: usize = DEFAULT_TERMINAL_LINES,
    const WIDTH: usize = DEFAULT_LINE_WIDTH,
> {
    inputs: [FixedLine<WIDTH>; LINES],
    in_head: usize,
    in_tail: usize,
    outputs: [FixedLine<WIDTH>; LINES],
    out_len: usize,
}

impl<const LINES: usize, const WIDTH: usize> MemoryTerminal<LINES, WIDTH> {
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

impl<const LINES: usize, const WIDTH: usize> Default for MemoryTerminal<LINES, WIDTH> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const LINES: usize, const WIDTH: usize> LineReader for MemoryTerminal<LINES, WIDTH> {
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

impl<const LINES: usize, const WIDTH: usize> LineWriter for MemoryTerminal<LINES, WIDTH> {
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

impl<T: Terminal> LineReader for PromptedTerminal<'_, T> {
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

impl<T: LineWriter> LineWriter for PromptedTerminal<'_, T> {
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

impl<T: LineReader, const LINES: usize, const WIDTH: usize> LineReader
    for TranscriptTerminal<T, LINES, WIDTH>
{
    fn read_line<'a>(&mut self, buf: &'a mut [u8]) -> Result<Option<&'a str>, TerminalFault> {
        self.origin.read_line(buf)
    }
}

impl<T: LineWriter, const LINES: usize, const WIDTH: usize> LineWriter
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompted_and_transcript_terminal_decorators_compose_cleanly() {
        let mut mem = MemoryTerminal::<8, 64>::new();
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
}
