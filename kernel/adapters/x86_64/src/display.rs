//! Shared bare-metal x86_64 display, unified PS/2 + USB xHCI-HID input, software cursor, and
//! ACPI power primitives (`profile-desktop`) reused by both [`crate::desktop`] and [`crate::updater`].

use core::arch::asm;
use core::sync::atomic::{compiler_fence, Ordering};

use badger_compositor::{
    Color, DisplayScale, Framebuffer, InputEvent, KeyStroke, KeyboardDock, KeyboardToggleButton,
    KeyboardVisibility, Rect, TouchId, TouchSwipe, ViewportFramebuffer, VirtualKeyInput,
    VirtualKeyboard, VirtualKeyboardLayout, VisualPreferences,
};
use badger_desktop::{KeyboardLayout, ScreenSize};
use badger_ps2::{
    I8042Controller, Ps2Event, Ps2Fault, Ps2InputDevice, Ps2Layout, Ps2PacketByte, PS2_DATA_PORT,
    PS2_STATUS_CMD_PORT,
};
use badger_x86_64::{
    AcpiBoardTopology, BgrSwizzledFramebuffer, BoundedPortBus, DoubleBufferedFramebuffer,
    GopFramebuffer, GopPixelFormat, UefiBoot, UefiFramebuffer,
};

use crate::dma_pool::claim_shadow_planes;
use crate::i2c_hid_hw::X86I2cTouchDiscovery;
use crate::power::IrqIdleSleep;
use crate::xhci_hw::UsbXhciProbe;
use crate::{trap, HardwarePortBus};

/// Narrow 4-method polymorphic presentation contract decoupling rendering from double-buffered vs.
/// direct scanout implementations (`R14`, `R15`, zero enum type-switching).
pub(crate) trait PresentableSurface {
    fn dimensions(&self) -> (u32, u32);
    fn canvas(&mut self) -> &mut dyn Framebuffer;
    fn present_all(&mut self);
    fn present_region(&mut self, region: Rect);
}

impl<F: Framebuffer> PresentableSurface for DoubleBufferedFramebuffer<'_, F> {
    fn dimensions(&self) -> (u32, u32) {
        (self.width(), self.height())
    }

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

/// Direct hardware scanout fallback implementing [`PresentableSurface`] strictly when the boot
/// memory map lacks sufficient contiguous `ConventionalRam` for two offscreen shadow planes.
struct DirectSurface<'a> {
    front: &'a mut dyn Framebuffer,
}

impl<'a> DirectSurface<'a> {
    const fn new(front: &'a mut dyn Framebuffer) -> Self {
        Self { front }
    }
}

impl PresentableSurface for DirectSurface<'_> {
    fn dimensions(&self) -> (u32, u32) {
        (self.front.width(), self.front.height())
    }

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
        // SAFETY: Ring-0 read of RFLAGS and masking of maskable IRQs preserves stack/memory safety;
        // omitting `preserves_flags` reflects the intentional mutation of `RFLAGS.IF`.
        unsafe {
            asm!("pushfq", "pop {}", "cli", out(reg) rflags);
        }
        compiler_fence(Ordering::SeqCst);
        Self {
            restore_if: (rflags & Self::RFLAGS_IF) != 0,
        }
    }
}

impl Drop for IrqGuard {
    #[inline]
    fn drop(&mut self) {
        if self.restore_if {
            compiler_fence(Ordering::SeqCst);
            // SAFETY: Re-enables IRQs strictly when they were already enabled prior to `enter()`;
            // omitting `nomem` prevents LLVM from sinking critical-section accesses past `sti`.
            unsafe {
                asm!("sti", options(nostack));
            }
        }
    }
}

/// Caller-facing per-iteration viewport update demand (`R14`).
///
/// Cursor refreshes and docked-keyboard partial repaints are tracked internally by
/// [`HardwareConsole`] so desktop/installer runners never duplicate pointer-move or
/// keycap-highlight plumbing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameDemand {
    Idle,
    MediaOnly,
    ViewportOnly,
    FullFrame,
}

impl FrameDemand {
    pub(crate) const fn merge(self, next: Self) -> Self {
        match (self, next) {
            (Self::FullFrame, _) | (_, Self::FullFrame) => Self::FullFrame,
            (Self::ViewportOnly, _) | (_, Self::ViewportOnly) => Self::ViewportOnly,
            (Self::MediaOnly, _) | (_, Self::MediaOnly) => Self::MediaOnly,
            (Self::Idle, Self::Idle) => Self::Idle,
        }
    }
}

/// Internal flush plan emitted by a single cursor-bracketed [`HardwareConsole::present_pass`].
#[derive(Clone, Copy)]
enum PresentPlan {
    All,
    Regions([Option<Rect>; 2]),
}

/// Typed visibility policy of the software cursor sprite (hidden on touchscreen input, restored
/// on mouse/touchpad pointer movement or clicks — zero naked `bool` flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CursorVisibility {
    Visible,
    Hidden,
}

/// Dimensions of the crisp arrow pointer sprite (`12×12` logical pixels).
const CURSOR_SIZE: usize = 12;
/// Maximum integer HiDPI scale supported by [`CursorOverlay`] (`3×` = `36×36` physical pixels).
const MAX_CURSOR_SCALE: usize = 3;
/// Maximum physical edge length of the scaled cursor sprite.
const MAX_CURSOR_DIM: usize = CURSOR_SIZE * MAX_CURSOR_SCALE;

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

/// Saved-patch software cursor sprite avoiding full-screen redraws on pure touchpad movement,
/// scaling crisply on HiDPI panels, and automatically hiding on touchscreen input (3 cohesive
/// fields, zero naked `bool`).
pub(crate) struct CursorOverlay {
    scale: u32,
    drawn_at: Option<(u32, u32)>,
    saved: [u32; MAX_CURSOR_DIM * MAX_CURSOR_DIM],
}

impl CursorOverlay {
    const fn from_scale(scale: u32) -> Self {
        Self {
            scale,
            drawn_at: None,
            saved: [0; MAX_CURSOR_DIM * MAX_CURSOR_DIM],
        }
    }

    pub(crate) const fn new(display_scale: DisplayScale) -> Self {
        let f = display_scale.factor();
        let clamped = if f < 1 {
            1
        } else if f > MAX_CURSOR_SCALE as u32 {
            MAX_CURSOR_SCALE as u32
        } else {
            f
        };
        Self::from_scale(clamped)
    }

    const fn dim(&self) -> usize {
        CURSOR_SIZE * (self.scale as usize)
    }

    const fn needs_update(&self, visibility: CursorVisibility, x: u32, y: u32) -> bool {
        match visibility {
            CursorVisibility::Visible => match self.drawn_at {
                Some((dx, dy)) => dx != x || dy != y,
                None => true,
            },
            CursorVisibility::Hidden => self.drawn_at.is_some(),
        }
    }

    const fn patch_rect(&self, x: u32, y: u32) -> Rect {
        let d = self.dim() as u32;
        Rect::new(x, y, d, d)
    }

    fn restore(&mut self, fb: &mut dyn Framebuffer) -> Option<Rect> {
        let (x, y) = self.drawn_at.take()?;
        let dim = self.dim();
        for dy in 0..dim {
            for dx in 0..dim {
                let px = x.saturating_add(dx as u32);
                let py = y.saturating_add(dy as u32);
                if px < fb.width() && py < fb.height() {
                    fb.put_pixel(
                        px,
                        py,
                        Color::from_argb_u32(self.saved[dy * MAX_CURSOR_DIM + dx]),
                    );
                }
            }
        }
        Some(self.patch_rect(x, y))
    }

    fn paint_at(&mut self, fb: &mut dyn Framebuffer, x: u32, y: u32) -> Rect {
        let _ = self.restore(fb);
        let outline = Color::rgb(0x10, 0x14, 0x1A);
        let fill = Color::rgb(0xFF, 0xFF, 0xFF);
        let scale = self.scale as usize;
        let dim = self.dim();
        for dy in 0..dim {
            let src_y = dy / scale;
            for dx in 0..dim {
                let src_x = dx / scale;
                let px = x.saturating_add(dx as u32);
                let py = y.saturating_add(dy as u32);
                let idx = dy * MAX_CURSOR_DIM + dx;
                if px < fb.width() && py < fb.height() {
                    self.saved[idx] = fb.get_pixel(px, py).raw();
                    match CURSOR_BITMAP[src_y][src_x] {
                        1 => fb.put_pixel(px, py, outline),
                        2 => fb.put_pixel(px, py, fill),
                        _ => {}
                    }
                } else {
                    self.saved[idx] = 0;
                }
            }
        }
        self.drawn_at = Some((x, y));
        self.patch_rect(x, y)
    }

    fn paint_if_visible(
        &mut self,
        fb: &mut dyn Framebuffer,
        visibility: CursorVisibility,
        x: u32,
        y: u32,
    ) -> Option<Rect> {
        match visibility {
            CursorVisibility::Visible => Some(self.paint_at(fb, x, y)),
            CursorVisibility::Hidden => None,
        }
    }

    fn sync_and_present(
        &mut self,
        surface: &mut dyn PresentableSurface,
        visibility: CursorVisibility,
        x: u32,
        y: u32,
    ) -> bool {
        if !self.needs_update(visibility, x, y) {
            return false;
        }
        let (prev_rect, next_rect) = {
            let fb = surface.canvas();
            let prev = self.restore(fb);
            let next = self.paint_if_visible(fb, visibility, x, y);
            (prev, next)
        };
        if let Some(prev) = prev_rect {
            surface.present_region(prev);
        }
        if let Some(next) = next_rect {
            surface.present_region(next);
        }
        true
    }
}

/// Hardware-agnostic semantic console input event produced by PS/2, USB xHCI-HID, or I²C-HID devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConsoleInputEvent {
    /// Semantic keyboard stroke or primary mouse/touchpad pointer click.
    Input(InputEvent),
    /// Mouse/touchpad cursor moved to `(x, y)` without emitting a click.
    PointerMoved { x: u32, y: u32 },
    /// Touchscreen contact `id` touched down at `(x, y)` (immediate press — no `Tip Up` delay).
    TouchDown { id: TouchId, x: u32, y: u32 },
    /// Held touchscreen contact `id` moved to `(x, y)`.
    TouchMoved { id: TouchId, x: u32, y: u32 },
    /// Touchscreen contact `id` lifted from the display.
    TouchUp { id: TouchId },
}

/// Narrow 4-method dyn-compatible pointer & event input contract decoupling [`HardwareConsole`]
/// from concrete PS/2, USB xHCI-HID, and I²C-HID touchscreen stacks (`R14`, `R15`).
pub(crate) trait ConsoleInput {
    fn next_event(&mut self) -> Option<ConsoleInputEvent>;
    fn cursor(&self) -> (u32, u32);
    fn set_cursor(&mut self, x: u32, y: u32);
    fn cursor_visibility(&self) -> CursorVisibility {
        CursorVisibility::Visible
    }
    fn connected_gamepads(&self) -> u8 {
        0
    }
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

/// Typed origin of a pointer coordinate update used to synchronize sibling input sources
/// without naked `(Option<usize>, bool)` flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorOrigin {
    Keyboard(usize),
    Touch,
    External,
}

/// Polymorphic composite input multiplexing optional keyboard-capable (`PS/2`, `USB xHCI-HID`)
/// and pointer-only (`I²C-HID touchscreen`) sources while synchronizing cursor coordinates and
/// touch-aware [`CursorVisibility`] across all active sources (`R14`, `R15`).
struct CombinedConsoleInput<'a> {
    keyboards: [Option<&'a mut dyn KeyboardConsoleInput>; 2],
    touch: Option<&'a mut dyn ConsoleInput>,
    fallback_cursor: (u32, u32),
    cursor_visibility: CursorVisibility,
}

impl<'a> CombinedConsoleInput<'a> {
    /// Code-free primary constructor.
    const fn with_visibility(
        keyboards: [Option<&'a mut dyn KeyboardConsoleInput>; 2],
        touch: Option<&'a mut dyn ConsoleInput>,
        fallback_cursor: (u32, u32),
        cursor_visibility: CursorVisibility,
    ) -> Self {
        Self {
            keyboards,
            touch,
            fallback_cursor,
            cursor_visibility,
        }
    }

    /// Secondary constructor hiding the software cursor initially when a touchscreen is attached.
    const fn new(
        keyboards: [Option<&'a mut dyn KeyboardConsoleInput>; 2],
        touch: Option<&'a mut dyn ConsoleInput>,
        fallback_cursor: (u32, u32),
    ) -> Self {
        let initial_visibility = if touch.is_some() {
            CursorVisibility::Hidden
        } else {
            CursorVisibility::Visible
        };
        Self::with_visibility(keyboards, touch, fallback_cursor, initial_visibility)
    }

    fn sync_peers(&mut self, origin: CursorOrigin, pos: (u32, u32)) {
        self.fallback_cursor = pos;
        for (idx, kbd) in self.keyboards.iter_mut().enumerate() {
            if origin != CursorOrigin::Keyboard(idx) {
                if let Some(peer) = kbd.as_deref_mut() {
                    peer.set_cursor(pos.0, pos.1);
                }
            }
        }
        if origin != CursorOrigin::Touch {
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
                if matches!(
                    ev,
                    ConsoleInputEvent::PointerMoved { .. }
                        | ConsoleInputEvent::Input(InputEvent::PointerClick { .. })
                ) {
                    self.cursor_visibility = CursorVisibility::Visible;
                }
                self.sync_peers(CursorOrigin::Keyboard(idx), pos);
                return Some(ev);
            }
        }
        let touch_event = match self.touch.as_deref_mut() {
            Some(src) => src.next_event().map(|ev| (ev, src.cursor())),
            None => None,
        };
        if let Some((ev, pos)) = touch_event {
            self.cursor_visibility = CursorVisibility::Hidden;
            self.sync_peers(CursorOrigin::Touch, pos);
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
        self.sync_peers(CursorOrigin::External, (x, y));
    }

    fn cursor_visibility(&self) -> CursorVisibility {
        self.cursor_visibility
    }

    fn connected_gamepads(&self) -> u8 {
        let mut mask = 0u8;
        for source in &self.keyboards {
            if let Some(src) = source.as_deref() {
                mask |= src.connected_gamepads();
            }
        }
        mask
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

/// Milliseconds elapsed per APIC timer tick (`100 Hz`).
const MS_PER_TIMER_TICK: u64 = 10;

/// Typed paint damage of [`DockedKeyboard`] (no naked `bool` flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyboardDamage {
    Clean,
    Partial(Rect),
    Full,
    /// Visibility toggled (`Expanded ↔ Collapsed`) — viewport height changed and requires a full
    /// redraw of both viewport and optional keyboard dock.
    LayoutChanged,
}

impl KeyboardDamage {
    const fn merge_rect(self, rect: Rect) -> Self {
        match self {
            Self::Clean => Self::Partial(rect),
            Self::Partial(existing) => Self::Partial(existing.union(rect)),
            Self::Full => Self::Full,
            Self::LayoutChanged => Self::LayoutChanged,
        }
    }

    const fn is_dirty(self) -> bool {
        !matches!(self, Self::Clean)
    }

    const fn needs_full_frame(self) -> bool {
        matches!(self, Self::LayoutChanged)
    }

    const fn resolve(self, panel: Rect) -> Option<Rect> {
        match self {
            Self::Clean => None,
            Self::Partial(rect) => Some(panel.intersect(rect)),
            Self::Full | Self::LayoutChanged => Some(panel),
        }
    }
}

/// Collapsible docked bottom on-screen keyboard state enabled strictly when a bare-metal
/// touchscreen is attached (4 cohesive fields, zero generics, `R14`, `R15`).
struct DockedKeyboard {
    keyboard: VirtualKeyboard,
    visual: VisualPreferences,
    damage: KeyboardDamage,
    visibility: KeyboardVisibility,
}

impl DockedKeyboard {
    const fn new(display_scale: DisplayScale) -> Self {
        Self {
            keyboard: VirtualKeyboard::new(VirtualKeyboardLayout::UsQwerty),
            visual: VisualPreferences::standard().with_display_scale(display_scale),
            damage: KeyboardDamage::Clean,
            visibility: KeyboardVisibility::Expanded,
        }
    }

    const fn visibility(&self) -> KeyboardVisibility {
        self.visibility
    }

    const fn is_expanded(&self) -> bool {
        self.visibility.is_expanded()
    }

    fn toggle_visibility(&mut self) {
        self.visibility = self.visibility.toggle();
        self.keyboard.clear_active_presses();
        self.damage = KeyboardDamage::LayoutChanged;
    }

    const fn toggle_button(&self, viewport: Rect) -> Option<KeyboardToggleButton> {
        KeyboardToggleButton::for_viewport(viewport, self.visual.ui_scale(), self.visibility)
    }

    fn sync_layout(&mut self, layout: KeyboardLayout) {
        let desired = match layout {
            KeyboardLayout::UsQwerty => VirtualKeyboardLayout::UsQwerty,
            KeyboardLayout::DeQwertz => VirtualKeyboardLayout::DeQwertz,
        };
        if self.keyboard.set_layout(desired) && self.is_expanded() {
            self.damage = match self.damage {
                KeyboardDamage::LayoutChanged => KeyboardDamage::LayoutChanged,
                _ => KeyboardDamage::Full,
            };
        }
    }

    fn sync_visual(&mut self, visual: VisualPreferences) {
        if self.visual != visual {
            let scale_changed = self.visual.ui_scale() != visual.ui_scale();
            self.visual = visual;
            self.damage = if scale_changed || self.damage.needs_full_frame() {
                KeyboardDamage::LayoutChanged
            } else if self.is_expanded() {
                KeyboardDamage::Full
            } else {
                KeyboardDamage::Clean
            };
        }
    }

    const fn is_dirty(&self) -> bool {
        self.damage.is_dirty()
    }

    const fn needs_full_frame(&self) -> bool {
        self.damage.needs_full_frame()
    }

    fn handle(&mut self, panel: Rect, input: VirtualKeyInput) -> Option<KeyStroke> {
        if !self.is_expanded() {
            return None;
        }
        let before = self.keyboard;
        let outcome = self.keyboard.handle(panel, input);
        if outcome.needs_repaint() {
            if let Some(dirty) = self.keyboard.dirty_region(panel, before) {
                self.damage = self.damage.merge_rect(dirty);
            }
        }
        outcome.stroke()
    }

    fn draw_toggle_into(&self, mut fb: &mut dyn Framebuffer, viewport: Rect) {
        if let Some(button) = self.toggle_button(viewport) {
            button.draw_into(&mut fb, self.visual.resolved_theme());
        }
    }

    fn draw_into(&mut self, mut fb: &mut dyn Framebuffer, panel: Rect) {
        if self.is_expanded() {
            self.keyboard
                .draw_into(&mut fb, panel, self.visual.resolved_theme());
        }
        self.damage = KeyboardDamage::Clean;
    }

    fn draw_dirty_into(&mut self, mut fb: &mut dyn Framebuffer, panel: Rect) -> Option<Rect> {
        if !self.is_expanded() {
            self.damage = KeyboardDamage::Clean;
            return None;
        }
        let dirty = self.damage.resolve(panel)?;
        self.keyboard
            .draw_rect_into(&mut fb, panel, dirty, self.visual.resolved_theme());
        self.damage = KeyboardDamage::Clean;
        Some(dirty)
    }
}

/// Cohesive 5-field hardware console bundling framebuffer scanout, polymorphic input (`PS/2` +
/// `USB xHCI-HID` + `I²C-HID touchscreen`), the saved-patch software cursor sprite, an optional
/// docked touch [`VirtualKeyboard`], and viewport [`TouchSwipe`] gestures (`R14`, `R15` — zero
/// generics).
pub(crate) struct HardwareConsole<'s> {
    surface: &'s mut dyn PresentableSurface,
    input: &'s mut dyn KeyboardConsoleInput,
    cursor: CursorOverlay,
    keyboard: Option<DockedKeyboard>,
    swipe: TouchSwipe,
}

impl<'s> HardwareConsole<'s> {
    fn new(
        surface: &'s mut dyn PresentableSurface,
        input: &'s mut dyn KeyboardConsoleInput,
        cursor: CursorOverlay,
        keyboard: Option<DockedKeyboard>,
        swipe: TouchSwipe,
    ) -> Self {
        Self {
            surface,
            input,
            cursor,
            keyboard,
            swipe,
        }
    }

    pub(crate) fn display_scale(&self) -> DisplayScale {
        let (w, h) = self.surface.dimensions();
        DisplayScale::for_dimensions(w, h)
    }

    pub(crate) fn connected_gamepads(&self) -> u8 {
        self.input.connected_gamepads()
    }

    fn dock(&self) -> KeyboardDock {
        let (w, h) = self.surface.dimensions();
        let visibility = self
            .keyboard
            .as_ref()
            .map_or(KeyboardVisibility::Collapsed, DockedKeyboard::visibility);
        KeyboardDock::for_screen_with(w, h, visibility)
    }

    pub(crate) fn screen(&self) -> ScreenSize {
        let phys = self.dock().viewport();
        ScreenSize::new(phys.width(), phys.height())
    }

    fn cursor_needs_refresh(&self) -> bool {
        let (cx, cy) = self.input.cursor();
        self.cursor
            .needs_update(self.input.cursor_visibility(), cx, cy)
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

    /// Drains the next semantic [`InputEvent`], absorbing pointer movement updates (handled
    /// automatically by [`Self::apply_demand`]), translating docked virtual-keyboard touches, and
    /// advancing press-highlight / hold-to-repeat timers.
    pub(crate) fn next_event(&mut self) -> Option<InputEvent> {
        let now_ms = trap::timer_ticks().saturating_mul(MS_PER_TIMER_TICK);
        loop {
            let dock = self.dock();
            let viewport = dock.viewport();
            let panel = dock.panel();
            match self.input.next_event() {
                Some(ConsoleInputEvent::PointerMoved { .. }) => {}
                Some(ConsoleInputEvent::TouchMoved { id, x, y }) => {
                    if self
                        .keyboard
                        .as_ref()
                        .is_some_and(DockedKeyboard::is_expanded)
                        && panel.contains(x, y)
                    {
                        self.swipe.cancel(id);
                    } else if let Some(arrow) = self.swipe.advance(id, x, y) {
                        return Some(InputEvent::plain(arrow));
                    }
                    if let Some(kbd) = self.keyboard.as_mut() {
                        if let Some(stroke) =
                            kbd.handle(panel, VirtualKeyInput::Move { id, x, y, now_ms })
                        {
                            return Some(InputEvent::Key(stroke));
                        }
                    }
                }
                Some(ConsoleInputEvent::TouchUp { id }) => {
                    if let Some(kbd) = self.keyboard.as_mut() {
                        let _ = kbd.handle(panel, VirtualKeyInput::Release { id, now_ms });
                    }
                    if let Some((tx, ty)) = self.swipe.finish(id) {
                        return Some(InputEvent::PointerClick { x: tx, y: ty });
                    }
                }
                Some(ConsoleInputEvent::TouchDown { id, x, y }) => {
                    if let Some(ev) = self.route_touch_down(viewport, panel, id, x, y, now_ms) {
                        return Some(ev);
                    }
                }
                Some(ConsoleInputEvent::Input(InputEvent::PointerClick { x, y })) => {
                    if let Some(ev) = self.route_pointer_click(viewport, panel, x, y, now_ms) {
                        return Some(ev);
                    }
                }
                Some(ConsoleInputEvent::Input(input)) => return Some(input),
                None => {
                    if let Some(kbd) = self.keyboard.as_mut() {
                        if let Some(stroke) = kbd.handle(panel, VirtualKeyInput::Tick { now_ms }) {
                            return Some(InputEvent::Key(stroke));
                        }
                    }
                    return None;
                }
            }
        }
    }

    fn route_touch_down(
        &mut self,
        viewport: Rect,
        panel: Rect,
        id: TouchId,
        x: u32,
        y: u32,
        now_ms: u64,
    ) -> Option<InputEvent> {
        if let Some(kbd) = self.keyboard.as_mut() {
            if kbd
                .toggle_button(viewport)
                .is_some_and(|button| button.contains(x, y))
            {
                self.swipe.reset();
                kbd.toggle_visibility();
                return None;
            }
            if kbd.is_expanded() && panel.contains(x, y) {
                self.swipe.cancel(id);
                return kbd
                    .handle(panel, VirtualKeyInput::Press { id, x, y, now_ms })
                    .map(InputEvent::Key);
            }
            let _ = kbd.handle(panel, VirtualKeyInput::Release { id, now_ms });
        }
        self.swipe.begin(id, x, y);
        None
    }

    fn route_pointer_click(
        &mut self,
        viewport: Rect,
        panel: Rect,
        x: u32,
        y: u32,
        now_ms: u64,
    ) -> Option<InputEvent> {
        if let Some(kbd) = self.keyboard.as_mut() {
            if kbd
                .toggle_button(viewport)
                .is_some_and(|button| button.contains(x, y))
            {
                self.swipe.reset();
                kbd.toggle_visibility();
                return None;
            }
            if kbd.is_expanded() && panel.contains(x, y) {
                return kbd
                    .handle(panel, VirtualKeyInput::Click { x, y, now_ms })
                    .map(InputEvent::Key);
            }
        }
        Some(InputEvent::PointerClick { x, y })
    }

    fn paint_viewport_with_toggle<F: FnOnce(&mut dyn Framebuffer)>(
        fb: &mut dyn Framebuffer,
        keyboard: Option<&DockedKeyboard>,
        viewport_rect: Rect,
        paint: F,
    ) {
        match keyboard {
            Some(kbd) if kbd.is_expanded() => {
                {
                    let mut viewport = ViewportFramebuffer::new(&mut *fb, viewport_rect);
                    paint(&mut viewport);
                }
                kbd.draw_toggle_into(fb, viewport_rect);
            }
            Some(kbd) => {
                paint(fb);
                kbd.draw_toggle_into(fb, viewport_rect);
            }
            None => paint(fb),
        }
    }

    pub(crate) fn present_full<F: FnOnce(&mut dyn Framebuffer)>(&mut self, paint: F) {
        let dock = self.dock();
        let viewport_rect = dock.viewport();
        let panel_rect = dock.panel();
        let keyboard = &mut self.keyboard;
        Self::present_pass(
            self.surface,
            &mut self.cursor,
            self.input.cursor(),
            self.input.cursor_visibility(),
            |fb| {
                Self::paint_viewport_with_toggle(fb, keyboard.as_ref(), viewport_rect, paint);
                if let Some(kbd) = keyboard.as_mut() {
                    kbd.draw_into(fb, panel_rect);
                }
                PresentPlan::All
            },
        );
    }

    fn present_pass<P: FnOnce(&mut dyn Framebuffer) -> PresentPlan>(
        surface: &mut dyn PresentableSurface,
        cursor: &mut CursorOverlay,
        cursor_pos: (u32, u32),
        visibility: CursorVisibility,
        paint: P,
    ) {
        let (prev_cursor, plan, next_cursor) = {
            let fb = surface.canvas();
            let prev = cursor.restore(fb);
            let plan = paint(fb);
            let next = cursor.paint_if_visible(fb, visibility, cursor_pos.0, cursor_pos.1);
            (prev, plan, next)
        };
        match plan {
            PresentPlan::All => surface.present_all(),
            PresentPlan::Regions(regions) => {
                for region in regions.into_iter().flatten() {
                    surface.present_region(region);
                }
                if let Some(prev) = prev_cursor {
                    surface.present_region(prev);
                }
                if let Some(next) = next_cursor {
                    surface.present_region(next);
                }
            }
        }
    }

    pub(crate) fn apply_demand<F: FnOnce(&mut dyn Framebuffer)>(
        &mut self,
        demand: FrameDemand,
        paint: F,
    ) {
        self.apply_demand_with_media(demand, paint, |_| None);
    }

    pub(crate) fn apply_demand_with_media<
        F: FnOnce(&mut dyn Framebuffer),
        M: FnOnce(&mut dyn Framebuffer) -> Option<Rect>,
    >(
        &mut self,
        demand: FrameDemand,
        paint: F,
        paint_media: M,
    ) {
        let keyboard_dirty = self.keyboard.as_ref().is_some_and(DockedKeyboard::is_dirty);
        let keyboard_full_frame = self
            .keyboard
            .as_ref()
            .is_some_and(DockedKeyboard::needs_full_frame);
        if matches!(demand, FrameDemand::FullFrame) || keyboard_full_frame {
            self.present_full(paint);
            return;
        }
        if matches!(demand, FrameDemand::Idle) && !keyboard_dirty {
            if self.cursor_needs_refresh() {
                let (nx, ny) = self.input.cursor();
                if self.cursor.sync_and_present(
                    self.surface,
                    self.input.cursor_visibility(),
                    nx,
                    ny,
                ) {
                    return;
                }
            }
            IrqIdleSleep::new().pause();
            return;
        }

        let dock = self.dock();
        let viewport_rect = dock.viewport();
        let panel_rect = dock.panel();
        let keyboard = &mut self.keyboard;
        Self::present_pass(
            self.surface,
            &mut self.cursor,
            self.input.cursor(),
            self.input.cursor_visibility(),
            |fb| {
                let has_expanded_keyboard =
                    keyboard.as_ref().is_some_and(DockedKeyboard::is_expanded);
                let primary_region = match demand {
                    FrameDemand::Idle => None,
                    FrameDemand::ViewportOnly => {
                        Self::paint_viewport_with_toggle(
                            fb,
                            keyboard.as_ref(),
                            viewport_rect,
                            paint,
                        );
                        if has_expanded_keyboard {
                            Some(viewport_rect)
                        } else {
                            if let Some(kbd) = keyboard.as_mut() {
                                let _ = kbd.draw_dirty_into(fb, panel_rect);
                            }
                            return PresentPlan::All;
                        }
                    }
                    FrameDemand::MediaOnly => {
                        let painted = if has_expanded_keyboard {
                            let mut viewport = ViewportFramebuffer::new(&mut *fb, viewport_rect);
                            paint_media(&mut viewport)
                        } else {
                            paint_media(fb)
                        };
                        if let Some(local) = painted {
                            Some(
                                Rect::new(
                                    viewport_rect.x().saturating_add(local.x()),
                                    viewport_rect.y().saturating_add(local.y()),
                                    local.width(),
                                    local.height(),
                                )
                                .intersect(viewport_rect),
                            )
                        } else {
                            Self::paint_viewport_with_toggle(
                                fb,
                                keyboard.as_ref(),
                                viewport_rect,
                                paint,
                            );
                            if has_expanded_keyboard {
                                Some(viewport_rect)
                            } else {
                                if let Some(kbd) = keyboard.as_mut() {
                                    let _ = kbd.draw_dirty_into(fb, panel_rect);
                                }
                                return PresentPlan::All;
                            }
                        }
                    }
                    FrameDemand::FullFrame => unreachable!(),
                };
                let kbd_region = if keyboard_dirty {
                    keyboard
                        .as_mut()
                        .and_then(|kbd| kbd.draw_dirty_into(fb, panel_rect))
                } else {
                    None
                };
                PresentPlan::Regions([primary_region, kbd_region])
            },
        );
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

    fn bind_surface<'f>(
        boot_info: &UefiBoot,
        phys_offset: u64,
        front: &'f mut dyn Framebuffer,
    ) -> (
        Option<DoubleBufferedFramebuffer<'static, &'f mut dyn Framebuffer>>,
        Option<DirectSurface<'f>>,
    ) {
        let w = front.width();
        let h = front.height();
        let required = (w as usize).saturating_mul(h as usize);
        if w > 0 && h > 0 {
            if let Some((back, presented)) = claim_shadow_planes(boot_info, phys_offset, w, h) {
                if back.len() >= required && presented.len() >= required {
                    if let Ok(buffered) = DoubleBufferedFramebuffer::new(front, back, presented) {
                        return (Some(buffered), None);
                    }
                    unreachable!("validated non-zero dimensions and sufficient plane lengths");
                }
            }
        }
        (None, Some(DirectSurface::new(front)))
    }

    /// Initializes the live [`HardwareConsole`] (PS/2 + optional USB xHCI-HID + I²C-HID touch)
    /// and runs `session`.
    pub(crate) fn launch<R>(self, session: impl FnOnce(HardwareConsole<'_>) -> R) -> Option<R> {
        let mut base = GopFramebuffer::new(self.fb_info, self.pixels).ok()?;
        let mut swizzled = BgrSwizzledFramebuffer::new(&mut base as &mut dyn Framebuffer);
        let front: &mut dyn Framebuffer = match self.fb_info.format() {
            GopPixelFormat::Bgrx8888 => swizzled.inner_mut(),
            GopPixelFormat::Rgbx8888 => &mut swizzled,
        };

        let (mut buffered_slot, mut direct_slot) =
            Self::bind_surface(self.boot_info, self.phys_offset, front);
        let surface: &mut dyn PresentableSurface = match buffered_slot.as_mut() {
            Some(buffered) => buffered,
            None => direct_slot.as_mut().expect("fallback direct surface"),
        };

        let (width, height) = (self.fb_info.width(), self.fb_info.height());
        let controller = I8042Controller::new(
            BoundedPortBus::new(HardwarePortBus, PS2_DATA_PORT, 1),
            BoundedPortBus::new(HardwarePortBus, PS2_STATUS_CMD_PORT, 1),
        );
        let mut ps2_dev = Ps2InputDevice::new(controller, Ps2Layout::EnUs, width, height);
        // Keep the physically present i8042 device even if an EC command times out during cold
        // boot; only drop PS/2 when the controller bus is absent (`0xFF`) or faults.
        let mut ps2_input = match ps2_dev.initialize() {
            Ok(()) | Err(Ps2Fault::Timeout) => Some(IrqPs2Input::new(ps2_dev)),
            Err(Ps2Fault::ControllerAbsent | Ps2Fault::Bus(_)) => None,
        };

        let mut usb_input =
            UsbXhciProbe::new(self.boot_info, self.phys_offset, self.topology).probe(width, height);
        let display_scale = DisplayScale::for_dimensions(width, height);
        let mut i2c_touch =
            X86I2cTouchDiscovery::new(self.phys_offset, self.topology).attach(width, height);
        let docked_keyboard = i2c_touch
            .as_ref()
            .map(|_| DockedKeyboard::new(display_scale));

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
            (width / 2, height / 2),
        );
        let console = HardwareConsole::new(
            surface,
            &mut combined,
            CursorOverlay::new(display_scale),
            docked_keyboard,
            TouchSwipe::with_scale(display_scale),
        );
        Some(session(console))
    }
}
