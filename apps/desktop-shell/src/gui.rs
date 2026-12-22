#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Instant;

use badger_abi::TaskStatus;
use badger_compositor::{
    BoundedUiTree, CapabilityGatedUiTree, Chrome, DesktopCompositor, DesktopScene, DesktopTheme,
    FrozenUiTree, IntentOverlay, NavFocus, PowerModalState, RailPeek, RailView, SearchVisibility,
    SliceFramebuffer, StatusTelemetry, SurfaceGrant, UiFrame, UiLimits, UiTreeSource,
    DEFAULT_RAIL_PEEK_MS,
};
use badger_desktop_shell::ui_demo::TaskUiTreeSource;
use badger_desktop_shell::{DesktopShell, KeyEvent};
use badger_intent::FakeWebSearch;
use badger_workspace::{
    AppSize, RailMode, SplitSlot, TaskId, TaskKind, WorkspaceLayout, APP_RESIZE_STEP_PERCENT,
};

const INDEX_HTML: &str = include_str!("gui_ui.html");
const DEFAULT_COMPOSITOR_WIDTH: u32 = 1280;
const DEFAULT_COMPOSITOR_HEIGHT: u32 = 720;
const COMPOSITOR_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Badger OS — no_std Pixel Compositor Preview</title>
<style>
  body { margin: 0; background: #141821; color: #eef1f7; font-family: system-ui, sans-serif; display: flex; flex-direction: column; align-items: center; justify-content: center; height: 100vh; gap: 12px; }
  canvas { border-radius: 12px; box-shadow: 0 20px 50px rgba(0,0,0,0.45); max-width: 96vw; max-height: 90vh; }
  small { color: #9aa3b5; }
</style>
</head>
<body>
<canvas id="fb" width="1280" height="720"></canvas>
<small>Live native-resolution ARGB8888 pixel buffer streamed from no_std badger-compositor</small>
<script>
const canvas = document.getElementById('fb');
const ctx = canvas.getContext('2d');
function targetSize() {
  const w = Math.max(320, Math.min(2560, Math.floor(window.innerWidth * 0.94)));
  const h = Math.max(200, Math.min(1440, Math.floor(window.innerHeight * 0.86)));
  return { w, h };
}
async function draw() {
  const { w, h } = targetSize();
  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
  }
  const res = await fetch(`/api/frame.rgba?w=${w}&h=${h}`);
  const bytes = new Uint8ClampedArray(await res.arrayBuffer());
  if (bytes.length === w * h * 4) {
    ctx.putImageData(new ImageData(bytes, w, h), 0, 0);
  }
}
window.addEventListener('resize', draw);
draw();
setInterval(draw, 500);
</script>
</body>
</html>"#;

struct GuiSession {
    shell: DesktopShell<FakeWebSearch>,
    rail_peek: RailPeek,
    started_at: Instant,
}

impl GuiSession {
    fn demo() -> Self {
        let shell = DesktopShell::demo();
        let rail_peek = RailPeek::seeded(shell.workspace(), DEFAULT_RAIL_PEEK_MS);
        Self {
            shell,
            rail_peek,
            started_at: Instant::now(),
        }
    }

    fn refresh_peek(&mut self) {
        let now_ms = self.started_at.elapsed().as_millis() as u64;
        self.rail_peek = self.rail_peek.next(self.shell.workspace(), now_ms);
    }
}

/// Starts the localhost graphical UI server backed live by [`DesktopShell`].
pub fn run_gui_server(port: u16) -> Result<(), String> {
    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr)
        .map_err(|err| format!("failed to bind graphical desktop server on {addr}: {err}"))?;

    println!("Badger OS Graphical Desktop running at http://{addr}");
    println!("Open this URL in your browser (press Ctrl+C to stop).");

    let mut session = GuiSession::demo();

    for incoming in listener.incoming() {
        let Ok(mut stream) = incoming else {
            continue;
        };
        handle_connection(&mut stream, &mut session);
    }
    Ok(())
}

fn handle_connection(stream: &mut TcpStream, session: &mut GuiSession) {
    let Some((method, path, body)) = read_http_request(stream) else {
        return;
    };

    let (route, query) = path.split_once('?').unwrap_or((path.as_str(), ""));
    match (method.as_str(), route) {
        ("GET", "/") | ("GET", "/index.html") => {
            write_http_response(stream, "200 OK", "text/html; charset=utf-8", INDEX_HTML);
        }
        ("GET", "/compositor") => {
            write_http_response(
                stream,
                "200 OK",
                "text/html; charset=utf-8",
                COMPOSITOR_HTML,
            );
        }
        ("GET", "/api/frame.rgba") => {
            session.refresh_peek();
            let size = FrameSize::from_query(query);
            let rgba =
                render_compositor_rgba(&session.shell, session.rail_peek.peek_percent(), size);
            write_http_bytes(stream, "200 OK", "application/octet-stream", &rgba);
        }
        ("GET", "/api/state") => {
            session.refresh_peek();
            let json = render_state_json(&session.shell);
            write_http_response(stream, "200 OK", "application/json; charset=utf-8", &json);
        }
        ("POST", "/api/action") => {
            apply_form_action(&mut session.shell, &body);
            session.refresh_peek();
            let json = render_state_json(&session.shell);
            write_http_response(stream, "200 OK", "application/json; charset=utf-8", &json);
        }
        _ => {
            write_http_response(
                stream,
                "404 Not Found",
                "text/plain; charset=utf-8",
                "not found",
            );
        }
    }
}

fn apply_form_action(shell: &mut DesktopShell<FakeWebSearch>, body: &str) {
    for pair in body.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let value = percent_decode(v);
        match k {
            "query" => shell.set_query(&value),
            "confirm" => {
                if let Ok(idx) = value.parse::<usize>() {
                    shell.confirm_suggestion(idx);
                }
            }
            "focus" => {
                if let Ok(raw) = value.parse::<u16>() {
                    shell.focus_task_by_id(TaskId::new(raw));
                }
            }
            "focus_slot" => {
                if let Some(req) = FocusSlotRequest::parse(&value) {
                    req.apply(shell);
                }
            }
            "focus_single" => {
                if let Ok(raw) = value.parse::<u16>() {
                    shell.focus_single_by_id(TaskId::new(raw));
                }
            }
            "focus_pair" => {
                if let Some(req) = FocusPairRequest::parse(&value) {
                    req.apply(shell);
                }
            }
            "close" => {
                if let Ok(raw) = value.parse::<u16>() {
                    shell.close_task_by_id(TaskId::new(raw));
                }
            }
            "resolve" => {
                if let Some((raw_id, action)) = value.split_once(':') {
                    if let Ok(raw) = raw_id.parse::<u16>() {
                        let id = TaskId::new(raw);
                        match action {
                            "confirm" => shell.resolve_task(
                                id,
                                TaskStatus::Done,
                                "Confirmed pending action — task completed",
                            ),
                            "retry" => shell.resolve_task(
                                id,
                                TaskStatus::InProgress { done: 1, total: 4 },
                                "Retrying task — now In Progress (1/4)",
                            ),
                            "cancel" => shell.resolve_task(
                                id,
                                TaskStatus::Idle,
                                "Action cancelled — task paused",
                            ),
                            _ => {}
                        }
                    }
                }
            }
            "rail" => match value.as_str() {
                "Expanded" => shell.set_rail_mode(RailMode::Expanded),
                "Hidden" => shell.set_rail_mode(RailMode::Hidden),
                _ => {}
            },
            "resize" => {
                if let Some(req) = ResizeRequest::parse(&value) {
                    req.apply(shell);
                }
            }
            "key" => {
                if let Some(ev) = parse_key_name(&value) {
                    let _ = shell.handle_key(ev);
                }
            }
            _ => {}
        }
    }
}

/// Immutable parsed `focus_slot=<left|right>:<task_id>` form command.
#[derive(Clone, Copy)]
struct FocusSlotRequest {
    task_id: TaskId,
    slot: SplitSlot,
}

impl FocusSlotRequest {
    const fn new(task_id: TaskId, slot: SplitSlot) -> Self {
        Self { task_id, slot }
    }

    fn parse(raw: &str) -> Option<Self> {
        let (slot_str, id_str) = raw.split_once(':')?;
        let slot = match slot_str {
            "left" => SplitSlot::Left,
            "right" => SplitSlot::Right,
            _ => return None,
        };
        let id = id_str.parse::<u16>().ok()?;
        Some(Self::new(TaskId::new(id), slot))
    }

    fn apply(self, shell: &mut DesktopShell<FakeWebSearch>) {
        shell.focus_task_in_slot(self.task_id, self.slot);
    }
}

/// Immutable parsed `focus_pair=<left>:<right>:<left|right>` form command.
#[derive(Clone, Copy)]
struct FocusPairRequest {
    left: TaskId,
    right: TaskId,
    active: SplitSlot,
}

impl FocusPairRequest {
    const fn new(left: TaskId, right: TaskId, active: SplitSlot) -> Self {
        Self {
            left,
            right,
            active,
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.split(':');
        let left = parts.next()?.parse::<u16>().ok()?;
        let right = parts.next()?.parse::<u16>().ok()?;
        let active = match parts.next()? {
            "right" => SplitSlot::Right,
            "left" => SplitSlot::Left,
            _ => return None,
        };
        Some(Self::new(TaskId::new(left), TaskId::new(right), active))
    }

    fn apply(self, shell: &mut DesktopShell<FakeWebSearch>) {
        shell.focus_pair_by_id(self.left, self.right, self.active);
    }
}

/// Immutable parsed `resize=<task_id>:<width_pct>:<height_pct>` form command.
#[derive(Clone, Copy)]
struct ResizeRequest {
    task_id: TaskId,
    size: AppSize,
}

impl ResizeRequest {
    const fn new(task_id: TaskId, size: AppSize) -> Self {
        Self { task_id, size }
    }

    fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.split(':');
        let id = parts.next()?.parse::<u16>().ok()?;
        let w = parts.next()?.parse::<u8>().ok()?;
        let h = parts.next()?.parse::<u8>().ok()?;
        Some(Self::new(TaskId::new(id), AppSize::clamped(w, h)))
    }

    fn apply(self, shell: &mut DesktopShell<FakeWebSearch>) {
        shell.set_task_size(self.task_id, self.size);
    }
}

fn parse_key_name(name: &str) -> Option<KeyEvent> {
    match name {
        "ToggleIntent" => Some(KeyEvent::ToggleIntent),
        "NextTask" => Some(KeyEvent::NextTask),
        "PrevTask" => Some(KeyEvent::PrevTask),
        "JumpAttention" => Some(KeyEvent::JumpAttention),
        "ToggleFullscreen" => Some(KeyEvent::ToggleFullscreen),
        "ToggleSplit" => Some(KeyEvent::ToggleSplit),
        "ToggleRail" => Some(KeyEvent::ToggleRail),
        "TickBackground" => Some(KeyEvent::TickBackground),
        "CloseTask" => Some(KeyEvent::CloseTask),
        "Up" => Some(KeyEvent::Up),
        "Down" => Some(KeyEvent::Down),
        "Enter" => Some(KeyEvent::Enter),
        "Escape" => Some(KeyEvent::Escape),
        "ResizeW" => Some(KeyEvent::ResizeFocused {
            dw: 0,
            dh: -APP_RESIZE_STEP_PERCENT,
        }),
        "ResizeS" => Some(KeyEvent::ResizeFocused {
            dw: 0,
            dh: APP_RESIZE_STEP_PERCENT,
        }),
        "ResizeA" => Some(KeyEvent::ResizeFocused {
            dw: -APP_RESIZE_STEP_PERCENT,
            dh: 0,
        }),
        "ResizeD" => Some(KeyEvent::ResizeFocused {
            dw: APP_RESIZE_STEP_PERCENT,
            dh: 0,
        }),
        _ => None,
    }
}

fn render_state_json(shell: &DesktopShell<FakeWebSearch>) -> String {
    let ws = shell.workspace();
    let (layout_mode, focused_id, split_right_id) = match ws.layout() {
        WorkspaceLayout::Empty => ("Home", None, None),
        WorkspaceLayout::SingleFocus(id) => ("Single-Focus", Some(id.raw()), None),
        WorkspaceLayout::Fullscreen(id) => ("Fullscreen", Some(id.raw()), None),
        WorkspaceLayout::Split { left, right, .. } => {
            ("2-Slot Split (50/50)", Some(left.raw()), Some(right.raw()))
        }
    };
    let rail_mode = match ws.rail_mode() {
        RailMode::Expanded => "Expanded",
        RailMode::Hidden => "Hidden",
    };

    let mut out = String::with_capacity(2048);
    out.push('{');
    let _ = write!(
        out,
        "\"version\":\"{}\",\"layout_mode\":\"{layout_mode}\",\"is_fullscreen\":{},\"rail_mode\":\"{rail_mode}\",\"attention_count\":{},\"learned_selections\":{},\"intent_open\":{},\"selected_idx\":{},",
        env!("CARGO_PKG_VERSION"),
        ws.is_fullscreen(),
        ws.attention_count(),
        shell.intent_engine().profile().total_selections(),
        shell.is_intent_open(),
        shell.selected_index(),
    );
    out.push_str("\"query\":");
    push_json_str(&mut out, shell.query());
    out.push_str(",\"notice\":");
    push_json_str(&mut out, shell.notice());
    out.push_str(",\"focused_id\":");
    match focused_id {
        Some(id) => {
            let _ = write!(out, "{id}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"split_right_id\":");
    match split_right_id {
        Some(id) => {
            let _ = write!(out, "{id}");
        }
        None => out.push_str("null"),
    }

    // Ranked suggestions (open-task switching + probabilistic intent engine)
    out.push_str(",\"suggestions\":[");
    for (idx, item) in shell.proposals().iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let label = item.label_text();
        out.push('{');
        out.push_str("\"label\":");
        push_json_str(&mut out, label.as_str());
        out.push_str(",\"category\":");
        push_json_str(&mut out, item.category());
        let _ = write!(
            out,
            ",\"confidence\":{},\"is_web\":{}",
            item.confidence(),
            item.is_web()
        );
        out.push('}');
    }
    out.push(']');

    // Open tasks + live status
    out.push_str(",\"tasks\":[");
    for (idx, entry) in ws.tasks().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let kind_name = match entry.kind() {
            TaskKind::Spreadsheet => "Spreadsheet",
            TaskKind::Calculator => "Calculator",
            TaskKind::Note => "Note",
            TaskKind::Library => "Library",
            TaskKind::Settings => "Settings",
            TaskKind::WebResults => "WebResults",
            TaskKind::BackgroundJob => "BackgroundJob",
        };
        let (status_kind, done, total) = match entry.status() {
            TaskStatus::Idle => ("Idle", 0, 0),
            TaskStatus::InProgress { done, total } => ("InProgress", done, total),
            TaskStatus::PendingInput => ("PendingInput", 0, 0),
            TaskStatus::Done => ("Done", 0, 0),
            TaskStatus::Error => ("Error", 0, 0),
        };
        let status_text = format!("{}", entry.status());
        out.push('{');
        let _ = write!(out, "\"id\":{},\"kind\":\"{kind_name}\",", entry.id().raw());
        out.push_str("\"kind_label\":");
        push_json_str(&mut out, entry.kind().label());
        out.push_str(",\"title\":");
        push_json_str(&mut out, entry.title());
        out.push_str(",\"detail\":");
        push_json_str(&mut out, entry.detail());
        out.push_str(",\"glyph\":");
        push_json_str(&mut out, entry.status().glyph());
        out.push_str(",\"status_kind\":\"");
        out.push_str(status_kind);
        out.push_str("\",\"status_text\":");
        push_json_str(&mut out, &status_text);
        let size = entry.size();
        let _ = write!(
            out,
            ",\"done\":{done},\"total\":{total},\"width_percent\":{},\"height_percent\":{}",
            size.width_percent(),
            size.height_percent()
        );

        if let Some(results) = shell.web_results(entry.id()) {
            out.push_str(",\"web_results\":[");
            for (r_idx, res) in results.iter().enumerate() {
                if r_idx > 0 {
                    out.push(',');
                }
                out.push_str("{\"title\":");
                push_json_str(&mut out, res.title());
                out.push_str(",\"source\":");
                push_json_str(&mut out, res.source());
                out.push_str(",\"snippet\":");
                push_json_str(&mut out, res.snippet());
                out.push('}');
            }
            out.push(']');
        }
        out.push('}');
    }
    out.push_str("]}");
    out
}

fn push_json_str(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, String)> {
    let mut buf = [0u8; 8192];
    let mut total = 0usize;
    let header_end;

    loop {
        if total >= buf.len() {
            return None;
        }
        let n = stream.read(&mut buf[total..]).ok()?;
        if n == 0 {
            return None;
        }
        total += n;
        if let Some(pos) = find_header_end(&buf[..total]) {
            header_end = pos;
            break;
        }
    }

    let header_text = std::str::from_utf8(&buf[..header_end]).ok()?;
    let mut lines = header_text.lines();
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();

    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                content_length = val.trim().parse().unwrap_or(0);
            }
        }
    }

    let body_start = header_end + 4;
    let mut body_bytes = buf[body_start..total].to_vec();
    while body_bytes.len() < content_length && body_bytes.len() < 4096 {
        let mut chunk = [0u8; 1024];
        let remaining = (content_length - body_bytes.len()).min(chunk.len());
        let n = stream.read(&mut chunk[..remaining]).ok()?;
        if n == 0 {
            break;
        }
        body_bytes.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&body_bytes).into_owned();
    Some((method, path, body))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn write_http_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    write_http_bytes(stream, status, content_type, body.as_bytes());
}

fn write_http_bytes(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

/// Immutable bounded preview framebuffer dimensions parsed from `/api/frame.rgba?w=...&h=...`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameSize {
    width: u32,
    height: u32,
}

impl FrameSize {
    const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    fn from_query(query: &str) -> Self {
        let mut width = DEFAULT_COMPOSITOR_WIDTH;
        let mut height = DEFAULT_COMPOSITOR_HEIGHT;
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if let Ok(val) = v.parse::<u32>() {
                    match k {
                        "w" => width = val.clamp(320, 2560),
                        "h" => height = val.clamp(200, 1440),
                        _ => {}
                    }
                }
            }
        }
        Self::new(width, height)
    }

    const fn width(self) -> u32 {
        self.width
    }

    const fn height(self) -> u32 {
        self.height
    }

    const fn pixel_count(self) -> usize {
        (self.width as usize) * (self.height as usize)
    }
}

fn render_compositor_rgba(
    shell: &DesktopShell<FakeWebSearch>,
    rail_peek_percent: u8,
    size: FrameSize,
) -> Vec<u8> {
    let pixel_count = size.pixel_count();
    let mut argb = vec![0u32; pixel_count];
    if let Ok(mut fb) = SliceFramebuffer::new(&mut argb, size.width(), size.height()) {
        let nav = if shell.is_intent_open() {
            NavFocus::NavSearch
        } else {
            NavFocus::NavApp
        };
        let visibility = if shell.is_intent_open() {
            SearchVisibility::Open
        } else {
            SearchVisibility::Closed
        };
        let scene = DesktopScene::new(
            shell.workspace(),
            IntentOverlay::new(
                shell.proposals(),
                shell.query(),
                visibility,
                shell.selected_index(),
            ),
            Chrome::new(
                nav,
                StatusTelemetry::new("14:32", "TUE 08 DEC", true, 92),
                RailView::with_peek_percent(None, rail_peek_percent),
                PowerModalState::Closed,
            ),
            DesktopTheme::calm_light(),
            None,
        );
        // ADR-001: the focused app publishes a declarative tree, never pixels.
        let focused = shell
            .workspace()
            .focused_id()
            .and_then(|id| shell.workspace().task(id));
        let accepted = focused.map(|task| {
            let outcome = CapabilityGatedUiTree::new(
                BoundedUiTree::new(
                    FrozenUiTree::new(TaskUiTreeSource::new(task)),
                    UiLimits::compositor_default(),
                ),
                SurfaceGrant::DeclarativeOnly,
            )
            .ui_tree();
            (task.id(), outcome)
        });
        let scene = match &accepted {
            Some((id, outcome)) => scene.with_ui(UiFrame::from_outcome(*id, outcome)),
            None => scene,
        };
        let _ = DesktopCompositor::new().render(&scene, &mut fb);
    }
    let mut rgba = Vec::with_capacity(pixel_count * 4);
    for px in argb {
        rgba.push(((px >> 16) & 0xFF) as u8);
        rgba.push(((px >> 8) & 0xFF) as u8);
        rgba.push((px & 0xFF) as u8);
        rgba.push(((px >> 24) & 0xFF) as u8);
    }
    rgba
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
