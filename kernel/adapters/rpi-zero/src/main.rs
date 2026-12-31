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

use badger_abi::PcmRingBuffer;
use badger_compositor::{Color, Font, Framebuffer, Rect, SystemFont};
use badger_console::{
    ConsoleCompositor, ConsoleGameStore, ConsoleInput, ConsoleMode, ConsoleSession,
    ConsoleSettings, ConsoleStatusBar, RenderDirty, UsbLinkSpeed, UsbPollDiag,
};
use badger_rpi::{
    find_mbr_partition, hdmi_audio, BcmEmmc, BcmHdmiAudio, BoardProfile, BoundedSd, ClockId,
    DmaChannelId, DmaControlBlock, FirmwareQueries, HdmiAudioConfig, HdmiAudioDmaRing,
    HdmiFramebufferInfo, HdmiFramebufferRequest, PixelOrder, PowerDeviceId, PowerState,
    PropertyMailbox, RpiMmioBus, SdBlockDevice, SdFault, VideoCoreDisplay, BADGER_STORE_MBR_TYPE,
    DEFAULT_720P60_PIXEL_CLOCK_HZ, HDMI_AUDIO_HALF_WORDS, HDMI_AUDIO_RING_SEGMENTS,
};
use badger_store::{
    BlockDevice as StoreBlockDevice, BlockId, DeviceFault, LogStore, ObjectStore, StoreFault,
    SuperblockFault, BLOCK_SIZE, LOG_START_BLOCK,
};
use badger_usb_dwc2::{
    Dwc2Clock, Dwc2DmaBuffer, Dwc2Fault, Dwc2GamepadDriver, Dwc2Host, Dwc2Speed, BCM2835_USB_BASE,
    DWC2_MMIO_SPAN, MAX_DWC2_GAMEPADS,
};

/// Build version stamped at compile time by `cargo xtask build-rpi-zero` (e.g. `V0.1.0-84E107E`).
const BUILD_VERSION: &str = match option_env!("BADGER_ARCADE_BUILD") {
    Some(v) => v,
    None => concat!("V", env!("CARGO_PKG_VERSION")),
};

global_asm!(
    r#"
    .section .text.boot, "ax"
    .global _start
    .arm
_start:
    /* Disable IRQ & FIQ on ARM1176JZF-S (ARMv6). */
    cpsid if

    /* Install ARMv6 exception vector table at 0x0000_0000..0x0000_0040 (16 words). */
    ldr r0, =__armv6_vectors
    mov r1, #0
    mov r2, #16
0:
    ldr r3, [r0], #4
    str r3, [r1], #4
    subs r2, r2, #1
    bne 0b

    /* Set up the 16 KiB IRQ stack (mode 0x12) and 256 KiB SVC stack (mode 0x13). */
    cps #0x12
    ldr sp, =__irq_stack_top
    cps #0x13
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

    .balign 4
__armv6_vectors:
    ldr pc, [pc, #0x18]
    ldr pc, [pc, #0x18]
    ldr pc, [pc, #0x18]
    ldr pc, [pc, #0x18]
    ldr pc, [pc, #0x18]
    ldr pc, [pc, #0x18]
    ldr pc, [pc, #0x18]
    ldr pc, [pc, #0x18]
    .word _start
    .word exc_undef
    .word exc_svc
    .word exc_pabt
    .word exc_dabt
    .word exc_undef
    .word exc_irq
    .word exc_fiq

    .global exc_undef
exc_undef:
    mov r0, #1
    b exc_common

    .global exc_svc
exc_svc:
    mov r0, #2
    b exc_common

    .global exc_pabt
exc_pabt:
    mov r0, #3
    b exc_common

    .global exc_dabt
exc_dabt:
    mov r0, #4
    b exc_common

    .global exc_irq
exc_irq:
    sub lr, lr, #4
    stmfd sp!, {{r0-r3, r12, lr}}
    bl armv6_irq_dispatch
    ldmfd sp!, {{r0-r3, r12, pc}}^

    .global exc_fiq
exc_fiq:
    mov r0, #6
    b exc_common

exc_common:
    cpsid if
    mov r1, lr
    mrc p15, 0, r2, c5, c0, 0
    cmp r0, #3
    mrceq p15, 0, r2, c5, c0, 1
    mrc p15, 0, r3, c6, c0, 0
    ldr sp, =__stack_top
    sub sp, sp, #4096
    bic sp, sp, #7
    bl armv6_exception_handler
3:
    wfe
    b 3b
    "#
);

/// BCM2835 System Timer lower 32-bit free-running microsecond counter (`CLO`).
const BCM2835_SYSTIMER_CLO: usize = 0x2000_3004;

/// BCM2835 ARM Interrupt Controller (`0x2000_B200`) GPU IRQ 0..=31 mask/unmask bridge.
struct Bcm2835IrqController;

impl Bcm2835IrqController {
    const ENABLE_IRQS_1: usize = 0x2000_B210;
    const DISABLE_IRQS_1: usize = 0x2000_B21C;

    fn enable_gpu_irq_1(irq: u32) {
        if irq < 32 {
            // SAFETY: Valid BCM2835 Interrupt Controller `ENABLE_IRQS_1` MMIO register.
            unsafe { write_volatile(Self::ENABLE_IRQS_1 as *mut u32, 1u32 << irq) };
        }
    }

    fn disable_gpu_irq_1(irq: u32) {
        if irq < 32 {
            // SAFETY: Valid BCM2835 Interrupt Controller `DISABLE_IRQS_1` MMIO register.
            unsafe { write_volatile(Self::DISABLE_IRQS_1 as *mut u32, 1u32 << irq) };
        }
    }
}

/// Lock-free SPSC PCM ring capacity (`8192` frames ≈ `170 ms` at 48 kHz) decoupling the main
/// render/simulation loop from the 16 ms BCM2835 HDMI audio DMA interrupt.
const HDMI_AUDIO_PCM_RING_FRAMES: usize = 8192;

/// Target producer lead in [`HDMI_AUDIO_PCM_RING`] (`3840` frames = `80 ms` = 5 DMA segments at
/// 48 kHz), absorbing full-frame renders and SD saves without underrunning.
const HDMI_AUDIO_TARGET_LEAD_FRAMES: usize = 3840;

/// Lock-free SPSC stereo PCM ring shared between the main loop (producer) and DMA5 IRQ (consumer).
static HDMI_AUDIO_PCM_RING: PcmRingBuffer<HDMI_AUDIO_PCM_RING_FRAMES> = PcmRingBuffer::new();

type RpiHdmiAudio = BcmHdmiAudio<Bcm2835Mmio, Bcm2835Mmio, Bcm2835Mmio, StaticHdmiAudioRing>;

/// IRQ-owned BCM2835 HDMI audio driver slot (written only with IRQs masked, serviced exclusively
/// inside [`armv6_irq_dispatch`]).
static mut HDMI_AUDIO_IRQ_DRIVER: Option<RpiHdmiAudio> = None;

/// Handle representing an active IRQ-driven HDMI audio stream on BCM2835.
struct IrqHdmiAudio {
    irq_num: u32,
}

impl IrqHdmiAudio {
    /// Hands exclusive ownership of `audio` to [`HDMI_AUDIO_IRQ_DRIVER`] while IRQs are masked,
    /// enables its BCM2835 GPU IRQ line, and unmasks ARMv6 IRQs (`cpsie i`).
    fn install(audio: RpiHdmiAudio) -> Self {
        let irq_num = audio.dma_irq_number();
        // SAFETY: IRQs are masked before `install`; driver moves to IRQ-exclusive storage before
        // unmasking DMA completion IRQ and ARMv6 IRQs.
        unsafe {
            *core::ptr::addr_of_mut!(HDMI_AUDIO_IRQ_DRIVER) = Some(audio);
        }
        Bcm2835IrqController::enable_gpu_irq_1(irq_num);
        // SAFETY: `SP_irq` and `HDMI_AUDIO_IRQ_DRIVER` are initialized; only DMA IRQ is unmasked.
        unsafe {
            asm!("cpsie i", options(nomem, nostack, preserves_flags));
        }
        Self { irq_num }
    }

    const fn irq_num(&self) -> u32 {
        self.irq_num
    }

    /// Tops up [`HDMI_AUDIO_PCM_RING`] from `source` up to [`HDMI_AUDIO_TARGET_LEAD_FRAMES`].
    fn feed(&self, source: &mut dyn badger_abi::AudioSource) {
        let _ = HDMI_AUDIO_PCM_RING.push_from_source(source, HDMI_AUDIO_TARGET_LEAD_FRAMES);
    }

    /// Masks IRQs, disables the DMA IRQ line, and stops the HDMI audio DMA channel cleanly.
    fn stop(self) {
        // SAFETY: Mask IRQs before reclaiming exclusive access to `HDMI_AUDIO_IRQ_DRIVER`.
        unsafe {
            asm!("cpsid if", options(nomem, nostack, preserves_flags));
        }
        Bcm2835IrqController::disable_gpu_irq_1(self.irq_num);
        // SAFETY: IRQs are masked; exclusive access to `HDMI_AUDIO_IRQ_DRIVER` is restored.
        if let Some(audio) = unsafe { (*core::ptr::addr_of_mut!(HDMI_AUDIO_IRQ_DRIVER)).as_mut() } {
            audio.stop();
        }
    }
}

/// ARMv6 IRQ dispatcher invoked from `exc_irq` on the dedicated 16 KiB IRQ stack (IRQs masked by
/// hardware during execution). Drains [`HDMI_AUDIO_PCM_RING`] into completed 16 ms DMA segments.
#[no_mangle]
extern "C" fn armv6_irq_dispatch() {
    // SAFETY: Exclusively accessed by the non-reentrant ARMv6 IRQ handler once enabled.
    let slot = unsafe { &mut *core::ptr::addr_of_mut!(HDMI_AUDIO_IRQ_DRIVER) };
    if let Some(audio) = slot.as_mut() {
        let mut reader = HDMI_AUDIO_PCM_RING.reader();
        let _ = audio.service_irq(&mut reader);
    }
}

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

/// ARM1176JZF-S L1 D-cache line size in bytes.
const ARMV6_DCACHE_LINE: usize = 32;

/// Cleans (writes back) every L1 D-cache line covering `[addr, addr + len)` to RAM so a DMA
/// master (VideoCore mailbox, DWC2 Internal DMA) observes the CPU's latest writes.
fn armv6_dcache_clean_range(addr: usize, len: usize) {
    let mut line = addr & !(ARMV6_DCACHE_LINE - 1);
    let end = addr + len;
    while line < end {
        // SAFETY: CP15 c7,c10,1 "Clean D-cache line by MVA" only writes back cached data.
        unsafe {
            asm!("mcr p15, 0, {a}, c7, c10, 1", a = in(reg) line as u32, options(nostack, preserves_flags));
        }
        line += ARMV6_DCACHE_LINE;
    }
    armv6_dsb();
}

/// Invalidates every L1 D-cache line covering `[addr, addr + len)` so subsequent CPU reads fetch
/// DMA-written bytes from RAM. Callers must pass a cache-line aligned, line-sized buffer.
fn armv6_dcache_invalidate_range(addr: usize, len: usize) {
    armv6_dsb();
    let mut line = addr & !(ARMV6_DCACHE_LINE - 1);
    let end = addr + len;
    while line < end {
        // SAFETY: CP15 c7,c6,1 "Invalidate D-cache line by MVA"; the targeted DMA slots are
        // 32-byte aligned and padded so no unrelated dirty data shares these lines.
        unsafe {
            asm!("mcr p15, 0, {a}, c7, c6, 1", a = in(reg) line as u32, options(nostack, preserves_flags));
        }
        line += ARMV6_DCACHE_LINE;
    }
    armv6_dsb();
}

/// Number of 1 MiB sections in the ARMv6 L1 translation table (full 4 GiB address space).
const ARMV6_SECTION_COUNT: usize = 4096;
/// First 1 MiB section of the BCM2835 peripheral window (`0x2000_0000`).
const BCM2835_PERIPHERAL_SECTION: usize = 0x200;

/// ARMv6 (`SCTLR.XP = 1`) section descriptor attribute bits.
const SECT_TYPE: u32 = 0b10;
const SECT_B: u32 = 1 << 2;
const SECT_C: u32 = 1 << 3;
const SECT_XN: u32 = 1 << 4;
const SECT_AP_RW: u32 = 0b11 << 10;
/// Normal memory, inner/outer write-back (ARM RAM, code, stack, `.bss`).
const SECT_NORMAL_WB: u32 = SECT_TYPE | SECT_AP_RW | SECT_C | SECT_B;
/// Normal memory, write-through (HDMI framebuffer: cached reads, writes always reach SDRAM).
const SECT_NORMAL_WT: u32 = SECT_TYPE | SECT_AP_RW | SECT_C | SECT_XN;
/// Strongly-ordered, execute-never (BCM2835 peripherals; same semantics as MMU-off accesses).
const SECT_STRONGLY_ORDERED: u32 = SECT_TYPE | SECT_AP_RW | SECT_XN;

/// 16 KiB-aligned flat identity-mapped ARMv6 L1 section table.
#[repr(C, align(16384))]
struct Armv6SectionTable {
    entries: [u32; ARMV6_SECTION_COUNT],
}

static mut ARMV6_SECTION_TABLE: Armv6SectionTable = Armv6SectionTable {
    entries: [0; ARMV6_SECTION_COUNT],
};

/// Enables the ARM1176JZF-S MMU with a flat 1:1 section map, the L1 Data Cache (`SCTLR.C`), the
/// L1 Instruction Cache (`SCTLR.I`) and Branch Prediction (`SCTLR.Z`).
///
/// Without the D-cache every stack spill, compositor table lookup, and sprite read hits uncached
/// SDRAM, making the ARMv6 core several times slower. Coherency is preserved by:
/// - BCM2835 peripherals mapped strongly-ordered (identical to the MMU-off behaviour),
/// - the HDMI framebuffer mapped write-through (VideoCore scanout always sees every store),
/// - explicit D-cache clean/invalidate around the mailbox and DWC2 DMA slots.
fn enable_armv6_mmu_and_caches(fb_info: HdmiFramebufferInfo) {
    let fb_start = fb_info.arm_phys_addr() as usize;
    let fb_bytes = (fb_info.pitch_bytes() as usize) * (fb_info.virtual_height() as usize);
    let fb_first_section = fb_start >> 20;
    let fb_end_section = (fb_start + fb_bytes + 0x000F_FFFF) >> 20;

    let table = core::ptr::addr_of_mut!(ARMV6_SECTION_TABLE);
    for section in 0..ARMV6_SECTION_COUNT {
        let attrs = if section >= BCM2835_PERIPHERAL_SECTION {
            SECT_STRONGLY_ORDERED
        } else if (fb_first_section..fb_end_section).contains(&section) {
            SECT_NORMAL_WT
        } else {
            SECT_NORMAL_WB
        };
        // SAFETY: Single-core boot path with MMU/D-cache still off; exclusive table access.
        unsafe {
            write_volatile(
                core::ptr::addr_of_mut!((*table).entries[section]),
                ((section as u32) << 20) | attrs,
            );
        }
    }
    armv6_dsb();

    let ttbr0 = table as usize as u32;
    // SAFETY: Standard ARM1176JZF-S MMU bring-up: invalidate caches/BTAC/TLB, program TTBCR,
    // TTBR0 and DACR (domain 0 = client), then set SCTLR.M|C|Z|I|XP. The identity map keeps the
    // currently executing code at the same address across the switch.
    unsafe {
        let zero: u32 = 0;
        asm!(
            "mcr p15, 0, {z}, c7, c6, 0",
            "mcr p15, 0, {z}, c7, c5, 0",
            "mcr p15, 0, {z}, c7, c5, 6",
            "mcr p15, 0, {z}, c8, c7, 0",
            "mcr p15, 0, {z}, c7, c10, 4",
            "mcr p15, 0, {z}, c2, c0, 2",
            "mcr p15, 0, {ttb}, c2, c0, 0",
            "mcr p15, 0, {dacr}, c3, c0, 0",
            "mcr p15, 0, {z}, c7, c5, 4",
            z = in(reg) zero,
            ttb = in(reg) ttbr0,
            dacr = in(reg) 0x5555_5555_u32,
            options(nostack, preserves_flags)
        );
        let mut sctlr: u32;
        asm!("mrc p15, 0, {r}, c1, c0, 0", r = out(reg) sctlr, options(nostack, preserves_flags));
        sctlr |= (1 << 0) | (1 << 2) | (1 << 11) | (1 << 12) | (1 << 23);
        asm!(
            "mcr p15, 0, {r}, c1, c0, 0",
            "mcr p15, 0, {z}, c7, c5, 4",
            r = in(reg) sctlr,
            z = in(reg) zero,
            options(nostack, preserves_flags)
        );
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

/// Thin adapter bridging any partition-confined [`SdBlockDevice`] to `badger-store`'s
/// hardware-blind [`StoreBlockDevice`] contract (`R10`, `R12`).
struct SdStoreDevice<S> {
    sd: S,
}

impl<S> SdStoreDevice<S> {
    const fn new(sd: S) -> Self {
        Self { sd }
    }
}

fn map_sd_fault(fault: SdFault) -> DeviceFault {
    match fault {
        SdFault::OutOfRange { sector, capacity } => DeviceFault::OutOfBounds {
            block: BlockId::new(sector),
            limit: capacity,
        },
        SdFault::ReadOnly => DeviceFault::ReadOnly,
        SdFault::Timeout => DeviceFault::Timeout,
        SdFault::HardwareError(_) | SdFault::UnsupportedCard => DeviceFault::IoError,
    }
}

impl<S: SdBlockDevice> StoreBlockDevice for SdStoreDevice<S> {
    fn block_count(&self) -> u64 {
        self.sd.sector_count()
    }

    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.sd.read_sector(id.raw(), buf).map_err(map_sd_fault)
    }

    fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.sd.write_sector(id.raw(), buf).map_err(map_sd_fault)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        self.sd.flush().map_err(map_sd_fault)
    }
}

/// Capacity (in 512-byte blocks) of the Pi Zero `badger-store` in-RAM log index (`128 KiB` store,
/// up to `16` independent per-game save roots, automatic crash-safe A/B GC).
const RPI_GAME_STORE_BLOCKS: usize = 256;
const RPI_GAME_STORE_BATCH: usize = 8;
const RPI_GAME_STORE_ROOTS: usize = 16;
const RPI_GAME_STORE_PINS: usize = 4;

type RpiGameLogStore = LogStore<
    SdStoreDevice<BoundedSd<BcmEmmc<Bcm2835Mmio>>>,
    RPI_GAME_STORE_BLOCKS,
    RPI_GAME_STORE_BATCH,
    RPI_GAME_STORE_ROOTS,
    RPI_GAME_STORE_PINS,
>;

fn open_or_format_sd_store(
    profile: &BoardProfile,
    uart: &mut Bcm2835Uart0,
) -> Option<RpiGameLogStore> {
    let sd_bus = Bcm2835Mmio::with_aperture(profile.emmc_base(), 0x100);
    let mut emmc = match BcmEmmc::init(sd_bus, 0x0010_0000, 100_000) {
        Ok(dev) => dev,
        Err(err) => {
            let _ = writeln!(uart, "[badger-rpi-zero] SD EMMC init skipped: {err}");
            return None;
        }
    };
    let part = match find_mbr_partition(&mut emmc, BADGER_STORE_MBR_TYPE) {
        Ok(p) => p,
        Err(err) => {
            let _ = writeln!(
                uart,
                "[badger-rpi-zero] no badger-store MBR partition (type 0xBA): {err}"
            );
            return None;
        }
    };
    let max_sectors = (RPI_GAME_STORE_BLOCKS as u64) + LOG_START_BLOCK.raw();
    let bounded_sectors = part.sector_count().min(max_sectors);
    let dev = SdStoreDevice::new(BoundedSd::new(emmc, part.start_lba(), bounded_sectors));

    match RpiGameLogStore::mount(dev) {
        Ok(store) => {
            let _ = writeln!(
                uart,
                "[badger-rpi-zero] badger-store mounted (LBA {}, {} blocks, gen {})",
                part.start_lba(),
                bounded_sectors,
                store.stats().generation()
            );
            Some(store)
        }
        Err(StoreFault::Superblock(SuperblockFault::NoValidSuperblock)) => {
            // Re-init bounded device on the dedicated 0xBA partition and format fresh A/B superblocks.
            let sd_bus = Bcm2835Mmio::with_aperture(profile.emmc_base(), 0x100);
            let emmc = BcmEmmc::init(sd_bus, 0x0010_0000, 100_000).ok()?;
            let dev = SdStoreDevice::new(BoundedSd::new(emmc, part.start_lba(), bounded_sectors));
            match RpiGameLogStore::format(dev, 8) {
                Ok(store) => {
                    let _ = writeln!(
                        uart,
                        "[badger-rpi-zero] badger-store formatted (LBA {}, {} blocks)",
                        part.start_lba(),
                        bounded_sectors
                    );
                    Some(store)
                }
                Err(err) => {
                    let _ = writeln!(uart, "[badger-rpi-zero] badger-store format failed: {err}");
                    None
                }
            }
        }
        Err(err) => {
            let _ = writeln!(uart, "[badger-rpi-zero] badger-store mount skipped: {err}");
            None
        }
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
            let mut spins = 0u32;
            while (read_volatile((self.base + Self::FR) as *const u32) & Self::FR_TXFF) != 0 {
                if spins >= 100_000 {
                    return;
                }
                spins += 1;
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

/// 32-byte (ARM1176 cache-line) aligned static mailbox transfer buffer in RAM so VideoCore DMA
/// reads a stable physical address and D-cache maintenance never touches unrelated data.
#[repr(C, align(32))]
struct AlignedMailboxSlot {
    words: [u32; badger_rpi::mailbox::MAX_MAILBOX_WORDS],
}

static mut MAILBOX_SLOT: AlignedMailboxSlot = AlignedMailboxSlot {
    words: [0; badger_rpi::mailbox::MAX_MAILBOX_WORDS],
};

/// 64-byte aligned static DMA transfer buffer in RAM for DWC2 Internal DMA (`HCDMA`).
#[repr(C, align(64))]
struct AlignedDwc2DmaSlot {
    bytes: [u8; 256],
}

static mut DWC2_DMA_SLOT: AlignedDwc2DmaSlot = AlignedDwc2DmaSlot { bytes: [0; 256] };

/// Thin BCM2835 DWC2 Internal DMA buffer bridge implementing [`Dwc2DmaBuffer`] with strict
/// volatile accesses and ARMv6 `dsb` barriers over `DWC2_DMA_SLOT`.
struct StaticDwc2DmaBuf {
    dma_bus_alias: u32,
}

impl StaticDwc2DmaBuf {
    const fn new(profile: &BoardProfile) -> Self {
        Self {
            dma_bus_alias: profile.dma_bus_alias() as u32,
        }
    }
}

impl Dwc2DmaBuffer for StaticDwc2DmaBuf {
    fn capacity(&self) -> usize {
        256
    }

    fn bus_addr(&self) -> u32 {
        let phys = core::ptr::addr_of!(DWC2_DMA_SLOT) as usize as u32;
        phys | self.dma_bus_alias
    }

    fn write_from(&mut self, src: &[u8]) {
        // SAFETY: Single-core ARM1176 with IRQs disabled; exclusive access to DWC2_DMA_SLOT.
        let slot_ptr = core::ptr::addr_of_mut!(DWC2_DMA_SLOT);
        let n = src.len().min(256);
        for (i, &b) in src[..n].iter().enumerate() {
            unsafe {
                write_volatile(core::ptr::addr_of_mut!((*slot_ptr).bytes[i]), b);
            }
        }
        armv6_dcache_clean_range(slot_ptr as usize, 256);
    }

    fn read_into(&self, dst: &mut [u8]) {
        let slot_ptr = core::ptr::addr_of!(DWC2_DMA_SLOT);
        // Drop any stale L1 D-cache lines so the CPU observes the DWC2 DMA-written bytes.
        armv6_dcache_invalidate_range(slot_ptr as usize, 256);
        // SAFETY: Single-core ARM1176 with IRQs disabled; DWC2 DMA completed before CHHLTD.
        let n = dst.len().min(256);
        for (i, slot) in dst[..n].iter_mut().enumerate() {
            *slot = unsafe { read_volatile(core::ptr::addr_of!((*slot_ptr).bytes[i])) };
        }
    }
}

/// 32-byte aligned static cyclic DMA ring (4 control blocks + 4 × 12 KiB IEC 60958 buffers =
/// 128 ms total) feeding BCM2835 HDMI MAI audio (`DREQ 17`).
#[repr(C, align(32))]
struct AlignedHdmiAudioRing {
    cbs: [DmaControlBlock; HDMI_AUDIO_RING_SEGMENTS],
    halves: [[u32; HDMI_AUDIO_HALF_WORDS]; HDMI_AUDIO_RING_SEGMENTS],
}

static mut HDMI_AUDIO_RING: AlignedHdmiAudioRing = AlignedHdmiAudioRing {
    cbs: [DmaControlBlock::linear(0, 0, 0, 0); HDMI_AUDIO_RING_SEGMENTS],
    halves: [[0; HDMI_AUDIO_HALF_WORDS]; HDMI_AUDIO_RING_SEGMENTS],
};

/// Thin BCM2835 HDMI audio DMA ring bridge implementing [`HdmiAudioDmaRing`] with explicit
/// ARM1176 L1 D-cache cleaning before every DMA read.
struct StaticHdmiAudioRing {
    dma_bus_alias: u32,
}

impl StaticHdmiAudioRing {
    const fn new(profile: &BoardProfile) -> Self {
        Self {
            dma_bus_alias: profile.dma_bus_alias() as u32,
        }
    }
}

impl HdmiAudioDmaRing for StaticHdmiAudioRing {
    fn cb_bus_addr(&self, half: usize) -> u32 {
        let idx = half % HDMI_AUDIO_RING_SEGMENTS;
        // SAFETY: Pure address computation of static 32-byte-aligned control block.
        let phys = unsafe {
            core::ptr::addr_of!((*core::ptr::addr_of!(HDMI_AUDIO_RING)).cbs[idx]) as usize as u32
        };
        phys | self.dma_bus_alias
    }

    fn buf_bus_addr(&self, half: usize) -> u32 {
        let idx = half % HDMI_AUDIO_RING_SEGMENTS;
        // SAFETY: Pure address computation of static 32-byte-aligned sample ring segment.
        let phys = unsafe {
            core::ptr::addr_of!((*core::ptr::addr_of!(HDMI_AUDIO_RING)).halves[idx]) as usize as u32
        };
        phys | self.dma_bus_alias
    }

    fn write_cb(&mut self, half: usize, cb: DmaControlBlock) {
        let idx = half % HDMI_AUDIO_RING_SEGMENTS;
        // SAFETY: Single-core ARM1176 with IRQs disabled; CB written before DMA activation.
        unsafe {
            let dst = core::ptr::addr_of_mut!((*core::ptr::addr_of_mut!(HDMI_AUDIO_RING)).cbs[idx]);
            write_volatile(dst, cb);
            armv6_dcache_clean_range(dst as usize, core::mem::size_of::<DmaControlBlock>());
        }
    }

    fn write_half_words(&mut self, half: usize, offset_words: usize, words: &[u32]) {
        let idx = half % HDMI_AUDIO_RING_SEGMENTS;
        let end = offset_words.saturating_add(words.len());
        if end > HDMI_AUDIO_HALF_WORDS {
            return;
        }
        // SAFETY: Single-core ARM1176; caller only writes to completed/inactive DMA segments.
        unsafe {
            let base =
                core::ptr::addr_of_mut!((*core::ptr::addr_of_mut!(HDMI_AUDIO_RING)).halves[idx])
                    .cast::<u32>();
            core::ptr::copy_nonoverlapping(words.as_ptr(), base.add(offset_words), words.len());
        }
    }

    fn commit_half(&mut self, half: usize) {
        let idx = half % HDMI_AUDIO_RING_SEGMENTS;
        // SAFETY: Clean L1 D-cache lines for the refilled ring segment so BCM2835 DMA reads it.
        let addr = unsafe {
            core::ptr::addr_of!((*core::ptr::addr_of!(HDMI_AUDIO_RING)).halves[idx]) as usize
        };
        armv6_dcache_clean_range(addr, HDMI_AUDIO_HALF_WORDS * core::mem::size_of::<u32>());
    }
}

/// Saved visible HDMI framebuffer geometry so [`panic`] can render a visible red diagnostic bar
/// directly on the TV when no UART serial cable is attached.
static mut PANIC_FB: Option<HdmiFramebufferInfo> = None;

/// Hardware VideoCore Channel-8 [`PropertyMailbox`] bridge writing/reading `MAILBOX_SLOT` with
/// strict volatile accesses so LLVM LTO can never cache pre-DMA words across VideoCore handoffs.
struct StaticSlotMailbox {
    mbox_base: usize,
    dma_bus_alias: u32,
    timeout_us: u32,
}

impl StaticSlotMailbox {
    const fn new(profile: &BoardProfile, timeout_us: u32) -> Self {
        Self {
            mbox_base: profile.mailbox_base() as usize,
            dma_bus_alias: profile.dma_bus_alias() as u32,
            timeout_us,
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
        armv6_dcache_clean_range(
            slot_ptr as usize,
            core::mem::size_of::<AlignedMailboxSlot>(),
        );

        // Wait until write FIFO has space (bounded by real 1 MHz System Timer deadline).
        let write_start = Bcm2835Clock::read_lo();
        while (unsafe { read_volatile((self.mbox_base + mreg::MBOX_STATUS) as *const u32) }
            & mreg::STATUS_FULL)
            != 0
        {
            if Bcm2835Clock::read_lo().wrapping_sub(write_start) >= self.timeout_us {
                return Err(badger_rpi::MailboxFault::Timeout);
            }
            core::hint::spin_loop();
        }
        unsafe {
            write_volatile((self.mbox_base + mreg::MBOX_WRITE) as *mut u32, tagged);
        }

        // Wait for matching channel-8 response (bounded by real 1 MHz System Timer deadline).
        let read_start = Bcm2835Clock::read_lo();
        loop {
            while (unsafe { read_volatile((self.mbox_base + mreg::MBOX_STATUS) as *const u32) }
                & mreg::STATUS_EMPTY)
                != 0
            {
                if Bcm2835Clock::read_lo().wrapping_sub(read_start) >= self.timeout_us {
                    return Err(badger_rpi::MailboxFault::Timeout);
                }
                core::hint::spin_loop();
            }
            let reply = unsafe { read_volatile((self.mbox_base + mreg::MBOX_READ) as *const u32) };
            if reply == tagged {
                break;
            }
            if Bcm2835Clock::read_lo().wrapping_sub(read_start) >= self.timeout_us {
                return Err(badger_rpi::MailboxFault::Timeout);
            }
        }
        armv6_dcache_invalidate_range(
            slot_ptr as usize,
            core::mem::size_of::<AlignedMailboxSlot>(),
        );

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
        let x0 = bounds.x() as usize;
        let span = bounds.width() as usize;
        for py in bounds.y()..bounds.bottom() {
            let row_base = self.page_offset_words + (py as usize) * stride + x0;
            // SAFETY: `bounds` is strictly clipped to `(width, height)`, so the row span lies
            // inside the VideoCore-allocated (write-through mapped) framebuffer page. A plain
            // slice fill lets LLVM emit burst `stm` stores instead of one volatile `str` per
            // pixel; `armv6_dsb()` after each frame publishes the stores before scanout.
            let row = unsafe { core::slice::from_raw_parts_mut(self.base.add(row_base), span) };
            row.fill(encoded);
        }
    }
}

/// Capacity of the cached Write-Back RAM shadow framebuffer (`640×360` 32-bpp = 900 KiB).
const SHADOW_FB_PIXELS: usize = 640 * 360;

#[repr(C, align(64))]
struct AlignedShadowFb {
    pixels: [u32; SHADOW_FB_PIXELS],
}

static mut SHADOW_FB: AlignedShadowFb = AlignedShadowFb {
    pixels: [0; SHADOW_FB_PIXELS],
};

/// L1-cached Write-Back RAM shadow [`Framebuffer`] eliminating both live-scanout flicker
/// (offscreen clears never reach the TV) and per-pixel Write-Through SDRAM stalls on ARMv6.
struct ShadowHdmiFb {
    base: *mut u32,
    width: u32,
    height: u32,
    pixel_order: PixelOrder,
    dirty_min_y: u32,
    dirty_max_y: u32,
}

impl ShadowHdmiFb {
    fn try_for(info: HdmiFramebufferInfo) -> Option<Self> {
        let pixels = (info.width() as usize).checked_mul(info.height() as usize)?;
        if pixels > SHADOW_FB_PIXELS {
            return None;
        }
        let slot_ptr = core::ptr::addr_of_mut!(SHADOW_FB);
        // SAFETY: Single-core ARM1176 with IRQs disabled; exclusive owner of `SHADOW_FB`.
        let base = unsafe { core::ptr::addr_of_mut!((*slot_ptr).pixels) as *mut u32 };
        Some(Self {
            base,
            width: info.width(),
            height: info.height(),
            pixel_order: info.pixel_order(),
            dirty_min_y: u32::MAX,
            dirty_max_y: 0,
        })
    }

    #[inline(always)]
    fn mark_rows_dirty(&mut self, y0: u32, y1: u32) {
        if y0 < self.dirty_min_y {
            self.dirty_min_y = y0;
        }
        if y1 > self.dirty_max_y {
            self.dirty_max_y = y1;
        }
    }

    /// Presents the entire completed offscreen frame to `dst` using contiguous burst copies
    /// (`memcpy`) and clears the dirty row span.
    fn present_to(&mut self, dst: &VideoCoreHdmiFb) {
        self.dirty_min_y = 0;
        self.dirty_max_y = self.height;
        self.present_dirty_to(dst);
    }

    /// Presents only the dirty scanlines (`dirty_min_y..dirty_max_y`) to `dst` using contiguous
    /// burst copies (`memcpy`) and resets the dirty span.
    fn present_dirty_to(&mut self, dst: &VideoCoreHdmiFb) {
        if self.dirty_min_y >= self.dirty_max_y {
            return;
        }
        let y0 = self.dirty_min_y.min(self.height) as usize;
        let y1 = self.dirty_max_y.min(self.height) as usize;
        self.dirty_min_y = u32::MAX;
        self.dirty_max_y = 0;

        let w = self.width as usize;
        let dst_stride = dst.stride as usize;
        // SAFETY: Both buffers were validated against identical `(width, height)` geometry;
        // `dst` is mapped Write-Through and `armv6_dsb()` flushes the write buffer before scanout.
        unsafe {
            let dst_start = dst.base.add(dst.page_offset_words);
            if dst_stride == w {
                core::ptr::copy_nonoverlapping(
                    self.base.add(y0 * w),
                    dst_start.add(y0 * w),
                    (y1 - y0) * w,
                );
            } else {
                for y in y0..y1 {
                    core::ptr::copy_nonoverlapping(
                        self.base.add(y * w),
                        dst_start.add(y * dst_stride),
                        w,
                    );
                }
            }
        }
        armv6_dsb();
    }
}

impl Framebuffer for ShadowHdmiFb {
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
        self.mark_rows_dirty(y, y + 1);
        let idx = (y as usize) * (self.width as usize) + (x as usize);
        let encoded = VideoCoreHdmiFb::encode(self.pixel_order, color);
        // SAFETY: `(x, y)` is bounds-checked against `(self.width, self.height)`.
        unsafe {
            *self.base.add(idx) = encoded;
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        if x >= self.width || y >= self.height {
            return Color::TRANSPARENT;
        }
        let idx = (y as usize) * (self.width as usize) + (x as usize);
        // SAFETY: `(x, y)` is bounds-checked against `(self.width, self.height)`.
        let raw = unsafe { *self.base.add(idx) };
        VideoCoreHdmiFb::decode(self.pixel_order, raw)
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let bounds = Rect::new(0, 0, self.width, self.height).intersect(rect);
        if bounds.is_empty() || color.alpha() == 0 {
            return;
        }
        self.mark_rows_dirty(bounds.y(), bounds.bottom());
        if color.alpha() < 255 {
            for py in bounds.y()..bounds.bottom() {
                for px in bounds.x()..bounds.right() {
                    self.blend_pixel(px, py, color);
                }
            }
            return;
        }
        let encoded = VideoCoreHdmiFb::encode(self.pixel_order, color);
        let stride = self.width as usize;
        let x0 = bounds.x() as usize;
        let span = bounds.width() as usize;
        for py in bounds.y()..bounds.bottom() {
            let row_base = (py as usize) * stride + x0;
            // SAFETY: `bounds` is strictly clipped to `(self.width, self.height)`.
            let row = unsafe { core::slice::from_raw_parts_mut(self.base.add(row_base), span) };
            row.fill(encoded);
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
        b'm' | b'M' => Some(ConsoleInput::ToggleMenu),
        b'?' => Some(ConsoleInput::ToggleHelp),
        _ => None,
    }
}

fn encode_usb_fault(fault: Dwc2Fault) -> u32 {
    match fault {
        Dwc2Fault::TransferTimeout => 1,
        Dwc2Fault::Stall => 2,
        Dwc2Fault::TransactionError(hcint) => 0x0001_0000 | (hcint & 0xFFFF),
        Dwc2Fault::NoDeviceConnected => 3,
        Dwc2Fault::PortEnableTimeout => 4,
        Dwc2Fault::ResetTimeout => 5,
        Dwc2Fault::UnexpectedCoreId(_) => 6,
    }
}

fn map_usb_speed(speed: Dwc2Speed) -> UsbLinkSpeed {
    match speed {
        Dwc2Speed::Low => UsbLinkSpeed::Low,
        Dwc2Speed::Full => UsbLinkSpeed::Full,
        Dwc2Speed::High => UsbLinkSpeed::High,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn kmain() -> ! {
    let profile = BoardProfile::pi_zero();
    let mut uart = Bcm2835Uart0::new(profile.uart0_base());
    uart.init();
    let _ = writeln!(
        uart,
        "[badger-rpi-zero] booting {} (Badger Arcade TV Desktop {})",
        profile.model(),
        BUILD_VERSION
    );

    // 500 ms real-time VideoCore Mailbox deadline (1 MHz BCM2835 System Timer).
    let mut slot_mbox = StaticSlotMailbox::new(&profile, 500_000);

    // Default to single-buffered 640x360 (exact 2x integer hardware scale to 720p TV via
    // VideoCore HVS, zero runtime SetVirtualOffset mailbox flips that can lock scanout on page 1).
    let (primary_req, fallback_req) = if cfg!(feature = "fb-720p") {
        (
            HdmiFramebufferRequest::tv_720p(),
            HdmiFramebufferRequest::tv_360p(),
        )
    } else if cfg!(feature = "fb-540p") {
        (
            HdmiFramebufferRequest::new(960, 540, 540, PixelOrder::Bgr),
            HdmiFramebufferRequest::tv_360p(),
        )
    } else {
        (
            HdmiFramebufferRequest::tv_360p(),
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
    // SAFETY: Single-core ARMv6 with IRQs disabled; saved once for headless HDMI panic banner.
    unsafe {
        write_volatile(core::ptr::addr_of_mut!(PANIC_FB), Some(fb_info));
    }

    enable_armv6_mmu_and_caches(fb_info);
    let _ = writeln!(
        uart,
        "[badger-rpi-zero] ARM1176 MMU + L1 D/I-cache + branch prediction enabled"
    );

    // The VideoCore firmware starts the ARM core at `arm_freq_min` (700 MHz on Pi Zero) and never
    // boosts on its own; the OS kernel (here: Badger) must request rates explicitly, as Linux'
    // cpufreq driver does. Launcher idles at the minimum, games run at `arm_freq` (1 GHz).
    let mut arm_clock = ArmClockGovernor::probe(StaticSlotMailbox::new(&profile, 500_000));
    let _ = writeln!(
        uart,
        "[badger-rpi-zero] ARM clock policy: launcher {} MHz, game {} MHz",
        arm_clock.idle_hz / 1_000_000,
        arm_clock.boost_hz / 1_000_000
    );
    arm_clock.apply_logged(ConsoleMode::Launcher, &mut uart);

    // Power on the BCM2835 SD card & DWC2 USB-OTG controllers via VideoCore before probing, and
    // query the live HDMI pixel clock for Audio Clock Regeneration (CTS).
    let hdmi_pixel_clock_hz = {
        let mut fw = FirmwareQueries::new(&mut slot_mbox, 0);
        let _ = fw.set_power_state(PowerDeviceId::SdCard, PowerState::On);
        match fw.set_power_state(PowerDeviceId::UsbHcd, PowerState::On) {
            Ok(state) => {
                let _ = writeln!(uart, "[badger-rpi-zero] USB HCD power state={state:#x}");
            }
            Err(err) => {
                let _ = writeln!(uart, "[badger-rpi-zero] USB HCD power-on note: {err}");
            }
        }
        match fw.clock_rate_hz(ClockId::Pixel) {
            Ok(hz) if hz > 0 => hz,
            _ => DEFAULT_720P60_PIXEL_CLOCK_HZ,
        }
    };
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
    let mut shadow_fb = ShadowHdmiFb::try_for(fb_info);

    // Start BCM2835 VideoCore IV HDMI Audio (48 kHz 16-bit stereo IEC 60958 over DMA channel 5)
    // driven by hardware DMA completion IRQs (IRQ 21) decoupled via `HDMI_AUDIO_PCM_RING`.
    let mut hdmi_audio = match (
        profile.vc4_hd_base(),
        profile.vc4_hdmi_base(),
        profile.vc4_hdmi_mai_data_bus_addr(),
        DmaChannelId::new(5),
    ) {
        (Some(hd_base), Some(hdmi_base), Some(mai_data_bus), Some(dma_ch)) => {
            let hd_bus = Bcm2835Mmio::with_aperture(hd_base, hdmi_audio::reg::HD_MMIO_SPAN);
            let hdmi_bus = Bcm2835Mmio::with_aperture(hdmi_base, hdmi_audio::reg::HDMI_MMIO_SPAN);
            let dma_bus = Bcm2835Mmio::with_aperture(profile.dma_base(), 0x1000);
            let audio_ring = StaticHdmiAudioRing::new(&profile);
            let audio_cfg = HdmiAudioConfig::new(
                dma_ch,
                mai_data_bus,
                hdmi_pixel_clock_hz,
                badger_rpi::DEFAULT_BCM2835_HSM_CLOCK_HZ,
            );
            match BcmHdmiAudio::start(hd_bus, hdmi_bus, dma_bus, audio_ring, audio_cfg) {
                Ok(audio) => {
                    let handle = IrqHdmiAudio::install(audio);
                    let _ = writeln!(
                        uart,
                        "[badger-rpi-zero] HDMI audio ready (48 kHz stereo IEC958, DMA ch={}, IRQ {}, pixel={} Hz)",
                        dma_ch.index(),
                        handle.irq_num(),
                        hdmi_pixel_clock_hz
                    );
                    Some(handle)
                }
                Err(err) => {
                    let _ = writeln!(uart, "[badger-rpi-zero] HDMI audio skipped: {err}");
                    None
                }
            }
        }
        _ => None,
    };
    let mut session = ConsoleSession::with_screen_size(fb_info.width(), fb_info.height());
    session.set_build_version(BUILD_VERSION);

    // Mount dedicated MBR type-0xBA `badger-store` partition for console settings & per-game save data.
    let mut game_store = open_or_format_sd_store(&profile, &mut uart);
    if let Some(ref mut store) = game_store {
        let mut console_store = ConsoleGameStore::new(store);
        match console_store.load_console_settings() {
            Ok(settings) => {
                session.restore_audio_volume(settings.audio_volume());
                let _ = writeln!(
                    uart,
                    "[badger-rpi-zero] console settings loaded (volume {}%)",
                    settings.audio_volume().percent()
                );
            }
            Err(err) => {
                let _ = writeln!(uart, "[badger-rpi-zero] console settings load note: {err}");
            }
        }
        match console_store.load_badger_maze_scores() {
            Ok(table) => {
                if table.count() > 0 {
                    session.set_badger_maze_high_scores(table);
                    let _ = writeln!(
                        uart,
                        "[badger-rpi-zero] Badger Maze high scores loaded ({} entries)",
                        table.count()
                    );
                }
            }
            Err(err) => {
                let _ = writeln!(uart, "[badger-rpi-zero] high-score load note: {err}");
            }
        }
        match console_store.load_burnt_badger_progress() {
            Ok(progress) => {
                if progress.total_stars() > 0 {
                    session.set_burnt_badger_progress(progress);
                    let _ = writeln!(
                        uart,
                        "[badger-rpi-zero] Burnt Badger progress loaded ({} stars)",
                        progress.total_stars()
                    );
                }
            }
            Err(err) => {
                let _ = writeln!(uart, "[badger-rpi-zero] Burnt Badger load note: {err}");
            }
        }
    }
    let compositor = ConsoleCompositor::new();
    let mut clock = Bcm2835Clock::new();
    let mut active_page: u32 = 0;
    let mut double_buffered = fb_info.is_double_buffered();

    // Probe DWC2 Micro-USB OTG port for an attached USB HID gamepad in Internal DMA mode.
    let usb_bus = Bcm2835Mmio::with_aperture(BCM2835_USB_BASE, DWC2_MMIO_SPAN);
    let usb_dma = StaticDwc2DmaBuf::new(&profile);
    let mut gamepad =
        Dwc2GamepadDriver::new(Dwc2Host::new(usb_bus, Bcm2835DelayClock, usb_dma, 50_000));
    match gamepad.init_and_probe() {
        Ok(snpsid) => {
            let mask = gamepad.connected_mask();
            session.set_connected_gamepads(mask);
            let _ = writeln!(
                uart,
                "[badger-rpi-zero] USB HID gamepad ready (mask={mask:#06b}, DWC2 GSNPSID={snpsid:#010x})"
            );
        }
        Err(err) => {
            let _ = writeln!(uart, "[badger-rpi-zero] USB gamepad skipped: {err}");
        }
    }

    let mut usb_ok: u32 = 0;
    let mut usb_nak: u32 = 0;
    let mut usb_err: u32 = 0;
    let mut usb_last_err: u32 = 0;
    let mut usb_last_raw: [u8; 8] = [0; 8];
    let mut usb_last_raw_len: u8 = 0;

    let initial_usb_diag = gamepad
        .link_info()
        .map_or_else(UsbPollDiag::default, |link| {
            UsbPollDiag::new(
                link.endpoint_num(),
                map_usb_speed(link.speed()),
                0,
                0,
                0,
                0,
                [0; 8],
                0,
            )
        });
    session.update_status_bar(ConsoleStatusBar::new(
        BUILD_VERSION,
        0,
        Some(initial_usb_diag),
    ));

    // Render initial Badger Arcade TV Desktop frame immediately.
    if let Some(ref mut shadow) = shadow_fb {
        compositor.render(&session, shadow);
        shadow.present_to(&fb);
    } else {
        compositor.render(&session, &mut fb);
        armv6_dsb();
    }
    let _ = session.take_dirty();
    let _ = writeln!(uart, "[badger-rpi-zero] Badger Arcade rendered");

    let mut last_usb_poll_ms: u64 = 0;
    let mut last_hotplug_ms: u64 = 0;
    let mut last_status_sec: u32 = 0;
    let mut status_dirty = false;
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
                usb_ok = 0;
                usb_nak = 0;
                usb_err = 0;
                usb_last_err = 0;
                usb_last_raw = [0; 8];
                usb_last_raw_len = 0;
                status_dirty = true;
                let mask = gamepad.connected_mask();
                session.set_connected_gamepads(mask);
                if mask != 0 {
                    let _ = writeln!(
                        uart,
                        "[badger-rpi-zero] USB HID gamepad hot-plugged (mask={mask:#06b})"
                    );
                } else {
                    let _ = writeln!(uart, "[badger-rpi-zero] USB HID gamepad disconnected");
                }
            }
        }

        // Poll USB Interrupt-IN at ~62.5 Hz (16 ms) across all connected gamepad slots.
        if gamepad.is_connected() && now_ms.saturating_sub(last_usb_poll_ms) >= 16 {
            last_usb_poll_ms = now_ms;
            let mask = gamepad.connected_mask();
            for slot in 0..MAX_DWC2_GAMEPADS {
                if (mask & (1u8 << slot)) == 0 {
                    continue;
                }
                match gamepad.poll_gamepad_sample_at(slot) {
                    Ok(Some(sample)) => {
                        let first_ok = usb_ok == 0;
                        usb_ok = usb_ok.saturating_add(1);
                        if sample.raw_bytes() != usb_last_raw
                            || sample.raw_len() != usb_last_raw_len
                        {
                            usb_last_raw = sample.raw_bytes();
                            usb_last_raw_len = sample.raw_len();
                            status_dirty = true;
                        } else if first_ok {
                            status_dirty = true;
                        }
                        if let Some(pad_state) = sample.state() {
                            let _ = session.handle_input(ConsoleInput::Gamepad(pad_state));
                        }
                    }
                    Ok(None) => {
                        usb_nak = usb_nak.saturating_add(1);
                    }
                    Err(fault) => {
                        let code = encode_usb_fault(fault);
                        if usb_err == 0 || usb_last_err != code {
                            status_dirty = true;
                        }
                        usb_err = usb_err.saturating_add(1);
                        usb_last_err = code;
                    }
                }
            }
        }

        let uptime_secs = (now_ms / 1000) as u32;
        if session.mode() == ConsoleMode::Launcher
            && (uptime_secs != last_status_sec || status_dirty)
        {
            last_status_sec = uptime_secs;
            status_dirty = false;
            let diag = gamepad
                .link_info()
                .map_or_else(UsbPollDiag::default, |link| {
                    UsbPollDiag::new(
                        link.endpoint_num(),
                        map_usb_speed(link.speed()),
                        usb_ok,
                        usb_nak,
                        usb_err,
                        usb_last_err,
                        usb_last_raw,
                        usb_last_raw_len,
                    )
                });
            session.update_status_bar(ConsoleStatusBar::new(
                BUILD_VERSION,
                uptime_secs,
                Some(diag),
            ));
        }

        let _ = session.tick(now_ms);
        if let Some(ref audio) = hdmi_audio {
            audio.feed(&mut session);
        }
        arm_clock.apply_logged(session.mode(), &mut uart);

        if let Some(volume) = session.take_dirty_audio_volume() {
            if let Some(ref mut store) = game_store {
                match ConsoleGameStore::new(store)
                    .save_console_settings(ConsoleSettings::new(volume))
                {
                    Ok(receipt) => {
                        let _ = writeln!(
                            uart,
                            "[badger-rpi-zero] badger-store saved console settings (volume {}%, gen {})",
                            volume.percent(),
                            receipt.generation()
                        );
                    }
                    Err(err) => {
                        let _ = writeln!(
                            uart,
                            "[badger-rpi-zero] badger-store settings save note: {err}"
                        );
                    }
                }
            }
        }

        if let Some(table) = session.take_dirty_badger_maze_scores() {
            if let Some(ref mut store) = game_store {
                match ConsoleGameStore::new(store).save_badger_maze_scores(table) {
                    Ok(receipt) => {
                        let _ = writeln!(
                            uart,
                            "[badger-rpi-zero] badger-store saved Badger Maze ({} entries, gen {})",
                            table.count(),
                            receipt.generation()
                        );
                    }
                    Err(err) => {
                        let _ = writeln!(uart, "[badger-rpi-zero] badger-store save note: {err}");
                    }
                }
            }
        }

        if let Some(progress) = session.take_dirty_burnt_badger_progress() {
            if let Some(ref mut store) = game_store {
                match ConsoleGameStore::new(store).save_burnt_badger_progress(progress) {
                    Ok(receipt) => {
                        let _ = writeln!(
                            uart,
                            "[badger-rpi-zero] badger-store saved Burnt Badger ({} stars, gen {})",
                            progress.total_stars(),
                            receipt.generation()
                        );
                    }
                    Err(err) => {
                        let _ = writeln!(uart, "[badger-rpi-zero] Burnt Badger save note: {err}");
                    }
                }
            }
        }

        if session.take_power_off_request() {
            if let Some(audio) = hdmi_audio.take() {
                audio.stop();
            }
            power_off_bcm2835(&profile, &mut display, &mut uart);
        }

        let dirty = session.take_render_dirty();
        if dirty != RenderDirty::None {
            if let Some(ref mut shadow) = shadow_fb {
                compositor.render_dirty(&session, dirty, shadow);
                if double_buffered {
                    let back_page = active_page ^ 1;
                    let target_y = back_page * fb_info.height();
                    fb.select_page(fb_info, back_page);
                    shadow.present_to(&fb);
                    if matches!(
                        display.set_virtual_offset(0, target_y),
                        Ok((_, out_y)) if out_y == target_y
                    ) {
                        active_page = back_page;
                    } else {
                        double_buffered = false;
                        fb.select_page(fb_info, active_page);
                        shadow.present_to(&fb);
                    }
                } else {
                    shadow.present_dirty_to(&fb);
                }
            } else if double_buffered {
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
                    // Stay on the currently visible `active_page` instead of hardcoding page 0!
                    double_buffered = false;
                    fb.select_page(fb_info, active_page);
                    compositor.render(&session, &mut fb);
                    armv6_dsb();
                }
            } else {
                compositor.render_dirty(&session, dirty, &mut fb);
                armv6_dsb();
            }
            if let Some(ref audio) = hdmi_audio {
                audio.feed(&mut session);
            }
        } else {
            core::hint::spin_loop();
        }
    }
}

/// Mode-driven ARM core clock policy: the launcher idles at the firmware minimum
/// (`arm_freq_min`), fullscreen games (including their in-game modals) run at the firmware
/// maximum (`arm_freq`). Only issues a VideoCore mailbox call when the target rate changes.
struct ArmClockGovernor {
    fw: FirmwareQueries<StaticSlotMailbox>,
    idle_hz: u32,
    boost_hz: u32,
    applied_hz: u32,
}

impl ArmClockGovernor {
    /// Code-free primary constructor.
    const fn new(
        fw: FirmwareQueries<StaticSlotMailbox>,
        idle_hz: u32,
        boost_hz: u32,
        applied_hz: u32,
    ) -> Self {
        Self {
            fw,
            idle_hz,
            boost_hz,
            applied_hz,
        }
    }

    /// Secondary constructor querying the firmware's current/min/max ARM clock. Missing answers
    /// degrade gracefully to "keep the current clock" so a picky firmware never blocks boot.
    fn probe(mbox: StaticSlotMailbox) -> Self {
        use badger_rpi::ClockId;
        let mut fw = FirmwareQueries::new(mbox, 0);
        let current = fw.clock_rate_hz(ClockId::Arm).unwrap_or(0);
        let idle = fw.min_clock_rate_hz(ClockId::Arm).unwrap_or(current);
        let boost = fw.max_clock_rate_hz(ClockId::Arm).unwrap_or(idle).max(idle);
        Self::new(fw, idle, boost, current)
    }

    const fn target_hz(&self, mode: ConsoleMode) -> u32 {
        match mode {
            ConsoleMode::Launcher => self.idle_hz,
            ConsoleMode::Playing(_) => self.boost_hz,
        }
    }

    /// Applies the clock for `mode` if it differs from the active rate and logs the switch.
    fn apply_logged(&mut self, mode: ConsoleMode, uart: &mut Bcm2835Uart0) {
        let target = self.target_hz(mode);
        if target == 0 || target == self.applied_hz {
            return;
        }
        match self.fw.set_clock_rate_hz(badger_rpi::ClockId::Arm, target) {
            Ok(hz) => {
                // Remember the requested target so a firmware clamp does not retrigger each loop.
                self.applied_hz = target;
                let _ = writeln!(uart, "[badger-rpi-zero] ARM clock {} MHz", hz / 1_000_000);
            }
            Err(err) => {
                // Stop retrying this target every loop iteration; keep the current clock.
                self.applied_hz = target;
                let _ = writeln!(uart, "[badger-rpi-zero] ARM clock switch note: {err}");
            }
        }
    }
}

/// Cleanly shuts down the Raspberry Pi Zero Rev 1.3 (BCM2835):
/// 1. Powers off the USB HCD via VideoCore Property Mailbox.
/// 2. Blanks the HDMI output (`PropertyTag::BlankScreen`).
/// 3. Triggers the BCM2835 Power Manager VideoCore Halt (partition 63 in `PM_RSTS`, matching
///    Linux `bcm2835_power_off`), then parks the ARM1176 core in `wfi` with IRQs masked.
///
/// Note: The Pi Zero has no physical 5 V load switch, so USB power remains present until
/// unplugged, but the SoC enters the same low-power VideoCore Halt state as `sudo poweroff`.
fn power_off_bcm2835(
    profile: &BoardProfile,
    display: &mut VideoCoreDisplay<StaticSlotMailbox>,
    uart: &mut Bcm2835Uart0,
) -> ! {
    const BCM2835_PM_RSTC: usize = 0x2010_001C;
    const BCM2835_PM_RSTS: usize = 0x2010_0020;
    const BCM2835_PM_WDOG: usize = 0x2010_0024;
    const PM_PASSWORD: u32 = 0x5A00_0000;
    const PM_RSTC_WRCFG_FULL_RESET: u32 = 0x0000_0020;
    /// Partition 63 encoded across `PM_RSTS` bits 0, 2, 4, 6, 8, 10 (VideoCore halt convention).
    const PM_RSTS_HALT_PARTITION: u32 = 0x0000_0555;

    let _ = writeln!(
        uart,
        "[badger-rpi-zero] Power Off requested — halting BCM2835"
    );

    // 1. Power down the SD card & DWC2 USB controllers cleanly before halting.
    let mut fw = FirmwareQueries::new(StaticSlotMailbox::new(profile, 500_000), 0);
    let _ = fw.set_power_state(PowerDeviceId::SdCard, PowerState::Off);
    let _ = fw.set_power_state(PowerDeviceId::UsbHcd, PowerState::Off);

    // 2. Blank HDMI scanout.
    let _ = display.blank_screen(true);
    armv6_dsb();

    // 3. Request VideoCore Halt via BCM2835 Power Manager watchdog (partition 63).
    // SAFETY: BCM2835 PM registers at 0x2010_001C..0x2010_0024 are mapped strongly-ordered.
    unsafe {
        let rsts = read_volatile(BCM2835_PM_RSTS as *const u32);
        write_volatile(
            BCM2835_PM_RSTS as *mut u32,
            PM_PASSWORD | (rsts & 0x00FF_FFFF) | PM_RSTS_HALT_PARTITION,
        );
        write_volatile(BCM2835_PM_WDOG as *mut u32, PM_PASSWORD | 10);
        write_volatile(
            BCM2835_PM_RSTC as *mut u32,
            PM_PASSWORD | PM_RSTC_WRCFG_FULL_RESET,
        );
    }
    armv6_dsb();

    // 4. Fallback halt loop (e.g. under QEMU) with interrupts disabled.
    loop {
        // SAFETY: ARMv6 WFI parks the core cleanly until reset/power removal.
        unsafe {
            asm!("cpsid if", "mcr p15, 0, {z}, c7, c0, 4", z = in(reg) 0u32, options(nostack, preserves_flags));
        }
    }
}

/// Fixed-capacity stack buffer for formatting headless HDMI panic messages without a heap.
struct PanicLine {
    bytes: [u8; 96],
    len: usize,
}

impl PanicLine {
    const fn new() -> Self {
        Self {
            bytes: [0; 96],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("PANIC")
    }
}

impl Write for PanicLine {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.len >= self.bytes.len() {
                break;
            }
            let ch = if (0x20..=0x7E).contains(&b) { b } else { b' ' };
            self.bytes[self.len] = ch.to_ascii_uppercase();
            self.len += 1;
        }
        Ok(())
    }
}

fn paint_hdmi_crash_banner(msg: &str) {
    // SAFETY: Single-core crash path; reads the saved VideoCore framebuffer descriptor.
    if let Some(fb_info) = unsafe { read_volatile(core::ptr::addr_of!(PANIC_FB)) } {
        let mut fb = VideoCoreHdmiFb::new(fb_info);
        let font = SystemFont::new();
        let pages = if fb_info.is_double_buffered() { 2 } else { 1 };
        for page in 0..pages {
            fb.select_page(fb_info, page);
            fb.fill_rect(
                Rect::new(0, 0, fb_info.width(), 22),
                Color::rgb(0xB8, 0x14, 0x14),
            );
            font.paint_text(&mut fb, 8, 6, msg, Color::rgb(0xFF, 0xFF, 0xFF));
        }
        armv6_dsb();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn armv6_exception_handler(kind: u32, fault_lr: u32, fsr: u32, far: u32) -> ! {
    let label = match kind {
        1 => "UNDEF",
        2 => "SVC",
        3 => "PABT",
        4 => "DABT",
        5 => "IRQ",
        6 => "FIQ",
        _ => "EXC",
    };
    let mut uart = Bcm2835Uart0::new(BoardProfile::pi_zero().uart0_base());
    let _ = writeln!(
        uart,
        "[badger-rpi-zero] ARMv6 {label} LR={fault_lr:#010x} FSR={fsr:#010x} FAR={far:#010x}"
    );
    let mut line = PanicLine::new();
    let _ = write!(
        line,
        "ARMV6 {label} LR={fault_lr:08X} FSR={fsr:08X} FAR={far:08X}"
    );
    paint_hdmi_crash_banner(line.as_str());
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    // SAFETY: Halt interrupts immediately on fatal panic before emitting crash diagnostics.
    unsafe {
        asm!("cpsid if", options(nomem, nostack, preserves_flags));
    }
    let mut uart = Bcm2835Uart0::new(BoardProfile::pi_zero().uart0_base());
    let _ = writeln!(uart, "[badger-rpi-zero] PANIC: {info}");

    let mut line = PanicLine::new();
    let _ = write!(line, "PANIC: {info}");
    paint_hdmi_crash_banner(line.as_str());

    loop {
        core::hint::spin_loop();
    }
}
