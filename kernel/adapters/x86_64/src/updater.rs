//! Bare-metal USB-to-SATA GPT A/B installer and updater bridge for `adapter-x86_64`.
//!
//! Invoked exclusively when Limine supplies a boot module (`badger-update.bin`) via
//! `LIMINE_MODULE_REQUEST`. Keeps all bare-metal `unsafe` strictly inside:
//! - [`MappedModuleSlice`] (mapping the bootloader-provided RAM module)
//! - [`MappedDmaPage`] & [`HardwareAhciDescriptors`] (HHDM-mapped 4-KiB physical AHCI DMA frames)
//!
//! All package verification, GPT parsing, A/B slot switching, and SATA protocol logic live in
//! `#![forbid(unsafe_code)]` [`badger_x86_64::gpt_updater`] and [`badger_ahci`].

use core::arch::asm;
use core::sync::atomic::{fence, Ordering};

use badger_abi::{CapSlot, DmaHandle, ExclusivePage};
use badger_ahci::{
    AhciDescriptorSink, AhciPort, AhciPortDmaLayout, AHCI_MMIO_SPAN, COMMAND_HEADER_BYTES,
    COMMAND_TABLE_BYTES,
};
use badger_core::{Console, Scribe};
use badger_dma::{
    DmaAddress, DmaBuf, DmaChannel, DmaFault, DmaRequest, DmaStorage, DmaTicket, TransferProgress,
    CACHE_LINE_SIZE, PAGE_SIZE,
};
use badger_x86_64::{
    AcpiBoardTopology, AcpiPowerController, BoundedMmio, BoundedPortBus, BusFault, DiskUpdater,
    EcamConfigSpace, FadtPowerDescriptor, PciConfigSpace, PciEcamScanner, PortBus, RawLimineModule,
    UefiBoot, UefiMemoryKind, UpdateMode, UpdatePackage, UpdatePlan, UpdateProgress, UpdateStage,
    COM1_BASE_PORT, COM1_PORT_SPAN, PCI_CMD_BUS_MASTER, PCI_CMD_MEMORY_SPACE,
    PCI_REG_COMMAND_STATUS,
};

#[cfg(feature = "profile-desktop")]
use badger_compositor::{Framebuffer, InputEvent};
#[cfg(feature = "profile-desktop")]
use badger_core::MirroredConsole;
#[cfg(feature = "profile-desktop")]
use badger_ps2::{
    I8042Controller, Ps2Event, Ps2InputDevice, Ps2Layout, Ps2PacketByte, PS2_DATA_PORT,
    PS2_STATUS_CMD_PORT,
};
#[cfg(feature = "profile-desktop")]
use badger_x86_64::{
    BgrSwizzledFramebuffer, FramebufferConsole, GopFramebuffer, GopPixelFormat, UefiFramebuffer,
};

use crate::{CpuHalt, HardwareMmioBus, HardwarePortBus};

/// Maximum accepted USB update module size (`128 MiB`, safely below 1015PX 2 GiB RAM).
const MAX_UPDATE_MODULE_BYTES: u64 = 128 * 1024 * 1024;
/// Minimum physical base for allocating the 4 contiguous AHCI DMA frames (`1 MiB`).
const MIN_DMA_PHYS_BASE: u64 = 0x0010_0000;
/// Number of 4 KiB physical frames reserved for AHCI (`CLB`, `FB`, `CTBA`, `Data`).
const AHCI_DMA_FRAMES: u64 = 4;
/// COM1 Line Status Register Data Ready bit (`LSR.DR`).
const UART_LSR_DR: u8 = 1 << 0;

/// User decision harvested from the PS/2 keyboard (1015PX) or COM1 serial (QEMU).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UserAction {
    Confirm,
    Reboot,
    PowerOff,
}

/// Hardware-backed 4 KiB DMA page mapped directly onto a physical conventional-RAM frame
/// via HHDM (`phys + phys_offset`) so AHCI PRDT bus addresses alias the exact bytes accessed by CPU.
struct MappedDmaPage<'a> {
    bytes: &'a mut [u8; PAGE_SIZE],
}

impl<'a> MappedDmaPage<'a> {
    /// # Safety
    /// Caller guarantees `phys_addr` is a dedicated, 4-KiB-aligned usable physical frame mapped
    /// writable at `phys_addr + phys_offset` with exclusive lifetime `'a`.
    unsafe fn from_phys(phys_addr: u64, phys_offset: u64) -> Option<Self> {
        let virt = phys_addr.checked_add(phys_offset)?;
        let ptr = usize::try_from(virt).ok()? as *mut [u8; PAGE_SIZE];
        let bytes = unsafe { &mut *ptr };
        bytes.fill(0);
        Some(Self { bytes })
    }
}

impl DmaStorage for MappedDmaPage<'_> {
    const ALIGNMENT: usize = PAGE_SIZE;
    const CAPACITY: usize = PAGE_SIZE;

    fn as_bytes(&self) -> &[u8] {
        self.bytes
    }

    fn as_bytes_mut(&mut self) -> &mut [u8] {
        self.bytes
    }

    fn scrub(&mut self) {
        self.bytes.fill(0);
    }
}

/// Bare-metal [`AhciDescriptorSink`] writing 32-byte Command Headers and 144-byte Command Tables
/// directly into the HHDM-mapped physical `CLB` and `CTBA` frames with full memory barriers.
struct HardwareAhciDescriptors<'a> {
    clb_frame: &'a mut [u8; PAGE_SIZE],
    ctba_frame: &'a mut [u8; PAGE_SIZE],
}

impl<'a> HardwareAhciDescriptors<'a> {
    /// # Safety
    /// Caller guarantees `clb_phys`, `fb_phys`, and `ctba_phys` are three distinct, dedicated
    /// 4-KiB-aligned usable physical frames mapped writable via `phys_offset`.
    unsafe fn from_phys(
        clb_phys: u64,
        fb_phys: u64,
        ctba_phys: u64,
        phys_offset: u64,
    ) -> Option<Self> {
        let clb_virt = clb_phys.checked_add(phys_offset)?;
        let fb_virt = fb_phys.checked_add(phys_offset)?;
        let ctba_virt = ctba_phys.checked_add(phys_offset)?;
        let clb_frame = unsafe { &mut *(usize::try_from(clb_virt).ok()? as *mut [u8; PAGE_SIZE]) };
        let fb_frame = unsafe { &mut *(usize::try_from(fb_virt).ok()? as *mut [u8; PAGE_SIZE]) };
        let ctba_frame =
            unsafe { &mut *(usize::try_from(ctba_virt).ok()? as *mut [u8; PAGE_SIZE]) };
        clb_frame.fill(0);
        fb_frame.fill(0);
        ctba_frame.fill(0);
        fence(Ordering::SeqCst);
        Some(Self {
            clb_frame,
            ctba_frame,
        })
    }
}

impl AhciDescriptorSink for HardwareAhciDescriptors<'_> {
    fn write_command_header(
        &mut self,
        slot: usize,
        header: &[u8; COMMAND_HEADER_BYTES],
    ) -> Result<(), BusFault> {
        let off = slot
            .checked_mul(COMMAND_HEADER_BYTES)
            .ok_or(BusFault::OutOfRange)?;
        if off + COMMAND_HEADER_BYTES > self.clb_frame.len() {
            return Err(BusFault::OutOfRange);
        }
        self.clb_frame[off..off + COMMAND_HEADER_BYTES].copy_from_slice(header);
        fence(Ordering::SeqCst);
        Ok(())
    }

    fn write_command_table(
        &mut self,
        slot: usize,
        table: &[u8; COMMAND_TABLE_BYTES],
    ) -> Result<(), BusFault> {
        if slot != 0 {
            return Err(BusFault::OutOfRange);
        }
        self.ctba_frame[..COMMAND_TABLE_BYTES].copy_from_slice(table);
        fence(Ordering::SeqCst);
        Ok(())
    }
}

/// Coherent x86_64 [`DmaChannel`] enforcing full memory fences around AHCI DMA submission and
/// completion (x86_64 PCIe/SATA DMA is hardware cache-coherent with CPU caches).
struct CoherentX86DmaChannel {
    next_ticket: u64,
    active_len: usize,
}

impl CoherentX86DmaChannel {
    const fn new() -> Self {
        Self {
            next_ticket: 1,
            active_len: 0,
        }
    }
}

impl DmaChannel for CoherentX86DmaChannel {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        if request.bus_addr().raw() == 0
            || !request
                .bus_addr()
                .raw()
                .is_multiple_of(CACHE_LINE_SIZE as u64)
        {
            return Err(DmaFault::MisalignedAddress);
        }
        fence(Ordering::SeqCst);
        let id = self.next_ticket;
        self.next_ticket = self.next_ticket.saturating_add(1);
        self.active_len = request.range().len();
        Ok(DmaTicket::new(id))
    }

    fn poll(&mut self, _ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        // `AhciPort` already polled `PxCI == 0` before polling the DMA ticket.
        fence(Ordering::SeqCst);
        Ok(TransferProgress::Completed {
            bytes_transferred: self.active_len,
        })
    }

    fn abort(&mut self, _ticket: DmaTicket) -> Result<(), DmaFault> {
        fence(Ordering::SeqCst);
        self.active_len = 0;
        Ok(())
    }
}

/// Selects 4 contiguous 4-KiB conventional RAM frames from the Limine memory map (`>= 1 MiB`)
/// for AHCI command list, received FIS, command table, and DMA transfer buffer.
fn select_ahci_dma_phys_base(boot_info: &UefiBoot) -> Option<u64> {
    let mut fallback: Option<u64> = None;
    for idx in 0..boot_info.region_count() {
        let Some(region) = boot_info.region(idx) else {
            continue;
        };
        if region.kind() != UefiMemoryKind::ConventionalRam || region.page_count() < AHCI_DMA_FRAMES
        {
            continue;
        }
        let base = region.base().raw();
        let end = base.checked_add(region.page_count().checked_mul(PAGE_SIZE as u64)?)?;
        // Prefer an address >= 16 MiB (well clear of low memory and legacy BIOS ranges).
        let preferred = base.max(0x0100_0000);
        if preferred.checked_add(AHCI_DMA_FRAMES * PAGE_SIZE as u64)? <= end {
            return Some(preferred);
        }
        let low_ok = base.max(MIN_DMA_PHYS_BASE);
        if fallback.is_none() && low_ok.checked_add(AHCI_DMA_FRAMES * PAGE_SIZE as u64)? <= end {
            fallback = Some(low_ok);
        }
    }
    fallback
}

/// Maps the bootloader-supplied Limine module into an immutable byte slice after bounds checks.
fn map_module_slice<'a>(module: RawLimineModule) -> Option<&'a [u8]> {
    if !module.is_valid() || module.size() > MAX_UPDATE_MODULE_BYTES {
        return None;
    }
    let ptr = usize::try_from(module.address()).ok()? as *const u8;
    let len = usize::try_from(module.size()).ok()?;
    // SAFETY: Limine maps the boot module read-only/readable for its exact `size` at `address`
    // in kernel-accessible memory for the entire lifetime of the boot session.
    Some(unsafe { core::slice::from_raw_parts(ptr, len) })
}

/// Console progress reporter formatting percentage milestones cleanly onto both COM1 and display.
struct ConsoleUpdateProgress<'a> {
    console: &'a mut dyn Console,
    last_write_pct: u64,
    last_verify_pct: u64,
}

impl<'a> ConsoleUpdateProgress<'a> {
    fn new(console: &'a mut dyn Console) -> Self {
        Self {
            console,
            last_write_pct: 101,
            last_verify_pct: 101,
        }
    }
}

impl UpdateProgress for ConsoleUpdateProgress<'_> {
    fn on_stage(&mut self, stage: UpdateStage) {
        let mut scribe = Scribe::new(&mut *self.console);
        match stage {
            UpdateStage::WritingBootloader => {
                scribe.println("[UPDATE] Schreibe Limine BIOS Stage 2 (Partition 1)...");
            }
            UpdateStage::WritingSlot {
                slot,
                written_sectors,
                total_sectors,
            } => {
                let pct = written_sectors
                    .saturating_mul(100)
                    .checked_div(total_sectors)
                    .unwrap_or(100);
                if self.last_write_pct == 101
                    || pct >= self.last_write_pct.saturating_add(10)
                    || pct == 100
                {
                    self.last_write_pct = pct;
                    scribe.inscribe_line(format_args!(
                        "[UPDATE] Schreibe {} ({pct}% - {written_sectors}/{total_sectors} Sektoren)...",
                        slot.label()
                    ));
                }
            }
            UpdateStage::VerifyingSlot {
                slot,
                verified_sectors,
                total_sectors,
            } => {
                let pct = verified_sectors
                    .saturating_mul(100)
                    .checked_div(total_sectors)
                    .unwrap_or(100);
                if self.last_verify_pct == 101
                    || pct >= self.last_verify_pct.saturating_add(25)
                    || pct == 100
                {
                    self.last_verify_pct = pct;
                    scribe.inscribe_line(format_args!(
                        "[UPDATE] Pruefe SHA-256 Readback {} ({pct}%)...",
                        slot.label()
                    ));
                }
            }
            UpdateStage::SwitchingActiveSlot { target } => {
                scribe.inscribe_line(format_args!(
                    "[UPDATE] Aktiviere GPT {} atomar...",
                    target.label()
                ));
            }
            UpdateStage::Completed { active_slot } => {
                scribe.inscribe_line(format_args!(
                    "[UPDATE] Fertig! Aktiver Boot-Slot: {}.",
                    active_slot.label()
                ));
            }
        }
    }
}

/// Polls COM1 RX (`0x3F8`) non-blockingly for an ASCII control key (`j`/`y`/`r`/`p`).
fn poll_serial_action() -> Option<UserAction> {
    let mut port = BoundedPortBus::new(HardwarePortBus, COM1_BASE_PORT, COM1_PORT_SPAN);
    let lsr = port.read_u8(5).ok()?;
    if (lsr & UART_LSR_DR) == 0 {
        return None;
    }
    let ch = port.read_u8(0).ok()?;
    match ch {
        b'j' | b'J' | b'y' | b'Y' => Some(UserAction::Confirm),
        b'r' | b'R' => Some(UserAction::Reboot),
        b'p' | b'P' => Some(UserAction::PowerOff),
        _ => None,
    }
}

/// Waits for an explicit keyboard or serial action (`Confirm`, `Reboot`, or `PowerOff`).
fn wait_for_user_action(allow_confirm: bool) -> UserAction {
    #[cfg(feature = "profile-desktop")]
    let mut ps2 = {
        let controller = I8042Controller::new(
            BoundedPortBus::new(HardwarePortBus, PS2_DATA_PORT, 1),
            BoundedPortBus::new(HardwarePortBus, PS2_STATUS_CMD_PORT, 1),
        );
        let mut dev = Ps2InputDevice::new(controller, Ps2Layout::EnUs, 1024, 600);
        let _ = dev.initialize();
        dev
    };

    loop {
        if let Some(action) = poll_serial_action() {
            if allow_confirm || action != UserAction::Confirm {
                return action;
            }
        }

        #[cfg(feature = "profile-desktop")]
        {
            while let Some((is_aux, byte)) = crate::trap::pop_ps2_irq_byte() {
                if is_aux {
                    continue;
                }
                if let Some(Ps2Event::Input(InputEvent::Key(stroke))) =
                    ps2.feed_packet(Ps2PacketByte::Keyboard(byte))
                {
                    if let Some(action) = map_key_char(stroke.resolved_char()) {
                        if allow_confirm || action != UserAction::Confirm {
                            return action;
                        }
                    }
                }
            }
            if let Ok(Some(Ps2Event::Input(InputEvent::Key(stroke)))) = ps2.poll_next() {
                if let Some(action) = map_key_char(stroke.resolved_char()) {
                    if allow_confirm || action != UserAction::Confirm {
                        return action;
                    }
                }
            }
        }

        // Low-power pause until next IRQ (APIC timer / PS/2).
        // SAFETY: Ring-0 idle halt with interrupts enabled.
        unsafe {
            asm!("sti", "hlt", options(nomem, nostack));
        }
    }
}

#[cfg(feature = "profile-desktop")]
fn map_key_char(ch: Option<char>) -> Option<UserAction> {
    match ch {
        Some('j' | 'J' | 'y' | 'Y') => Some(UserAction::Confirm),
        Some('r' | 'R') => Some(UserAction::Reboot),
        Some('p' | 'P') => Some(UserAction::PowerOff),
        _ => None,
    }
}

fn execute_power_action(action: UserAction, fadt: Option<FadtPowerDescriptor>) -> ! {
    let mut power = AcpiPowerController::new(HardwarePortBus, fadt);
    match action {
        UserAction::Reboot => {
            let _ = power.reboot();
        }
        UserAction::PowerOff => {
            let _ = power.shutdown_s5();
        }
        UserAction::Confirm => {}
    }
    CpuHalt::new().forever()
}

fn run_updater_on_console(
    boot_info: &UefiBoot,
    phys_offset: u64,
    topology: &AcpiBoardTopology,
    raw_module: RawLimineModule,
    console: &mut dyn Console,
) -> ! {
    {
        let mut scribe = Scribe::new(&mut *console);
        scribe.println("============================================================");
        scribe.println("  Badger OS USB Installer & Updater (GPT A/B, 100% nativ)");
        scribe.println("============================================================");
    }

    let Some(raw_bytes) = map_module_slice(raw_module) else {
        Scribe::new(&mut *console).println("[FEHLER] Limine-Update-Modul ungueltig oder zu gross.");
        finish_and_wait_power(console, topology.fadt());
    };

    let package = match UpdatePackage::parse_and_verify(raw_bytes) {
        Ok(pkg) => pkg,
        Err(err) => {
            Scribe::new(&mut *console).inscribe_line(format_args!(
                "[FEHLER] Update-Paket Pruefung fehlgeschlagen: {err}"
            ));
            finish_and_wait_power(console, topology.fadt());
        }
    };
    {
        let hdr = package.header();
        Scribe::new(&mut *console).inscribe_line(format_args!(
            "[OK] USB-Paket {} geprueft (Slot: {} KiB, SHA-256 OK)",
            hdr.version(),
            hdr.slot_image_len() / 1024
        ));
    }

    // Discover SATA AHCI controller via ACPI MCFG and enable Memory Space + Bus Master DMA.
    let Some(mcfg) = topology.mcfg() else {
        Scribe::new(&mut *console).println("[FEHLER] ACPI MCFG fehlt - kein PCIe-AHCI gefunden.");
        finish_and_wait_power(console, topology.fadt());
    };
    let bus0_span = mcfg.mmio_span().min(1024 * 1024);
    let ecam_mmio = BoundedMmio::new(
        HardwareMmioBus::with_phys_offset(mcfg.base_phys(), phys_offset),
        bus0_span,
    );
    let mut ecam = EcamConfigSpace::new(mcfg, ecam_mmio);
    let ahci_dev = {
        let scanner = PciEcamScanner::new(&mut ecam, mcfg.start_bus(), mcfg.start_bus());
        match scanner.find_ahci_controller() {
            Ok(Some(dev)) => dev,
            _ => {
                Scribe::new(&mut *console)
                    .println("[FEHLER] Kein SATA AHCI-Controller (01:06:01) gefunden.");
                finish_and_wait_power(console, topology.fadt());
            }
        }
    };

    if let Ok(cmd) = ecam.read_u32(ahci_dev.bdf(), PCI_REG_COMMAND_STATUS) {
        let _ = ecam.write_u32(
            ahci_dev.bdf(),
            PCI_REG_COMMAND_STATUS,
            cmd | PCI_CMD_MEMORY_SPACE | PCI_CMD_BUS_MASTER,
        );
    }

    let Some(dma_phys_base) = select_ahci_dma_phys_base(boot_info) else {
        Scribe::new(&mut *console)
            .println("[FEHLER] Keine 4 freien physischen 4-KiB-Seiten fuer AHCI-DMA gefunden.");
        finish_and_wait_power(console, topology.fadt());
    };
    let clb_phys = dma_phys_base;
    let fb_phys = dma_phys_base + PAGE_SIZE as u64;
    let ctba_phys = dma_phys_base + (2 * PAGE_SIZE as u64);
    let data_phys = dma_phys_base + (3 * PAGE_SIZE as u64);

    let Some(dma_layout) = AhciPortDmaLayout::new(
        DmaAddress::new(clb_phys),
        DmaAddress::new(fb_phys),
        DmaAddress::new(ctba_phys),
    ) else {
        Scribe::new(&mut *console).println("[FEHLER] AHCI-DMA-Layout Ausrichtung ungueltig.");
        finish_and_wait_power(console, topology.fadt());
    };

    // SAFETY: `dma_phys_base..+16KiB` is exclusively selected from Limine's usable RAM map.
    let Some(descriptors) =
        (unsafe { HardwareAhciDescriptors::from_phys(clb_phys, fb_phys, ctba_phys, phys_offset) })
    else {
        Scribe::new(&mut *console).println("[FEHLER] AHCI-Deskriptor-Mapping fehlgeschlagen.");
        finish_and_wait_power(console, topology.fadt());
    };
    let Some(data_page) = (unsafe { MappedDmaPage::from_phys(data_phys, phys_offset) }) else {
        Scribe::new(&mut *console).println("[FEHLER] AHCI-DMA-Datenpuffer-Mapping fehlgeschlagen.");
        finish_and_wait_power(console, topology.fadt());
    };

    let dma_buf = DmaBuf::new(
        data_page,
        ExclusivePage::new(CapSlot::new(0)),
        DmaAddress::new(data_phys),
    );
    let ahci_mmio = BoundedMmio::new(
        HardwareMmioBus::with_phys_offset(ahci_dev.bar5_phys(), phys_offset),
        AHCI_MMIO_SPAN,
    );

    let mut ahci_port = match AhciPort::probe_and_init(
        ahci_mmio,
        descriptors,
        CoherentX86DmaChannel::new(),
        DmaHandle::new(CapSlot::new(1)),
        dma_layout,
        dma_buf,
        1,
    ) {
        Ok(port) => port,
        Err(err) => {
            Scribe::new(&mut *console).inscribe_line(format_args!(
                "[FEHLER] AHCI-Port Init fehlgeschlagen: {err}"
            ));
            finish_and_wait_power(console, topology.fadt());
        }
    };

    let disk_sectors = match ahci_port.identify_sectors() {
        Ok(sectors) => sectors,
        Err(err) => {
            Scribe::new(&mut *console).inscribe_line(format_args!(
                "[FEHLER] ATA IDENTIFY auf SATA-Platte fehlgeschlagen: {err}"
            ));
            finish_and_wait_power(console, topology.fadt());
        }
    };

    let disk_mib = disk_sectors / 2048;
    Scribe::new(&mut *console).inscribe_line(format_args!(
        "[OK] Interne SATA-Platte: AHCI Port {}, {} MiB ({} Sektoren)",
        ahci_port.port_index(),
        disk_mib,
        disk_sectors
    ));

    let updater = DiskUpdater::new();
    let plan = match updater.inspect(&mut ahci_port, &package) {
        Ok(plan) => plan,
        Err(err) => {
            Scribe::new(&mut *console)
                .inscribe_line(format_args!("[FEHLER] Platte nicht geeignet: {err}"));
            finish_and_wait_power(console, topology.fadt());
        }
    };

    announce_plan(console, plan);

    match wait_for_user_action(true) {
        UserAction::Confirm => {
            Scribe::new(&mut *console).println("");
            Scribe::new(&mut *console).println("[UPDATE] Starte Installation/Update...");
            let mut progress = ConsoleUpdateProgress::new(&mut *console);
            match updater.apply(&mut ahci_port, &package, &mut progress) {
                Ok(outcome) => {
                    let mut scribe = Scribe::new(&mut *console);
                    scribe.println("");
                    scribe.println("============================================================");
                    scribe.inscribe_line(format_args!(
                        "  ERFOLG! Aktiver Boot-Slot: {} (SHA-256 verifiziert)",
                        outcome.active_slot().label()
                    ));
                    scribe.println("  Bitte USB-Stick entfernen!");
                    scribe.println("  [R] Neustart   |   [P] Ausschalten");
                    scribe.println("============================================================");
                }
                Err(err) => {
                    let mut scribe = Scribe::new(&mut *console);
                    scribe.inscribe_line(format_args!("[FEHLER] Update abgebrochen: {err}"));
                    scribe.println("  Bisheriger aktiver Boot-Slot blieb unveraendert.");
                }
            }
            finish_and_wait_power(console, topology.fadt());
        }
        other => execute_power_action(other, topology.fadt()),
    }
}

fn announce_plan(console: &mut dyn Console, plan: UpdatePlan) {
    let mut scribe = Scribe::new(console);
    scribe.println("");
    match plan.mode() {
        UpdateMode::FreshInstall => {
            scribe.println("Modus: ERSTINSTALLATION (GPT A/B + badger-store Partition)");
            scribe.println(
                "ACHTUNG: Bestehende Daten auf der internen SATA-Platte werden geloescht!",
            );
            scribe.inscribe_line(format_args!(
                "Layout: Slot A (64 MiB), Slot B (64 MiB), badger-store ({} MiB)",
                plan.layout().store_sectors() / 2048
            ));
        }
        UpdateMode::SlotUpdate { from, to } => {
            scribe.inscribe_line(format_args!(
                "Modus: UPDATE ({} -> {})",
                from.label(),
                to.label()
            ));
            scribe.println(
                "Sicherheit: Bisheriger Slot und badger-store Nutzerdaten bleiben erhalten!",
            );
        }
    }
    scribe.println("");
    scribe.println("Druecke [J] / [Y] zum Starten, [R] fuer Neustart, [P] zum Ausschalten.");
}

fn finish_and_wait_power(console: &mut dyn Console, fadt: Option<FadtPowerDescriptor>) -> ! {
    Scribe::new(console).println("Warte auf [R] (Neustart) oder [P] (Ausschalten)...");
    let action = wait_for_user_action(false);
    execute_power_action(action, fadt)
}

#[cfg(feature = "profile-desktop")]
fn map_updater_fb<'a>(fb_info: UefiFramebuffer, phys_offset: u64) -> Option<&'a mut [u32]> {
    let byte_len = fb_info.byte_len()?;
    let pixel_count = usize::try_from(byte_len / 4).ok()?;
    if fb_info.phys_base() == 0 || pixel_count == 0 {
        return None;
    }
    let virt = fb_info.phys_base().checked_add(phys_offset)?;
    let ptr = usize::try_from(virt).ok()? as *mut u32;
    // SAFETY: Linear framebuffer is exclusively owned during updater execution.
    Some(unsafe { core::slice::from_raw_parts_mut(ptr, pixel_count) })
}

/// Entry point for the bare-metal USB-to-SATA GPT A/B installer/updater mode.
pub fn run_usb_disk_updater(
    boot_info: &UefiBoot,
    phys_offset: u64,
    topology: &AcpiBoardTopology,
    raw_module: RawLimineModule,
    serial_console: &mut dyn Console,
) -> ! {
    #[cfg(feature = "profile-desktop")]
    if let Some(fb_info) = boot_info.framebuffer() {
        if let Some(pixels) = map_updater_fb(fb_info, phys_offset) {
            if let Ok(mut base) = GopFramebuffer::new(fb_info, pixels) {
                match fb_info.format() {
                    GopPixelFormat::Bgrx8888 => {
                        let mut screen = FramebufferConsole::new(&mut base as &mut dyn Framebuffer);
                        screen.clear();
                        let mut mirrored = MirroredConsole::new(serial_console, &mut screen);
                        run_updater_on_console(
                            boot_info,
                            phys_offset,
                            topology,
                            raw_module,
                            &mut mirrored,
                        )
                    }
                    GopPixelFormat::Rgbx8888 => {
                        let mut swizzled =
                            BgrSwizzledFramebuffer::new(&mut base as &mut dyn Framebuffer);
                        let mut screen =
                            FramebufferConsole::new(&mut swizzled as &mut dyn Framebuffer);
                        screen.clear();
                        let mut mirrored = MirroredConsole::new(serial_console, &mut screen);
                        run_updater_on_console(
                            boot_info,
                            phys_offset,
                            topology,
                            raw_module,
                            &mut mirrored,
                        )
                    }
                }
            }
        }
    }

    run_updater_on_console(boot_info, phys_offset, topology, raw_module, serial_console)
}
