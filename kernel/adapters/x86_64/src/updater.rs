//! Bare-metal USB-to-SATA GPT A/B installer and updater bridge for `adapter-x86_64`.
//!
//! Invoked exclusively when Limine supplies a boot module (`badger-update.bin`) via
//! `LIMINE_MODULE_REQUEST`. Keeps bare-metal `unsafe` strictly inside [`LimineModuleSlice`] and
//! [`crate::ahci_hw`], reusing [`crate::desktop_boot::map_framebuffer_slice`],
//! [`crate::display::HardwareConsoleHost`], and [`crate::power::AcpiPowerMachine`].
//!
//! Architectural boundaries (`R10`, `R13`, `R14`):
//! - Technical diagnostics (`[INSTALL]`, `[OK]`, `[ERROR]`) are always emitted in English to
//!   `COM1` serial (`serial_console`).
//! - Under `profile-desktop` with an active GOP/Limine framebuffer, users interact exclusively
//!   with the calm graphical [`badger_desktop::InstallerWizard`] (Language -> Review -> Progress
//!   -> Complete / Error) via keyboard and touchpad.
//! - Under `profile-headless` (or when firmware exposes no framebuffer), [`SerialInstallerRunner`]
//!   drives the exact same `#![forbid(unsafe_code)]` [`DiskUpdater`] over English serial I/O.

use badger_ahci::AhciFault;
use badger_core::{Console, PowerTransition, Scribe};
use badger_x86_64::{
    AcpiBoardTopology, BoundedPortBus, DiskUpdater, PortBus, RawLimineModule, UefiBoot,
    UpdateFault, UpdateMode, UpdatePackage, UpdatePlan, UpdateProgress, UpdateStage,
    COM1_BASE_PORT, COM1_PORT_SPAN,
};

#[cfg(feature = "profile-desktop")]
use badger_compositor::{
    InputEvent, InstallerDetail, InstallerIssue, InstallerMode, InstallerPhase, InstallerProgress,
    InstallerTarget, InstallerVersion, VisualPreferences,
};
#[cfg(feature = "profile-desktop")]
use badger_desktop::{InstallerOutcome, InstallerProbe, InstallerWizard};

use crate::ahci_hw::{AhciProbeFault, ProbedSataDisk, SataAhciProbe};
#[cfg(feature = "profile-desktop")]
use crate::clock::LiveRtcClock;
#[cfg(feature = "profile-desktop")]
use crate::display::{FrameDemand, HardwareConsole, HardwareConsoleHost};
use crate::power::{AcpiPowerMachine, IrqIdleSleep};
#[cfg(feature = "profile-desktop")]
use crate::trap;
use crate::HardwarePortBus;

/// Maximum accepted USB update module size (`128 MiB`, safely below 1015PX 2 GiB RAM).
const MAX_UPDATE_MODULE_BYTES: u64 = 128 * 1024 * 1024;
/// COM1 Line Status Register Data Ready bit (`LSR.DR`).
const UART_LSR_DR: u8 = 1 << 0;
/// Sectors per MiB (`2048` 512-byte sectors).
const SECTORS_PER_MIB: u64 = 2048;

/// Thin hardware bridge validating and mapping a Limine boot module into an immutable byte slice.
#[derive(Clone, Copy)]
struct LimineModuleSlice {
    module: RawLimineModule,
}

impl LimineModuleSlice {
    /// # Safety
    /// Caller guarantees `module` came directly from Limine's bootloader module response and
    /// points to readable, permanently mapped memory for `module.size()` bytes.
    const unsafe fn new(module: RawLimineModule) -> Self {
        Self { module }
    }

    fn bytes<'a>(self) -> Option<&'a [u8]> {
        if !self.module.is_valid() || self.module.size() > MAX_UPDATE_MODULE_BYTES {
            return None;
        }
        let _end = self.module.address().checked_add(self.module.size())?;
        let len = usize::try_from(self.module.size()).ok()?;
        if len > isize::MAX as usize {
            return None;
        }
        let ptr = usize::try_from(self.module.address()).ok()? as *const u8;
        // SAFETY: `LimineModuleSlice::new` verified that Limine mapped the boot module readable
        // for `len` bytes without wrap-around for the lifetime of the boot session.
        Some(unsafe { core::slice::from_raw_parts(ptr, len) })
    }
}

/// Verified package + probed SATA disk + inspected GPT plan ready for writing (3 cohesive fields).
struct LiveInstallTarget<'a> {
    package: UpdatePackage<'a>,
    disk: ProbedSataDisk,
    plan: UpdatePlan,
}

impl<'a> LiveInstallTarget<'a> {
    const fn new(package: UpdatePackage<'a>, disk: ProbedSataDisk, plan: UpdatePlan) -> Self {
        Self {
            package,
            disk,
            plan,
        }
    }

    #[cfg(feature = "profile-desktop")]
    fn mode(&self) -> InstallerMode {
        match self.plan.mode() {
            UpdateMode::FreshInstall => InstallerMode::FreshInstall,
            UpdateMode::SlotUpdate { from, to } => InstallerMode::SlotUpdate {
                from_slot: from.label(),
                to_slot: to.label(),
            },
        }
    }

    #[cfg(feature = "profile-desktop")]
    fn summary(&self) -> InstallerTarget {
        let ver = self.package.header().version();
        InstallerTarget::new(
            InstallerVersion::new(ver.major(), ver.minor(), ver.patch()),
            self.disk.disk_mib(),
            self.plan.layout().store_sectors() / SECTORS_PER_MIB,
            self.mode(),
        )
    }
}

/// Formats a compact, single-line AHCI diagnostic (<= 64 bytes) for COM1-less error screens.
#[cfg(feature = "profile-desktop")]
fn format_ahci_detail(fault: AhciFault) -> InstallerDetail {
    match fault {
        AhciFault::Timeout { ci, tfd, is, ssts } => InstallerDetail::from_args(format_args!(
            "AHCI timeout ci={ci:#x} tfd={tfd:#x} is={is:#x} ssts={ssts:#x}"
        )),
        AhciFault::CommandError { tfd, is } => {
            InstallerDetail::from_args(format_args!("AHCI cmd err tfd={tfd:#x} is={is:#x}"))
        }
        AhciFault::NoActiveSataPort => {
            InstallerDetail::from_args(format_args!("No active SATA ATA port on AHCI HBA"))
        }
        AhciFault::Quarantined => {
            InstallerDetail::from_args(format_args!("AHCI port quarantined after reset"))
        }
        AhciFault::OutOfBounds { lba, limit } => {
            InstallerDetail::from_args(format_args!("AHCI LBA {lba} >= {limit}"))
        }
        AhciFault::Bus(b) => InstallerDetail::from_args(format_args!("AHCI MMIO fault: {b:?}")),
        AhciFault::Dma(d) => InstallerDetail::from_args(format_args!("AHCI DMA fault: {d:?}")),
    }
}

/// Formats a compact, single-line pre-flight probe diagnostic for COM1-less error screens.
#[cfg(feature = "profile-desktop")]
fn format_probe_detail(fault: AhciProbeFault) -> InstallerDetail {
    match fault {
        AhciProbeFault::MissingMcfg => {
            InstallerDetail::from_args(format_args!("ACPI MCFG missing (no PCIe AHCI)"))
        }
        AhciProbeFault::NoAhciController => {
            InstallerDetail::from_args(format_args!("No SATA AHCI controller (01:06:01)"))
        }
        AhciProbeFault::NoDmaMemory => {
            InstallerDetail::from_args(format_args!("No 4 free 4 KiB DMA pages available"))
        }
        AhciProbeFault::InvalidDmaLayout | AhciProbeFault::DmaMapFailed => {
            InstallerDetail::from_args(format_args!("AHCI DMA frame mapping failed"))
        }
        AhciProbeFault::PortInit(err) | AhciProbeFault::Identify(err) => format_ahci_detail(err),
    }
}

/// Formats a compact, single-line disk update diagnostic (preferring concrete AHCI register state).
#[cfg(feature = "profile-desktop")]
fn format_update_detail(err: UpdateFault, ahci_fault: Option<AhciFault>) -> InstallerDetail {
    if let (UpdateFault::Device(_), Some(ahci)) = (err, ahci_fault) {
        return format_ahci_detail(ahci);
    }
    match err {
        UpdateFault::InvalidPackage => {
            InstallerDetail::from_args(format_args!("Invalid update package header"))
        }
        UpdateFault::PackageIntegrityMismatch => {
            InstallerDetail::from_args(format_args!("Update package SHA-256 mismatch"))
        }
        UpdateFault::DiskTooSmall {
            disk_sectors,
            required_sectors,
        } => InstallerDetail::from_args(format_args!(
            "Disk {disk_sectors} < {required_sectors} sectors"
        )),
        UpdateFault::BufferTooSmall => {
            InstallerDetail::from_args(format_args!("Update buffer too small"))
        }
        UpdateFault::Device(dev) => InstallerDetail::from_args(format_args!("SATA error: {dev}")),
        UpdateFault::ReadbackVerificationFailed => {
            InstallerDetail::from_args(format_args!("SHA-256 readback mismatch"))
        }
    }
}

/// Pre-flight probe failure carrying localized issue classification and compact single-line
/// technical diagnostic detail under `profile-desktop`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProbeFailure {
    #[cfg(feature = "profile-desktop")]
    issue: InstallerIssue,
    #[cfg(feature = "profile-desktop")]
    detail: InstallerDetail,
}

impl ProbeFailure {
    fn invalid_package(#[allow(unused_variables)] detail: &str) -> Self {
        Self {
            #[cfg(feature = "profile-desktop")]
            issue: InstallerIssue::InvalidPackage,
            #[cfg(feature = "profile-desktop")]
            detail: InstallerDetail::from_args(format_args!("{detail}")),
        }
    }

    fn from_ahci_probe(#[allow(unused_variables)] err: AhciProbeFault) -> Self {
        Self {
            #[cfg(feature = "profile-desktop")]
            issue: InstallerIssue::NoTargetDisk,
            #[cfg(feature = "profile-desktop")]
            detail: format_probe_detail(err),
        }
    }

    fn from_inspect_fault(
        #[allow(unused_variables)] err: UpdateFault,
        #[allow(unused_variables)] ahci_fault: Option<AhciFault>,
    ) -> Self {
        Self {
            #[cfg(feature = "profile-desktop")]
            issue: match err {
                UpdateFault::DiskTooSmall { .. } => InstallerIssue::DiskTooSmall,
                _ => InstallerIssue::NoTargetDisk,
            },
            #[cfg(feature = "profile-desktop")]
            detail: format_update_detail(err, ahci_fault),
        }
    }
}

/// Encapsulated pre-flight probe verifying the USB package, SATA AHCI disk, and GPT layout while
/// logging English technical diagnostics strictly onto `serial` (4 cohesive fields).
struct InstallTargetProbe<'a> {
    boot_info: &'a UefiBoot,
    phys_offset: u64,
    topology: &'a AcpiBoardTopology,
    module: LimineModuleSlice,
}

impl<'a> InstallTargetProbe<'a> {
    const fn new(
        boot_info: &'a UefiBoot,
        phys_offset: u64,
        topology: &'a AcpiBoardTopology,
        module: LimineModuleSlice,
    ) -> Self {
        Self {
            boot_info,
            phys_offset,
            topology,
            module,
        }
    }

    fn probe(&self, serial: &mut dyn Console) -> Result<LiveInstallTarget<'a>, ProbeFailure> {
        Scribe::new(&mut *serial).println("[INSTALL] Badger OS GPT A/B installer initialized");

        let Some(raw_bytes) = self.module.bytes() else {
            Scribe::new(&mut *serial).println("[ERROR] Limine update module invalid or oversized");
            return Err(ProbeFailure::invalid_package(
                "Update module invalid or oversized",
            ));
        };

        let package = match UpdatePackage::parse_and_verify(raw_bytes) {
            Ok(pkg) => pkg,
            Err(err) => {
                Scribe::new(&mut *serial).inscribe_line(format_args!(
                    "[ERROR] Update package verification failed: {err}"
                ));
                let summary = match err {
                    UpdateFault::PackageIntegrityMismatch => "Update package SHA-256 mismatch",
                    _ => "Invalid update package header",
                };
                return Err(ProbeFailure::invalid_package(summary));
            }
        };
        {
            let hdr = package.header();
            Scribe::new(&mut *serial).inscribe_line(format_args!(
                "[OK] Verified USB package {} (slot image: {} KiB, SHA-256 OK)",
                hdr.version(),
                hdr.slot_image_len() / 1024
            ));
        }

        let mut disk =
            match SataAhciProbe::new(self.boot_info, self.phys_offset, self.topology).probe() {
                Ok(found) => found,
                Err(err) => {
                    Scribe::new(&mut *serial).inscribe_line(format_args!("[ERROR] {err}"));
                    return Err(ProbeFailure::from_ahci_probe(err));
                }
            };

        Scribe::new(&mut *serial).inscribe_line(format_args!(
            "[OK] Internal SATA disk: AHCI port {}, {} MiB ({} sectors)",
            disk.port_index(),
            disk.disk_mib(),
            disk.sectors()
        ));

        let plan = match DiskUpdater::new().inspect(disk.port_mut(), &package) {
            Ok(plan) => plan,
            Err(err) => {
                let ahci_fault = disk.port().last_fault();
                Scribe::new(&mut *serial)
                    .inscribe_line(format_args!("[ERROR] Target disk unsuitable: {err}"));
                if let Some(ahci_err) = ahci_fault {
                    Scribe::new(&mut *serial)
                        .inscribe_line(format_args!("[ERROR] AHCI detail: {ahci_err}"));
                }
                return Err(ProbeFailure::from_inspect_fault(err, ahci_fault));
            }
        };

        Ok(LiveInstallTarget::new(package, disk, plan))
    }
}

/// Cohesive percentage throttle replacing C-style magic sentinels (`101`) in progress logging.
#[derive(Clone, Copy)]
struct PercentStepGate {
    step: u64,
    last: Option<u64>,
}

impl PercentStepGate {
    const fn new(step: u64) -> Self {
        Self { step, last: None }
    }

    fn accept(&mut self, pct: u64) -> bool {
        let should_emit = match self.last {
            None => true,
            Some(prev) => pct >= prev.saturating_add(self.step) || (pct == 100 && prev != 100),
        };
        if should_emit {
            self.last = Some(pct);
        }
        should_emit
    }
}

/// English technical serial progress reporter emitting sector/SHA-256 milestones to `COM1`.
struct SerialUpdateProgress<'a> {
    console: &'a mut dyn Console,
    write_gate: PercentStepGate,
    verify_gate: PercentStepGate,
}

impl<'a> SerialUpdateProgress<'a> {
    fn new(console: &'a mut dyn Console) -> Self {
        Self {
            console,
            write_gate: PercentStepGate::new(10),
            verify_gate: PercentStepGate::new(25),
        }
    }
}

impl UpdateProgress for SerialUpdateProgress<'_> {
    fn on_stage(&mut self, stage: UpdateStage) {
        let mut scribe = Scribe::new(&mut *self.console);
        match stage {
            UpdateStage::WritingBootloader => {
                scribe.println("[INSTALL] Writing Limine BIOS Stage 2 (Partition 1)...");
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
                if self.write_gate.accept(pct) {
                    scribe.inscribe_line(format_args!(
                        "[INSTALL] Writing {} ({pct}% - {written_sectors}/{total_sectors} sectors)...",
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
                if self.verify_gate.accept(pct) {
                    scribe.inscribe_line(format_args!(
                        "[INSTALL] Verifying SHA-256 readback on {} ({pct}%)...",
                        slot.label()
                    ));
                }
            }
            UpdateStage::SwitchingActiveSlot { target } => {
                scribe.inscribe_line(format_args!(
                    "[INSTALL] Activating GPT {} atomically...",
                    target.label()
                ));
            }
            UpdateStage::Completed { active_slot } => {
                scribe.inscribe_line(format_args!(
                    "[INSTALL] Complete! Active boot slot: {}.",
                    active_slot.label()
                ));
            }
        }
    }
}

/// Interactive confirmation decision harvested over COM1 serial (`[Y]` / `[R]` / `[P]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SerialDecision {
    Confirm,
    Power(PowerTransition),
}

/// Injected COM1 serial control-key reader (zero ambient `HardwarePortBus`, zero boolean flags).
struct SerialControlPort<P> {
    port: P,
    idle: IrqIdleSleep,
}

impl<P> SerialControlPort<P> {
    const fn new(port: P, idle: IrqIdleSleep) -> Self {
        Self { port, idle }
    }
}

impl SerialControlPort<BoundedPortBus<HardwarePortBus>> {
    const fn com1() -> Self {
        Self::new(
            BoundedPortBus::new(HardwarePortBus, COM1_BASE_PORT, COM1_PORT_SPAN),
            IrqIdleSleep::new(),
        )
    }
}

impl<P: PortBus> SerialControlPort<P> {
    fn poll_byte(&mut self) -> Option<u8> {
        let lsr = self.port.read_u8(5).ok()?;
        if (lsr & UART_LSR_DR) == 0 {
            return None;
        }
        self.port.read_u8(0).ok()
    }

    fn poll_decision(&mut self) -> Option<SerialDecision> {
        match self.poll_byte()? {
            b'y' | b'Y' => Some(SerialDecision::Confirm),
            b'r' | b'R' => Some(SerialDecision::Power(PowerTransition::Restart)),
            b'p' | b'P' => Some(SerialDecision::Power(PowerTransition::PowerOff)),
            _ => None,
        }
    }

    fn poll_power(&mut self) -> Option<PowerTransition> {
        match self.poll_byte()? {
            b'r' | b'R' => Some(PowerTransition::Restart),
            b'p' | b'P' => Some(PowerTransition::PowerOff),
            _ => None,
        }
    }

    fn await_decision(&mut self) -> SerialDecision {
        loop {
            if let Some(decision) = self.poll_decision() {
                return decision;
            }
            self.idle.pause();
        }
    }

    fn await_power(&mut self) -> PowerTransition {
        loop {
            if let Some(transition) = self.poll_power() {
                return transition;
            }
            self.idle.pause();
        }
    }
}

/// Clean English serial-only installer runner used when `profile-headless` is active or firmware
/// provides no linear framebuffer (`R13`, 3 cohesive fields).
struct SerialInstallerRunner<'a, P> {
    serial: &'a mut dyn Console,
    control: SerialControlPort<P>,
    power: AcpiPowerMachine,
}

impl<'a, P> SerialInstallerRunner<'a, P> {
    const fn new(
        serial: &'a mut dyn Console,
        control: SerialControlPort<P>,
        power: AcpiPowerMachine,
    ) -> Self {
        Self {
            serial,
            control,
            power,
        }
    }
}

impl<P: PortBus> SerialInstallerRunner<'_, P> {
    fn run(mut self, probe: Result<LiveInstallTarget<'_>, ProbeFailure>) -> ! {
        let mut target = match probe {
            Ok(found) => found,
            Err(_) => self.await_power_and_exit(),
        };

        self.announce_plan(&target);
        match self.control.await_decision() {
            SerialDecision::Confirm => {
                Scribe::new(&mut *self.serial).println("[INSTALL] Starting disk write...");
                let mut progress = SerialUpdateProgress::new(&mut *self.serial);
                match DiskUpdater::new().apply_paged(
                    target.disk.port_mut(),
                    &target.package,
                    &mut progress,
                ) {
                    Ok(outcome) => {
                        Scribe::new(&mut *self.serial).inscribe_line(format_args!(
                            "[OK] Success! Active boot slot: {} (SHA-256 verified). Remove USB stick.",
                            outcome.active_slot().label()
                        ));
                    }
                    Err(err) => {
                        Scribe::new(&mut *self.serial)
                            .inscribe_line(format_args!("[ERROR] Installation aborted: {err}"));
                        if let Some(ahci_err) = target.disk.port().last_fault() {
                            Scribe::new(&mut *self.serial)
                                .inscribe_line(format_args!("[ERROR] AHCI detail: {ahci_err}"));
                        }
                        if matches!(target.plan.mode(), UpdateMode::SlotUpdate { .. }) {
                            Scribe::new(&mut *self.serial)
                                .println("[INFO] Previous active boot slot was left unchanged.");
                        }
                    }
                }
                self.await_power_and_exit()
            }
            SerialDecision::Power(transition) => self.power.execute_now(transition),
        }
    }

    fn announce_plan(&mut self, target: &LiveInstallTarget<'_>) {
        let mut scribe = Scribe::new(&mut *self.serial);
        scribe.println("");
        match target.plan.mode() {
            UpdateMode::FreshInstall => {
                scribe.println("Mode: FRESH INSTALLATION (GPT A/B + encrypted badger-store)");
                scribe.println(
                    "WARNING: All existing data on the internal SATA disk will be erased!",
                );
                scribe.inscribe_line(format_args!(
                    "Target disk: {} MiB (Slot A 64 MiB, Slot B 64 MiB, badger-store {} MiB)",
                    target.disk.disk_mib(),
                    target.plan.layout().store_sectors() / SECTORS_PER_MIB
                ));
            }
            UpdateMode::SlotUpdate { from, to } => {
                scribe.inscribe_line(format_args!(
                    "Mode: UPDATE ({} -> {})",
                    from.label(),
                    to.label()
                ));
                scribe
                    .println("Safety: Previous boot slot and badger-store user data stay intact.");
            }
        }
        scribe.println("Press [Y] to start, [R] to restart, or [P] to power off.");
    }

    fn await_power_and_exit(mut self) -> ! {
        Scribe::new(&mut *self.serial).println("Waiting for [R] (Restart) or [P] (Power Off)...");
        let transition = self.control.await_power();
        self.power.execute_now(transition)
    }
}

/// Bridges [`UpdateProgress`] simultaneously to English `COM1` diagnostics and the graphical
/// [`InstallerWizard`] progress bar on [`HardwareConsole`] using the shared
/// [`UpdateStage::weighted_percent`] scale (5 cohesive fields).
#[cfg(feature = "profile-desktop")]
struct GraphicalUpdateProgress<'c, 's> {
    serial: SerialUpdateProgress<'c>,
    console: &'c mut HardwareConsole<'s>,
    wizard: &'c mut InstallerWizard,
    board: &'c mut InstallerBoard,
    last_drawn: Option<InstallerProgress>,
}

#[cfg(feature = "profile-desktop")]
impl<'c, 's> GraphicalUpdateProgress<'c, 's> {
    fn new(
        serial_console: &'c mut dyn Console,
        console: &'c mut HardwareConsole<'s>,
        wizard: &'c mut InstallerWizard,
        board: &'c mut InstallerBoard,
    ) -> Self {
        Self {
            serial: SerialUpdateProgress::new(serial_console),
            console,
            wizard,
            board,
            last_drawn: None,
        }
    }

    const fn stage_progress(stage: UpdateStage) -> InstallerProgress {
        let phase = match stage {
            UpdateStage::WritingBootloader => InstallerPhase::PreparingBootloader,
            UpdateStage::WritingSlot { .. } => InstallerPhase::WritingSystem,
            UpdateStage::VerifyingSlot { .. } => InstallerPhase::VerifyingIntegrity,
            UpdateStage::SwitchingActiveSlot { .. } | UpdateStage::Completed { .. } => {
                InstallerPhase::ActivatingSlot
            }
        };
        InstallerProgress::new(phase, stage.weighted_percent())
    }
}

#[cfg(feature = "profile-desktop")]
impl UpdateProgress for GraphicalUpdateProgress<'_, '_> {
    fn on_stage(&mut self, stage: UpdateStage) {
        self.serial.on_stage(stage);
        let next = Self::stage_progress(stage);
        let should_draw = match self.last_drawn {
            None => true,
            Some(prev) => {
                prev.phase() != next.phase()
                    || next.percent() >= prev.percent().saturating_add(2)
                    || next.percent() == 100
            }
        };
        if should_draw && self.wizard.update_progress(next) {
            self.last_drawn = Some(next);
            let _ = self.board.sync_clock(self.wizard, trap::timer_ticks());
            present_installer_frame(self.console, self.wizard, FrameDemand::ViewportOnly);
        }
    }
}

/// Presents `wizard` onto `console` according to `demand` (single shared presentation path).
#[cfg(feature = "profile-desktop")]
fn present_installer_frame(
    console: &mut HardwareConsole<'_>,
    wizard: &InstallerWizard,
    demand: FrameDemand,
) {
    console.apply_demand(demand, |fb| {
        let _ = wizard.render_into(fb);
    });
}

/// Honest ownership state of the probed SATA target during graphical installer execution
/// (borrowing `&mut LiveInstallTarget` keeps the enum tiny on the Ring-0 stack, `R15`).
#[cfg(feature = "profile-desktop")]
enum InstallSession<'t, 'a> {
    Ready(&'t mut LiveInstallTarget<'a>),
    Unavailable,
    Consumed,
}

#[cfg(feature = "profile-desktop")]
impl<'t, 'a> InstallSession<'t, 'a> {
    fn take_ready(&mut self) -> Option<&'t mut LiveInstallTarget<'a>> {
        match core::mem::replace(self, Self::Consumed) {
            Self::Ready(live) => Some(live),
            Self::Unavailable => {
                *self = Self::Unavailable;
                None
            }
            Self::Consumed => None,
        }
    }
}

/// Encapsulated board-level power & wall-clock services (strictly private fields, behavioral
/// methods only — zero anemic DTO field reaching).
#[cfg(feature = "profile-desktop")]
struct InstallerBoard {
    power: AcpiPowerMachine,
    clock: LiveRtcClock,
}

#[cfg(feature = "profile-desktop")]
impl InstallerBoard {
    const fn new(power: AcpiPowerMachine, clock: LiveRtcClock) -> Self {
        Self { power, clock }
    }

    fn handle_emergency_shortcut(&self, input: InputEvent) {
        self.power.handle_emergency_shortcut(input);
    }

    fn execute_power(&self, transition: PowerTransition) -> ! {
        self.power.execute_now(transition)
    }

    fn seed_clock(&mut self, wizard: &mut InstallerWizard) {
        let _ = self.clock.refresh_now();
        let _ = wizard.update_clock(self.clock.as_str());
    }

    fn sync_clock(&mut self, wizard: &mut InstallerWizard, current_tick: u64) -> bool {
        self.clock.poll_if_due(current_tick) && wizard.update_clock(self.clock.as_str())
    }
}

/// Cohesive bidirectional serial channel bundling output logging and operator control polling
/// (eliminating anonymous tuple plumbing in [`GraphicalInstallerRunner`], `R14`).
#[cfg(feature = "profile-desktop")]
struct SerialChannel<'t, P> {
    console: &'t mut dyn Console,
    control: SerialControlPort<P>,
}

#[cfg(feature = "profile-desktop")]
impl<'t, P> SerialChannel<'t, P> {
    const fn new(console: &'t mut dyn Console, control: SerialControlPort<P>) -> Self {
        Self { console, control }
    }

    fn println(&mut self, line: &str) {
        Scribe::new(&mut *self.console).println(line);
    }

    fn inscribe_line(&mut self, args: core::fmt::Arguments<'_>) {
        Scribe::new(&mut *self.console).inscribe_line(args);
    }

    fn console_mut(&mut self) -> &mut dyn Console {
        &mut *self.console
    }
}

#[cfg(feature = "profile-desktop")]
impl<P: PortBus> SerialChannel<'_, P> {
    fn poll_power(&mut self) -> Option<PowerTransition> {
        self.control.poll_power()
    }
}

/// Interactive graphical Badger OS Installer runner over [`HardwareConsole`] (5 cohesive fields,
/// code-free primary constructor).
#[cfg(feature = "profile-desktop")]
struct GraphicalInstallerRunner<'t, 'a, 's, P> {
    console: HardwareConsole<'s>,
    wizard: InstallerWizard,
    session: InstallSession<'t, 'a>,
    serial: SerialChannel<'t, P>,
    board: InstallerBoard,
}

#[cfg(feature = "profile-desktop")]
impl<'t, 'a, 's, P> GraphicalInstallerRunner<'t, 'a, 's, P> {
    /// Code-free primary constructor.
    const fn new(
        console: HardwareConsole<'s>,
        wizard: InstallerWizard,
        session: InstallSession<'t, 'a>,
        serial: SerialChannel<'t, P>,
        board: InstallerBoard,
    ) -> Self {
        Self {
            console,
            wizard,
            session,
            serial,
            board,
        }
    }

    /// Secondary constructor assembling [`InstallerWizard`] and [`InstallSession`] from a probe.
    fn from_probe(
        console: HardwareConsole<'s>,
        probe_result: Result<&'t mut LiveInstallTarget<'a>, ProbeFailure>,
        serial: &'t mut dyn Console,
        control: SerialControlPort<P>,
        power: AcpiPowerMachine,
    ) -> Self {
        let (probe, session) = match probe_result {
            Ok(live) => (
                InstallerProbe::Ready(live.summary()),
                InstallSession::Ready(live),
            ),
            Err(failure) => (
                InstallerProbe::unavailable_with_detail(failure.issue, failure.detail),
                InstallSession::Unavailable,
            ),
        };
        let visual = VisualPreferences::standard().with_display_scale(console.display_scale());
        Self::new(
            console,
            InstallerWizard::new(probe, visual),
            session,
            SerialChannel::new(serial, control),
            InstallerBoard::new(power, LiveRtcClock::cmos(trap::timer_ticks())),
        )
    }
}

#[cfg(feature = "profile-desktop")]
impl<P: PortBus> GraphicalInstallerRunner<'_, '_, '_, P> {
    fn run(mut self) -> ! {
        self.board.seed_clock(&mut self.wizard);
        self.console.sync_layout(self.wizard.keyboard_layout());
        self.console.sync_visual(self.wizard.visual());
        present_installer_frame(&mut self.console, &self.wizard, FrameDemand::FullFrame);
        loop {
            let mut demand = FrameDemand::Idle;
            while let Some(input) = self.console.next_event() {
                self.board.handle_emergency_shortcut(input);
                let screen = self.console.screen();
                match self.wizard.apply(input, screen) {
                    InstallerOutcome::Unchanged => {}
                    InstallerOutcome::Changed => {
                        self.console.sync_layout(self.wizard.keyboard_layout());
                        self.console.sync_visual(self.wizard.visual());
                        demand = demand.merge(FrameDemand::ViewportOnly);
                    }
                    InstallerOutcome::StartInstall => {
                        self.execute_install();
                        demand = demand.merge(FrameDemand::ViewportOnly);
                    }
                    InstallerOutcome::Power(transition) => {
                        self.board.execute_power(transition);
                    }
                }
            }
            if self.board.sync_clock(&mut self.wizard, trap::timer_ticks()) {
                demand = demand.merge(FrameDemand::ViewportOnly);
            }
            if self.wizard.accepts_power_requests() {
                if let Some(transition) = self.serial.poll_power() {
                    self.board.execute_power(transition);
                }
            }
            present_installer_frame(&mut self.console, &self.wizard, demand);
        }
    }

    fn execute_install(&mut self) {
        present_installer_frame(&mut self.console, &self.wizard, FrameDemand::ViewportOnly);
        let Some(live) = self.session.take_ready() else {
            self.wizard
                .report_failure(InstallerIssue::NoTargetDisk, InstallerMode::FreshInstall);
            return;
        };
        let mode = live.mode();
        self.serial
            .println("[INSTALL] User confirmed disk write; starting...");
        let result = {
            let mut progress = GraphicalUpdateProgress::new(
                self.serial.console_mut(),
                &mut self.console,
                &mut self.wizard,
                &mut self.board,
            );
            DiskUpdater::new().apply_paged(live.disk.port_mut(), &live.package, &mut progress)
        };
        match result {
            Ok(outcome) => {
                self.serial.inscribe_line(format_args!(
                    "[OK] Success! Active boot slot: {} (SHA-256 verified)",
                    outcome.active_slot().label()
                ));
                self.wizard
                    .report_complete(outcome.active_slot().label(), mode);
            }
            Err(err) => {
                let ahci_fault = live.disk.port().last_fault();
                self.serial
                    .inscribe_line(format_args!("[ERROR] Installation aborted: {err}"));
                if let Some(ahci_err) = ahci_fault {
                    self.serial
                        .inscribe_line(format_args!("[ERROR] AHCI detail: {ahci_err}"));
                }
                let issue = match err {
                    UpdateFault::ReadbackVerificationFailed => InstallerIssue::VerifyFailed,
                    _ => InstallerIssue::WriteFailed,
                };
                let detail = format_update_detail(err, ahci_fault);
                self.wizard.report_failure_with_detail(issue, mode, detail);
            }
        }
    }
}

/// Entry point for the bare-metal USB-to-SATA GPT A/B installer/updater mode.
pub fn run_usb_disk_updater(
    boot_info: &UefiBoot,
    phys_offset: u64,
    topology: &AcpiBoardTopology,
    raw_module: RawLimineModule,
    serial_console: &mut dyn Console,
) -> ! {
    // SAFETY: `raw_module` comes straight from Limine's bootloader response and remains mapped
    // readable for the entire lifetime of the boot session.
    let module_slice = unsafe { LimineModuleSlice::new(raw_module) };
    #[allow(unused_mut)]
    let mut probe = InstallTargetProbe::new(boot_info, phys_offset, topology, module_slice)
        .probe(serial_console);
    let power = AcpiPowerMachine::new(topology.fadt());

    #[cfg(feature = "profile-desktop")]
    if let Some(fb_info) = boot_info.framebuffer() {
        if let Some(pixels) = crate::desktop_boot::map_framebuffer_slice(fb_info, phys_offset) {
            let _ = HardwareConsoleHost::new(fb_info, pixels, boot_info, phys_offset, topology)
                .launch(|console| {
                    GraphicalInstallerRunner::from_probe(
                        console,
                        probe.as_mut().map_err(|err| *err),
                        serial_console,
                        SerialControlPort::com1(),
                        power,
                    )
                    .run()
                });
        }
    }

    SerialInstallerRunner::new(serial_console, SerialControlPort::com1(), power).run(probe)
}
