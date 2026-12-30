//! Bare-metal Raspberry Pi Zero Rev 1.3 (`BCM2835`, 32-bit ARMv6) kernel adapter for Badger OS.
//!
//! Boots directly from `kernel.img` at `0x0000_8000`, negotiates a 32-bpp HDMI framebuffer via the
//! VideoCore Property Tag Mailbox (`badger-rpi`), and renders the hardware-blind Badger Arcade
//! TV Desktop (`badger-console`) to the connected TV.

#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::fmt::{self, Write};
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};

use badger_compositor::{Color, Framebuffer, Rect};
use badger_console::{ConsoleCompositor, ConsoleInput, ConsoleSession};
use badger_rpi::{
    BoardProfile, FirmwareQueries, HdmiFramebufferInfo, HdmiFramebufferRequest, PixelOrder,
    PowerDeviceId, PowerState, PropertyMailbox, RpiMmioBus, VideoCoreDisplay,
};
use badger_usb_dwc2::{Dwc2Clock, Dwc2GamepadDriver, Dwc2Host, BCM2835_USB_BASE, DWC2_MMIO_SPAN};

global_asm!(
    r#"
    .section .text.boot, "ax"
    .global _start
    .arm
_start:
    /* Disable IRQ & FIQ on ARM1176JZF-S (ARMv6). */
    cpsid if

    /* Set up the 256 KiB kernel stack. */
    ldr sp, =__stack_top

    /* Zero-initialize .bss. */
    ldr r0, =__bss_start
    ldr r1, =__bss_end
    mov r2, #0
1:
    cmp r0, r1
    strlo r2, [r0], #4
    blo 1b

    bl kmain

2:
    wfe
    b 2b
    "#
);

/// BCM2835 System Timer lower 32-bit free-running microsecond counter (`CLO`).
const BCM2835_SYSTIMER_CLO: usize = 0x2000_3004;

/// Thin ARMv6 MMIO register bridge implementing [`RpiMmioBus`].
struct Bcm2835Mmio {
    base: usize,
    aperture: usize,
}

impl Bcm2835Mmio {
    const fn with_aperture(base: u64, aperture: usize) -> Self {
        Self {
            base: base as usize,
            aperture,
        }
    }
}

#[inline(always)]
fn armv6_dmb() {
    // SAFETY: ARMv6 Data Memory Barrier (CP15 c7, c10, 5) has no memory-safety preconditions.
    unsafe {
        asm!("mcr p15, 0, {zero}, c7, c10, 5", zero = in(reg) 0u32, options(nostack, preserves_flags));
    }
}

#[inline(always)]
fn armv6_dsb() {
    // SAFETY: ARMv6 Data Synchronization Barrier (CP15 c7, c10, 4) flushes write buffers.
    unsafe {
        asm!("mcr p15, 0, {zero}, c7, c10, 4", zero = in(reg) 0u32, options(nostack, preserves_flags));
    }
}

#[inline(always)]
fn armv6_isb() {
    // SAFETY: ARMv6 Prefetch Flush (CP15 c7, c5, 4) synchronizes the instruction pipeline.
    unsafe {
        asm!("mcr p15, 0, {zero}, c7, c5, 4", zero = in(reg) 0u32, options(nostack, preserves_flags));
    }
}

/// Enables the ARM1176JZF-S L1 Instruction Cache (`SCTLR.I`) and Branch Prediction (`SCTLR.Z`)
/// without enabling the MMU or L1 Data Cache. This gives a major ARMv6 instruction-fetch speedup
/// while keeping VideoCore Mailbox DMA, DWC2 USB MMIO, and the HDMI framebuffer 100% coherent
/// without page-table or D-cache aliasing hazards.
fn enable_armv6_icache_and_branch_pred() {
    // SAFETY: Standard ARM1176JZF-S CP15 sequence invalidating the I-cache & branch target cache
    // before setting SCTLR.I (bit 12) and SCTLR.Z (bit 11).
    unsafe {
        let zero: u32 = 0;
        asm!(
            "mcr p15, 0, {z}, c7, c5, 0",
            "mcr p15, 0, {z}, c7, c5, 6",
            "mcr p15, 0, {z}, c7, c10, 4",
            z = in(reg) zero,
            options(nostack, preserves_flags)
        );
        let mut sctlr: u32;
        asm!("mrc p15, 0, {r}, c1, c0, 0", r = out(reg) sctlr, options(nostack, preserves_flags));
        sctlr |= (1 << 11) | (1 << 12);
        asm!("mcr p15, 0, {r}, c1, c0, 0", r = in(reg) sctlr, options(nostack, preserves_flags));
    }
    armv6_dsb();
    armv6_isb();
}

impl RpiMmioBus for Bcm2835Mmio {
    fn read_u32(&self, offset: usize) -> u32 {
        armv6_dmb();
        // SAFETY: `self.base + offset` points to a 32-bit-aligned BCM2835 peripheral register.
        let value = unsafe { read_volatile((self.base + offset) as *const u32) };
        armv6_dmb();
        value
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        armv6_dmb();
        // SAFETY: `self.base + offset` points to a 32-bit-aligned BCM2835 peripheral register.
        unsafe { write_volatile((self.base + offset) as *mut u32, value) };
        armv6_dmb();
    }

    fn aperture_bytes(&self) -> usize {
        self.aperture
    }
}

/// BCM2835 System Timer microsecond delay adapter implementing [`Dwc2Clock`].
struct Bcm2835DelayClock;

impl Dwc2Clock for Bcm2835DelayClock {
    fn delay_us(&mut self, us: u32) {
        let start = Bcm2835Clock::read_lo();
        while Bcm2835Clock::read_lo().wrapping_sub(start) < us {
            core::hint::spin_loop();
        }
    }
}

/// Minimal PL011 UART0 adapter (`0x2020_1000`) for boot diagnostics and QEMU serial test keys.
struct Bcm2835Uart0 {
    base: usize,
}

impl Bcm2835Uart0 {
    const DR: usize = 0x00;
    const FR: usize = 0x18;
    const IBRD: usize = 0x24;
    const FBRD: usize = 0x28;
    const LCRH: usize = 0x2C;
    const CR: usize = 0x30;
    const ICR: usize = 0x44;
    #[cfg(feature = "uart-input")]
    const FR_RXFE: u32 = 1 << 4;
    const FR_TXFF: u32 = 1 << 5;

    const fn new(base: u64) -> Self {
        Self {
            base: base as usize,
        }
    }

    fn init(&self) {
        // SAFETY: PL011 control registers are 32-bit MMIO registers at BCM2835 UART0 base.
        unsafe {
            write_volatile((self.base + Self::CR) as *mut u32, 0);
            write_volatile((self.base + Self::ICR) as *mut u32, 0x7FF);
            write_volatile((self.base + Self::IBRD) as *mut u32, 1);
            write_volatile((self.base + Self::FBRD) as *mut u32, 40);
            write_volatile((self.base + Self::LCRH) as *mut u32, (3 << 5) | (1 << 4));
            write_volatile(
                (self.base + Self::CR) as *mut u32,
                (1 << 0) | (1 << 8) | (1 << 9),
            );
        }
    }

    fn put_byte(&self, byte: u8) {
        // SAFETY: PL011 FR/DR are 32-bit MMIO registers at BCM2835 UART0 base.
        unsafe {
            while (read_volatile((self.base + Self::FR) as *const u32) & Self::FR_TXFF) != 0 {
                core::hint::spin_loop();
            }
            write_volatile((self.base + Self::DR) as *mut u32, u32::from(byte));
        }
    }

    #[cfg(feature = "uart-input")]
    fn try_read_byte(&self) -> Option<u8> {
        // SAFETY: PL011 FR/DR are 32-bit MMIO registers at BCM2835 UART0 base.
        unsafe {
            if (read_volatile((self.base + Self::FR) as *const u32) & Self::FR_RXFE) != 0 {
                return None;
            }
            Some((read_volatile((self.base + Self::DR) as *const u32) & 0xFF) as u8)
        }
    }
}

impl Write for Bcm2835Uart0 {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if b == b'\n' {
                self.put_byte(b'\r');
            }
            self.put_byte(b);
        }
        Ok(())
    }
}

/// Monotonic 1 MHz BCM2835 System Timer reader returning milliseconds.
struct Bcm2835Clock {
    last_lo: u32,
    total_us: u64,
}

impl Bcm2835Clock {
    fn new() -> Self {
        Self {
            last_lo: Self::read_lo(),
            total_us: 0,
        }
    }

    fn read_lo() -> u32 {
        // SAFETY: BCM2835 System Timer CLO is a read-only 32-bit MMIO register at 0x2000_3004.
        unsafe { read_volatile(BCM2835_SYSTIMER_CLO as *const u32) }
    }

    fn now_ms(&mut self) -> u64 {
        let lo = Self::read_lo();
        let delta = lo.wrapping_sub(self.last_lo);
        self.last_lo = lo;
        self.total_us = self.total_us.wrapping_add(u64::from(delta));
        self.total_us / 1000
    }
}

/// 16-byte aligned static mailbox transfer buffer in RAM so VideoCore DMA reads a stable
/// physical address.
#[repr(C, align(16))]
struct AlignedMailboxSlot {
    words: [u32; badger_rpi::mailbox::MAX_MAILBOX_WORDS],
}

static mut MAILBOX_SLOT: AlignedMailboxSlot = AlignedMailboxSlot {
    words: [0; badger_rpi::mailbox::MAX_MAILBOX_WORDS],
};

/// Hardware VideoCore Channel-8 [`PropertyMailbox`] bridge writing/reading `MAILBOX_SLOT` with
/// strict volatile accesses so LLVM LTO can never cache pre-DMA words across VideoCore handoffs.
struct StaticSlotMailbox {
    mbox_base: usize,
    dma_bus_alias: u32,
    poll_budget: u32,
}

impl StaticSlotMailbox {
    const fn new(profile: &BoardProfile, poll_budget: u32) -> Self {
        Self {
            mbox_base: profile.mailbox_base() as usize,
            dma_bus_alias: profile.dma_bus_alias() as u32,
            poll_budget,
        }
    }
}

impl PropertyMailbox for StaticSlotMailbox {
    fn call(
        &mut self,
        _phys_addr: u64,
        msg: &mut badger_rpi::MailboxMessage,
    ) -> Result<(), badger_rpi::MailboxFault> {
        use badger_rpi::mailbox::{reg as mreg, CODE_RESPONSE_OK, PROPERTY_CHANNEL};

        msg.validate()?;
        // SAFETY: Single-core ARM1176JZF-S with IRQs disabled; exclusive access to MAILBOX_SLOT.
        let slot_ptr = core::ptr::addr_of_mut!(MAILBOX_SLOT);
        let slot_phys = slot_ptr as usize as u32;
        let tagged = ((slot_phys | self.dma_bus_alias) & !0x0f_u32) | (PROPERTY_CHANNEL & 0x0f);

        for (i, &w) in msg.words().iter().enumerate() {
            unsafe {
                write_volatile(core::ptr::addr_of_mut!((*slot_ptr).words[i]), w);
            }
        }
        armv6_dsb();

        // Wait until write FIFO has space.
        let mut spins = 0u32;
        while (unsafe { read_volatile((self.mbox_base + mreg::MBOX_STATUS) as *const u32) }
            & mreg::STATUS_FULL)
            != 0
        {
            if spins >= self.poll_budget {
                return Err(badger_rpi::MailboxFault::Timeout);
            }
            spins += 1;
            core::hint::spin_loop();
        }
        unsafe {
            write_volatile((self.mbox_base + mreg::MBOX_WRITE) as *mut u32, tagged);
        }

        // Wait for matching channel-8 response.
        spins = 0;
        loop {
            while (unsafe { read_volatile((self.mbox_base + mreg::MBOX_STATUS) as *const u32) }
                & mreg::STATUS_EMPTY)
                != 0
            {
                if spins >= self.poll_budget {
                    return Err(badger_rpi::MailboxFault::Timeout);
                }
                spins += 1;
                core::hint::spin_loop();
            }
            let reply = unsafe { read_volatile((self.mbox_base + mreg::MBOX_READ) as *const u32) };
            if reply == tagged {
                break;
            }
            if spins >= self.poll_budget {
                return Err(badger_rpi::MailboxFault::Timeout);
            }
            spins += 1;
        }
        armv6_dsb();

        // Volatile reload of VideoCore's DMA-written response words.
        let mut out = [0u32; badger_rpi::mailbox::MAX_MAILBOX_WORDS];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = unsafe { read_volatile(core::ptr::addr_of!((*slot_ptr).words[i])) };
        }
        *msg = badger_rpi::MailboxMessage::from_raw_words(out);

        let code = msg.response_code();
        if code != CODE_RESPONSE_OK {
            return Err(badger_rpi::MailboxFault::FirmwareRejected(code));
        }
        Ok(())
    }
}

/// Linear VideoCore HDMI framebuffer implementing [`Framebuffer`] with automatic RGB/BGR channel
/// conversion and optional double-buffered page selection.
struct VideoCoreHdmiFb {
    base: *mut u32,
    width: u32,
    height: u32,
    stride: u32,
    pixel_order: PixelOrder,
    page_offset_words: usize,
}

impl VideoCoreHdmiFb {
    const fn new(info: HdmiFramebufferInfo) -> Self {
        Self {
            base: info.arm_phys_addr() as usize as *mut u32,
            width: info.width(),
            height: info.height(),
            stride: info.stride_pixels(),
            pixel_order: info.pixel_order(),
            page_offset_words: 0,
        }
    }

    fn select_page(&mut self, info: HdmiFramebufferInfo, page: u32) {
        self.page_offset_words = (info.page_offset_bytes(page) / 4) as usize;
    }

    #[inline(always)]
    const fn encode(self_order: PixelOrder, color: Color) -> u32 {
        match self_order {
            PixelOrder::Bgr => color.raw() | 0xFF00_0000,
            PixelOrder::Rgb => {
                0xFF00_0000
                    | ((color.blue() as u32) << 16)
                    | ((color.green() as u32) << 8)
                    | (color.red() as u32)
            }
        }
    }

    #[inline(always)]
    const fn decode(self_order: PixelOrder, raw: u32) -> Color {
        match self_order {
            PixelOrder::Bgr => Color::from_argb_u32(raw | 0xFF00_0000),
            PixelOrder::Rgb => Color::rgb(
                (raw & 0xFF) as u8,
                ((raw >> 8) & 0xFF) as u8,
                ((raw >> 16) & 0xFF) as u8,
            ),
        }
    }
}

impl Framebuffer for VideoCoreHdmiFb {
    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = self.page_offset_words + (y as usize) * (self.stride as usize) + (x as usize);
        let encoded = Self::encode(self.pixel_order, color);
        // SAFETY: `(x, y)` is bounds-checked against the VideoCore-allocated framebuffer geometry.
        unsafe {
            write_volatile(self.base.add(idx), encoded);
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        if x >= self.width || y >= self.height {
            return Color::TRANSPARENT;
        }
        let idx = self.page_offset_words + (y as usize) * (self.stride as usize) + (x as usize);
        // SAFETY: `(x, y)` is bounds-checked against the VideoCore-allocated framebuffer geometry.
        let raw = unsafe { read_volatile(self.base.add(idx)) };
        Self::decode(self.pixel_order, raw)
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let bounds = Rect::new(0, 0, self.width, self.height).intersect(rect);
        if bounds.is_empty() || color.alpha() == 0 {
            return;
        }
        if color.alpha() < 255 {
            for py in bounds.y()..bounds.bottom() {
                for px in bounds.x()..bounds.right() {
                    self.blend_pixel(px, py, color);
                }
            }
            return;
        }
        let encoded = Self::encode(self.pixel_order, color);
        let stride = self.stride as usize;
        for py in bounds.y()..bounds.bottom() {
            let row_base = self.page_offset_words + (py as usize) * stride;
            for px in bounds.x()..bounds.right() {
                // SAFETY: `bounds` is strictly clipped to `(width, height)`.
                unsafe {
                    write_volatile(self.base.add(row_base + px as usize), encoded);
                }
            }
        }
    }
}

#[cfg(feature = "uart-input")]
fn translate_uart_byte(byte: u8) -> Option<ConsoleInput> {
    match byte {
        b'a' | b'A' | b'h' => Some(ConsoleInput::Left),
        b'd' | b'D' | b'l' => Some(ConsoleInput::Right),
        b'w' | b'W' | b'k' => Some(ConsoleInput::Up),
        b's' | b'S' | b'j' => Some(ConsoleInput::Down),
        b'\r' | b'\n' | b' ' => Some(ConsoleInput::Confirm),
        0x1B | b'q' | b'Q' => Some(ConsoleInput::MenuBack),
        b'?' => Some(ConsoleInput::ToggleHelp),
        _ => None,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn kmain() -> ! {
    let profile = BoardProfile::pi_zero();
    let mut uart = Bcm2835Uart0::new(profile.uart0_base());
    uart.init();
    let _ = writeln!(
        uart,
        "[badger-rpi-zero] booting {} (Badger Arcade TV Desktop)",
        profile.model()
    );

    let mut slot_mbox = StaticSlotMailbox::new(&profile, 1_000_000);

    // Default to 640x360 double-buffered (exact 2x integer hardware scale to 720p TV via VideoCore
    // HVS, 4x fewer CPU pixels for smooth ARMv6 gameplay). Opt into 540p or 720p via Cargo features.
    let (primary_req, fallback_req) = if cfg!(feature = "fb-720p") {
        (
            HdmiFramebufferRequest::tv_720p_double_buffered(),
            HdmiFramebufferRequest::tv_720p(),
        )
    } else if cfg!(feature = "fb-540p") {
        (
            HdmiFramebufferRequest::tv_540p_double_buffered(),
            HdmiFramebufferRequest::tv_360p(),
        )
    } else {
        (
            HdmiFramebufferRequest::tv_360p_double_buffered(),
            HdmiFramebufferRequest::tv_360p(),
        )
    };
    let fb_info = {
        let mut display = VideoCoreDisplay::new(&mut slot_mbox, 0);
        match display.allocate(primary_req) {
            Ok(info) => info,
            Err(_) => match display.allocate(fallback_req) {
                Ok(info) => info,
                Err(err) => {
                    let _ = writeln!(
                        uart,
                        "[badger-rpi-zero] HDMI framebuffer init failed: {err}"
                    );
                    loop {
                        core::hint::spin_loop();
                    }
                }
            },
        }
    };

    enable_armv6_icache_and_branch_pred();
    let _ = writeln!(
        uart,
        "[badger-rpi-zero] ARM1176 L1 I-cache + branch prediction enabled"
    );

    // Power on the BCM2835 DWC2 USB-OTG controller via VideoCore before probing USB gamepads.
    {
        let mut fw = FirmwareQueries::new(&mut slot_mbox, 0);
        match fw.set_power_state(PowerDeviceId::UsbHcd, PowerState::On) {
            Ok(state) => {
                let _ = writeln!(uart, "[badger-rpi-zero] USB HCD power state={state:#x}");
            }
            Err(err) => {
                let _ = writeln!(uart, "[badger-rpi-zero] USB HCD power-on note: {err}");
            }
        }
    }
    let mut display = VideoCoreDisplay::new(slot_mbox, 0);

    let _ = writeln!(
        uart,
        "[badger-rpi-zero] HDMI ready: {}x{} (virtual_h={}, pitch={}B, phys={:#010x}, order={:?})",
        fb_info.width(),
        fb_info.height(),
        fb_info.virtual_height(),
        fb_info.pitch_bytes(),
        fb_info.arm_phys_addr(),
        fb_info.pixel_order(),
    );

    let mut fb = VideoCoreHdmiFb::new(fb_info);
    let mut session = ConsoleSession::new();
    let compositor = ConsoleCompositor::new();
    let mut clock = Bcm2835Clock::new();
    let mut active_page: u32 = 0;
    let mut double_buffered = fb_info.is_double_buffered();

    // Probe DWC2 Micro-USB OTG port for an attached USB HID gamepad (non-fatal if absent).
    let usb_bus = Bcm2835Mmio::with_aperture(BCM2835_USB_BASE, DWC2_MMIO_SPAN);
    let mut gamepad = Dwc2GamepadDriver::new(Dwc2Host::new(usb_bus, Bcm2835DelayClock, 50_000));
    match gamepad.init_and_probe() {
        Ok(snpsid) => {
            session.set_connected_gamepads(0b0001);
            let _ = writeln!(
                uart,
                "[badger-rpi-zero] USB HID gamepad ready (DWC2 GSNPSID={snpsid:#010x})"
            );
        }
        Err(err) => {
            let _ = writeln!(uart, "[badger-rpi-zero] USB gamepad skipped: {err}");
        }
    }

    // Render initial Badger Arcade TV Desktop frame immediately.
    compositor.render(&session, &mut fb);
    let _ = session.take_dirty();
    let _ = writeln!(uart, "[badger-rpi-zero] Badger Arcade rendered");

    let mut last_usb_poll_ms: u64 = 0;
    let mut last_hotplug_ms: u64 = 0;
    loop {
        #[cfg(feature = "uart-input")]
        while let Some(byte) = uart.try_read_byte() {
            if let Some(input) = translate_uart_byte(byte) {
                let _ = session.handle_input(input);
            }
        }

        let now_ms = clock.now_ms();
        if now_ms.saturating_sub(last_hotplug_ms) >= 250 {
            last_hotplug_ms = now_ms;
            if gamepad.check_hotplug() {
                if gamepad.is_connected() {
                    session.set_connected_gamepads(0b0001);
                    let _ = writeln!(uart, "[badger-rpi-zero] USB HID gamepad hot-plugged");
                } else {
                    session.set_connected_gamepads(0);
                    let _ = writeln!(uart, "[badger-rpi-zero] USB HID gamepad disconnected");
                }
            }
        }

        if gamepad.is_connected() && now_ms.saturating_sub(last_usb_poll_ms) >= 8 {
            last_usb_poll_ms = now_ms;
            if let Ok(Some(pad_state)) = gamepad.poll_gamepad() {
                let _ = session.handle_input(ConsoleInput::Gamepad(pad_state));
            }
        }

        let _ = session.tick(now_ms);

        if session.take_dirty() {
            if double_buffered {
                let back_page = active_page ^ 1;
                let target_y = back_page * fb_info.height();
                fb.select_page(fb_info, back_page);
                compositor.render(&session, &mut fb);
                armv6_dsb();
                if matches!(
                    display.set_virtual_offset(0, target_y),
                    Ok((_, out_y)) if out_y == target_y
                ) {
                    active_page = back_page;
                } else {
                    double_buffered = false;
                    active_page = 0;
                    fb.select_page(fb_info, 0);
                    compositor.render(&session, &mut fb);
                    armv6_dsb();
                }
            } else {
                compositor.render(&session, &mut fb);
                armv6_dsb();
            }
        } else {
            core::hint::spin_loop();
        }
    }
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    let mut uart = Bcm2835Uart0::new(BoardProfile::pi_zero().uart0_base());
    let _ = writeln!(uart, "[badger-rpi-zero] PANIC: {info}");
    loop {
        core::hint::spin_loop();
    }
}
