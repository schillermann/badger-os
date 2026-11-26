use std::io::{self, Write};

use badger_core::{Console, SanitizedConsole};

/// Byte-stream [`Console`] forwarding output into any [`std::io::Write`] sink.
pub struct StreamConsole<W> {
    sink: W,
}

impl<W> StreamConsole<W> {
    /// Binds `sink` as a [`Console`] output destination.
    pub const fn new(sink: W) -> Self {
        Self { sink }
    }
}

impl<W: Write> Console for StreamConsole<W> {
    fn put(&mut self, byte: u8) {
        self.sink
            .write_all(&[byte])
            .expect("StreamConsole write failed");
    }
}

/// Envelope wrapping Linux `stdout` inside [`SanitizedConsole`].
pub struct HostTerminal {
    inner: SanitizedConsole<StreamConsole<io::Stdout>>,
}

impl HostTerminal {
    /// Constructs a sanitized console writing to standard output.
    pub fn new() -> Self {
        Self {
            inner: SanitizedConsole::new(StreamConsole::new(io::stdout())),
        }
    }
}

impl Default for HostTerminal {
    fn default() -> Self {
        Self::new()
    }
}

impl Console for HostTerminal {
    fn put(&mut self, byte: u8) {
        self.inner.put(byte);
    }
}
