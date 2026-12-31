#![forbid(unsafe_code)]

mod gui;

use std::env;
use std::io::{self, Read, Write};
use std::process::Command;

use badger_desktop_shell::{DesktopShell, KeyEvent};

struct RawTerminalGuard {
    active: bool,
}

impl RawTerminalGuard {
    fn enter() -> Self {
        let ok = Command::new("stty")
            .args(["-icanon", "-echo", "min", "1", "time", "0"])
            .status()
            .is_ok_and(|s| s.success());
        Self { active: ok }
    }
}

impl Drop for RawTerminalGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = Command::new("stty").arg("sane").status();
        }
        let mut stdout = io::stdout();
        let _ = stdout.write_all(b"\x1b[?25h\x1b[0m\r\n");
        let _ = stdout.flush();
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.iter().any(|arg| arg == "--demo") {
        let shell = DesktopShell::demo();
        let mut frame = String::new();
        let _ = shell.render_vt100(&mut frame);
        print!("{frame}");
        return;
    }

    if args.iter().any(|arg| arg == "--tui") {
        run_tui();
        return;
    }

    let port = parse_port(&args).unwrap_or(7878);
    if let Err(err) = gui::run_gui_server(port) {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn parse_port(args: &[String]) -> Option<u16> {
    let idx = args.iter().position(|a| a == "--port")?;
    args.get(idx + 1)?.parse().ok()
}

fn run_tui() {
    let mut shell = DesktopShell::demo();
    let _guard = RawTerminalGuard::enter();
    let mut stdin = io::stdin();
    let mut stdout = io::stdout();
    let _ = stdout.write_all(b"\x1b[?25l");

    loop {
        let mut frame = String::new();
        let _ = shell.render_vt100(&mut frame);
        if stdout.write_all(frame.as_bytes()).is_err() || stdout.flush().is_err() {
            break;
        }

        let Some(key) = read_key(&mut stdin) else {
            break;
        };
        if !shell.handle_key(key) {
            break;
        }
    }
}

fn read_key(stdin: &mut impl Read) -> Option<KeyEvent> {
    let mut first = [0u8; 1];
    if stdin.read_exact(&mut first).is_err() {
        return None;
    }
    let byte = first[0];
    match byte {
        0x00 => Some(KeyEvent::ToggleIntent),     // Ctrl+Space
        0x01 => Some(KeyEvent::JumpAttention),    // Ctrl+A
        0x03 | 0x11 => Some(KeyEvent::Quit),      // Ctrl+C / Ctrl+Q
        0x06 => Some(KeyEvent::ToggleFullscreen), // Ctrl+F
        0x08 | 0x7F => Some(KeyEvent::Backspace),
        0x0A | 0x0D => Some(KeyEvent::Enter),
        0x0E => Some(KeyEvent::NextTask),       // Ctrl+N
        0x10 => Some(KeyEvent::PrevTask),       // Ctrl+P
        0x12 => Some(KeyEvent::ToggleRail),     // Ctrl+R
        0x13 => Some(KeyEvent::ToggleSplit),    // Ctrl+S
        0x14 => Some(KeyEvent::TickBackground), // Ctrl+T
        0x17 => Some(KeyEvent::CloseTask),      // Ctrl+W
        0x1B => decode_escape(stdin),
        0x20..=0x7E => Some(KeyEvent::Char(byte as char)),
        b if b >= 0xC0 => decode_utf8(b, stdin).map(KeyEvent::Char),
        _ => read_key(stdin),
    }
}

fn decode_escape(stdin: &mut impl Read) -> Option<KeyEvent> {
    let mut seq = [0u8; 1];
    if stdin.read_exact(&mut seq).is_err() {
        return Some(KeyEvent::Escape);
    }
    if seq[0] == b'[' {
        let mut code = [0u8; 1];
        if stdin.read_exact(&mut code).is_ok() {
            return match code[0] {
                b'A' => Some(KeyEvent::Up),
                b'B' => Some(KeyEvent::Down),
                _ => Some(KeyEvent::Escape),
            };
        }
    }
    Some(KeyEvent::Escape)
}

fn decode_utf8(first: u8, stdin: &mut impl Read) -> Option<char> {
    let needed = if first & 0xE0 == 0xC0 {
        2
    } else if first & 0xF0 == 0xE0 {
        3
    } else if first & 0xF8 == 0xF0 {
        4
    } else {
        return None;
    };
    let mut buf = [0u8; 4];
    buf[0] = first;
    stdin.read_exact(&mut buf[1..needed]).ok()?;
    std::str::from_utf8(&buf[..needed]).ok()?.chars().next()
}
