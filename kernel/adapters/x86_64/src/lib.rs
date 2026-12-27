//! Bare-metal `x86_64` Long-Mode hardware adapter library for Badger OS (`UEFI` / `Limine` /
//! `QEMU q35` / `VirtualBox` / real `x86_64` PCs).
//!
//! Enforces ADR-005 mutually exclusive boot profiles (`profile-desktop` vs. `profile-headless`),
//! probes CPUID (`PCID`) and live ACPI tables (`RSDP v2 -> XSDT -> MADT / DMAR / IVRS`) through
//! a configurable direct-map `phys_offset` (`0` for 1:1 UEFI identity mapping, HHDM offset for
//! Limine), masks legacy 8259A PIC lines before APIC bring-up, binds linear framebuffers and
//! COM1-free panic/boot diagnostics in `profile-desktop` (while keeping `profile-headless`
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

mod ahci_hw;
#[cfg(feature = "profile-desktop")]
mod clock;
#[cfg(feature = "profile-desktop")]
mod desktop;
#[cfg(feature = "profile-desktop")]
mod display;
mod dma_pool;
#[cfg(feature = "profile-desktop")]
mod hda_hw;
#[cfg(feature = "profile-desktop")]
mod i2c_hid_hw;
mod power;
mod syscall;
mod trap;
mod updater;
#[cfg(feature = "profile-desktop")]
mod xhci_hw;

use core::arch::asm;
use core::panic::PanicInfo;

#[cfg(feature = "profile-desktop")]
use badger_core::IrqLine;
use badger_core::{
    AbsentIommu, AsidCompensatedPlatform, Console, CounterFrequency, HardwareSubstrate, Iommu,
    IrqChip, Kernel, LoggedKernel, Microkernel, Mmu, Platform, Scribe, Timer, TimerQuantum,
};
use badger_x86_64::{
    AcpiBoardTopology, AcpiDiscovery, AcpiFault, AcpiMemory, AcpiTables, ApicIrqChip, ApicTimer,
    ApicTimerCalibrator, AuditedAcpi, AuditedX86Platform, BootSessionMode, BoundedAcpiMemory,
    BoundedMmio, BoundedPortBus, BusFault, ChecksumVerifiedAcpi, Com1Serial, CountedIrqChip,
    CpuidLeaf, CpuidSource, Cr3Value, CrlfConsole, EcamConfigSpace, HpetClock,
    IommuEnforcedPlatform, LegacyPicSilencer, MmioBus, MonotonicTsc, PciEcamScanner, PortBus,
    PrefixedConsole, RawLimineModule, SafeApicIrqChip, SafeX86Mmu, TscSource, UefiBoot,
    VendorTaggedIommu, X86ContextBank, X86CpuControl, X86Iommu, X86Mmu, X86PageTable, X86TlbFence,
    X86Va, X86_64Cpu, X86_64Platform, APIC_MMIO_SPAN, COM1_BASE_PORT, COM1_PORT_SPAN,
    HPET_MMIO_SPAN, IOAPIC_DEFAULT_PHYS, LAPIC_DEFAULT_PHYS, PIC1_DATA_PORT, PIC2_DATA_PORT,
};

/// Upper physical address bound for firmware ACPI table discovery (4 GiB).
const ACPI_PHYS_LIMIT: u64 = 0x0001_0000_0000;

/// Live x86_64 `in`/`out` I/O port bus adapter confined by `BoundedPortBus`.
pub struct HardwarePortBus;

impl PortBus for HardwarePortBus {
    fn read_u8(&mut self, port: u16) -> Result<u8, BusFault> {
        let value: u8;
        // SAFETY: Port access is confined by `BoundedPortBus` to the caller's authorized I/O range.
        unsafe {
            asm!("in al, dx", out("al") value, in("dx") port, options(nomem, nostack, preserves_flags));
        }
        Ok(value)
    }

    fn write_u8(&mut self, port: u16, value: u8) -> Result<(), BusFault> {
        // SAFETY: Port access is confined by `BoundedPortBus` to the caller's authorized I/O range.
        unsafe {
            asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
        }
        Ok(())
    }

    fn write_u16(&mut self, port: u16, value: u16) -> Result<(), BusFault> {
        // SAFETY: 16-bit port output (`outw`) used for ACPI `PM1a_CNT`/`PM1b_CNT` S5 transitions.
        unsafe {
            asm!("out dx, ax", in("dx") port, in("ax") value, options(nomem, nostack, preserves_flags));
        }
        Ok(())
    }

    fn read_u32(&mut self, port: u16) -> Result<u32, BusFault> {
        let value: u32;
        // SAFETY: Port access is confined by `BoundedPortBus`.
        unsafe {
            asm!("in eax, dx", out("eax") value, in("dx") port, options(nomem, nostack, preserves_flags));
        }
        Ok(value)
    }

    fn write_u32(&mut self, port: u16, value: u32) -> Result<(), BusFault> {
        // SAFETY: Port access is confined by `BoundedPortBus`.
        unsafe {
            asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags));
        }
        Ok(())
    }
}

/// Live x86_64 `CPUID` feature-query adapter implementing [`CpuidSource`].
struct HardwareCpuid;

impl CpuidSource for HardwareCpuid {
    fn leaf(&self, leaf: u32) -> CpuidLeaf {
        let result = core::arch::x86_64::__cpuid(leaf);
        CpuidLeaf::new(result.eax, result.ebx, result.ecx, result.edx)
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

/// Live x86_64 MMIO register aperture translated through a configurable `phys_offset`
/// (`0` for 1:1 UEFI identity mapping, HHDM offset for higher-half Limine boot), always
/// confined by [`BoundedMmio`].
struct HardwareMmioBus {
    base_phys: u64,
    phys_offset: u64,
}

impl HardwareMmioBus {
    const fn with_phys_offset(base_phys: u64, phys_offset: u64) -> Self {
        Self {
            base_phys,
            phys_offset,
        }
    }

    fn ptr_at(&self, offset: usize) -> Result<usize, BusFault> {
        let phys = self
            .base_phys
            .checked_add(offset as u64)
            .ok_or(BusFault::OutOfRange)?;
        let virt = phys
            .checked_add(self.phys_offset)
            .ok_or(BusFault::OutOfRange)?;
        usize::try_from(virt).map_err(|_| BusFault::OutOfRange)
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

/// Direct-mapped physical memory reader for firmware ACPI tables translated by `phys_offset`
/// (`0` for 1:1 UEFI identity mapping, HHDM offset for Limine) and confined by
/// [`BoundedAcpiMemory`].
struct OffsetAcpiMemory {
    phys_offset: u64,
}

impl OffsetAcpiMemory {
    const fn new(phys_offset: u64) -> Self {
        Self { phys_offset }
    }
}

impl AcpiMemory for OffsetAcpiMemory {
    fn read_bytes(&self, phys: u64, dst: &mut [u8]) -> Result<(), AcpiFault> {
        let virt = phys
            .checked_add(self.phys_offset)
            .ok_or(AcpiFault::OutOfBounds {
                phys,
                len: dst.len(),
            })?;
        let base = usize::try_from(virt).map_err(|_| AcpiFault::OutOfBounds {
            phys,
            len: dst.len(),
        })?;
        // SAFETY: Caller confines `phys..phys+dst.len()` to mapped firmware ACPI RAM
        // via `BoundedAcpiMemory` and provides the active direct-map `phys_offset`.
        let src = unsafe { core::slice::from_raw_parts(base as *const u8, dst.len()) };
        dst.copy_from_slice(src);
        Ok(())
    }
}

/// Encapsulated x86_64 firmware handoff driving CPUID/ACPI discovery, legacy PIC silencing,
/// profile-specific bring-up, and unmodified `badger-core::Microkernel` boot.
struct X86BootHandoff<'a> {
    boot_info: &'a UefiBoot,
    phys_offset: u64,
    update_module: Option<RawLimineModule>,
    boot_mode: BootSessionMode,
}

impl<'a> X86BootHandoff<'a> {
    const fn with_phys_offset(
        boot_info: &'a UefiBoot,
        phys_offset: u64,
        update_module: Option<RawLimineModule>,
        boot_mode: BootSessionMode,
    ) -> Self {
        Self {
            boot_info,
            phys_offset,
            update_module,
            boot_mode,
        }
    }

    fn discover_topology(&self) -> Option<AcpiBoardTopology> {
        let rsdp = self.boot_info.rsdp_phys();
        if rsdp == 0 {
            return None;
        }
        let bounded = BoundedAcpiMemory::new(
            OffsetAcpiMemory::new(self.phys_offset),
            0x1000,
            ACPI_PHYS_LIMIT,
        );
        let verified = ChecksumVerifiedAcpi::new(AcpiTables::new(&bounded), &bounded);
        let mut audited = AuditedAcpi::<_, 4>::new(verified);
        audited.discover(rsdp).ok()
    }

    fn boot(self, console: &mut dyn Console) -> ! {
        #[cfg(feature = "profile-desktop")]
        desktop_boot::register_panic_framebuffer(self.boot_info, self.phys_offset);

        let topology = {
            #[cfg(feature = "profile-desktop")]
            {
                desktop_boot::announce_early_boot(self.boot_info, self.phys_offset, console);
            }
            #[cfg(feature = "profile-headless")]
            {
                Scribe::new(&mut *console).println("Booting Badger OS x86_64 Long-Mode adapter...");
            }
            self.discover_topology()
                .unwrap_or_else(|| AcpiBoardTopology::new(LAPIC_DEFAULT_PHYS))
        };

        #[cfg(feature = "profile-desktop")]
        if self.update_module.is_none() {
            desktop_boot::DesktopBootSurface::new(self.boot_info, self.phys_offset)
                .present(console);
        }

        #[cfg(feature = "profile-headless")]
        headless_boot::HeadlessBootBanner::new().announce(console);

        // Read-only PCIe ECAM scan of bus 0 via ACPI `MCFG` to report AHCI SATA HBA (`01:06:01`)
        // without issuing any destructive disk writes during boot.
        if let Some(mcfg) = topology.mcfg() {
            let bus0_span = mcfg.mmio_span().min(1024 * 1024);
            if bus0_span >= 4096 {
                let ecam_mmio = BoundedMmio::new(
                    HardwareMmioBus::with_phys_offset(mcfg.base_phys(), self.phys_offset),
                    bus0_span,
                );
                let scanner = PciEcamScanner::new(
                    EcamConfigSpace::new(mcfg, ecam_mmio),
                    mcfg.start_bus(),
                    mcfg.start_bus(),
                );
                if let Ok(Some(ahci)) = scanner.find_ahci_controller() {
                    let bdf = ahci.bdf();
                    Scribe::new(&mut *console).inscribe_line(format_args!(
                        "[x86_64] PCIe AHCI {:02x}:{:02x}.{} ({:04x}:{:04x}) BAR5={:#x}",
                        bdf.bus(),
                        bdf.device(),
                        bdf.function(),
                        ahci.vendor_id(),
                        ahci.device_id(),
                        ahci.bar5_phys(),
                    ));
                }
            }
        }

        // Silence legacy 8259A dual-PIC lines once before Local/I/O APIC bring-up so legacy
        // BIOS interrupts cannot interfere with I/O APIC delivery.
        let mut legacy_pic = LegacyPicSilencer::new(
            BoundedPortBus::new(HardwarePortBus, PIC1_DATA_PORT, 1),
            BoundedPortBus::new(HardwarePortBus, PIC2_DATA_PORT, 1),
        );
        let _ = legacy_pic.mask_all();

        let cpu = X86_64Cpu::from_hardware_probe(HardwareX86CpuControl, &HardwareCpuid, &topology);
        let lapic_phys = topology.local_apic_phys();
        let ioapic_phys = topology
            .primary_io_apic()
            .map_or(IOAPIC_DEFAULT_PHYS, |desc| desc.phys_base());

        // Install flat 64-bit Ring-0/Ring-3 GDT (`0x08`/`0x10`/`0x1B`/`0x23`), TSS (`RSP0`), and
        // `syscall`/`sysret` MSRs (`EFER.SCE|NXE`, `STAR`, `LSTAR`, `FMASK`, `KERNEL_GS_BASE`)
        // before installing the live IDT so all interrupt gates capture `KERNEL_CS_SELECTOR` (`0x08`).
        syscall::Ring3Hardware::install();

        // Install live x86_64 IDT (CPU exceptions + IOAPIC GSI 0..23 + APIC timer vector 56).
        if let Some(lapic_virt) = lapic_phys.checked_add(self.phys_offset) {
            trap::LiveIdt::install(lapic_virt);
        }

        // Calibrate Local APIC timer against ACPI HPET (10 ms window -> exact 100 Hz ticks)
        // with graceful fallback when HPET is absent.
        let calibrated_freq = topology
            .hpet()
            .and_then(|hpet_desc| {
                let lapic_cal = BoundedMmio::new(
                    HardwareMmioBus::with_phys_offset(lapic_phys, self.phys_offset),
                    APIC_MMIO_SPAN,
                );
                let hpet_mmio = BoundedMmio::new(
                    HardwareMmioBus::with_phys_offset(hpet_desc.phys_base(), self.phys_offset),
                    HPET_MMIO_SPAN,
                );
                let hpet = HpetClock::new(hpet_mmio, hpet_desc.is_counter_64bit());
                let mut calibrator = ApicTimerCalibrator::new(lapic_cal, hpet);
                calibrator
                    .calibrate_micros(10_000)
                    .ok()
                    .and_then(|c| c.counter_frequency())
            })
            .unwrap_or_else(|| CounterFrequency::new(1_000_000).expect("non-zero frequency"));

        let mut page_table_pool = [X86PageTable::empty(); 16];
        let mut mmu = SafeX86Mmu::new(X86Mmu::<HardwareCr3TlbFence, 8>::with_pcid(
            HardwareCr3TlbFence::new(),
            0x0010_0000,
            cpu.pcid_mode(),
            &mut page_table_pool,
        ));
        let lapic_mmio = BoundedMmio::new(
            HardwareMmioBus::with_phys_offset(lapic_phys, self.phys_offset),
            APIC_MMIO_SPAN,
        );
        let ioapic_mmio = BoundedMmio::new(
            HardwareMmioBus::with_phys_offset(ioapic_phys, self.phys_offset),
            APIC_MMIO_SPAN,
        );
        let mut raw_apic = ApicIrqChip::new(lapic_mmio, ioapic_mmio);
        raw_apic.initialize();
        #[cfg(feature = "profile-desktop")]
        {
            // Unmask i8042 keyboard (GSI 1) and auxiliary touchpad (GSI 12) on the I/O APIC.
            let _ = raw_apic.unmask(IrqLine::new(1));
            let _ = raw_apic.unmask(IrqLine::new(12));
        }
        let mut safe_irq = SafeApicIrqChip::new(raw_apic);
        let mut irq_chip = CountedIrqChip::new(&mut safe_irq as &mut dyn IrqChip);
        let mut timer = ApicTimer::new(
            BoundedMmio::new(
                HardwareMmioBus::with_phys_offset(lapic_phys, self.phys_offset),
                APIC_MMIO_SPAN,
            ),
            MonotonicTsc::new(HardwareRdtsc::new(), 0),
            calibrated_freq,
            0,
        );
        if let Some(quantum) = TimerQuantum::from_millis(10) {
            let _ = timer.arm(quantum);
        }
        let contexts = X86ContextBank::<16>::new();
        let substrate = HardwareSubstrate::with_contexts(
            &mut mmu as &mut dyn Mmu,
            &mut irq_chip as &mut dyn IrqChip,
            &mut timer as &mut dyn Timer,
            contexts,
        );

        let mut hw_iommu = topology
            .iommu_vendor()
            .map(|vendor| VendorTaggedIommu::new(X86Iommu::<64>::new(), vendor));
        let mut absent_iommu = AbsentIommu::new();
        let iommu: &mut dyn Iommu = match hw_iommu.as_mut() {
            Some(present) => present,
            None => &mut absent_iommu,
        };

        let mut raw_platform =
            X86_64Platform::new(cpu, trap::LiveTrapEventSource::new(), substrate, iommu);
        let mut iommu_platform = IommuEnforcedPlatform::new(&mut raw_platform as &mut dyn Platform);
        let mut audited_platform =
            AuditedX86Platform::new(&mut iommu_platform as &mut dyn Platform);
        let platform = AsidCompensatedPlatform::new(&mut audited_platform as &mut dyn Platform);

        let kernel = LoggedKernel::new(Microkernel::new(platform));
        let _live = kernel.boot(console);

        if let Some(raw_module) = self.update_module {
            updater::run_usb_disk_updater(
                self.boot_info,
                self.phys_offset,
                &topology,
                raw_module,
                console,
            );
        }

        if topology.i2c_host_count() > 0 || topology.i2c_hid_target_count() > 0 {
            Scribe::new(&mut *console).inscribe_line(format_args!(
                "[x86_64] ACPI I2C-HID discovery: {} host(s), {} target(s)",
                topology.i2c_host_count(),
                topology.i2c_hid_target_count()
            ));
        }

        if self.boot_mode.is_live_demo() {
            Scribe::new(&mut *console)
                .println("[x86_64] Boot mode: live-demo (volatile RAM, SATA untouched)");
        }

        #[cfg(feature = "profile-desktop")]
        desktop_boot::launch_interactive_session(
            self.boot_info,
            self.phys_offset,
            &topology,
            self.boot_mode,
        );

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

/// Emits a structured `[PANIC]` diagnostic over COM1 and, in `profile-desktop`, onto the active
/// linear framebuffer banner (`FramebufferConsole`) for COM1-less PCs.
pub fn report_panic(info: &PanicInfo<'_>) {
    let mut com1 = Com1Serial::new(BoundedPortBus::new(
        HardwarePortBus,
        COM1_BASE_PORT,
        COM1_PORT_SPAN,
    ));
    com1.initialize();
    let mut serial = CrlfConsole::new(com1);
    Scribe::new(&mut serial).inscribe_line(format_args!("[PANIC] {info}"));

    #[cfg(feature = "profile-desktop")]
    desktop_boot::paint_panic_args(format_args!("[PANIC] {info}"));
}

/// Emits a structured CPU exception diagnostic (`#DE`, `#UD`, `#DF`, `#GP`, `#PF`) over COM1 and
/// the crimson framebuffer banner before halting cleanly.
pub(crate) fn report_exception(vector: u8, error_code: u64, rip: u64, cr2: u64) -> ! {
    let mut com1 = Com1Serial::new(BoundedPortBus::new(
        HardwarePortBus,
        COM1_BASE_PORT,
        COM1_PORT_SPAN,
    ));
    com1.initialize();
    let mut serial = CrlfConsole::new(com1);
    Scribe::new(&mut serial).inscribe_line(format_args!(
        "[PANIC] x86_64 exception vec={vector} err={error_code:#x} rip={rip:#x} cr2={cr2:#x}"
    ));

    #[cfg(feature = "profile-desktop")]
    desktop_boot::paint_panic_args(format_args!(
        "[PANIC] x86_64 exception vec={vector} err={error_code:#x} rip={rip:#x} cr2={cr2:#x}"
    ));

    CpuHalt::new().forever()
}

#[cfg(feature = "profile-desktop")]
mod desktop_boot {
    use core::fmt;
    use core::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};

    use badger_abi::TaskStatus;
    use badger_compositor::{
        Chrome, DesktopCompositor, DesktopScene, DesktopTheme, Framebuffer, IntentOverlay,
        NavFocus, Rect, StatusTelemetry, ThemeMode,
    };
    use badger_core::{Console, MirroredConsole, Scribe};
    use badger_intent::ProposalList;
    use badger_workspace::{TaskKind, Workspace};
    use badger_x86_64::{
        AcpiBoardTopology, BgrSwizzledFramebuffer, BootSessionMode, ClippedGopFramebuffer,
        CountedGopFramebuffer, FramebufferConsole, GopFramebuffer, GopPixelFormat, UefiBoot,
        UefiFramebuffer,
    };

    const PANIC_BANNER_HEIGHT_PX: u32 = 72;
    const FORMAT_BGRX: u8 = 0;
    const FORMAT_RGBX: u8 = 1;

    /// Atomic snapshot of the active linear framebuffer for COM1-free panic banners.
    static PANIC_FB_VIRT: AtomicU64 = AtomicU64::new(0);
    static PANIC_FB_WIDTH: AtomicU32 = AtomicU32::new(0);
    static PANIC_FB_HEIGHT: AtomicU32 = AtomicU32::new(0);
    static PANIC_FB_STRIDE: AtomicU32 = AtomicU32::new(0);
    static PANIC_FB_FORMAT: AtomicU8 = AtomicU8::new(FORMAT_BGRX);

    pub(crate) fn map_framebuffer_slice<'a>(
        fb_info: UefiFramebuffer,
        phys_offset: u64,
    ) -> Option<&'a mut [u32]> {
        let byte_len = fb_info.byte_len()?;
        let pixel_count = usize::try_from(byte_len / 4).ok()?;
        if fb_info.phys_base() == 0 || pixel_count == 0 {
            return None;
        }
        let virt = fb_info.phys_base().checked_add(phys_offset)?;
        let ptr = usize::try_from(virt).ok()? as *mut u32;
        // SAFETY: Firmware/bootloader guarantees `fb_info.phys_base() + phys_offset` points to a
        // valid mapped 32-bit linear framebuffer of `pixel_count` u32 pixels, and callers ensure
        // exclusive non-overlapping borrows across boot stages.
        Some(unsafe { core::slice::from_raw_parts_mut(ptr, pixel_count) })
    }

    /// Publishes the mapped linear framebuffer descriptor for [`paint_panic_banner`].
    pub fn register_panic_framebuffer(boot_info: &UefiBoot, phys_offset: u64) {
        let Some(fb_info) = boot_info.framebuffer() else {
            return;
        };
        if fb_info.phys_base() == 0 || fb_info.byte_len().is_none() {
            return;
        }
        let Some(virt) = fb_info.phys_base().checked_add(phys_offset) else {
            return;
        };
        let format_tag = match fb_info.format() {
            GopPixelFormat::Bgrx8888 => FORMAT_BGRX,
            GopPixelFormat::Rgbx8888 => FORMAT_RGBX,
        };
        PANIC_FB_WIDTH.store(fb_info.width(), Ordering::Relaxed);
        PANIC_FB_HEIGHT.store(fb_info.height(), Ordering::Relaxed);
        PANIC_FB_STRIDE.store(fb_info.stride_pixels(), Ordering::Relaxed);
        PANIC_FB_FORMAT.store(format_tag, Ordering::Relaxed);
        PANIC_FB_VIRT.store(virt, Ordering::Release);
    }

    /// Mirrors early boot status onto COM1 and the linear framebuffer (before the desktop paints).
    pub fn announce_early_boot(boot_info: &UefiBoot, phys_offset: u64, console: &mut dyn Console) {
        let Some(fb_info) = boot_info.framebuffer() else {
            Scribe::new(console).println("Booting Badger OS x86_64 Long-Mode adapter...");
            return;
        };
        let Some(pixels) = map_framebuffer_slice(fb_info, phys_offset) else {
            Scribe::new(console).println("Booting Badger OS x86_64 Long-Mode adapter...");
            return;
        };
        let Ok(mut base) = GopFramebuffer::new(fb_info, pixels) else {
            Scribe::new(console).println("Booting Badger OS x86_64 Long-Mode adapter...");
            return;
        };
        match fb_info.format() {
            GopPixelFormat::Bgrx8888 => {
                let mut screen = FramebufferConsole::new(&mut base as &mut dyn Framebuffer);
                screen.clear();
                let mut mirrored = MirroredConsole::new(console, &mut screen);
                Scribe::new(&mut mirrored).println("Booting Badger OS x86_64 Long-Mode adapter...");
            }
            GopPixelFormat::Rgbx8888 => {
                let mut swizzled = BgrSwizzledFramebuffer::new(&mut base as &mut dyn Framebuffer);
                let mut screen = FramebufferConsole::new(&mut swizzled as &mut dyn Framebuffer);
                screen.clear();
                let mut mirrored = MirroredConsole::new(console, &mut screen);
                Scribe::new(&mut mirrored).println("Booting Badger OS x86_64 Long-Mode adapter...");
            }
        }
    }

    /// Paints a crimson panic/exception strip across the top of the active framebuffer if registered.
    pub fn paint_panic_args(args: fmt::Arguments<'_>) {
        let virt = PANIC_FB_VIRT.load(Ordering::Acquire);
        if virt == 0 {
            return;
        }
        let width = PANIC_FB_WIDTH.load(Ordering::Relaxed);
        let height = PANIC_FB_HEIGHT.load(Ordering::Relaxed);
        let stride = PANIC_FB_STRIDE.load(Ordering::Relaxed);
        let format = if PANIC_FB_FORMAT.load(Ordering::Relaxed) == FORMAT_RGBX {
            GopPixelFormat::Rgbx8888
        } else {
            GopPixelFormat::Bgrx8888
        };
        let fb_info = UefiFramebuffer::with_format(virt, width, height, stride, format);
        let Some(pixels) = map_framebuffer_slice(fb_info, 0) else {
            return;
        };
        let Ok(mut base) = GopFramebuffer::new(fb_info, pixels) else {
            return;
        };
        match format {
            GopPixelFormat::Bgrx8888 => {
                let mut banner = FramebufferConsole::panic_banner(
                    &mut base as &mut dyn Framebuffer,
                    PANIC_BANNER_HEIGHT_PX,
                );
                banner.clear();
                Scribe::new(&mut banner).inscribe_line(args);
            }
            GopPixelFormat::Rgbx8888 => {
                let mut swizzled = BgrSwizzledFramebuffer::new(&mut base as &mut dyn Framebuffer);
                let mut banner = FramebufferConsole::panic_banner(
                    &mut swizzled as &mut dyn Framebuffer,
                    PANIC_BANNER_HEIGHT_PX,
                );
                banner.clear();
                Scribe::new(&mut banner).inscribe_line(args);
            }
        }
    }

    /// Launches the live PS/2 interactive desktop loop if a valid linear framebuffer is mapped.
    pub fn launch_interactive_session(
        boot_info: &UefiBoot,
        phys_offset: u64,
        topology: &AcpiBoardTopology,
        boot_mode: BootSessionMode,
    ) {
        let Some(fb_info) = boot_info.framebuffer() else {
            return;
        };
        let Some(pixels) = map_framebuffer_slice(fb_info, phys_offset) else {
            return;
        };
        crate::desktop::run_interactive_desktop(
            fb_info,
            pixels,
            boot_info,
            phys_offset,
            topology,
            boot_mode,
        )
    }

    /// Encapsulated UEFI GOP / Limine linear desktop presenter rendering the initial
    /// Intent-First Desktop frame.
    pub struct DesktopBootSurface<'a> {
        boot_info: &'a UefiBoot,
        phys_offset: u64,
    }

    impl<'a> DesktopBootSurface<'a> {
        /// Primary code-free constructor.
        pub const fn new(boot_info: &'a UefiBoot, phys_offset: u64) -> Self {
            Self {
                boot_info,
                phys_offset,
            }
        }

        /// Presents the initial desktop frame onto the linear framebuffer.
        pub fn present(&self, console: &mut dyn Console) {
            let mut scribe = Scribe::new(&mut *console);
            scribe.println("[x86_64] Profile: profile-desktop (UEFI GOP + badger-compositor)");
            let Some(fb_info) = self.boot_info.framebuffer() else {
                scribe.println(
                    "[x86_64] UEFI GOP framebuffer absent in handoff; serial-only fallback",
                );
                return;
            };
            let Some(pixels) = map_framebuffer_slice(fb_info, self.phys_offset) else {
                return;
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
                    NavFocus::Typing,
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
                    let mut surface =
                        CountedGopFramebuffer::new(&mut clipped as &mut dyn Framebuffer);
                    let _ = compositor.render(&scene, &mut surface);
                }
                GopPixelFormat::Rgbx8888 => {
                    let mut swizzled =
                        BgrSwizzledFramebuffer::new(&mut base as &mut dyn Framebuffer);
                    let mut clipped =
                        ClippedGopFramebuffer::new(&mut swizzled as &mut dyn Framebuffer, clip);
                    let mut surface =
                        CountedGopFramebuffer::new(&mut clipped as &mut dyn Framebuffer);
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

/// Boot-protocol-neutral `x86_64` entry point supporting both 1:1 identity mapping
/// (`phys_offset == 0`, UEFI) and higher-half direct maps (`phys_offset == HHDM`, Limine),
/// with an optional USB-loaded [`RawLimineModule`] and explicit [`BootSessionMode`]
/// (`Persistent` vs. volatile RAM `LiveDemo`).
pub fn badger_x86_entry_with_options(
    boot_info: &UefiBoot,
    phys_offset: u64,
    update_module: Option<RawLimineModule>,
    boot_mode: BootSessionMode,
) -> ! {
    let mut com1 = Com1Serial::new(BoundedPortBus::new(
        HardwarePortBus,
        COM1_BASE_PORT,
        COM1_PORT_SPAN,
    ));
    com1.initialize();
    let mut console = PrefixedConsole::new(CrlfConsole::new(com1), b"[badger-x86_64] ");
    X86BootHandoff::with_phys_offset(boot_info, phys_offset, update_module, boot_mode)
        .boot(&mut console)
}

/// Boot-protocol-neutral `x86_64` entry point supporting both 1:1 identity mapping
/// (`phys_offset == 0`, UEFI) and higher-half direct maps (`phys_offset == HHDM`, Limine),
/// with an optional USB-loaded [`RawLimineModule`] launching the native GPT A/B disk updater.
pub fn badger_x86_entry_with_update(
    boot_info: &UefiBoot,
    phys_offset: u64,
    update_module: Option<RawLimineModule>,
) -> ! {
    badger_x86_entry_with_options(
        boot_info,
        phys_offset,
        update_module,
        BootSessionMode::Persistent,
    )
}

/// Boot-protocol-neutral `x86_64` entry point supporting both 1:1 identity mapping
/// (`phys_offset == 0`, UEFI) and higher-half direct maps (`phys_offset == HHDM`, Limine).
#[no_mangle]
pub extern "C" fn badger_x86_entry(boot_info: &UefiBoot, phys_offset: u64) -> ! {
    badger_x86_entry_with_update(boot_info, phys_offset, None)
}

/// Direct UEFI bootloader handoff entry point (`EFI/BOOT/BOOTX64.EFI -> adapter-x86_64`,
/// 1:1 identity-mapped `phys_offset = 0`).
#[no_mangle]
pub extern "C" fn badger_uefi_entry(boot_info: &UefiBoot) -> ! {
    badger_x86_entry(boot_info, 0)
}
