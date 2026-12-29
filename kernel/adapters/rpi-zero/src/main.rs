//! Bare-metal Raspberry Pi Zero Rev 1.3 (`BCM2835`, 32-bit ARMv6) kernel adapter for Badger OS.
//!
//! Boots directly from `kernel.img` at `0x0000_8000`, negotiates a 32-bpp HDMI framebuffer via the
//! VideoCore Property Tag Mailbox (`badger-rpi`), and renders the hardware-blind PlayStation-style
//! Console Desktop (`badger-console`) to the connected TV.

#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::fmt::{self, Write};
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};

use badger_compositor::{Color, Framebuffer, Rect};
use badger_console::{ConsoleCompositor, ConsoleInput, ConsoleSession};
use badger_dma::{CacheCoherency, DmaAddress, DmaDirection, DmaFault};
use badger_rpi::{
    BcmBusAliasMap, BoardProfile, HdmiFramebufferInfo, HdmiFramebufferRequest, PixelOrder,
    PropertyMailbox, RpiMmioBus, VideoCoreDisplay, VideoCoreMailbox,
};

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
}

impl Bcm2835Mmio {
    const fn new(base: u64) -> Self {
        Self {
            base: base as usize,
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
        0x100
    }
}

/// ARMv6 barrier-backed cache coherency shim for VideoCore Mailbox DMA handoffs.
struct Bcm2835Cache;

impl CacheCoherency for Bcm2835Cache {
    fn prepare(
        &mut self,
        _addr: DmaAddress,
        _len: usize,
        _dir: DmaDirection,
    ) -> Result<(), DmaFault> {
        armv6_dsb();
        Ok(())
    }

    fn finish(
        &mut self,
        _addr: DmaAddress,
        _len: usize,
        _dir: DmaDirection,
    ) -> Result<(), DmaFault> {
        armv6_dsb();
        Ok(())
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

/// Mailbox wrapper that copies each [`badger_rpi::MailboxMessage`] into `MAILBOX_SLOT` so the
/// VideoCore firmware always receives a valid 16-byte-aligned physical RAM address.
struct StaticSlotMailbox<B, M, C> {
    inner: VideoCoreMailbox<B, M, C>,
}

impl<B, M, C> StaticSlotMailbox<B, M, C> {
    const fn new(inner: VideoCoreMailbox<B, M, C>) -> Self {
        Self { inner }
    }
}

impl<B: RpiMmioBus, M: badger_rpi::BusAddressMap, C: CacheCoherency> PropertyMailbox
    for StaticSlotMailbox<B, M, C>
{
    fn call(
        &mut self,
        _phys_addr: u64,
        msg: &mut badger_rpi::MailboxMessage,
    ) -> Result<(), badger_rpi::MailboxFault> {
        // SAFETY: Single-core ARM1176JZF-S with IRQs disabled; exclusive access to MAILBOX_SLOT.
        let slot_ptr = core::ptr::addr_of_mut!(MAILBOX_SLOT);
        let slot_phys = slot_ptr as usize as u64;
        unsafe {
            (*slot_ptr).words.copy_from_slice(msg.words());
        }
        // Transfer directly in MAILBOX_SLOT via raw pointer cast to MailboxMessage layout.
        let result = {
            let slot_msg = unsafe { &mut *(slot_ptr as *mut badger_rpi::MailboxMessage) };
            self.inner.call(slot_phys, slot_msg)
        };
        if result.is_ok() {
            *msg = badger_rpi::MailboxMessage::from_raw_words(unsafe { (*slot_ptr).words });
        }
        result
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

fn translate_uart_byte(byte: u8) -> Option<ConsoleInput> {
    match byte {
        b'a' | b'A' | b'h' => Some(ConsoleInput::Left),
        b'd' | b'D' | b'l' => Some(ConsoleInput::Right),
        b'w' | b'W' | b'k' => Some(ConsoleInput::Up),
        b's' | b'S' | b'j' => Some(ConsoleInput::Down),
        b'\r' | b'\n' | b' ' => Some(ConsoleInput::Confirm),
        0x1B | b'q' | b'Q' => Some(ConsoleInput::MenuBack),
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
        "[badger-rpi-zero] booting {} (PlayStation Console Desktop)",
        profile.model()
    );

    let mbox_bus = Bcm2835Mmio::new(profile.mailbox_base());
    let bus_map = BcmBusAliasMap::new(profile.dma_bus_alias());
    let raw_mbox = VideoCoreMailbox::new(mbox_bus, bus_map, Bcm2835Cache, 1_000_000);
    let slot_mbox = StaticSlotMailbox::new(raw_mbox);
    let mut display = VideoCoreDisplay::new(slot_mbox, 0);

    // Prefer double-buffered 720p HDMI for crisp TV visuals; fall back to single-buffered 720p.
    let fb_info = match display.allocate(HdmiFramebufferRequest::tv_720p_double_buffered()) {
        Ok(info) => info,
        Err(_) => match display.allocate(HdmiFramebufferRequest::tv_720p()) {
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
    };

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

    // Render initial PlayStation Console Desktop frame immediately.
    compositor.render(&session, &mut fb);
    let _ = session.take_dirty();
    let _ = writeln!(
        uart,
        "[badger-rpi-zero] PlayStation Desktop rendered (UART keys: a/d=tile, Enter=play, q/Esc=menu)"
    );

    loop {
        while let Some(byte) = uart.try_read_byte() {
            if let Some(input) = translate_uart_byte(byte) {
                let _ = session.handle_input(input);
            }
        }

        let now_ms = clock.now_ms();
        let _ = session.tick(now_ms);

        if session.take_dirty() {
            if fb_info.is_double_buffered() {
                let back_page = active_page ^ 1;
                fb.select_page(fb_info, back_page);
                compositor.render(&session, &mut fb);
                armv6_dsb();
                if display
                    .set_virtual_offset(0, back_page * fb_info.height())
                    .is_ok()
                {
                    active_page = back_page;
                }
            } else {
                compositor.render(&session, &mut fb);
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
