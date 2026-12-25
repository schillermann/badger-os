//! Thin Classic PC hardware adapter (`profile-desktop`) for `adapter-x86_64`.
//!
//! Wires `badger-ps2` (i8042 keyboard + Elantech touchpad), CMOS RTC wall clock, ACPI `FACP`
//! power management, APIC 100 Hz ticks, and a double-buffered diff-presenting UEFI GOP / Limine
//! linear framebuffer (+ 12×12 saved-patch software cursor sprite) directly into the unified
//! hardware-blind [`badger_desktop::GatedDesktop`] engine (`R10`, Plan 02).

use core::arch::asm;
use core::cell::{RefCell, UnsafeCell};
use core::sync::atomic::{AtomicBool, Ordering};

use badger_compositor::{Color, Framebuffer, InputEvent, Rect, StatusTelemetry};
use badger_core::{MachinePower, PowerFault, PowerTransition};
use badger_desktop::{
    DesktopAccount, DesktopHostSlot, DesktopStorageSlots, GatedDesktop, KeyboardLayout,
    MountedDesktop, ProvisionedAuthority, ScreenSize,
};
use badger_ps2::{
    I8042Controller, Ps2Event, Ps2InputDevice, Ps2Layout, Ps2PacketByte, PS2_DATA_PORT,
    PS2_STATUS_CMD_PORT,
};
use badger_storage::ObjectStore;
use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};
use badger_x86_64::{
    AcpiPowerController, BgrSwizzledFramebuffer, BoundedPortBus, CmosRtc,
    DoubleBufferedFramebuffer, FadtPowerDescriptor, GopFramebuffer, GopPixelFormat,
    UefiFramebuffer, RTC_INDEX_PORT, RTC_PORT_SPAN,
};

use crate::{trap, CpuHalt, HardwarePortBus};

/// APIC timer ticks between CMOS RTC status-bar polls (`100 Hz` -> once per second).
const RTC_POLL_INTERVAL_TICKS: u64 = 100;
/// Milliseconds per APIC timer tick (`100 Hz`).
const MS_PER_APIC_TICK: u64 = 10;
/// Deterministic initial seed for the local Trusted-Path [`ProvisionedAuthority`].
const X86_AUTHORITY_SEED: u64 = 0x5838_365F_4241_4447;
/// Initial welcome note content rendered on live Classic PC boot.
const WELCOME_NOTE_BODY: &str = "\
# Badger OS (x86_64)

Native 64-bit bare-metal desktop (badger-desktop).
- Press Alt+Space for Intent Search
- Press Alt+T for Split View
- Press Alt+, for Settings (Theme / Language / Keyboard)
- Press Alt+P for Power & Session Menu
- Press Alt+? for all shortcuts";

/// One-shot `.bss` storage cell guaranteeing exclusive mutable ownership on bare metal (`G2`).
struct OnceSlot<T> {
    taken: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: Single-core bare-metal boot loop; `OnceSlot` hands out `&'static mut T` at most once
// (enforced via atomic `swap`), and ISR handlers never touch desktop storage slots.
unsafe impl<T> Sync for OnceSlot<T> {}

impl<T> OnceSlot<T> {
    const fn new(value: T) -> Self {
        Self {
            taken: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    #[allow(clippy::mut_from_ref)]
    fn take(&'static self) -> &'static mut T {
        assert!(
            !self.taken.swap(true, Ordering::AcqRel),
            "OnceSlot already taken"
        );
        // SAFETY: Atomic `swap` ensures at most one mutable reference is ever created.
        unsafe { &mut *self.value.get() }
    }
}

type LiveRamDisk = FakeRamDisk<64>;
type LiveLogStore = LogStore<&'static mut dyn StoreBlockDevice, 64, 32, 4, 8>;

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

/// Composition-root `.bss` arena holding all single-ownership desktop backing storage behind one
/// [`OnceSlot`] (`G2`: claimed once at boot; zero `static` globals inside domain objects).
struct DesktopArena {
    ram_disk: LiveRamDisk,
    log_store: Option<RefCell<LiveLogStore>>,
    storage_slots: DesktopStorageSlots,
    host_slot: DesktopHostSlot<'static>,
    shadows: ShadowBuffers,
}

impl DesktopArena {
    const fn new() -> Self {
        Self {
            ram_disk: FakeRamDisk::new(),
            log_store: None,
            storage_slots: DesktopStorageSlots::new(),
            host_slot: DesktopHostSlot::new(),
            shadows: ShadowBuffers::new(),
        }
    }

    #[inline(never)]
    fn mount_desktop(&'static mut self) -> (MountedDesktop<'static>, &'static mut ShadowBuffers) {
        let disk: &'static mut dyn StoreBlockDevice = &mut self.ram_disk;
        let store = LiveLogStore::format(disk, 6).expect("format x86_64 desktop badger-store");
        let store_ref: &'static RefCell<dyn ObjectStore> =
            self.log_store.insert(RefCell::new(store));
        let mounted =
            MountedDesktop::mount(store_ref, &mut self.storage_slots, &mut self.host_slot)
                .expect("mount x86_64 badger-desktop");
        (mounted, &mut self.shadows)
    }
}

static X86_DESKTOP_ARENA: OnceSlot<DesktopArena> = OnceSlot::new(DesktopArena::new());

/// Narrow 3-method polymorphic presentation contract decoupling desktop rendering from double-
/// buffered vs. direct scanout implementations (`R14`, `R15`, zero enum type-switching).
trait PresentableSurface {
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
enum FrameDemand {
    Idle,
    CursorOnly,
    FullFrame,
}

impl FrameDemand {
    const fn merge(self, next: Self) -> Self {
        match (self, next) {
            (Self::FullFrame, _) | (_, Self::FullFrame) => Self::FullFrame,
            (Self::CursorOnly, _) | (_, Self::CursorOnly) => Self::CursorOnly,
            (Self::Idle, Self::Idle) => Self::Idle,
        }
    }
}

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

/// Hardware [`MachinePower`] adapter routing Trusted-Path Power modal & emergency shortcuts
/// through ACPI `FACP` S5 shutdown / reset registers.
#[derive(Clone, Copy)]
struct AcpiPowerMachine {
    fadt: Option<FadtPowerDescriptor>,
}

impl AcpiPowerMachine {
    const fn new(fadt: Option<FadtPowerDescriptor>) -> Self {
        Self { fadt }
    }

    fn execute_now(&self, transition: PowerTransition) -> ! {
        let mut power = AcpiPowerController::new(HardwarePortBus, self.fadt);
        match transition {
            PowerTransition::PowerOff => {
                let _ = power.shutdown_s5();
            }
            PowerTransition::Restart => {
                let _ = power.reboot();
            }
        }
        CpuHalt::new().forever()
    }
}

impl MachinePower for AcpiPowerMachine {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        self.execute_now(request)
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

    /// Paints the sprite onto `surface` and flushes the full frame (`Tell, don't ask`).
    fn present_over(&mut self, surface: &mut dyn PresentableSurface, x: u32, y: u32) {
        self.paint_at(surface.canvas(), x, y);
        surface.present_all();
    }

    /// Moves the sprite when `(x, y)` changed and flushes strictly the old and new `12×12`
    /// cursor rects, returning `true` when any scanout region was presented.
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

/// Immutable mapping between desktop [`KeyboardLayout`] and hardware [`Ps2Layout`].
#[derive(Clone, Copy)]
struct Ps2LayoutMapping {
    layout: KeyboardLayout,
}

impl Ps2LayoutMapping {
    const fn new(layout: KeyboardLayout) -> Self {
        Self { layout }
    }

    const fn into_ps2(self) -> Ps2Layout {
        match self.layout {
            KeyboardLayout::UsQwerty => Ps2Layout::EnUs,
            KeyboardLayout::DeQwertz => Ps2Layout::DeQwertz,
        }
    }
}

/// Encapsulated live x86_64 interactive desktop session coordinating input, clocks, rendering,
/// and low-power idle sleeps with strictly 5 cohesive attributes and zero static references (`R14`).
struct InteractiveDesktop<'s, 'g, D, C> {
    surface: &'s mut dyn PresentableSurface,
    gated: GatedDesktop<'g, AcpiPowerMachine>,
    ps2: Ps2InputDevice<D, C>,
    clock: LiveRtcClock,
    cursor: CursorOverlay,
}

impl<'s, 'g, D, C> InteractiveDesktop<'s, 'g, D, C> {
    const fn new(
        surface: &'s mut dyn PresentableSurface,
        gated: GatedDesktop<'g, AcpiPowerMachine>,
        ps2: Ps2InputDevice<D, C>,
        clock: LiveRtcClock,
        cursor: CursorOverlay,
    ) -> Self {
        Self {
            surface,
            gated,
            ps2,
            clock,
            cursor,
        }
    }
}

impl<D: badger_x86_64::PortBus, C: badger_x86_64::PortBus> InteractiveDesktop<'_, '_, D, C> {
    fn run(mut self) -> ! {
        self.present_full_frame();
        loop {
            let demand = self.poll_demand();
            self.apply_demand(demand);
        }
    }

    fn screen(&mut self) -> ScreenSize {
        let fb = self.surface.canvas();
        ScreenSize::new(fb.width(), fb.height())
    }

    fn poll_demand(&mut self) -> FrameDemand {
        let mut demand = FrameDemand::Idle;

        // 1. Drain PS/2 bytes captured asynchronously by IRQ 1 / IRQ 12 ISR.
        while let Some((is_aux, byte)) = trap::pop_ps2_irq_byte() {
            let packet = if is_aux {
                Ps2PacketByte::AuxMouse(byte)
            } else {
                Ps2PacketByte::Keyboard(byte)
            };
            if let Some(ev) = self.ps2.feed_packet(packet) {
                demand = self.absorb_ps2(demand, ev);
            }
        }

        // 2. Fallback non-blocking i8042 poll (IRQs briefly masked to avoid racing IRQ 1/12 ISR).
        loop {
            let polled = {
                let _irq_guard = IrqGuard::enter();
                self.ps2.poll_next()
            };
            let Ok(Some(ev)) = polled else {
                break;
            };
            demand = self.absorb_ps2(demand, ev);
        }

        // 3. Drive real monotonic APIC ticks (AutoSave + rail peek) and CMOS RTC wall clock.
        let ticks = trap::timer_ticks();
        let now_ms = ticks.saturating_mul(MS_PER_APIC_TICK);
        if self.gated.observe_tick(now_ms) || self.clock.poll_if_due(ticks) {
            demand = demand.merge(FrameDemand::FullFrame);
        }

        demand
    }

    fn absorb_ps2(&mut self, demand: FrameDemand, ev: Ps2Event) -> FrameDemand {
        match ev {
            Ps2Event::Input(input) => {
                let mut next = demand;
                if self.dispatch_input(input) {
                    next = next.merge(FrameDemand::FullFrame);
                }
                let (cx, cy) = self.ps2.cursor();
                if self.cursor.has_moved_to(cx, cy) {
                    next = next.merge(FrameDemand::CursorOnly);
                }
                next
            }
            Ps2Event::PointerMoved { .. } => demand.merge(FrameDemand::CursorOnly),
        }
    }

    fn dispatch_input(&mut self, input: InputEvent) -> bool {
        if let InputEvent::Key(stroke) = input {
            let mods = stroke.modifiers();
            if mods.ctrl() && mods.alt() {
                let power = *self.gated.power_machine();
                match stroke.resolved_char() {
                    Some('p' | 'P') => power.execute_now(PowerTransition::PowerOff),
                    Some('r' | 'R') => power.execute_now(PowerTransition::Restart),
                    _ => {}
                }
            }
        }
        let screen = self.screen();
        let changed = self.gated.apply(input, screen);
        if changed {
            let desired = Ps2LayoutMapping::new(self.gated.active_keyboard()).into_ps2();
            if self.ps2.layout() != desired {
                self.ps2.set_layout(desired);
            }
        }
        changed
    }

    fn apply_demand(&mut self, demand: FrameDemand) {
        let (nx, ny) = self.ps2.cursor();
        match demand {
            FrameDemand::FullFrame => self.present_full_frame(),
            FrameDemand::CursorOnly => {
                if !self.cursor.move_and_present(self.surface, nx, ny) {
                    Self::sleep_until_irq();
                }
            }
            FrameDemand::Idle => Self::sleep_until_irq(),
        }
    }

    fn present_full_frame(&mut self) {
        let (nx, ny) = self.ps2.cursor();
        self.cursor.restore(self.surface.canvas());
        let _ = self.gated.render_into(
            self.surface.canvas(),
            StatusTelemetry::new(self.clock.as_str(), self.ps2.layout().label(), false, 100),
        );
        self.cursor.present_over(self.surface, nx, ny);
    }

    fn sleep_until_irq() {
        let _ = trap::take_pending_irq_mask();
        // SAFETY: Ring-0 low-power sleep until next APIC timer / PS/2 IRQ wakes the CPU.
        unsafe {
            asm!("sti", "hlt", options(nomem, nostack));
        }
    }
}

/// Composition-root entry point wiring the linear GOP/Limine framebuffer, `.bss` shadow buffers,
/// PS/2 keyboard & touchpad, CMOS RTC, and ACPI `FACP` power controls into [`InteractiveDesktop`].
pub fn run_interactive_desktop(
    fb_info: UefiFramebuffer,
    pixels: &mut [u32],
    fadt: Option<FadtPowerDescriptor>,
) -> ! {
    let Ok(mut base) = GopFramebuffer::new(fb_info, pixels) else {
        crate::CpuHalt::new().forever()
    };
    let mut swizzled = BgrSwizzledFramebuffer::new(&mut base as &mut dyn Framebuffer);
    let front: &mut dyn Framebuffer = match fb_info.format() {
        GopPixelFormat::Bgrx8888 => swizzled.inner_mut(),
        GopPixelFormat::Rgbx8888 => &mut swizzled,
    };

    let (mounted, shadows) = X86_DESKTOP_ARENA.take().mount_desktop();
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
    let mut ps2 = Ps2InputDevice::new(
        controller,
        Ps2Layout::EnUs,
        fb_info.width(),
        fb_info.height(),
    );
    let _ = ps2.initialize();

    let gated = GatedDesktop::bootstrap_welcome(
        mounted,
        AcpiPowerMachine::new(fadt),
        ProvisionedAuthority::new(X86_AUTHORITY_SEED).into_authority(),
        DesktopAccount::mario(),
        b"password",
        "Welcome to Badger OS",
        "Asus Eee PC 1015PX",
        WELCOME_NOTE_BODY,
    );
    let (cx, cy) = ps2.cursor();
    InteractiveDesktop::new(
        surface,
        gated,
        ps2,
        LiveRtcClock::new(),
        CursorOverlay::new(cx, cy),
    )
    .run()
}
