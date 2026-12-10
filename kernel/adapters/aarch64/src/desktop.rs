//! Bare-metal AArch64 QEMU graphical bring-up wiring the unmodified `badger-compositor`,
//! `badger-workspace`, and `badger-intent` crates onto live QEMU `virtio-gpu-device` (dirty-rect
//! scanout) and `virtio-keyboard-device` (`1× CapsLock` + `WASD` semantic input) via composable
//! Elegant Objects decorators.

use badger_abi::TaskStatus;
use badger_compositor::{
    DesktopCompositor, DesktopScene, DesktopTheme, InputEvent, NavFocus, Rect, SliceFramebuffer,
    StatusPillData, ThemeMode,
};
use badger_core::{Console, Kernel, LiveKernel, Scribe, TaggedConsole};
use badger_dma::CoherentCache;
use badger_intent::{IntentEngine, IntentResolver, OpenTaskRef, OpenTaskSwitchResolver};
use badger_virtio::{LinearOffsetTranslator, VirtioDeviceKind, VirtioMmioTransport};
use badger_virtio_gpu::{
    AuditedDisplay, ClippedDisplay, CountedDisplay, DisplayGeometry, GpuDisplay, RingGpuLog,
    VirtioGpuDriver, VirtioGpuMemory,
};
use badger_virtio_input::{
    evdev, AuditedInputSource, CountedInputSource, EvdevInputSource, FkRawEventSource, InputSource,
    NoRepeatRawSource, PointerBounds, RawInputEvent, RingInputLog, VirtioInputDriver,
    VirtioInputMemory,
};
use badger_workspace::{RailMode, TaskKind, Workspace, WorkspaceLayout};

use crate::fdt::VirtioBusDevice;
use crate::virtio::{Aarch64VirtioBus, FdtVirtioBus, OnceDmaSlot, KERNEL_VA_OFFSET};

const DESKTOP_WIDTH: u32 = 640;
const DESKTOP_HEIGHT: u32 = 480;
const DESKTOP_PIXELS: usize = (DESKTOP_WIDTH as usize) * (DESKTOP_HEIGHT as usize);

/// Page-aligned 640×480 ARGB8888 scanout framebuffer pinned in `.bss` for VirtIO-GPU DMA.
#[repr(C, align(4096))]
struct DesktopFramebuffer {
    pixels: [u32; DESKTOP_PIXELS],
}

impl DesktopFramebuffer {
    const fn new() -> Self {
        Self {
            pixels: [0; DESKTOP_PIXELS],
        }
    }
}

static DESKTOP_FB: OnceDmaSlot<DesktopFramebuffer> = OnceDmaSlot::new(DesktopFramebuffer::new());
static VIRTIO_GPU_MEM: OnceDmaSlot<VirtioGpuMemory> = OnceDmaSlot::new(VirtioGpuMemory::new());
static VIRTIO_INPUT_MEM: OnceDmaSlot<VirtioInputMemory> =
    OnceDmaSlot::new(VirtioInputMemory::new());

type LiveGpu = AuditedDisplay<
    CountedDisplay<
        ClippedDisplay<
            VirtioGpuDriver<'static, Aarch64VirtioBus, CoherentCache, LinearOffsetTranslator>,
        >,
    >,
    RingGpuLog<8>,
>;

type LiveInput = AuditedInputSource<
    CountedInputSource<
        EvdevInputSource<
            NoRepeatRawSource<
                VirtioInputDriver<'static, Aarch64VirtioBus, CoherentCache, LinearOffsetTranslator>,
            >,
        >,
    >,
    RingInputLog<8>,
>;

/// Encapsulated in-place Intent Search bar state (open flag, query buffer, selected proposal).
struct IntentBar {
    open: bool,
    selected: usize,
    query: [u8; 64],
    len: usize,
}

impl IntentBar {
    const fn closed() -> Self {
        Self {
            open: false,
            selected: 0,
            query: [0; 64],
            len: 0,
        }
    }

    const fn is_open(&self) -> bool {
        self.open
    }

    const fn selected(&self) -> usize {
        self.selected
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.query[..self.len]).unwrap_or("")
    }

    fn open_fresh(&mut self) {
        self.open = true;
        self.len = 0;
        self.selected = 0;
    }

    fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    fn push_ascii(&mut self, ch: char) -> bool {
        if !ch.is_ascii() || self.len >= self.query.len() {
            return false;
        }
        self.query[self.len] = ch as u8;
        self.len += 1;
        self.selected = 0;
        true
    }

    fn pop(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        self.len -= 1;
        true
    }
}

/// Hardware-blind desktop session combining unmodified `badger-workspace`, `badger-intent`,
/// and `badger-compositor` under Badger OS's uniform `1× CapsLock` + `WASD` navigation model.
struct DesktopSession {
    workspace: Workspace,
    intent: IntentEngine,
    theme: ThemeMode,
    nav_focus: NavFocus,
    bar: IntentBar,
}

impl DesktopSession {
    /// Code-free primary constructor.
    const fn new(
        workspace: Workspace,
        intent: IntentEngine,
        theme: ThemeMode,
        nav_focus: NavFocus,
        bar: IntentBar,
    ) -> Self {
        Self {
            workspace,
            intent,
            theme,
            nav_focus,
            bar,
        }
    }

    /// Secondary constructor seeding a Calm Light workspace with live background tasks.
    fn seeded() -> Self {
        let mut workspace = Workspace::new();
        let _ = workspace.open_task(
            TaskKind::Spreadsheet,
            "Budget Q4",
            "Monthly expenses & totals",
            TaskStatus::Idle,
            true,
        );
        let _ = workspace.open_task(
            TaskKind::BackgroundJob,
            "Build Badger OS",
            "cargo xtask build",
            TaskStatus::InProgress { done: 4, total: 5 },
            false,
        );
        let _ = workspace.open_task(
            TaskKind::BackgroundJob,
            "Sync Realm",
            "Waiting for confirmation",
            TaskStatus::PendingInput,
            false,
        );
        Self::new(
            workspace,
            IntentEngine::new(),
            ThemeMode::Light,
            NavFocus::Typing,
            IntentBar::closed(),
        )
    }

    const fn nav_focus(&self) -> NavFocus {
        self.nav_focus
    }

    const fn layout(&self) -> WorkspaceLayout {
        self.workspace.layout()
    }

    fn apply(&mut self, event: InputEvent) -> bool {
        match event {
            InputEvent::CapsLockToggle => {
                self.nav_focus = if self.nav_focus.is_nav_mode() {
                    NavFocus::Typing
                } else if self.bar.is_open() {
                    NavFocus::NavSearch
                } else {
                    NavFocus::NavApp
                };
                true
            }
            InputEvent::Escape => {
                if self.bar.is_open() {
                    self.bar.set_open(false);
                    self.nav_focus = NavFocus::Typing;
                    true
                } else if self.workspace.is_fullscreen() {
                    let _ = self.workspace.toggle_fullscreen();
                    true
                } else {
                    false
                }
            }
            InputEvent::KeyChar(ch) if self.nav_focus.is_nav_mode() => self.apply_nav_char(ch),
            InputEvent::KeyChar(' ') if !self.bar.is_open() => {
                self.bar.open_fresh();
                true
            }
            InputEvent::KeyChar(ch) if self.bar.is_open() => self.bar.push_ascii(ch),
            InputEvent::Backspace if self.bar.is_open() => self.bar.pop(),
            InputEvent::Enter if self.bar.is_open() => {
                self.bar.set_open(false);
                self.nav_focus = NavFocus::NavApp;
                true
            }
            _ => false,
        }
    }

    fn apply_nav_char(&mut self, ch: char) -> bool {
        match ch.to_ascii_lowercase() {
            'd' => {
                self.nav_focus = match self.nav_focus {
                    NavFocus::NavSearch => NavFocus::NavApp,
                    NavFocus::NavApp => NavFocus::NavTasks,
                    NavFocus::NavTasks | NavFocus::Typing => NavFocus::NavSearch,
                };
                self.bar.set_open(self.nav_focus == NavFocus::NavSearch);
                true
            }
            'a' => {
                self.nav_focus = match self.nav_focus {
                    NavFocus::NavSearch => NavFocus::NavTasks,
                    NavFocus::NavApp => NavFocus::NavSearch,
                    NavFocus::NavTasks | NavFocus::Typing => NavFocus::NavApp,
                };
                self.bar.set_open(self.nav_focus == NavFocus::NavSearch);
                true
            }
            'f' => self.workspace.toggle_fullscreen().is_ok(),
            't' => self.workspace.toggle_split().is_ok(),
            'r' => {
                let next = match self.workspace.rail_mode() {
                    RailMode::Expanded => RailMode::Compact,
                    RailMode::Compact => RailMode::Hidden,
                    RailMode::Hidden => RailMode::Expanded,
                };
                self.workspace.set_rail_mode(next);
                true
            }
            'e' => self.workspace.jump_next_attention().is_some(),
            '1'..='9' => {
                let idx = (ch as u8 - b'1') as usize;
                let target = self.workspace.tasks().nth(idx).map(|t| t.id());
                if let Some(id) = target {
                    let _ = self.workspace.focus_task(id);
                    self.nav_focus = NavFocus::NavApp;
                    self.bar.set_open(false);
                    true
                } else {
                    false
                }
            }
            ' ' => {
                self.bar.set_open(true);
                self.nav_focus = NavFocus::NavSearch;
                true
            }
            _ => false,
        }
    }

    #[inline(never)]
    fn render_into(&self, fb: &mut DesktopFramebuffer) -> (Option<Rect>, u64) {
        let mut resolver = OpenTaskSwitchResolver::<_, 8>::new(&self.intent);
        for task in self.workspace.tasks() {
            resolver.add_task(OpenTaskRef::new(
                task.id().raw(),
                task.title(),
                task.status().needs_attention(),
            ));
        }
        let proposals = resolver.resolve(self.bar.as_str());
        let pill = StatusPillData::new("10:00", "WED 09 DEC", true, 100);
        let scene = DesktopScene::new(
            &self.workspace,
            proposals,
            self.bar.as_str(),
            self.bar.is_open(),
            self.bar.selected(),
            self.nav_focus,
            DesktopTheme::for_mode(self.theme),
            pill,
        );
        let mut surface = SliceFramebuffer::new(&mut fb.pixels, DESKTOP_WIDTH, DESKTOP_HEIGHT)
            .expect("desktop framebuffer dimensions valid");
        let report = DesktopCompositor::new().render(&scene, &mut surface);
        (report.dirty, surface.checksum())
    }
}

/// Scripted boot-time `1× CapsLock` + `WASD` + Split self-test exercising the identical
/// evdev decorator stack against a live [`DesktopSession`].
struct NavSelfTest;

impl NavSelfTest {
    const fn new() -> Self {
        Self
    }

    fn verify(&self, session: &mut DesktopSession) {
        let mut scripted = FkRawEventSource::<8>::new();
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_CAPSLOCK)));
        assert!(scripted.push(RawInputEvent::key_repeat(evdev::KEY_CAPSLOCK)));
        assert!(scripted.push(RawInputEvent::key_release(evdev::KEY_CAPSLOCK)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_D)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_T)));

        let mut source = AuditedInputSource::new(
            CountedInputSource::new(EvdevInputSource::new(
                NoRepeatRawSource::new(scripted),
                PointerBounds::new(DESKTOP_WIDTH, DESKTOP_HEIGHT),
            )),
            RingInputLog::<8>::new(),
        );
        while let Ok(Some(ev)) = source.poll_event() {
            assert!(
                session.apply(ev),
                "expected navigation event to mutate desktop"
            );
        }
        assert_eq!(source.inner().events(), 3);
        assert_eq!(source.inner().capslock_toggles(), 1);
        assert_eq!(session.nav_focus(), NavFocus::NavTasks);
        assert!(matches!(session.layout(), WorkspaceLayout::Split { .. }));
    }
}

/// Active graphical runtime held by [`DesktopLive`] when VirtIO-GPU & VirtIO-Input are present.
struct ActiveDesktop {
    fb: &'static mut DesktopFramebuffer,
    gpu: LiveGpu,
    input: LiveInput,
    session: DesktopSession,
}

impl ActiveDesktop {
    fn poll_and_present(&mut self) {
        let mut changed = false;
        while let Ok(Some(event)) = self.input.poll_event() {
            if self.session.apply(event) {
                changed = true;
            }
        }
        if changed {
            let (dirty, _) = self.session.render_into(self.fb);
            if let Some(rect) = dirty {
                let _ = self.gpu.flush_rect(rect);
            }
        }
    }
}

/// Unactivated QEMU VirtIO-GPU & VirtIO-Input desktop ready to bind under the active `TTBR1_EL1`.
struct QemuDesktop {
    virtio: VirtioBusDevice,
}

impl QemuDesktop {
    const fn new(virtio: VirtioBusDevice) -> Self {
        Self { virtio }
    }

    #[inline(never)]
    fn activate(self, console: &mut dyn Console) -> ActiveDesktop {
        let bus = FdtVirtioBus::new(self.virtio);
        let translator = LinearOffsetTranslator::new(KERNEL_VA_OFFSET);
        let geometry = DisplayGeometry::new(DESKTOP_WIDTH, DESKTOP_HEIGHT);
        let fb = DESKTOP_FB.take();

        let gpu_slot = bus
            .find_slot(VirtioDeviceKind::Gpu)
            .expect("no VirtIO-GPU MMIO v2 device found on FDT VirtIO bus");
        let raw_gpu = VirtioGpuDriver::initialize(
            VirtioMmioTransport::new(bus.slot(gpu_slot)),
            VIRTIO_GPU_MEM.take(),
            CoherentCache::new(),
            translator,
            geometry,
            &fb.pixels,
        )
        .expect("VirtIO-GPU initialization failed");
        let mut gpu = AuditedDisplay::new(
            CountedDisplay::new(ClippedDisplay::new(raw_gpu)),
            RingGpuLog::<8>::new(),
        );

        let input_slot = bus
            .find_slot(VirtioDeviceKind::Input)
            .expect("no VirtIO-Input MMIO v2 device found on FDT VirtIO bus");
        let raw_input = VirtioInputDriver::initialize(
            VirtioMmioTransport::new(bus.slot(input_slot)),
            VIRTIO_INPUT_MEM.take(),
            CoherentCache::new(),
            translator,
        )
        .expect("VirtIO-Input initialization failed");
        let mut input = AuditedInputSource::new(
            CountedInputSource::new(EvdevInputSource::new(
                NoRepeatRawSource::new(raw_input),
                PointerBounds::new(DESKTOP_WIDTH, DESKTOP_HEIGHT),
            )),
            RingInputLog::<8>::new(),
        );
        // Verify live VirtIO-Input queue polls cleanly with no spurious boot events.
        assert_eq!(input.poll_event(), Ok(None));

        // 1. Render initial Calm Light desktop and flush dirty rect to live QEMU VirtIO-GPU.
        let mut session = DesktopSession::seeded();
        let (dirty_1, hash_1) = session.render_into(fb);
        let rect_1 = dirty_1.expect("initial desktop render must produce a dirty rect");
        gpu.flush_rect(rect_1)
            .expect("VirtIO-GPU initial dirty-rect scanout failed");
        assert_eq!(gpu.inner().flushes(), 1);

        // 2. Drive 1x CapsLock + WASD + Split through the identical evdev decorator stack.
        NavSelfTest::new().verify(&mut session);

        // 3. Re-render updated split desktop and flush dirty rect to live QEMU VirtIO-GPU.
        let (dirty_2, hash_2) = session.render_into(fb);
        assert_ne!(
            hash_1, hash_2,
            "CapsLock+WASD navigation must update pixels"
        );
        let rect_2 = dirty_2.expect("updated desktop render must produce a dirty rect");
        gpu.flush_rect(rect_2)
            .expect("VirtIO-GPU second dirty-rect scanout failed");
        assert_eq!(gpu.inner().flushes(), 2);
        assert_eq!(gpu.sink().total(), 2);

        Scribe::new(TaggedConsole::new(console, "[GFX  ] ")).inscribe_line(format_args!(
            "Self-test ok: VirtIO-GPU ({}x{}, dirty-rect scanout, {} flushes) & VirtIO-Input (1x CapsLock+WASD) verified",
            DESKTOP_WIDTH,
            DESKTOP_HEIGHT,
            gpu.inner().flushes(),
        ));

        ActiveDesktop {
            fb,
            gpu,
            input,
            session,
        }
    }
}

/// Post-MMU [`Kernel`] decorator bringing up live QEMU `virtio-gpu-device` (dirty-rect scanout)
/// and `virtio-keyboard-device` (`1× CapsLock` + `WASD` semantic input) under the final 4-level
/// `W^X` `TTBR1_EL1` page tables with unmodified `badger-compositor`, `badger-workspace`, and
/// `badger-intent`.
pub struct VerifiedDesktop<K> {
    virtio: VirtioBusDevice,
    origin: K,
}

impl<K> VerifiedDesktop<K> {
    /// Code-free primary constructor wrapping `origin` with the FDT-discovered `virtio` bus.
    #[must_use]
    pub const fn new(virtio: VirtioBusDevice, origin: K) -> Self {
        Self { virtio, origin }
    }
}

impl<K: Kernel> Kernel for VerifiedDesktop<K> {
    type Live = DesktopLive<K::Live>;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        let Self { virtio, origin } = self;
        let live = origin.boot(console);
        let desktop = QemuDesktop::new(virtio).activate(console);
        DesktopLive::new(desktop, live)
    }
}

/// [`LiveKernel`] decorator polling live QEMU `virtio-keyboard-device` input events and
/// presenting dirty-rect updates onto `virtio-gpu-device` alongside `origin`.
pub struct DesktopLive<L> {
    desktop: ActiveDesktop,
    origin: L,
}

impl<L> DesktopLive<L> {
    const fn new(desktop: ActiveDesktop, origin: L) -> Self {
        Self { desktop, origin }
    }
}

impl<L: LiveKernel> LiveKernel for DesktopLive<L> {
    fn step(&mut self) {
        self.desktop.poll_and_present();
        self.origin.step();
    }
}
