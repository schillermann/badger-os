//! Shared bare-metal x86_64 display, unified PS/2 + USB xHCI-HID input, software cursor, and
//! ACPI power primitives (`profile-desktop`) reused by both [`crate::desktop`] and [`crate::updater`].

use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use badger_compositor::{
    Color, Framebuffer, InputEvent, Rect, ViewportFramebuffer, VirtualKeyTap, VirtualKeyboard,
    VirtualKeyboardLayout, VisualPreferences,
};
use badger_desktop::{KeyboardLayout, ScreenSize};
use badger_ps2::{
    I8042Controller, Ps2Event, Ps2InputDevice, Ps2Layout, Ps2PacketByte, PS2_DATA_PORT,
    PS2_STATUS_CMD_PORT,
};
use badger_x86_64::{
    AcpiBoardTopology, BgrSwizzledFramebuffer, BoundedPortBus, DoubleBufferedFramebuffer,
    GopFramebuffer, GopPixelFormat, UefiBoot, UefiFramebuffer,
};

use crate::i2c_hid_hw::X86I2cTouchDiscovery;
use crate::power::IrqIdleSleep;
use crate::xhci_hw::UsbXhciProbe;
use crate::{trap, HardwarePortBus};

/// One-shot `.bss` storage cell guaranteeing exclusive mutable ownership on bare metal (`G2`).
pub(crate) struct OnceSlot<T> {
    taken: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: Single-core bare-metal boot loop; `OnceSlot` hands out `&'static mut T` at most once
// (enforced via atomic `swap`), and ISR handlers never touch desktop/installer storage slots.
unsafe impl<T> Sync for OnceSlot<T> {}

impl<T> OnceSlot<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self {
            taken: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    #[allow(clippy::mut_from_ref)]
    pub(crate) fn take(&'static self) -> &'static mut T {
        assert!(
            !self.taken.swap(true, Ordering::AcqRel),
            "OnceSlot already taken"
        );
        // SAFETY: Atomic `swap` ensures at most one mutable reference is ever created.
        unsafe { &mut *self.value.get() }
    }
}

/// Maximum resolution backed by `.bss` double-buffered shadow planes (`1920×1080` ≈ 7.9 MiB/plane).
const MAX_SHADOW_WIDTH: u32 = 1920;
const MAX_SHADOW_HEIGHT: u32 = 1080;
const MAX_SHADOW_PIXELS: usize = (MAX_SHADOW_WIDTH as usize) * (MAX_SHADOW_HEIGHT as usize);

/// Page-aligned `.bss` double-buffer pair backing flicker-free offscreen rendering & span-diff
/// presentation (`1920×1080` ≈ 7.9 MiB/plane).
#[repr(C, align(4096))]
struct ShadowBuffers {
    back: [u32; MAX_SHADOW_PIXELS],
    presented: [u32; MAX_SHADOW_PIXELS],
}

impl ShadowBuffers {
    const fn new() -> Self {
        Self {
            back: [0; MAX_SHADOW_PIXELS],
            presented: [0; MAX_SHADOW_PIXELS],
        }
    }

    fn planes_mut(&mut self) -> (&mut [u32], &mut [u32]) {
        (&mut self.back, &mut self.presented)
    }
}

/// Exclusive `.bss` shadow-buffer slot used by whichever interactive bare-metal mode boots
/// (Desktop session OR Graphical System Installer — mutually exclusive diverging entry points).
static X86_SHADOW_BUFFERS: OnceSlot<ShadowBuffers> = OnceSlot::new(ShadowBuffers::new());

/// Narrow 3-method polymorphic presentation contract decoupling rendering from double-buffered vs.
/// direct scanout implementations (`R14`, `R15`, zero enum type-switching).
pub(crate) trait PresentableSurface {
    fn canvas(&mut self) -> &mut dyn Framebuffer;
    fn present_all(&mut self);
    fn present_region(&mut self, region: Rect);
}

impl<F: Framebuffer> PresentableSurface for DoubleBufferedFramebuffer<'_, F> {
    fn canvas(&mut self) -> &mut dyn Framebuffer {
        self
    }

    fn present_all(&mut self) {
        let _ = self.present();
    }

    fn present_region(&mut self, region: Rect) {
        let _ = self.present_region(region);
    }
}

/// Direct hardware scanout fallback implementing [`PresentableSurface`] when display dimensions
/// exceed the `.bss` double-buffer capacity (`> 1920×1080`).
struct DirectSurface<'a> {
    front: &'a mut dyn Framebuffer,
}

impl<'a> DirectSurface<'a> {
    const fn new(front: &'a mut dyn Framebuffer) -> Self {
        Self { front }
    }
}

impl PresentableSurface for DirectSurface<'_> {
    fn canvas(&mut self) -> &mut dyn Framebuffer {
        self.front
    }

    fn present_all(&mut self) {}

    fn present_region(&mut self, _region: Rect) {}
}

/// RAII critical-section guard masking CPU interrupts on entry and restoring the prior
/// `RFLAGS.IF` bit on [`Drop`], preventing fallback i8042 port polls from racing IRQ 1 / IRQ 12.
struct IrqGuard {
    restore_if: bool,
}

impl IrqGuard {
    const RFLAGS_IF: u64 = 1 << 9;

    #[inline]
    fn enter() -> Self {
        let rflags: u64;
        // SAFETY: Ring-0 read of RFLAGS and masking of maskable IRQs preserves stack/memory safety.
        unsafe {
            asm!("pushfq", "pop {}", "cli", out(reg) rflags, options(preserves_flags));
        }
        Self {
            restore_if: (rflags & Self::RFLAGS_IF) != 0,
        }
    }
}

impl Drop for IrqGuard {
    #[inline]
    fn drop(&mut self) {
        if self.restore_if {
            // SAFETY: Re-enables IRQs strictly when they were already enabled prior to `enter()`.
            unsafe {
                asm!("sti", options(nomem, nostack));
            }
        }
    }
}

/// Typed per-iteration update state replacing loose `(frame_dirty, cursor_moved)` booleans.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameDemand {
    Idle,
    CursorOnly,
    FullFrame,
}

impl FrameDemand {
    pub(crate) const fn merge(self, next: Self) -> Self {
        match (self, next) {
            (Self::FullFrame, _) | (_, Self::FullFrame) => Self::FullFrame,
            (Self::CursorOnly, _) | (_, Self::CursorOnly) => Self::CursorOnly,
            (Self::Idle, Self::Idle) => Self::Idle,
        }
    }
}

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
pub(crate) struct CursorOverlay {
    x: u32,
    y: u32,
    saved: [u32; CURSOR_SIZE * CURSOR_SIZE],
    drawn: bool,
}

impl CursorOverlay {
    pub(crate) const fn new(x: u32, y: u32) -> Self {
        Self {
            x,
            y,
            saved: [0; CURSOR_SIZE * CURSOR_SIZE],
            drawn: false,
        }
    }

    const fn has_moved_to(&self, x: u32, y: u32) -> bool {
        self.x != x || self.y != y
    }

    const fn drawn_rect(&self) -> Option<Rect> {
        if self.drawn {
            Some(Rect::new(
                self.x,
                self.y,
                CURSOR_SIZE as u32,
                CURSOR_SIZE as u32,
            ))
        } else {
            None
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

    fn present_over(&mut self, surface: &mut dyn PresentableSurface, x: u32, y: u32) {
        self.paint_at(surface.canvas(), x, y);
        surface.present_all();
    }

    fn move_and_present(&mut self, surface: &mut dyn PresentableSurface, x: u32, y: u32) -> bool {
        if !self.has_moved_to(x, y) {
            return false;
        }
        let prev_rect = self.drawn_rect();
        self.paint_at(surface.canvas(), x, y);
        if let Some(prev) = prev_rect {
            surface.present_region(prev);
        }
        if let Some(next) = self.drawn_rect() {
            surface.present_region(next);
        }
        true
    }
}

/// Hardware-agnostic semantic console input event produced by PS/2 or USB xHCI-HID devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConsoleInputEvent {
    /// Semantic keyboard stroke or primary pointer click.
    Input(InputEvent),
    /// Pointer cursor moved to `(x, y)` without emitting a click.
    PointerMoved { x: u32, y: u32 },
}

/// Narrow 3-method dyn-compatible pointer & event input contract decoupling [`HardwareConsole`]
/// from concrete PS/2, USB xHCI-HID, and I²C-HID touchscreen stacks (`R14`, `R15`).
pub(crate) trait ConsoleInput {
    fn next_event(&mut self) -> Option<ConsoleInputEvent>;
    fn cursor(&self) -> (u32, u32);
    fn set_cursor(&mut self, x: u32, y: u32);
}

/// Extension contract for keyboard-capable [`ConsoleInput`] sources that synchronize scancode
/// tables with the active [`KeyboardLayout`] (keeps touch-only sources free of dead layout methods).
pub(crate) trait KeyboardConsoleInput: ConsoleInput {
    fn sync_layout(&mut self, layout: KeyboardLayout);
}

/// IRQ-buffered PS/2 input source draining ISR ring bytes before falling back to critical-section
/// controller polling, and synchronizing hardware scancode layout with [`KeyboardLayout`].
pub(crate) struct IrqPs2Input<D, C> {
    device: Ps2InputDevice<D, C>,
}

impl<D, C> IrqPs2Input<D, C> {
    pub(crate) const fn new(device: Ps2InputDevice<D, C>) -> Self {
        Self { device }
    }
}

impl<D: badger_x86_64::PortBus, C: badger_x86_64::PortBus> ConsoleInput for IrqPs2Input<D, C> {
    fn next_event(&mut self) -> Option<ConsoleInputEvent> {
        while let Some((is_aux, byte)) = trap::pop_ps2_irq_byte() {
            let packet = if is_aux {
                Ps2PacketByte::AuxMouse(byte)
            } else {
                Ps2PacketByte::Keyboard(byte)
            };
            if let Some(ev) = self.device.feed_packet(packet) {
                return Some(match ev {
                    Ps2Event::Input(input) => ConsoleInputEvent::Input(input),
                    Ps2Event::PointerMoved { x, y } => ConsoleInputEvent::PointerMoved { x, y },
                });
            }
        }
        let _irq_guard = IrqGuard::enter();
        self.device.poll_next().ok().flatten().map(|ev| match ev {
            Ps2Event::Input(input) => ConsoleInputEvent::Input(input),
            Ps2Event::PointerMoved { x, y } => ConsoleInputEvent::PointerMoved { x, y },
        })
    }

    fn cursor(&self) -> (u32, u32) {
        self.device.cursor()
    }

    fn set_cursor(&mut self, x: u32, y: u32) {
        self.device.set_cursor(x, y);
    }
}

impl<D: badger_x86_64::PortBus, C: badger_x86_64::PortBus> KeyboardConsoleInput
    for IrqPs2Input<D, C>
{
    fn sync_layout(&mut self, layout: KeyboardLayout) {
        let desired = match layout {
            KeyboardLayout::UsQwerty => Ps2Layout::EnUs,
            KeyboardLayout::DeQwertz => Ps2Layout::DeQwertz,
        };
        if self.device.layout() != desired {
            self.device.set_layout(desired);
        }
    }
}

/// Polymorphic composite input multiplexing optional keyboard-capable (`PS/2`, `USB xHCI-HID`)
/// and pointer-only (`I²C-HID touchscreen`) sources while synchronizing cursor coordinates across
/// all active sources (`R14`, `R15`).
struct CombinedConsoleInput<'a> {
    keyboards: [Option<&'a mut dyn KeyboardConsoleInput>; 2],
    touch: Option<&'a mut dyn ConsoleInput>,
    fallback_cursor: (u32, u32),
}

impl<'a> CombinedConsoleInput<'a> {
    /// Code-free primary constructor.
    const fn new(
        keyboards: [Option<&'a mut dyn KeyboardConsoleInput>; 2],
        touch: Option<&'a mut dyn ConsoleInput>,
        fallback_cursor: (u32, u32),
    ) -> Self {
        Self {
            keyboards,
            touch,
            fallback_cursor,
        }
    }

    fn sync_peers(&mut self, skip_kbd_idx: Option<usize>, skip_touch: bool, pos: (u32, u32)) {
        self.fallback_cursor = pos;
        for (idx, kbd) in self.keyboards.iter_mut().enumerate() {
            if skip_kbd_idx != Some(idx) {
                if let Some(peer) = kbd.as_deref_mut() {
                    peer.set_cursor(pos.0, pos.1);
                }
            }
        }
        if !skip_touch {
            if let Some(touch) = self.touch.as_deref_mut() {
                touch.set_cursor(pos.0, pos.1);
            }
        }
    }
}

impl ConsoleInput for CombinedConsoleInput<'_> {
    fn next_event(&mut self) -> Option<ConsoleInputEvent> {
        for idx in 0..self.keyboards.len() {
            let event = match self.keyboards[idx].as_deref_mut() {
                Some(src) => src.next_event().map(|ev| (ev, src.cursor())),
                None => None,
            };
            if let Some((ev, pos)) = event {
                self.sync_peers(Some(idx), false, pos);
                return Some(ev);
            }
        }
        let touch_event = match self.touch.as_deref_mut() {
            Some(src) => src.next_event().map(|ev| (ev, src.cursor())),
            None => None,
        };
        if let Some((ev, pos)) = touch_event {
            self.sync_peers(None, true, pos);
            return Some(ev);
        }
        None
    }

    fn cursor(&self) -> (u32, u32) {
        for source in &self.keyboards {
            if let Some(src) = source.as_deref() {
                return src.cursor();
            }
        }
        if let Some(touch) = self.touch.as_deref() {
            return touch.cursor();
        }
        self.fallback_cursor
    }

    fn set_cursor(&mut self, x: u32, y: u32) {
        self.sync_peers(None, false, (x, y));
    }
}

impl KeyboardConsoleInput for CombinedConsoleInput<'_> {
    fn sync_layout(&mut self, layout: KeyboardLayout) {
        for source in &mut self.keyboards {
            if let Some(src) = source.as_deref_mut() {
                src.sync_layout(layout);
            }
        }
    }
}

/// Permanently docked bottom on-screen keyboard state enabled strictly when a bare-metal
/// touchscreen is attached (3 cohesive fields, zero generics, `R14`, `R15`).
struct DockedKeyboard {
    keyboard: VirtualKeyboard,
    visual: VisualPreferences,
    dirty: bool,
}

impl DockedKeyboard {
    const fn new() -> Self {
        Self {
            keyboard: VirtualKeyboard::new(VirtualKeyboardLayout::UsQwerty),
            visual: VisualPreferences::standard(),
            dirty: false,
        }
    }

    fn sync_layout(&mut self, layout: KeyboardLayout) {
        let desired = match layout {
            KeyboardLayout::UsQwerty => VirtualKeyboardLayout::UsQwerty,
            KeyboardLayout::DeQwertz => VirtualKeyboardLayout::DeQwertz,
        };
        if self.keyboard.set_layout(desired) {
            self.dirty = true;
        }
    }

    fn sync_visual(&mut self, visual: VisualPreferences) {
        if self.visual != visual {
            self.visual = visual;
            self.dirty = true;
        }
    }

    fn take_dirty(&mut self) -> bool {
        core::mem::replace(&mut self.dirty, false)
    }

    fn tap(&mut self, panel: Rect, x: u32, y: u32) -> VirtualKeyTap {
        let tap = self.keyboard.tap(panel, x, y);
        if matches!(
            tap,
            VirtualKeyTap::ModifierToggled
                | VirtualKeyTap::Key {
                    modifiers_changed: true,
                    ..
                }
        ) {
            self.dirty = true;
        }
        tap
    }

    fn draw_into(&self, mut fb: &mut dyn Framebuffer, panel: Rect) {
        self.keyboard
            .draw_into(&mut fb, panel, self.visual.resolved_theme());
    }
}

/// Cohesive 4-field hardware console bundling framebuffer scanout, polymorphic input (`PS/2` +
/// `USB xHCI-HID` + `I²C-HID touchscreen`), the saved-patch software cursor sprite, and an
/// optional docked touch [`VirtualKeyboard`] (`R14`, `R15` — zero generics).
pub(crate) struct HardwareConsole<'s> {
    surface: &'s mut dyn PresentableSurface,
    input: &'s mut dyn KeyboardConsoleInput,
    cursor: CursorOverlay,
    keyboard: Option<DockedKeyboard>,
}

impl<'s> HardwareConsole<'s> {
    fn new(
        surface: &'s mut dyn PresentableSurface,
        input: &'s mut dyn KeyboardConsoleInput,
        cursor: CursorOverlay,
        keyboard: Option<DockedKeyboard>,
    ) -> Self {
        Self {
            surface,
            input,
            cursor,
            keyboard,
        }
    }

    pub(crate) fn screen(&mut self) -> ScreenSize {
        let fb = self.surface.canvas();
        let w = fb.width();
        let h = fb.height();
        let view_h = if self.keyboard.is_some() {
            VirtualKeyboard::viewport_height(h)
        } else {
            h
        };
        ScreenSize::new(w, view_h)
    }

    pub(crate) fn cursor_moved(&self) -> bool {
        let (cx, cy) = self.input.cursor();
        self.cursor.has_moved_to(cx, cy)
    }

    pub(crate) fn sync_layout(&mut self, layout: KeyboardLayout) {
        self.input.sync_layout(layout);
        if let Some(kbd) = &mut self.keyboard {
            kbd.sync_layout(layout);
        }
    }

    pub(crate) fn sync_visual(&mut self, visual: VisualPreferences) {
        if let Some(kbd) = &mut self.keyboard {
            kbd.sync_visual(visual);
        }
    }

    pub(crate) fn next_event(&mut self) -> Option<ConsoleInputEvent> {
        loop {
            let ev = self.input.next_event()?;
            let Some(kbd) = self.keyboard.as_mut() else {
                return Some(ev);
            };
            let ConsoleInputEvent::Input(InputEvent::PointerClick { x, y }) = ev else {
                return Some(ev);
            };
            let fb = self.surface.canvas();
            let panel = VirtualKeyboard::panel_rect(fb.width(), fb.height());
            if !panel.contains(x, y) {
                return Some(ev);
            }
            if let VirtualKeyTap::Key { stroke, .. } = kbd.tap(panel, x, y) {
                return Some(ConsoleInputEvent::Input(InputEvent::Key(stroke)));
            }
        }
    }

    pub(crate) fn present_full<F: FnOnce(&mut dyn Framebuffer)>(&mut self, paint: F) {
        let (nx, ny) = self.input.cursor();
        if let Some(kbd) = &mut self.keyboard {
            let _ = kbd.take_dirty();
        }
        {
            let fb = self.surface.canvas();
            self.cursor.restore(fb);
            if let Some(kbd) = &self.keyboard {
                let full_w = fb.width();
                let full_h = fb.height();
                let view_h = VirtualKeyboard::viewport_height(full_h);
                let panel = VirtualKeyboard::panel_rect(full_w, full_h);
                {
                    let mut viewport =
                        ViewportFramebuffer::new(&mut *fb, Rect::new(0, 0, full_w, view_h));
                    paint(&mut viewport);
                }
                kbd.draw_into(fb, panel);
            } else {
                paint(fb);
            }
        }
        self.cursor.present_over(self.surface, nx, ny);
    }

    pub(crate) fn apply_demand<F: FnOnce(&mut dyn Framebuffer)>(
        &mut self,
        demand: FrameDemand,
        paint: F,
    ) {
        let effective = if self
            .keyboard
            .as_mut()
            .is_some_and(DockedKeyboard::take_dirty)
        {
            demand.merge(FrameDemand::FullFrame)
        } else {
            demand
        };
        let (nx, ny) = self.input.cursor();
        match effective {
            FrameDemand::FullFrame => self.present_full(paint),
            FrameDemand::CursorOnly => {
                if !self.cursor.move_and_present(self.surface, nx, ny) {
                    IrqIdleSleep::new().pause();
                }
            }
            FrameDemand::Idle => IrqIdleSleep::new().pause(),
        }
    }
}

/// Encapsulated GOP/Limine display & PS/2 + USB xHCI-HID hardware host binding double-buffered
/// (or direct-fallback) scanout, BGR swizzling, unified input, and software cursor (`R15`).
pub(crate) struct HardwareConsoleHost<'a> {
    fb_info: UefiFramebuffer,
    pixels: &'a mut [u32],
    boot_info: &'a UefiBoot,
    phys_offset: u64,
    topology: &'a AcpiBoardTopology,
}

impl<'a> HardwareConsoleHost<'a> {
    /// Code-free primary constructor.
    pub(crate) fn new(
        fb_info: UefiFramebuffer,
        pixels: &'a mut [u32],
        boot_info: &'a UefiBoot,
        phys_offset: u64,
        topology: &'a AcpiBoardTopology,
    ) -> Self {
        Self {
            fb_info,
            pixels,
            boot_info,
            phys_offset,
            topology,
        }
    }

    /// Initializes the live [`HardwareConsole`] (PS/2 + optional USB xHCI-HID) and runs `session`.
    pub(crate) fn launch<R>(self, session: impl FnOnce(HardwareConsole<'_>) -> R) -> Option<R> {
        let mut base = GopFramebuffer::new(self.fb_info, self.pixels).ok()?;
        let mut swizzled = BgrSwizzledFramebuffer::new(&mut base as &mut dyn Framebuffer);
        let front: &mut dyn Framebuffer = match self.fb_info.format() {
            GopPixelFormat::Bgrx8888 => swizzled.inner_mut(),
            GopPixelFormat::Rgbx8888 => &mut swizzled,
        };

        let shadows = X86_SHADOW_BUFFERS.take();
        let (back, presented) = shadows.planes_mut();
        let required = (front.width() as usize).saturating_mul(front.height() as usize);
        let (mut buffered_slot, mut direct_slot) = if front.width() > 0
            && front.height() > 0
            && required <= back.len()
            && required <= presented.len()
        {
            (
                Some(
                    DoubleBufferedFramebuffer::new(front, back, presented)
                        .expect("validated double-buffer dimensions"),
                ),
                None,
            )
        } else {
            (None, Some(DirectSurface::new(front)))
        };
        let surface: &mut dyn PresentableSurface = match buffered_slot.as_mut() {
            Some(buffered) => buffered,
            None => direct_slot.as_mut().expect("fallback direct surface"),
        };

        let controller = I8042Controller::new(
            BoundedPortBus::new(HardwarePortBus, PS2_DATA_PORT, 1),
            BoundedPortBus::new(HardwarePortBus, PS2_STATUS_CMD_PORT, 1),
        );
        let mut ps2_dev = Ps2InputDevice::new(
            controller,
            Ps2Layout::EnUs,
            self.fb_info.width(),
            self.fb_info.height(),
        );
        let mut ps2_input = ps2_dev
            .initialize()
            .ok()
            .map(|()| IrqPs2Input::new(ps2_dev));

        let mut usb_input = UsbXhciProbe::new(self.boot_info, self.phys_offset, self.topology)
            .probe(self.fb_info.width(), self.fb_info.height());

        let mut i2c_touch = X86I2cTouchDiscovery::new(self.phys_offset, self.topology)
            .attach(self.fb_info.width(), self.fb_info.height());

        let docked_keyboard = i2c_touch.as_ref().map(|_| DockedKeyboard::new());

        let center = (self.fb_info.width() / 2, self.fb_info.height() / 2);
        let mut combined = CombinedConsoleInput::new(
            [
                ps2_input
                    .as_mut()
                    .map(|input| input as &mut dyn KeyboardConsoleInput),
                usb_input
                    .as_mut()
                    .map(|input| input as &mut dyn KeyboardConsoleInput),
            ],
            i2c_touch
                .as_mut()
                .map(|input| input as &mut dyn ConsoleInput),
            center,
        );
        let (cx, cy) = combined.cursor();
        let console = HardwareConsole::new(
            surface,
            &mut combined,
            CursorOverlay::new(cx, cy),
            docked_keyboard,
        );
        Some(session(console))
    }
}
