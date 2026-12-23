//! Bare-metal `x86_64` Long-Mode hardware adapter library for Badger OS (`UEFI` / `QEMU q35` / `VirtualBox`).
//!
//! Enforces ADR-005 mutually exclusive boot profiles (`profile-desktop` vs. `profile-headless`),
//! discovers hardware topology from live UEFI ACPI tables (`RSDP v2 -> XSDT -> MADT / DMAR / IVRS`),
//! binds UEFI GOP linear framebuffers in `profile-desktop` (while keeping `profile-headless`
//! strictly graphics-free), and delegates all policy, memory ownership, capability, and
//! scheduling logic to unmodified `badger-core` through `badger-x86_64`.

#![no_std]

#[cfg(all(feature = "profile-desktop", feature = "profile-headless"))]
compile_error!(
    "ADR-005: `profile-desktop` and `profile-headless` are mutually exclusive device profiles."
);

#[cfg(not(any(feature = "profile-desktop", feature = "profile-headless")))]
compile_error!(
    "ADR-005: enable exactly one of `profile-desktop` or `profile-headless` on `adapter-x86_64`."
);

use core::arch::asm;

use badger_core::{
    AsidCompensatedPlatform, Console, CounterFrequency, HardwareSubstrate, IrqChip, Kernel,
    LoggedKernel, Microkernel, Mmu, Platform, Scribe, Timer,
};
use badger_x86_64::{
    AcpiBoardTopology, AcpiDiscovery, AcpiFault, AcpiMemory, AcpiTables, ApicIrqChip, ApicTimer,
    AuditedAcpi, AuditedX86Platform, BoundedAcpiMemory, BoundedMmio, BoundedPortBus, BusFault,
    ChecksumVerifiedAcpi, Com1Serial, CountedIrqChip, Cr3Value, CrlfConsole, IommuEnforcedPlatform,
    IommuVendor, MmioBus, MonotonicTsc, PortBus, PrefixedConsole, RingTrapQueue, SafeApicIrqChip,
    SafeX86Mmu, TscSource, UefiBoot, VendorTaggedIommu, X86ContextBank, X86CpuControl, X86Iommu,
    X86Mmu, X86PageTable, X86TlbFence, X86Va, X86_64Cpu, X86_64Platform, APIC_MMIO_SPAN,
    COM1_BASE_PORT, COM1_PORT_SPAN, IOAPIC_DEFAULT_PHYS, LAPIC_DEFAULT_PHYS,
};

/// Upper physical address bound for identity-mapped UEFI ACPI table discovery (4 GiB).
const ACPI_IDENTITY_LIMIT: u64 = 0x0001_0000_0000;

/// Live x86_64 `in`/`out` I/O port bus adapter confined by `BoundedPortBus`.
pub struct HardwarePortBus;

impl PortBus for HardwarePortBus {
    fn read_u8(&mut self, port: u16) -> Result<u8, BusFault> {
        let value: u8;
        // SAFETY: Port access is bounded by `BoundedPortBus` to COM1 (`0x3F8..0x400`).
        unsafe {
            asm!("in al, dx", out("al") value, in("dx") port, options(nomem, nostack, preserves_flags));
        }
        Ok(value)
    }

    fn write_u8(&mut self, port: u16, value: u8) -> Result<(), BusFault> {
        // SAFETY: Port access is bounded by `BoundedPortBus` to COM1 (`0x3F8..0x400`).
        unsafe {
            asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
        }
        Ok(())
    }

    fn read_u32(&mut self, port: u16) -> Result<u32, BusFault> {
        let value: u32;
        // SAFETY: Port access is bounded by `BoundedPortBus`.
        unsafe {
            asm!("in eax, dx", out("eax") value, in("dx") port, options(nomem, nostack, preserves_flags));
        }
        Ok(value)
    }

    fn write_u32(&mut self, port: u16, value: u32) -> Result<(), BusFault> {
        // SAFETY: Port access is bounded by `BoundedPortBus`.
        unsafe {
            asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags));
        }
        Ok(())
    }
}

/// Live x86_64 Ring-0 CPU control (`sti; nop; cli` and `hlt`).
struct HardwareX86CpuControl;

impl X86CpuControl for HardwareX86CpuControl {
    fn pulse_irq_window(&mut self) {
        // SAFETY: Ring-0 interrupt window pulse matching `badger-core` event-loop discipline.
        unsafe {
            asm!("sti", "nop", "cli", options(nomem, nostack));
        }
    }

    fn halt(&mut self) {
        // SAFETY: Ring-0 low-power halt until next interrupt.
        unsafe {
            asm!("hlt", options(nomem, nostack));
        }
    }
}

/// Live identity-mapped x86_64 MMIO register aperture always confined by [`BoundedMmio`].
struct HardwareMmioBus {
    base_phys: u64,
}

impl HardwareMmioBus {
    const fn new(base_phys: u64) -> Self {
        Self { base_phys }
    }

    fn ptr_at(&self, offset: usize) -> Result<usize, BusFault> {
        let addr = self
            .base_phys
            .checked_add(offset as u64)
            .ok_or(BusFault::OutOfRange)?;
        usize::try_from(addr).map_err(|_| BusFault::OutOfRange)
    }
}

impl MmioBus for HardwareMmioBus {
    fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
        let addr = self.ptr_at(offset)?;
        // SAFETY: Caller confines `offset` and 4-byte alignment via `BoundedMmio`.
        Ok(unsafe { core::ptr::read_volatile(addr as *const u32) })
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), BusFault> {
        let addr = self.ptr_at(offset)?;
        // SAFETY: Caller confines `offset` and 4-byte alignment via `BoundedMmio`.
        unsafe {
            core::ptr::write_volatile(addr as *mut u32, value);
        }
        Ok(())
    }

    fn read_u64(&self, offset: usize) -> Result<u64, BusFault> {
        let addr = self.ptr_at(offset)?;
        // SAFETY: Caller confines `offset` and 8-byte alignment via `BoundedMmio`.
        Ok(unsafe { core::ptr::read_volatile(addr as *const u64) })
    }

    fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), BusFault> {
        let addr = self.ptr_at(offset)?;
        // SAFETY: Caller confines `offset` and 8-byte alignment via `BoundedMmio`.
        unsafe {
            core::ptr::write_volatile(addr as *mut u64, value);
        }
        Ok(())
    }
}

/// Live x86_64 Ring-0 `CR3` / `invlpg` TLB fence adapter.
struct HardwareCr3TlbFence;

impl HardwareCr3TlbFence {
    const fn new() -> Self {
        Self
    }
}

impl X86TlbFence for HardwareCr3TlbFence {
    fn load_cr3(&mut self, cr3: Cr3Value) {
        let raw = cr3.raw();
        // SAFETY: Ring-0 kernel updates CR3 with a validated PML4 physical root + PCID.
        unsafe {
            asm!("mov cr3, {}", in(reg) raw, options(nostack, preserves_flags));
        }
    }

    fn invlpg(&mut self, va: X86Va) {
        let addr = va.raw();
        // SAFETY: Ring-0 single-page TLB invalidation for canonical virtual address `addr`.
        unsafe {
            asm!("invlpg [{}]", in(reg) addr, options(nostack, preserves_flags));
        }
    }

    fn flush_all(&mut self) {
        // SAFETY: Reloading CR3 with its current value flushes all non-global TLB entries.
        unsafe {
            asm!(
                "mov {tmp}, cr3",
                "mov cr3, {tmp}",
                tmp = lateout(reg) _,
                options(nostack, preserves_flags)
            );
        }
    }

    fn flush_pcid(&mut self, _pcid: u16) {
        self.flush_all();
    }
}

/// Live x86_64 `rdtsc` time-stamp counter source always decorated by [`MonotonicTsc`].
struct HardwareRdtsc;

impl HardwareRdtsc {
    const fn new() -> Self {
        Self
    }
}

impl TscSource for HardwareRdtsc {
    fn now_ticks(&self) -> u64 {
        let low: u32;
        let high: u32;
        // SAFETY: `rdtsc` is an unprivileged read-only x86_64 counter instruction.
        unsafe {
            asm!(
                "rdtsc",
                out("eax") low,
                out("edx") high,
                options(nomem, nostack, preserves_flags)
            );
        }
        ((high as u64) << 32) | (low as u64)
    }
}

/// Identity-mapped physical memory reader for UEFI ACPI firmware tables confined by
/// [`BoundedAcpiMemory`].
struct IdentityAcpiMemory;

impl AcpiMemory for IdentityAcpiMemory {
    fn read_bytes(&self, phys: u64, dst: &mut [u8]) -> Result<(), AcpiFault> {
        let base = usize::try_from(phys).map_err(|_| AcpiFault::OutOfBounds {
            phys,
            len: dst.len(),
        })?;
        // SAFETY: Caller confines `phys..phys+dst.len()` to identity-mapped UEFI ACPI RAM
        // via `BoundedAcpiMemory`.
        let src = unsafe { core::slice::from_raw_parts(base as *const u8, dst.len()) };
        dst.copy_from_slice(src);
        Ok(())
    }
}

/// Encapsulated UEFI firmware handoff driving ACPI discovery, profile-specific bring-up,
/// and unmodified `badger-core::Microkernel` boot.
struct UefiBootHandoff<'a> {
    boot_info: &'a UefiBoot,
}

impl<'a> UefiBootHandoff<'a> {
    const fn new(boot_info: &'a UefiBoot) -> Self {
        Self { boot_info }
    }

    fn discover_topology(&self) -> Option<AcpiBoardTopology> {
        let rsdp = self.boot_info.rsdp_phys();
        if rsdp == 0 {
            return None;
        }
        let bounded = BoundedAcpiMemory::new(IdentityAcpiMemory, 0x1000, ACPI_IDENTITY_LIMIT);
        let verified = ChecksumVerifiedAcpi::new(AcpiTables::new(&bounded), &bounded);
        let mut audited = AuditedAcpi::<_, 4>::new(verified);
        audited.discover(rsdp).ok()
    }

    fn boot(self, console: &mut dyn Console) -> ! {
        Scribe::new(&mut *console).println("Booting Badger OS x86_64 Long-Mode adapter...");

        let topology = self
            .discover_topology()
            .unwrap_or_else(|| AcpiBoardTopology::new(LAPIC_DEFAULT_PHYS));
        let iommu_vendor = topology.iommu_vendor().unwrap_or(IommuVendor::IntelVtd);

        #[cfg(feature = "profile-desktop")]
        desktop_boot::DesktopBootSurface::new(self.boot_info).present(console);

        #[cfg(feature = "profile-headless")]
        headless_boot::HeadlessBootBanner::new().announce(console);

        let lapic_phys = topology.local_apic_phys();
        let ioapic_phys = topology
            .primary_io_apic()
            .map_or(IOAPIC_DEFAULT_PHYS, |desc| desc.phys_base());

        let mut page_table_pool = [X86PageTable::empty(); 16];
        let mut mmu = SafeX86Mmu::new(X86Mmu::<HardwareCr3TlbFence, 8>::new(
            HardwareCr3TlbFence::new(),
            0x0010_0000,
            &mut page_table_pool,
        ));
        let lapic_mmio = BoundedMmio::new(HardwareMmioBus::new(lapic_phys), APIC_MMIO_SPAN);
        let ioapic_mmio = BoundedMmio::new(HardwareMmioBus::new(ioapic_phys), APIC_MMIO_SPAN);
        let mut safe_irq = SafeApicIrqChip::new(ApicIrqChip::new(lapic_mmio, ioapic_mmio));
        let mut irq_chip = CountedIrqChip::new(&mut safe_irq as &mut dyn IrqChip);
        let freq = CounterFrequency::new(1_000_000).expect("non-zero frequency");
        let mut timer = ApicTimer::new(
            BoundedMmio::new(HardwareMmioBus::new(lapic_phys), APIC_MMIO_SPAN),
            MonotonicTsc::new(HardwareRdtsc::new(), 0),
            freq,
            0,
        );
        let contexts = X86ContextBank::<16>::new();
        let substrate = HardwareSubstrate::with_contexts(
            &mut mmu as &mut dyn Mmu,
            &mut irq_chip as &mut dyn IrqChip,
            &mut timer as &mut dyn Timer,
            contexts,
        );
        let iommu = VendorTaggedIommu::new(X86Iommu::<64>::new(), iommu_vendor);
        let cpu = X86_64Cpu::from_acpi_topology(HardwareX86CpuControl, 12, &topology);

        let mut raw_platform =
            X86_64Platform::new(cpu, RingTrapQueue::<32>::new(), substrate, iommu);
        let mut iommu_platform = IommuEnforcedPlatform::new(&mut raw_platform as &mut dyn Platform);
        let mut audited_platform =
            AuditedX86Platform::new(&mut iommu_platform as &mut dyn Platform);
        let platform = AsidCompensatedPlatform::new(&mut audited_platform as &mut dyn Platform);

        let kernel = LoggedKernel::new(Microkernel::new(platform));
        let _live = kernel.boot(console);

        CpuHalt::new().forever()
    }
}

/// Encapsulated Ring-0 permanent halt object (`cli; hlt`).
#[derive(Clone, Copy, Debug, Default)]
pub struct CpuHalt;

impl CpuHalt {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Permanently disables interrupts and halts the x86_64 CPU.
    pub fn forever(self) -> ! {
        loop {
            // SAFETY: Halt permanently once kernel returns or on unrecoverable panic.
            unsafe {
                asm!("cli", "hlt", options(nomem, nostack));
            }
        }
    }
}

#[cfg(feature = "profile-desktop")]
mod desktop_boot {
    use badger_abi::TaskStatus;
    use badger_compositor::{
        Chrome, DesktopCompositor, DesktopScene, DesktopTheme, IntentOverlay, NavFocus, Rect,
        StatusTelemetry, ThemeMode,
    };
    use badger_core::{Console, Scribe};
    use badger_intent::ProposalList;
    use badger_workspace::{TaskKind, Workspace};
    use badger_x86_64::{
        BgrSwizzledFramebuffer, ClippedGopFramebuffer, CountedGopFramebuffer, GopFramebuffer,
        GopPixelFormat, UefiBoot, UefiFramebuffer,
    };

    /// Encapsulated UEFI GOP desktop presenter rendering the initial Intent-First Desktop frame.
    pub struct DesktopBootSurface<'a> {
        boot_info: &'a UefiBoot,
    }

    impl<'a> DesktopBootSurface<'a> {
        /// Primary code-free constructor.
        pub const fn new(boot_info: &'a UefiBoot) -> Self {
            Self { boot_info }
        }

        /// Presents the initial desktop frame onto the UEFI GOP linear framebuffer.
        pub fn present(&self, console: &mut dyn Console) {
            let mut scribe = Scribe::new(&mut *console);
            scribe.println("[x86_64] Profile: profile-desktop (UEFI GOP + badger-compositor)");
            let Some(fb_info) = self.boot_info.framebuffer() else {
                scribe.println(
                    "[x86_64] UEFI GOP framebuffer absent in handoff; serial-only fallback",
                );
                return;
            };
            let Some(byte_len) = fb_info.byte_len() else {
                return;
            };
            let pixel_count = (byte_len / 4) as usize;
            if fb_info.phys_base() == 0 || pixel_count == 0 {
                return;
            }
            // SAFETY: UEFI firmware guarantees `fb_info.phys_base()` points to a valid
            // identity-mapped 32-bit linear GOP framebuffer of `pixel_count` u32 pixels.
            let pixels = unsafe {
                core::slice::from_raw_parts_mut(fb_info.phys_base() as *mut u32, pixel_count)
            };
            self.render_into(fb_info, pixels);
            scribe.println("[x86_64] UEFI GOP initial desktop frame rendered");
        }

        fn render_into(&self, fb_info: UefiFramebuffer, pixels: &mut [u32]) {
            let mut workspace = Workspace::new();
            let _ = workspace.open_task(
                TaskKind::Note,
                "Welcome to Badger OS",
                "Offline",
                TaskStatus::Idle,
                true,
            );
            let scene = DesktopScene::new(
                &workspace,
                IntentOverlay::closed(ProposalList::empty()),
                Chrome::basic(
                    NavFocus::NavApp,
                    StatusTelemetry::new("12:00", "UEFI GOP", false, 100),
                ),
                DesktopTheme::for_mode(ThemeMode::Light),
                None,
            );
            let clip = Rect::new(0, 0, fb_info.width(), fb_info.height());
            let compositor = DesktopCompositor::new();
            let Ok(mut base) = GopFramebuffer::new(fb_info, pixels) else {
                return;
            };
            match fb_info.format() {
                GopPixelFormat::Bgrx8888 => {
                    let mut clipped = ClippedGopFramebuffer::new(base, clip);
                    let mut surface = CountedGopFramebuffer::new(
                        &mut clipped as &mut dyn badger_compositor::Framebuffer,
                    );
                    let _ = compositor.render(&scene, &mut surface);
                }
                GopPixelFormat::Rgbx8888 => {
                    let mut swizzled = BgrSwizzledFramebuffer::new(
                        &mut base as &mut dyn badger_compositor::Framebuffer,
                    );
                    let mut clipped = ClippedGopFramebuffer::new(
                        &mut swizzled as &mut dyn badger_compositor::Framebuffer,
                        clip,
                    );
                    let mut surface = CountedGopFramebuffer::new(
                        &mut clipped as &mut dyn badger_compositor::Framebuffer,
                    );
                    let _ = compositor.render(&scene, &mut surface);
                }
            }
        }
    }
}

#[cfg(feature = "profile-headless")]
mod headless_boot {
    use badger_core::{Console, Scribe};

    /// ADR-005 strictly graphics-free headless profile banner object.
    pub struct HeadlessBootBanner;

    impl HeadlessBootBanner {
        /// Primary code-free constructor.
        pub const fn new() -> Self {
            Self
        }

        /// Announces headless serial-only boot mode onto `console`.
        pub fn announce(&self, console: &mut dyn Console) {
            Scribe::new(console)
                .println("[x86_64] Profile: profile-headless (ADR-005 serial-only, zero graphics)");
        }
    }
}

/// Direct UEFI bootloader handoff entry point (`EFI/BOOT/BOOTX64.EFI -> adapter-x86_64`).
#[no_mangle]
pub extern "C" fn badger_uefi_entry(boot_info: &UefiBoot) -> ! {
    let mut com1 = Com1Serial::new(BoundedPortBus::new(
        HardwarePortBus,
        COM1_BASE_PORT,
        COM1_PORT_SPAN,
    ));
    com1.initialize();
    let mut console = PrefixedConsole::new(CrlfConsole::new(com1), b"[badger-x86_64] ");
    UefiBootHandoff::new(boot_info).boot(&mut console)
}
