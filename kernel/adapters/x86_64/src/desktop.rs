//! Thin Classic PC hardware adapter (`profile-desktop`) for `adapter-x86_64`.
//!
//! Wires `badger-ps2` (i8042 keyboard + Elantech touchpad), CMOS RTC wall clock, ACPI `FACP`
//! power management, APIC 100 Hz ticks, and a dirty-tracked UEFI GOP / Limine linear framebuffer
//! (+ 12×12 saved-patch software cursor sprite) directly into the unified hardware-blind
//! [`badger_desktop::GatedDesktop`] engine (`R10`, Plan 02).

use core::arch::asm;
use core::cell::{RefCell, UnsafeCell};
use core::sync::atomic::{AtomicBool, Ordering};

use badger_compositor::{Color, DirtyTrackedFramebuffer, Framebuffer, InputEvent, StatusTelemetry};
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
    AcpiPowerController, BgrSwizzledFramebuffer, BoundedPortBus, CmosRtc, FadtPowerDescriptor,
    GopFramebuffer, GopPixelFormat, UefiFramebuffer, RTC_INDEX_PORT, RTC_PORT_SPAN,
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

static X86_RAM_DISK: OnceSlot<LiveRamDisk> = OnceSlot::new(FakeRamDisk::new());
static X86_LOG_STORE: OnceSlot<Option<RefCell<LiveLogStore>>> = OnceSlot::new(None);
static X86_STORAGE_SLOTS: OnceSlot<DesktopStorageSlots> = OnceSlot::new(DesktopStorageSlots::new());
static X86_HOST_SLOT: OnceSlot<DesktopHostSlot<'static>> = OnceSlot::new(DesktopHostSlot::new());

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

const fn to_ps2_layout(layout: KeyboardLayout) -> Ps2Layout {
    match layout {
        KeyboardLayout::UsQwerty => Ps2Layout::EnUs,
        KeyboardLayout::DeQwertz => Ps2Layout::DeQwertz,
    }
}

#[inline(never)]
fn mount_x86_desktop() -> MountedDesktop<'static> {
    let disk: &'static mut dyn StoreBlockDevice = X86_RAM_DISK.take();
    let store = LiveLogStore::format(disk, 6).expect("format x86_64 desktop badger-store");
    let store_ref: &'static RefCell<dyn ObjectStore> =
        X86_LOG_STORE.take().insert(RefCell::new(store));
    MountedDesktop::mount(store_ref, X86_STORAGE_SLOTS.take(), X86_HOST_SLOT.take())
        .expect("mount x86_64 badger-desktop")
}

fn dispatch_input<D, C>(
    gated: &mut GatedDesktop<'_, AcpiPowerMachine>,
    input: InputEvent,
    screen: ScreenSize,
    ps2: &mut Ps2InputDevice<D, C>,
    power: AcpiPowerMachine,
) -> bool {
    if let InputEvent::Key(stroke) = input {
        let mods = stroke.modifiers();
        if mods.ctrl() && mods.alt() {
            match stroke.resolved_char() {
                Some('p' | 'P') => power.execute_now(PowerTransition::PowerOff),
                Some('r' | 'R') => power.execute_now(PowerTransition::Restart),
                _ => {}
            }
        }
    }
    let changed = gated.apply(input, screen);
    if changed {
        let desired = to_ps2_layout(gated.active_keyboard());
        if ps2.layout() != desired {
            ps2.set_layout(desired);
        }
    }
    changed
}

/// Runs the live interactive desktop loop over `fb_info` + `pixels` using PS/2 keyboard &
/// Elantech touchpad input, live CMOS RTC wall-clock updates, APIC 100 Hz timer ticks, and ACPI
/// `FACP` power controls over the unified hardware-blind `badger-desktop` engine.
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

    let power = AcpiPowerMachine::new(fadt);
    let mounted = mount_x86_desktop();
    let mut gated = GatedDesktop::bootstrap_welcome(
        mounted,
        power,
        ProvisionedAuthority::new(X86_AUTHORITY_SEED).into_authority(),
        DesktopAccount::mario(),
        b"password",
        "Welcome to Badger OS",
        "Asus Eee PC 1015PX",
        WELCOME_NOTE_BODY,
    );
    let screen = ScreenSize::new(fb_info.width(), fb_info.height());
    let mut rtc_clock = LiveRtcClock::new();
    let (cx, cy) = ps2.cursor();
    let mut cursor = CursorOverlay::new(cx, cy);

    {
        let mut tracked = DirtyTrackedFramebuffer::new(&mut *fb);
        let _ = gated.render_into(
            &mut tracked,
            StatusTelemetry::new(rtc_clock.as_str(), ps2.layout().label(), false, 100),
        );
    }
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
                        if dispatch_input(&mut gated, input, screen, &mut ps2, power) {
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
                    if dispatch_input(&mut gated, input, screen, &mut ps2, power) {
                        frame_dirty = true;
                    }
                    cursor_moved = true;
                }
                Ps2Event::PointerMoved { .. } => {
                    cursor_moved = true;
                }
            }
        }

        // 3. Drive real monotonic clock ticks (AutoSave + rail peek) and CMOS RTC wall clock.
        let ticks = trap::timer_ticks();
        let now_ms = ticks.saturating_mul(MS_PER_APIC_TICK);
        if gated.observe_tick(now_ms) {
            frame_dirty = true;
        }
        if rtc_clock.poll_if_due(ticks) {
            frame_dirty = true;
        }

        let (nx, ny) = ps2.cursor();
        if frame_dirty {
            cursor.restore(fb);
            {
                let mut tracked = DirtyTrackedFramebuffer::new(&mut *fb);
                let _ = gated.render_into(
                    &mut tracked,
                    StatusTelemetry::new(rtc_clock.as_str(), ps2.layout().label(), false, 100),
                );
            }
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
