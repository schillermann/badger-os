//! Bare-metal USB-to-SATA GPT A/B installer and updater bridge for `adapter-x86_64`.
//!
//! Invoked exclusively when Limine supplies a boot module (`badger-update.bin`) via
//! `LIMINE_MODULE_REQUEST`. Keeps all bare-metal `unsafe` strictly inside
//! [`map_module_slice`] and [`crate::ahci_hw`].
//!
//! All package verification, GPT parsing, A/B slot switching, and SATA protocol logic live in
//! `#![forbid(unsafe_code)]` [`badger_x86_64::gpt_updater`] and [`badger_ahci`].

use core::arch::asm;

use badger_core::{Console, Scribe};
use badger_x86_64::{
    AcpiBoardTopology, AcpiPowerController, BoundedPortBus, DiskUpdater, FadtPowerDescriptor,
    PortBus, RawLimineModule, UefiBoot, UpdateMode, UpdatePackage, UpdatePlan, UpdateProgress,
    UpdateStage, COM1_BASE_PORT, COM1_PORT_SPAN,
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

use crate::ahci_hw::SataAhciProbe;
use crate::{CpuHalt, HardwarePortBus};

/// Maximum accepted USB update module size (`128 MiB`, safely below 1015PX 2 GiB RAM).
const MAX_UPDATE_MODULE_BYTES: u64 = 128 * 1024 * 1024;
/// COM1 Line Status Register Data Ready bit (`LSR.DR`).
const UART_LSR_DR: u8 = 1 << 0;

/// User decision harvested from the PS/2 keyboard (1015PX) or COM1 serial (QEMU).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UserAction {
    Confirm,
    Reboot,
    PowerOff,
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

    // Discover SATA AHCI controller via ACPI MCFG and initialize Slot-0 DMA port.
    let (mut ahci_port, disk_sectors) =
        match SataAhciProbe::new(boot_info, phys_offset, topology).probe() {
            Ok(found) => found,
            Err(err) => {
                Scribe::new(&mut *console).inscribe_line(format_args!("[FEHLER] {err}."));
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
