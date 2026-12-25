//! Thin Classic PC hardware adapter (`profile-desktop`) for `adapter-x86_64`.
//!
//! Wires persistent SATA AHCI Partition 4 (`badger-ahci` + `PartitionedBlockDevice` → `badger-store`
//! → encrypted `EncryptedRealmVault`), `badger-ps2` (i8042 keyboard + Elantech touchpad), CMOS RTC
//! wall clock, ACPI `FACP` power management, APIC 100 Hz ticks, and a double-buffered diff-presenting
//! UEFI GOP / Limine linear framebuffer (+ 12×12 saved-patch software cursor sprite) directly into
//! the unified hardware-blind [`badger_desktop::FirstBootGate`] and [`badger_desktop::GatedDesktop`]
//! engines (`R10`, `R12`, Plan 02 / Eee PC 1015PX Phase 5).

use core::cell::RefCell;

use badger_ahci::PartitionedBlockDevice;
use badger_compositor::{InputEvent, StatusTelemetry, VisualPreferences};
use badger_desktop::{
    AccountRegistry, AccountVault, DesktopAuthority, DesktopHostSlot, DesktopStorageSlots,
    FirstBootCredentials, FirstBootGate, FirstBootOutcome, GatedDesktop, LiveDemoProvision,
    MountedDesktop, WelcomeNote,
};
use badger_ps2::Ps2Event;
use badger_storage::{ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault};
use badger_store::{
    BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore, SuperblockPair, LOG_START_BLOCK,
};
use badger_x86_64::{
    AcpiBoardTopology, BootSessionMode, BoundedPortBus, CmosRtc, GptTableCodec, UefiBoot,
    UefiFramebuffer, RTC_INDEX_PORT, RTC_PORT_SPAN,
};

use crate::ahci_hw::{SataAhciProbe, X86SataPort};
use crate::display::{FrameDemand, HardwareConsole, HardwareConsoleHost, OnceSlot};
use crate::power::AcpiPowerMachine;
use crate::{trap, HardwarePortBus};

/// APIC timer ticks between CMOS RTC status-bar polls (`100 Hz` -> once per second).
const RTC_POLL_INTERVAL_TICKS: u64 = 100;
/// Milliseconds per APIC timer tick (`100 Hz`).
const MS_PER_APIC_TICK: u64 = 10;
/// Deterministic initial seed for the local Trusted-Path [`badger_privacy::OperatorConsole`].
const X86_AUTHORITY_SEED: u64 = 0x5838_365F_4241_4447;
/// Service capability token binding [`EncryptedRealmVault`] to its internal owner admin cap.
const X86_REALM_SERVICE_TOKEN: u64 = 0xBAD6_E250_5341_5441;
/// Log capacity in 512-byte blocks (`4096` blocks = 2 MiB persistent CoW Merkle log on Partition 4,
/// keeping `.bss` index lean at ~144 KiB and cold-boot mount scan instant on SATA HDD/SSD).
const LIVE_STORE_MAX_BLOCKS: usize = 4096;
/// Free-space reserve blocks for crash-safe A/B commits and garbage collection.
const LIVE_STORE_RESERVE_BLOCKS: u32 = 8;

/// Initial welcome note content shown strictly once right after First-Boot Device Owner setup.
const WELCOME_NOTE_BODY: &str = "\
# Badger OS (x86_64)

Persistent encrypted SATA Partition 4 is active.
- Press Alt+Space for Intent Search
- Press Alt+O for Operator Console (Add / Delete Users)
- Press Alt+T for Split View
- Press Alt+, for Settings (Theme / Language / Keyboard)
- Press Alt+P for Power & Logout (Multi-User Login)
- Press Alt+? for all shortcuts";

/// Initial welcome note shown in volatile RAM Live-Demo sessions (zero SATA writes).
const LIVE_DEMO_WELCOME_BODY: &str = "\
# Badger OS Live-Demo (x86_64)

Running purely in volatile RAM - your internal disk is untouched.
No password is required for Demo; all data is discarded on power off.
- Press Alt+Space for Intent Search (e.g. calc 12*8, note, files)
- Press Alt+O for Operator Console (Create / Delete Test Users)
- Press Alt+T for Split View
- Press Alt+, for Settings (Theme / Language / Keyboard)
- Press Alt+P for Log Out (Lockscreen) / Restart / Shut Down
- Press Alt+? for all shortcuts";

type SataPartition = PartitionedBlockDevice<X86SataPort>;
type FallbackRamDisk = FakeRamDisk<512>;
type LiveLogStore = LogStore<&'static mut dyn StoreBlockDevice, LIVE_STORE_MAX_BLOCKS, 32, 64, 16>;
type LiveRealmVault = EncryptedRealmVault<LiveLogStore, ChaCha20Poly1305, 8, 8, 4, 8, 1024, 1536>;

/// Persistent boot storage state discovered on SATA Partition 4 (or volatile RAM Live-Demo).
#[allow(clippy::large_enum_variant)]
enum StorageBootState {
    /// Volatile RAM Live-Demo (explicit `cmdline: badger.mode=live-demo` or no Badger OS GPT
    /// Partition 4 present): boots directly into the interactive desktop with the passwordless
    /// ephemeral `Demo` session and zero writes to internal SATA storage.
    LiveDemoReady {
        mounted: MountedDesktop<'static>,
        vault: &'static RefCell<dyn PersistentRealmVault + 'static>,
        demo: LiveDemoProvision,
    },
    /// Partition 4 is formatted and holds a valid persisted [`AccountRegistry`] -> boot directly
    /// into the real Multi-User Login Screen (`RealmGate`) with all realms locked.
    ReadyForLogin {
        mounted: MountedDesktop<'static>,
        authority: DesktopAuthority,
        accounts: AccountRegistry,
        vault: &'static RefCell<dyn PersistentRealmVault + 'static>,
    },
    /// Partition 4 is empty / unformatted (or has no owner account yet) -> display First-Boot
    /// Setup once to create the Device Owner and format `badger-store` + encrypted `RealmStorage`.
    NeedsFirstBoot {
        storage_label: &'static str,
        resources: FirstBootResources,
    },
}

enum UnprovisionedTarget {
    UnformattedDisk {
        disk: &'static mut dyn StoreBlockDevice,
        vault_slot: &'static mut Option<RefCell<LiveRealmVault>>,
    },
    FormattedVault(&'static RefCell<LiveRealmVault>),
}

struct FirstBootResources {
    target: UnprovisionedTarget,
    storage_slots: &'static mut DesktopStorageSlots,
    host_slot: &'static mut DesktopHostSlot<'static>,
}

impl FirstBootResources {
    const fn new(
        target: UnprovisionedTarget,
        storage_slots: &'static mut DesktopStorageSlots,
        host_slot: &'static mut DesktopHostSlot<'static>,
    ) -> Self {
        Self {
            target,
            storage_slots,
            host_slot,
        }
    }

    /// Formats Partition 4 (when still unformatted), initializes encrypted [`LiveRealmVault`],
    /// creates & persists the Device Owner account, unlocks the Owner's encrypted realm, and mounts
    /// the live [`GatedDesktop`].
    ///
    /// On recoverable failure after the vault is initialized, returns `Err(Some(Self))` so the
    /// operator can retry without losing the formatted vault handle.
    #[inline(never)]
    fn provision(
        self,
        creds: &FirstBootCredentials,
        power: AcpiPowerMachine,
    ) -> Result<GatedDesktop<'static, AcpiPowerMachine>, Option<Self>> {
        let Self {
            target,
            storage_slots,
            host_slot,
        } = self;

        let vault_cell: &'static RefCell<LiveRealmVault> = match target {
            UnprovisionedTarget::UnformattedDisk { disk, vault_slot } => {
                let Ok(store) = LiveLogStore::format(disk, LIVE_STORE_RESERVE_BLOCKS) else {
                    return Err(None);
                };
                let live_vault =
                    LiveRealmVault::open(store, ChaCha20Poly1305::new(), X86_REALM_SERVICE_TOKEN);
                vault_slot.insert(RefCell::new(live_vault))
            }
            UnprovisionedTarget::FormattedVault(cell) => cell,
        };

        let provisioned = {
            let mut guard = vault_cell.borrow_mut();
            AccountVault::new(&mut *guard).provision(
                X86_AUTHORITY_SEED,
                creds.owner_name(),
                creds.passphrase(),
            )
        };
        let Ok((accounts, authority, owner_session)) = provisioned else {
            return Err(Some(Self::new(
                UnprovisionedTarget::FormattedVault(vault_cell),
                storage_slots,
                host_slot,
            )));
        };

        let Some(owner) = accounts.get(0) else {
            return Err(Some(Self::new(
                UnprovisionedTarget::FormattedVault(vault_cell),
                storage_slots,
                host_slot,
            )));
        };
        let owner_label = owner.label();
        let obj_store: &'static RefCell<dyn ObjectStore> = vault_cell;
        let realm_vault: &'static RefCell<dyn PersistentRealmVault> = vault_cell;
        let Ok(mounted) = MountedDesktop::mount(obj_store, storage_slots, host_slot) else {
            return Err(None);
        };

        Ok(GatedDesktop::unlocked_owner_welcome(
            mounted,
            power,
            authority,
            accounts,
            realm_vault,
            owner_session,
            WelcomeNote::new("Welcome to Badger OS", owner_label, WELCOME_NOTE_BODY),
        ))
    }
}

/// Composition-root `.bss` arena holding single-ownership persistent SATA Partition 4 storage,
/// encrypted [`LiveRealmVault`], and zero-heap desktop app slots (`G2`).
struct DesktopStorageArena {
    sata_partition: Option<SataPartition>,
    fallback_ram_disk: FallbackRamDisk,
    vault: Option<RefCell<LiveRealmVault>>,
    storage_slots: DesktopStorageSlots,
    host_slot: DesktopHostSlot<'static>,
}

impl DesktopStorageArena {
    const fn new() -> Self {
        Self {
            sata_partition: None,
            fallback_ram_disk: FakeRamDisk::new(),
            vault: None,
            storage_slots: DesktopStorageSlots::new(),
            host_slot: DesktopHostSlot::new(),
        }
    }

    fn probe_sata_partition(
        sata_partition: &'static mut Option<SataPartition>,
        boot_info: &UefiBoot,
        phys_offset: u64,
        topology: &AcpiBoardTopology,
    ) -> Option<&'static mut dyn StoreBlockDevice> {
        let mut port = SataAhciProbe::new(boot_info, phys_offset, topology)
            .probe()
            .ok()?
            .into_port();
        let (_slot, layout) = GptTableCodec::detect_installed(&mut port).ok()??;
        let max_usable = (LIVE_STORE_MAX_BLOCKS as u64).saturating_add(LOG_START_BLOCK.raw());
        let usable = layout.store_sectors().min(max_usable);
        let part = PartitionedBlockDevice::new(port, layout.store_start(), usable)?;
        let part_ref: &'static mut SataPartition = sata_partition.insert(part);
        Some(part_ref)
    }

    #[inline(never)]
    fn provision_live_demo(
        fallback_ram_disk: &'static mut FallbackRamDisk,
        vault: &'static mut Option<RefCell<LiveRealmVault>>,
        storage_slots: &'static mut DesktopStorageSlots,
        host_slot: &'static mut DesktopHostSlot<'static>,
    ) -> StorageBootState {
        let disk: &'static mut dyn StoreBlockDevice = fallback_ram_disk;
        let store = LiveLogStore::format(disk, LIVE_STORE_RESERVE_BLOCKS)
            .expect("format live-demo RAM badger-store");
        let live_vault =
            LiveRealmVault::open(store, ChaCha20Poly1305::new(), X86_REALM_SERVICE_TOKEN);
        let vault_cell: &'static RefCell<LiveRealmVault> = vault.insert(RefCell::new(live_vault));
        let demo = {
            let mut guard = vault_cell.borrow_mut();
            AccountVault::new(&mut *guard)
                .provision_live_demo(X86_AUTHORITY_SEED)
                .expect("provision ephemeral live-demo realm")
        };
        let obj_store: &'static RefCell<dyn ObjectStore> = vault_cell;
        let realm_vault: &'static RefCell<dyn PersistentRealmVault> = vault_cell;
        let mounted = MountedDesktop::mount(obj_store, storage_slots, host_slot)
            .expect("mount live-demo x86_64 badger-desktop");
        StorageBootState::LiveDemoReady {
            mounted,
            vault: realm_vault,
            demo,
        }
    }

    /// Inspects [`BootSessionMode`] and (in persistent mode) Partition 4 read-only to choose
    /// between volatile RAM Live-Demo, First-Boot Setup, and Multi-User Login.
    #[inline(never)]
    fn probe_boot_state(
        &'static mut self,
        boot_info: &UefiBoot,
        phys_offset: u64,
        topology: &AcpiBoardTopology,
        boot_mode: BootSessionMode,
    ) -> StorageBootState {
        let DesktopStorageArena {
            sata_partition,
            fallback_ram_disk,
            vault,
            storage_slots,
            host_slot,
        } = self;

        if boot_mode.is_live_demo() {
            return Self::provision_live_demo(fallback_ram_disk, vault, storage_slots, host_slot);
        }

        let Some(disk) =
            Self::probe_sata_partition(sata_partition, boot_info, phys_offset, topology)
        else {
            return Self::provision_live_demo(fallback_ram_disk, vault, storage_slots, host_slot);
        };
        let storage_label = "STORAGE: SATA AHCI PARTITION 4 (PERSISTENT)";

        let has_superblock = SuperblockPair::new(&mut *disk).load().is_ok();
        if !has_superblock {
            return StorageBootState::NeedsFirstBoot {
                storage_label,
                resources: FirstBootResources::new(
                    UnprovisionedTarget::UnformattedDisk {
                        disk,
                        vault_slot: vault,
                    },
                    storage_slots,
                    host_slot,
                ),
            };
        }

        let store = LiveLogStore::mount(disk).expect("mount existing x86_64 badger-store");
        let live_vault =
            LiveRealmVault::open(store, ChaCha20Poly1305::new(), X86_REALM_SERVICE_TOKEN);
        let vault_cell: &'static RefCell<LiveRealmVault> = vault.insert(RefCell::new(live_vault));

        let restored = {
            let mut guard = vault_cell.borrow_mut();
            AccountVault::new(&mut *guard).restore().ok().flatten()
        };

        if let Some((accounts, authority)) = restored {
            let obj_store: &'static RefCell<dyn ObjectStore> = vault_cell;
            let realm_vault: &'static RefCell<dyn PersistentRealmVault> = vault_cell;
            let mounted = MountedDesktop::mount(obj_store, storage_slots, host_slot)
                .expect("mount locked x86_64 badger-desktop");
            return StorageBootState::ReadyForLogin {
                mounted,
                authority,
                accounts,
                vault: realm_vault,
            };
        }

        StorageBootState::NeedsFirstBoot {
            storage_label,
            resources: FirstBootResources::new(
                UnprovisionedTarget::FormattedVault(vault_cell),
                storage_slots,
                host_slot,
            ),
        }
    }
}

static X86_STORAGE_ARENA: OnceSlot<DesktopStorageArena> = OnceSlot::new(DesktopStorageArena::new());

/// Cached CMOS RTC `HH:MM` wall-clock formatter refreshing from ports `0x70`/`0x71`.
struct LiveRtcClock {
    buf: [u8; 5],
    last_poll_tick: u64,
}

impl LiveRtcClock {
    const fn from_parts(buf: [u8; 5], last_poll_tick: u64) -> Self {
        Self {
            buf,
            last_poll_tick,
        }
    }

    fn live() -> Self {
        let mut clock = Self::from_parts(*b"00:00", 0);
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

/// Interactive First-Boot Device Owner Setup runner over [`HardwareConsole`], looping until the
/// operator either powers off or successfully formats Partition 4 & creates the owner account.
struct FirstBootRunner<'c, 's, D, C> {
    console: &'c mut HardwareConsole<'s, D, C>,
    gate: FirstBootGate,
    power: AcpiPowerMachine,
    resources: Option<FirstBootResources>,
}

impl<'c, 's, D, C> FirstBootRunner<'c, 's, D, C> {
    fn new(
        console: &'c mut HardwareConsole<'s, D, C>,
        storage_label: &'static str,
        power: AcpiPowerMachine,
        resources: FirstBootResources,
    ) -> Self {
        Self {
            console,
            gate: FirstBootGate::new(storage_label, VisualPreferences::standard()),
            power,
            resources: Some(resources),
        }
    }
}

impl<D: badger_x86_64::PortBus, C: badger_x86_64::PortBus> FirstBootRunner<'_, '_, D, C> {
    fn run(mut self) -> GatedDesktop<'static, AcpiPowerMachine> {
        let gate = &self.gate;
        self.console.present_full(|fb| {
            let _ = gate.render_into(fb);
        });
        loop {
            let mut demand = FrameDemand::Idle;
            while let Some(ev) = self.console.next_event() {
                match ev {
                    Ps2Event::PointerMoved { .. } => {
                        demand = demand.merge(FrameDemand::CursorOnly);
                    }
                    Ps2Event::Input(input) => {
                        if let Some(gated) = self.handle_input(input, &mut demand) {
                            return gated;
                        }
                        if self.console.cursor_moved() {
                            demand = demand.merge(FrameDemand::CursorOnly);
                        }
                    }
                }
            }
            let gate = &self.gate;
            self.console.apply_demand(demand, |fb| {
                let _ = gate.render_into(fb);
            });
        }
    }

    fn handle_input(
        &mut self,
        input: InputEvent,
        demand: &mut FrameDemand,
    ) -> Option<GatedDesktop<'static, AcpiPowerMachine>> {
        self.power.handle_emergency_shortcut(input);
        let screen = self.console.screen();
        match self.gate.apply(input, screen) {
            FirstBootOutcome::Unchanged => None,
            FirstBootOutcome::Changed => {
                *demand = demand.merge(FrameDemand::FullFrame);
                None
            }
            FirstBootOutcome::Power(transition) => self.power.execute_now(transition),
            FirstBootOutcome::Submitted(creds) => {
                if let Some(res) = self.resources.take() {
                    match res.provision(&creds, self.power) {
                        Ok(gated) => return Some(gated),
                        Err(recoverable) => self.resources = recoverable,
                    }
                }
                self.gate.report_storage_error();
                *demand = demand.merge(FrameDemand::FullFrame);
                None
            }
        }
    }
}

/// Encapsulated live x86_64 interactive desktop session coordinating [`HardwareConsole`],
/// [`GatedDesktop`], and [`LiveRtcClock`] with strictly 3 cohesive attributes (`R14`).
struct InteractiveDesktop<'s, 'g, D, C> {
    console: HardwareConsole<'s, D, C>,
    gated: GatedDesktop<'g, AcpiPowerMachine>,
    clock: LiveRtcClock,
}

impl<'s, 'g, D, C> InteractiveDesktop<'s, 'g, D, C> {
    const fn new(
        console: HardwareConsole<'s, D, C>,
        gated: GatedDesktop<'g, AcpiPowerMachine>,
        clock: LiveRtcClock,
    ) -> Self {
        Self {
            console,
            gated,
            clock,
        }
    }
}

impl<D: badger_x86_64::PortBus, C: badger_x86_64::PortBus> InteractiveDesktop<'_, '_, D, C> {
    fn run(mut self) -> ! {
        self.present_full_frame();
        loop {
            let demand = self.poll_demand();
            let gated = &self.gated;
            let clock_str = self.clock.as_str();
            self.console.apply_demand(demand, |fb| {
                let _ = gated.render_into(fb, StatusTelemetry::without_date(clock_str, false, 100));
            });
        }
    }

    fn poll_demand(&mut self) -> FrameDemand {
        let mut demand = FrameDemand::Idle;
        while let Some(ev) = self.console.next_event() {
            demand = self.absorb_ps2(demand, ev);
        }

        // Drive real monotonic APIC ticks (AutoSave + rail peek) and CMOS RTC wall clock.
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
                if self.console.cursor_moved() {
                    next = next.merge(FrameDemand::CursorOnly);
                }
                next
            }
            Ps2Event::PointerMoved { .. } => demand.merge(FrameDemand::CursorOnly),
        }
    }

    fn dispatch_input(&mut self, input: InputEvent) -> bool {
        self.gated.power_machine().handle_emergency_shortcut(input);
        let screen = self.console.screen();
        let changed = self.gated.apply(input, screen);
        if changed {
            self.console.sync_layout(self.gated.active_keyboard());
        }
        changed
    }

    fn present_full_frame(&mut self) {
        let gated = &self.gated;
        let clock_str = self.clock.as_str();
        self.console.present_full(|fb| {
            let _ = gated.render_into(fb, StatusTelemetry::without_date(clock_str, false, 100));
        });
    }
}

/// Composition-root entry point wiring persistent SATA AHCI Partition 4 (`badger-ahci` →
/// `badger-store` → encrypted `RealmStorage`), the linear GOP/Limine framebuffer, `.bss` shadow
/// buffers, PS/2 keyboard & touchpad, CMOS RTC, and ACPI `FACP` power controls into First-Boot
/// Setup (when Partition 4 is empty) and [`InteractiveDesktop`] (multi-user Login Screen +
/// Operator Console).
pub fn run_interactive_desktop(
    fb_info: UefiFramebuffer,
    pixels: &mut [u32],
    boot_info: &UefiBoot,
    phys_offset: u64,
    topology: &AcpiBoardTopology,
    boot_mode: BootSessionMode,
) -> ! {
    let _ = HardwareConsoleHost::new(fb_info, pixels).launch(|mut console| {
        let power = AcpiPowerMachine::new(topology.fadt());

        let boot_state =
            X86_STORAGE_ARENA
                .take()
                .probe_boot_state(boot_info, phys_offset, topology, boot_mode);

        let gated = match boot_state {
            StorageBootState::LiveDemoReady {
                mounted,
                vault,
                demo,
            } => GatedDesktop::live_demo_welcome(
                mounted,
                power,
                vault,
                demo,
                WelcomeNote::new(
                    "Badger OS Live Demo",
                    "RAM (no install)",
                    LIVE_DEMO_WELCOME_BODY,
                ),
            ),
            StorageBootState::ReadyForLogin {
                mounted,
                authority,
                accounts,
                vault,
            } => GatedDesktop::locked(mounted, power, authority, accounts, vault),
            StorageBootState::NeedsFirstBoot {
                storage_label,
                resources,
            } => FirstBootRunner::new(&mut console, storage_label, power, resources).run(),
        };

        InteractiveDesktop::new(console, gated, LiveRtcClock::live()).run()
    });
    crate::CpuHalt::new().forever()
}
