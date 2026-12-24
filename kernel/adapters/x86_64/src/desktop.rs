//! Interactive Classic PC desktop event loop (`profile-desktop`) for `adapter-x86_64`.
//!
//! Connects `badger-ps2` (i8042 keyboard + Elantech touchpad), `badger-workspace`,
//! `badger-intent`, `badger-text`, `badger-calc`, and `badger-compositor` with a fast
//! dirty-tracked framebuffer + 12×12 saved-patch pointer sprite so moving the touchpad
//! runs smoothly on real Intel GMA 3150 (`1024×600`) hardware.

use core::arch::asm;

use badger_abi::{LanguageTag, TaskStatus};
use badger_calc::{BudgetedCalcAnswer, BudgetedEvaluator, CalcSession, ParsedEvaluator};
use badger_compositor::{
    Chrome, Color, DesktopCommand, DesktopCompositor, DesktopControls, DesktopKeyControls,
    DesktopLayoutMetrics, DesktopScene, DesktopStrings, DesktopTheme, DirtyTrackedFramebuffer,
    Framebuffer, InputEvent, IntentOverlay, KeyCode, KeyStroke, NavFocus, PointerControls,
    SearchVisibility, StatusTelemetry, ThemeMode, UiFrame, UiTreeSource, VerticalDirection,
};
use badger_intent::{InlineAnswerLookup, IntentKind, IntentLookup, Intents, ResolvedAction};
use badger_ps2::{
    I8042Controller, Ps2Event, Ps2InputDevice, Ps2Layout, Ps2PacketByte, PS2_DATA_PORT,
    PS2_STATUS_CMD_PORT,
};
use badger_text::{
    ClampedLens, DocumentKind, DualModeKeymap, EditorSession, Keymap, ModeHudUi, NullDiagnostics,
    ProseLens, TextBuffer, TextKey, TextViewportUi,
};
use badger_workspace::{TaskId, TaskKind, Workspace};
use badger_x86_64::{
    AcpiPowerController, BgrSwizzledFramebuffer, BoundedPortBus, CmosRtc, FadtPowerDescriptor,
    GopFramebuffer, GopPixelFormat, UefiFramebuffer, RTC_INDEX_PORT, RTC_PORT_SPAN,
};

use crate::{trap, CpuHalt, HardwarePortBus};

/// APIC timer ticks between CMOS RTC status-bar polls (`100 Hz` -> once per second).
const RTC_POLL_INTERVAL_TICKS: u64 = 100;

/// Cached CMOS RTC `HH:MM` wall-clock formatter refreshing from ports `0x70`/`0x71`.
struct LiveRtcClock {
    buf: [u8; 5],
    last_poll_tick: u64,
}

impl LiveRtcClock {
    fn new() -> Self {
        let mut clock = Self {
            buf: *b"00:00",
            last_poll_tick: 0,
        };
        let _ = clock.refresh_now();
        clock
    }

    fn refresh_now(&mut self) -> bool {
        let mut rtc = CmosRtc::new(BoundedPortBus::new(
            HardwarePortBus,
            RTC_INDEX_PORT,
            RTC_PORT_SPAN,
        ));
        let Ok(time) = rtc.read_time() else {
            return false;
        };
        let mut next = [0u8; 5];
        let _ = time.format_hh_mm(&mut next);
        if next != self.buf {
            self.buf = next;
            true
        } else {
            false
        }
    }

    fn poll_if_due(&mut self, current_tick: u64) -> bool {
        if current_tick.saturating_sub(self.last_poll_tick) < RTC_POLL_INTERVAL_TICKS {
            return false;
        }
        self.last_poll_tick = current_tick;
        self.refresh_now()
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf).unwrap_or("00:00")
    }
}

/// Requested hardware power transition triggered from desktop shortcut or Intent overlay.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PowerAction {
    ShutdownS5,
    Reboot,
}

impl PowerAction {
    fn execute(self, fadt: Option<FadtPowerDescriptor>) -> ! {
        let mut power = AcpiPowerController::new(HardwarePortBus, fadt);
        match self {
            Self::ShutdownS5 => {
                let _ = power.shutdown_s5();
            }
            Self::Reboot => {
                let _ = power.reboot();
            }
        }
        CpuHalt::new().forever()
    }
}

/// Maximum characters accepted in the Intent Search query bar.
const QUERY_CAP: usize = 64;
/// Dimensions of the crisp arrow pointer sprite (`12×12` pixels).
const CURSOR_SIZE: usize = 12;

/// 12×12 crisp arrow pointer mask: `0` = transparent, `1` = black outline, `2` = white fill.
const CURSOR_BITMAP: [[u8; CURSOR_SIZE]; CURSOR_SIZE] = [
    [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [1, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [1, 2, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0],
    [1, 2, 2, 2, 1, 0, 0, 0, 0, 0, 0, 0],
    [1, 2, 2, 2, 2, 1, 0, 0, 0, 0, 0, 0],
    [1, 2, 2, 2, 2, 2, 1, 0, 0, 0, 0, 0],
    [1, 2, 2, 2, 1, 1, 1, 1, 0, 0, 0, 0],
    [1, 2, 1, 2, 1, 0, 0, 0, 0, 0, 0, 0],
    [1, 1, 0, 1, 2, 1, 0, 0, 0, 0, 0, 0],
    [1, 0, 0, 1, 2, 1, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0],
];

/// Saved-patch software cursor sprite avoiding full-screen redraws on pure touchpad movement.
struct CursorOverlay {
    x: u32,
    y: u32,
    saved: [u32; CURSOR_SIZE * CURSOR_SIZE],
    drawn: bool,
}

impl CursorOverlay {
    const fn new(x: u32, y: u32) -> Self {
        Self {
            x,
            y,
            saved: [0; CURSOR_SIZE * CURSOR_SIZE],
            drawn: false,
        }
    }

    fn restore(&mut self, fb: &mut dyn Framebuffer) {
        if !self.drawn {
            return;
        }
        for dy in 0..CURSOR_SIZE {
            for dx in 0..CURSOR_SIZE {
                let px = self.x.saturating_add(dx as u32);
                let py = self.y.saturating_add(dy as u32);
                if px < fb.width() && py < fb.height() {
                    fb.put_pixel(
                        px,
                        py,
                        Color::from_argb_u32(self.saved[dy * CURSOR_SIZE + dx]),
                    );
                }
            }
        }
        self.drawn = false;
    }

    fn paint_at(&mut self, fb: &mut dyn Framebuffer, x: u32, y: u32) {
        self.restore(fb);
        self.x = x;
        self.y = y;
        let outline = Color::rgb(0x10, 0x14, 0x1A);
        let fill = Color::rgb(0xFF, 0xFF, 0xFF);
        for (dy, row) in CURSOR_BITMAP.iter().enumerate() {
            for (dx, &pixel_kind) in row.iter().enumerate() {
                let px = x.saturating_add(dx as u32);
                let py = y.saturating_add(dy as u32);
                let idx = dy * CURSOR_SIZE + dx;
                if px < fb.width() && py < fb.height() {
                    self.saved[idx] = fb.get_pixel(px, py).raw();
                    match pixel_kind {
                        1 => fb.put_pixel(px, py, outline),
                        2 => fb.put_pixel(px, py, fill),
                        _ => {}
                    }
                } else {
                    self.saved[idx] = 0;
                }
            }
        }
        self.drawn = true;
    }
}

/// Maximum AST evaluation steps budgeted for `badger-calc` inline and app evaluation.
const CALC_STEP_BUDGET: u32 = 64;

/// Interactive zero-heap desktop session wiring `badger-workspace`, `badger-intent`,
/// `badger-text`, `badger-calc`, and `badger-compositor`.
struct X86DesktopState {
    workspace: Workspace,
    note_id: TaskId,
    calc_id: Option<TaskId>,
    editor: EditorSession<ClampedLens<ProseLens>, NullDiagnostics, 512, 16>,
    calc: CalcSession<BudgetedEvaluator<ParsedEvaluator>, 6>,
    intents: Intents,
    nav_focus: NavFocus,
    search_open: bool,
    query: [u8; QUERY_CAP],
    query_len: usize,
    proposal_idx: usize,
    theme_mode: ThemeMode,
    language: LanguageTag,
}

impl X86DesktopState {
    fn new() -> Self {
        let mut workspace = Workspace::new();
        let note_id = workspace
            .open_task(
                TaskKind::Note,
                "Welcome to Badger OS",
                "Asus Eee PC 1015PX",
                TaskStatus::Idle,
                true,
            )
            .expect("open initial welcome note");
        let seed_buf = TextBuffer::<512>::parse(
            "# Badger OS (x86_64)\n\nNative 64-bit bare-metal desktop.\n- Press Alt+Space for Intent Search\n- Press Alt+T for Split View\n- Click EN/DE pill to toggle layout",
        )
        .unwrap_or_else(|_| TextBuffer::empty());
        let editor = EditorSession::open(
            seed_buf,
            DocumentKind::Prose,
            ClampedLens::new(ProseLens::new()),
            NullDiagnostics::new(),
        );
        let calc = CalcSession::new(BudgetedEvaluator::new(
            ParsedEvaluator::new(),
            CALC_STEP_BUDGET,
        ));
        Self {
            workspace,
            note_id,
            calc_id: None,
            editor,
            calc,
            intents: Intents::new(),
            nav_focus: NavFocus::Typing,
            search_open: false,
            query: [0; QUERY_CAP],
            query_len: 0,
            proposal_idx: 0,
            theme_mode: ThemeMode::Light,
            language: LanguageTag::EN_US,
        }
    }

    fn query_str(&self) -> &str {
        core::str::from_utf8(&self.query[..self.query_len]).unwrap_or("")
    }

    fn push_query_char(&mut self, ch: char) {
        let mut buf = [0u8; 4];
        let encoded = ch.encode_utf8(&mut buf).as_bytes();
        if self.query_len + encoded.len() <= QUERY_CAP {
            self.query[self.query_len..self.query_len + encoded.len()].copy_from_slice(encoded);
            self.query_len += encoded.len();
            self.proposal_idx = 0;
        }
    }

    fn backspace_query(&mut self) {
        while self.query_len > 0 {
            self.query_len -= 1;
            if (self.query[self.query_len] & 0xC0) != 0x80 {
                break;
            }
        }
        self.proposal_idx = 0;
    }

    fn open_or_focus_calc(&mut self) {
        if let Some(id) = self.calc_id {
            if self.workspace.focus_task(id).is_ok() {
                self.nav_focus = NavFocus::Typing;
                return;
            }
        }
        if let Ok(id) = self.workspace.open_task(
            TaskKind::Calculator,
            "Calculator",
            "Ready",
            TaskStatus::Idle,
            true,
        ) {
            self.calc_id = Some(id);
            self.nav_focus = NavFocus::Typing;
        }
    }

    fn handle_event<D, C>(
        &mut self,
        event: InputEvent,
        fb_width: u32,
        fb_height: u32,
        ps2: &mut Ps2InputDevice<D, C>,
        fadt: Option<FadtPowerDescriptor>,
    ) -> bool {
        if let InputEvent::Key(stroke) = event {
            let mods = stroke.modifiers();
            if mods.ctrl() && mods.alt() {
                match stroke.resolved_char() {
                    Some('p' | 'P') => PowerAction::ShutdownS5.execute(fadt),
                    Some('r' | 'R') => PowerAction::Reboot.execute(fadt),
                    _ => {}
                }
            }
        }

        let visibility = if self.search_open {
            SearchVisibility::Open
        } else {
            SearchVisibility::Closed
        };
        let metrics = DesktopLayoutMetrics::compute(fb_width, fb_height, &self.workspace);
        let controls = PointerControls::new(
            DesktopKeyControls::new(visibility),
            metrics,
            self.search_open,
        );

        if let Some(cmd) = controls.command(self.nav_focus, event) {
            if matches!(cmd, DesktopCommand::ConfirmSearch) {
                match self.query_str().trim() {
                    "poweroff" | "shutdown" | "herunterfahren" => {
                        PowerAction::ShutdownS5.execute(fadt)
                    }
                    "reboot" | "restart" | "neustart" => PowerAction::Reboot.execute(fadt),
                    _ => {}
                }
            }
            return self.apply_command(cmd, ps2);
        }

        if let InputEvent::Key(stroke) = event {
            if self.nav_focus == NavFocus::Typing && !self.search_open {
                return self.forward_key_to_focused_app(stroke);
            }
        }
        false
    }

    fn apply_command<D, C>(&mut self, cmd: DesktopCommand, ps2: &mut Ps2InputDevice<D, C>) -> bool {
        match cmd {
            DesktopCommand::OpenSearch => {
                self.search_open = true;
                self.nav_focus = NavFocus::NavSearch;
                self.proposal_idx = 0;
                true
            }
            DesktopCommand::TypeSearchChar(ch) => {
                self.search_open = true;
                self.push_query_char(ch);
                true
            }
            DesktopCommand::BackspaceSearch => {
                self.backspace_query();
                true
            }
            DesktopCommand::StepProposal(dir) => {
                match dir {
                    VerticalDirection::Up => {
                        self.proposal_idx = self.proposal_idx.saturating_sub(1);
                    }
                    VerticalDirection::Down => {
                        self.proposal_idx = self.proposal_idx.saturating_add(1).min(5);
                    }
                }
                true
            }
            DesktopCommand::ConfirmSearch => {
                self.execute_selected_proposal();
                self.search_open = false;
                self.query_len = 0;
                self.proposal_idx = 0;
                self.nav_focus = NavFocus::Typing;
                true
            }
            DesktopCommand::Dismiss => {
                if self.search_open {
                    self.search_open = false;
                    self.query_len = 0;
                    self.nav_focus = NavFocus::Typing;
                } else {
                    self.nav_focus = NavFocus::NavApp;
                }
                true
            }
            DesktopCommand::ToggleSplit => {
                if self.calc_id.is_none() {
                    self.open_or_focus_calc();
                }
                let _ = self.workspace.toggle_split();
                true
            }
            DesktopCommand::ToggleSplitFocus => {
                let _ = self.workspace.focus_next();
                true
            }
            DesktopCommand::ToggleFullscreen => {
                let _ = self.workspace.toggle_fullscreen();
                true
            }
            DesktopCommand::CycleTheme => {
                self.theme_mode = match self.theme_mode {
                    ThemeMode::Light => ThemeMode::Dark,
                    ThemeMode::Dark => ThemeMode::HighContrast,
                    ThemeMode::HighContrast => ThemeMode::Light,
                };
                true
            }
            DesktopCommand::CycleLanguage => {
                let next_layout = ps2.layout().toggled();
                ps2.set_layout(next_layout);
                self.language = match next_layout {
                    Ps2Layout::EnUs => LanguageTag::EN_US,
                    Ps2Layout::DeQwertz => LanguageTag::DE_DE,
                };
                self.intents.set_language(self.language);
                self.editor.set_language(self.language);
                true
            }
            DesktopCommand::FocusApp => {
                self.nav_focus = NavFocus::Typing;
                true
            }
            DesktopCommand::FocusTaskRail => {
                self.nav_focus = NavFocus::NavTasks;
                true
            }
            DesktopCommand::CloseFocusedTask => {
                if let Some(focused) = self.workspace.focused_id() {
                    if focused != self.note_id {
                        let _ = self.workspace.close_task(focused);
                        if self.calc_id == Some(focused) {
                            self.calc_id = None;
                        }
                    }
                }
                true
            }
            DesktopCommand::JumpTaskIndex(idx) => {
                let target = self.workspace.tasks().nth(idx).map(|entry| entry.id());
                if let Some(id) = target {
                    let _ = self.workspace.focus_task(id);
                }
                true
            }
            _ => false,
        }
    }

    fn execute_selected_proposal(&mut self) {
        let lookup =
            InlineAnswerLookup::new(&self.intents, BudgetedCalcAnswer::new(CALC_STEP_BUDGET));
        let proposals = lookup.resolve(self.query_str());
        let picked = proposals
            .iter()
            .nth(self.proposal_idx)
            .or_else(|| proposals.top());
        let Some(proposal) = picked else {
            return;
        };
        match proposal.action() {
            ResolvedAction::InlineAnswer(_) => {
                let query = self.query_str();
                self.calc = CalcSession::seeded(
                    query,
                    BudgetedEvaluator::new(ParsedEvaluator::new(), CALC_STEP_BUDGET),
                );
                let _ = self.calc.commit();
                self.open_or_focus_calc();
            }
            ResolvedAction::BuiltIn(IntentKind::CalculatorOpen) => {
                self.open_or_focus_calc();
            }
            ResolvedAction::BuiltIn(IntentKind::NoteCreate) => {
                let _ = self.workspace.focus_task(self.note_id);
            }
            _ => {}
        }
    }

    fn forward_key_to_focused_app(&mut self, stroke: KeyStroke) -> bool {
        let focused = self.workspace.focused_id();
        if self.calc_id.is_some() && focused == self.calc_id {
            return self.forward_key_to_calc(stroke);
        }
        self.forward_key_to_editor(stroke)
    }

    fn forward_key_to_calc(&mut self, stroke: KeyStroke) -> bool {
        match stroke.code() {
            KeyCode::Enter => {
                let _ = self.calc.commit();
                true
            }
            KeyCode::Backspace => self.calc.backspace(),
            KeyCode::Escape => {
                self.calc.clear();
                true
            }
            _ => stroke.text().is_some_and(|ch| self.calc.push_char(ch)),
        }
    }

    fn forward_key_to_editor(&mut self, stroke: KeyStroke) -> bool {
        let text_key = match stroke.code() {
            KeyCode::Backspace => Some(TextKey::Backspace),
            KeyCode::Delete => Some(TextKey::Delete),
            KeyCode::Enter => Some(TextKey::Enter),
            KeyCode::Escape => Some(TextKey::Escape),
            KeyCode::Home => Some(TextKey::Home),
            KeyCode::End => Some(TextKey::End),
            KeyCode::ArrowUp => Some(TextKey::Up),
            KeyCode::ArrowDown => Some(TextKey::Down),
            KeyCode::ArrowLeft => Some(TextKey::Left),
            KeyCode::ArrowRight => Some(TextKey::Right),
            KeyCode::Char(_) => stroke.text().map(TextKey::Char),
            _ => None,
        };
        let Some(key) = text_key else {
            return false;
        };
        let mode = self.editor.mode();
        if let Some(action) = DualModeKeymap::new().translate(mode, key) {
            let _ = self.editor.apply(action);
            true
        } else {
            false
        }
    }

    fn render(&mut self, fb: &mut dyn Framebuffer, clock_label: &str, layout_label: &'static str) {
        let calc_tree = self.calc.ui_tree();
        let hud = self.editor.hud();
        let note_tree = ModeHudUi::new(TextViewportUi::new(&self.editor, 16), hud).ui_tree();

        let lookup =
            InlineAnswerLookup::new(&self.intents, BudgetedCalcAnswer::new(CALC_STEP_BUDGET));
        let proposals = if self.search_open {
            lookup.resolve(self.query_str())
        } else {
            badger_intent::ProposalList::empty()
        };
        let visibility = if self.search_open {
            SearchVisibility::Open
        } else {
            SearchVisibility::Closed
        };
        let overlay =
            IntentOverlay::new(proposals, self.query_str(), visibility, self.proposal_idx);
        let strings = DesktopStrings::for_language(self.language);
        let chrome = Chrome::basic(
            self.nav_focus,
            StatusTelemetry::new(clock_label, layout_label, false, 100),
        )
        .with_strings(strings);

        let mut scene = DesktopScene::new(
            &self.workspace,
            overlay,
            chrome,
            DesktopTheme::for_mode(self.theme_mode),
            None,
        )
        .with_ui(UiFrame::from_outcome(self.note_id, &note_tree));

        if let Some(calc_id) = self.calc_id {
            scene = scene.with_secondary_ui(UiFrame::from_outcome(calc_id, &calc_tree));
        }

        let mut tracked = DirtyTrackedFramebuffer::new(fb);
        let compositor = DesktopCompositor::new();
        let _ = compositor.render(&scene, &mut tracked);
    }
}

/// Runs the live interactive desktop loop over `fb_info` + `pixels` using PS/2 keyboard &
/// Elantech touchpad input, live CMOS RTC wall-clock updates, and ACPI `FACP` power controls.
pub fn run_interactive_desktop(
    fb_info: UefiFramebuffer,
    pixels: &mut [u32],
    fadt: Option<FadtPowerDescriptor>,
) -> ! {
    let Ok(mut base) = GopFramebuffer::new(fb_info, pixels) else {
        crate::CpuHalt::new().forever()
    };
    let mut swizzled = BgrSwizzledFramebuffer::new(&mut base as &mut dyn Framebuffer);
    let fb: &mut dyn Framebuffer = match fb_info.format() {
        GopPixelFormat::Bgrx8888 => swizzled.inner_mut(),
        GopPixelFormat::Rgbx8888 => &mut swizzled,
    };

    let controller = I8042Controller::new(
        BoundedPortBus::new(HardwarePortBus, PS2_DATA_PORT, 1),
        BoundedPortBus::new(HardwarePortBus, PS2_STATUS_CMD_PORT, 1),
    );
    let mut ps2 = Ps2InputDevice::new(
        controller,
        Ps2Layout::EnUs,
        fb_info.width(),
        fb_info.height(),
    );
    let _ = ps2.initialize();

    let mut state = X86DesktopState::new();
    let mut rtc_clock = LiveRtcClock::new();
    let (cx, cy) = ps2.cursor();
    let mut cursor = CursorOverlay::new(cx, cy);

    state.render(fb, rtc_clock.as_str(), ps2.layout().label());
    cursor.paint_at(fb, cx, cy);

    loop {
        let mut frame_dirty = false;
        let mut cursor_moved = false;

        // 1. Drain any PS/2 bytes captured asynchronously by IRQ 1 / IRQ 12 ISR.
        while let Some((is_aux, byte)) = trap::pop_ps2_irq_byte() {
            let packet = if is_aux {
                Ps2PacketByte::AuxMouse(byte)
            } else {
                Ps2PacketByte::Keyboard(byte)
            };
            if let Some(ev) = ps2.feed_packet(packet) {
                match ev {
                    Ps2Event::Input(input) => {
                        if state.handle_event(
                            input,
                            fb_info.width(),
                            fb_info.height(),
                            &mut ps2,
                            fadt,
                        ) {
                            frame_dirty = true;
                        }
                        cursor_moved = true;
                    }
                    Ps2Event::PointerMoved { .. } => {
                        cursor_moved = true;
                    }
                }
            }
        }

        // 2. Also poll i8042 directly in case firmware routed IRQ 1/12 through an alternate GSI.
        while let Ok(Some(ev)) = ps2.poll_next() {
            match ev {
                Ps2Event::Input(input) => {
                    if state.handle_event(input, fb_info.width(), fb_info.height(), &mut ps2, fadt)
                    {
                        frame_dirty = true;
                    }
                    cursor_moved = true;
                }
                Ps2Event::PointerMoved { .. } => {
                    cursor_moved = true;
                }
            }
        }

        // 3. Refresh CMOS RTC wall-clock once per second; repaint only when `HH:MM` changes.
        if rtc_clock.poll_if_due(trap::timer_ticks()) {
            frame_dirty = true;
        }

        let (nx, ny) = ps2.cursor();
        if frame_dirty {
            cursor.restore(fb);
            state.render(fb, rtc_clock.as_str(), ps2.layout().label());
            cursor.paint_at(fb, nx, ny);
        } else if cursor_moved {
            cursor.paint_at(fb, nx, ny);
        } else {
            let _ = trap::take_pending_irq_mask();
            // SAFETY: Ring-0 low-power sleep until next APIC timer / PS/2 IRQ wakes the CPU.
            unsafe {
                asm!("sti", "hlt", options(nomem, nostack));
            }
        }
    }
}
