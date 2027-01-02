//! Thin Classic PC hardware adapter (`profile-desktop`) for `adapter-x86_64`.
//!
//! Wires persistent SATA AHCI Partition 4 (`badger-ahci` + `PartitionedBlockDevice` → `badger-store`
//! → encrypted `EncryptedRealmVault`), `badger-ps2` (i8042 keyboard + Elantech touchpad), CMOS RTC
//! wall clock, ACPI `FACP` power management, APIC 100 Hz ticks, and a double-buffered diff-presenting
//! UEFI GOP / Limine linear framebuffer (+ 12×12 saved-patch software cursor sprite) directly into
//! the unified hardware-blind [`badger_desktop::FirstBootGate`] and [`badger_desktop::GatedDesktop`]
//! engines (`R10`, `R12`, Plan 02 / Eee PC 1015PX Phase 5).

use core::cell::{RefCell, UnsafeCell};
use core::sync::atomic::{AtomicBool, Ordering};

use badger_ahci::PartitionedBlockDevice;
use badger_compositor::{InputEvent, StatusTelemetry, TickEffect, VisualPreferences};
use badger_desktop::{
    AccountRegistry, AccountVault, DesktopAuthority, DesktopHostSlot, DesktopStorageSlots,
    FirstBootCredentials, FirstBootGate, FirstBootOutcome, GatedDesktop, LiveDemoProvision,
    MountedDesktop, WelcomeNote,
};
use badger_storage::{ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault};
use badger_store::{
    BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore, SuperblockPair, LOG_START_BLOCK,
};
use badger_x86_64::{AcpiBoardTopology, BootSessionMode, GptTableCodec, UefiBoot, UefiFramebuffer};

use crate::ahci_hw::{SataAhciProbe, X86SataPort};
use crate::clock::LiveRtcClock;
use crate::display::{FrameDemand, HardwareConsole, HardwareConsoleHost};
use crate::hda_hw::{IntelHdaProbe, X86AudioOutput};
use crate::power::AcpiPowerMachine;
use crate::trap;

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

fn join_welcome_with_diag<'a>(base: &'a str, diag: &str, buf: &'a mut [u8]) -> &'a str {
    let mut len = 0usize;
    // Put live hardware diagnostic right at the top so it never truncates at Note's 512-byte seed cap.
    for chunk in [diag.as_bytes(), b"\n\n", base.as_bytes()] {
        for &b in chunk {
            if len >= buf.len() {
                break;
            }
            buf[len] = b;
            len += 1;
        }
    }
    core::str::from_utf8(&buf[..len]).unwrap_or(base)
}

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

/// Concrete single-core BSP `.bss` storage slot handing out [`DesktopStorageArena`] strictly once
/// (avoids a blanket `unsafe impl<T> Sync` over arbitrary `!Send` types, `G2`).
struct DesktopStorageSlot {
    taken: AtomicBool,
    arena: UnsafeCell<DesktopStorageArena>,
}

// SAFETY: `X86_STORAGE_ARENA` is taken strictly once on the bare-metal bootstrap processor (CPU 0)
// inside `run_interactive_desktop`, never sent to another core, and never touched by ISRs.
unsafe impl Sync for DesktopStorageSlot {}

impl DesktopStorageSlot {
    const fn new() -> Self {
        Self {
            taken: AtomicBool::new(false),
            arena: UnsafeCell::new(DesktopStorageArena::new()),
        }
    }

    #[allow(clippy::mut_from_ref)]
    fn take(&'static self) -> &'static mut DesktopStorageArena {
        assert!(
            !self.taken.swap(true, Ordering::AcqRel),
            "DesktopStorageSlot already taken"
        );
        // SAFETY: Atomic `swap` guarantees exclusive mutable access on CPU 0.
        unsafe { &mut *self.arena.get() }
    }
}

static X86_STORAGE_ARENA: DesktopStorageSlot = DesktopStorageSlot::new();

/// Interactive First-Boot Device Owner Setup runner over [`HardwareConsole`], looping until the
/// operator either powers off or successfully formats Partition 4 & creates the owner account.
struct FirstBootRunner<'c, 's> {
    console: &'c mut HardwareConsole<'s>,
    gate: FirstBootGate,
    power: AcpiPowerMachine,
    clock: &'c mut LiveRtcClock,
    resources: Option<FirstBootResources>,
}

impl<'c, 's> FirstBootRunner<'c, 's> {
    const fn from_parts(
        console: &'c mut HardwareConsole<'s>,
        gate: FirstBootGate,
        power: AcpiPowerMachine,
        clock: &'c mut LiveRtcClock,
        resources: Option<FirstBootResources>,
    ) -> Self {
        Self {
            console,
            gate,
            power,
            clock,
            resources,
        }
    }

    fn new(
        console: &'c mut HardwareConsole<'s>,
        storage_label: &'static str,
        power: AcpiPowerMachine,
        clock: &'c mut LiveRtcClock,
        resources: FirstBootResources,
    ) -> Self {
        let visual = VisualPreferences::standard().with_display_scale(console.display_scale());
        Self::from_parts(
            console,
            FirstBootGate::new(storage_label, visual),
            power,
            clock,
            Some(resources),
        )
    }

    fn run(mut self) -> GatedDesktop<'static, AcpiPowerMachine> {
        let _ = self.gate.update_clock(self.clock.as_str());
        self.console.sync_layout(self.gate.keyboard_layout());
        self.console.sync_visual(self.gate.visual());
        let gate = &self.gate;
        self.console.present_full(|fb| {
            let _ = gate.render_into(fb);
        });
        loop {
            let mut demand = FrameDemand::Idle;
            while let Some(input) = self.console.next_event() {
                if let Some(gated) = self.handle_input(input, &mut demand) {
                    return gated;
                }
            }
            if self.clock.poll_if_due(trap::timer_ticks())
                && self.gate.update_clock(self.clock.as_str())
            {
                demand = demand.merge(FrameDemand::ViewportOnly);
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
                self.console.sync_layout(self.gate.keyboard_layout());
                self.console.sync_visual(self.gate.visual());
                *demand = demand.merge(FrameDemand::ViewportOnly);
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
                *demand = demand.merge(FrameDemand::ViewportOnly);
                None
            }
        }
    }
}

/// Encapsulated live x86_64 interactive desktop session coordinating [`HardwareConsole`],
/// [`GatedDesktop`], [`LiveRtcClock`], and [`X86AudioOutput`] (`R14`).
struct InteractiveDesktop<'s, 'g> {
    console: HardwareConsole<'s>,
    gated: GatedDesktop<'g, AcpiPowerMachine>,
    clock: LiveRtcClock,
    audio: X86AudioOutput,
}

impl<'s, 'g> InteractiveDesktop<'s, 'g> {
    const fn new(
        console: HardwareConsole<'s>,
        gated: GatedDesktop<'g, AcpiPowerMachine>,
        clock: LiveRtcClock,
        audio: X86AudioOutput,
    ) -> Self {
        Self {
            console,
            gated,
            clock,
            audio,
        }
    }

    fn run(mut self) -> ! {
        self.console.sync_layout(self.gated.active_keyboard());
        self.console.sync_visual(self.gated.active_visual());
        self.audio.sync_volume(
            self.gated.active_audio_volume(),
            self.gated.is_audio_muted(),
        );
        self.present_full_frame();
        loop {
            let demand = self.poll_demand();
            self.audio.pump(&mut self.gated);
            let gated = &self.gated;
            let clock_str = self.clock.as_str();
            self.console.apply_demand_with_media(
                demand,
                |fb| {
                    let _ =
                        gated.render_into(fb, StatusTelemetry::without_date(clock_str, false, 100));
                },
                |fb| gated.render_media_only(fb),
            );
            if demand != FrameDemand::Idle {
                self.audio.pump(&mut self.gated);
            }
        }
    }

    fn poll_demand(&mut self) -> FrameDemand {
        let mut demand = FrameDemand::Idle;
        while let Some(input) = self.console.next_event() {
            if self.dispatch_input(input) {
                demand = demand.merge(FrameDemand::ViewportOnly);
            }
        }

        // Drive real monotonic APIC ticks (AutoSave + rail peek + live MediaSurface apps) and CMOS RTC wall clock.
        let ticks = trap::timer_ticks();
        let now_ms = ticks.saturating_mul(MS_PER_APIC_TICK);
        let tick_demand = match self.gated.observe_tick_effect(now_ms) {
            TickEffect::Idle => FrameDemand::Idle,
            TickEffect::MediaOnly => FrameDemand::MediaOnly,
            TickEffect::FullViewport => FrameDemand::ViewportOnly,
        };
        demand = demand.merge(tick_demand);
        if self.clock.poll_if_due(ticks) {
            demand = demand.merge(FrameDemand::ViewportOnly);
        }

        demand
    }

    fn dispatch_input(&mut self, input: InputEvent) -> bool {
        self.gated.power_machine().handle_emergency_shortcut(input);
        let screen = self.console.screen();
        let changed = self.gated.apply(input, screen);
        if changed {
            self.console.sync_layout(self.gated.active_keyboard());
            self.console.sync_visual(self.gated.active_visual());
            self.audio.sync_volume(
                self.gated.active_audio_volume(),
                self.gated.is_audio_muted(),
            );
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
/// `badger-store` → encrypted `RealmStorage`), the linear GOP/Limine framebuffer, dynamic
/// `ConventionalRam` double-buffer shadow planes, PS/2 + USB xHCI + I²C-HID input, CMOS RTC, and
/// ACPI `FACP` power controls into First-Boot Setup (when Partition 4 is empty) and
/// [`InteractiveDesktop`] (multi-user Login Screen + Operator Console).
pub fn run_interactive_desktop(
    fb_info: UefiFramebuffer,
    pixels: &mut [u32],
    boot_info: &UefiBoot,
    phys_offset: u64,
    topology: &AcpiBoardTopology,
    boot_mode: BootSessionMode,
) -> ! {
    let _ = HardwareConsoleHost::new(fb_info, pixels, boot_info, phys_offset, topology).launch(
        |mut console| {
            let power = AcpiPowerMachine::new(topology.fadt());

            let boot_state = X86_STORAGE_ARENA.take().probe_boot_state(
                boot_info,
                phys_offset,
                topology,
                boot_mode,
            );

            let audio = IntelHdaProbe::new(boot_info, phys_offset, topology).probe();
            let mut live_welcome = [0u8; 640];
            let live_welcome_str = join_welcome_with_diag(
                LIVE_DEMO_WELCOME_BODY,
                audio.diagnostic(),
                &mut live_welcome,
            );

            let mut clock = LiveRtcClock::cmos(trap::timer_ticks());
            let _ = clock.refresh_now();

            let mut gated = match boot_state {
                StorageBootState::LiveDemoReady {
                    mounted,
                    vault,
                    demo,
                } => GatedDesktop::live_demo_welcome(
                    mounted,
                    power,
                    vault,
                    demo,
                    WelcomeNote::new("Badger OS Live Demo", "RAM (no install)", live_welcome_str),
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
                } => {
                    FirstBootRunner::new(&mut console, storage_label, power, &mut clock, resources)
                        .run()
                }
            };
            gated.set_display_scale(console.display_scale());
            gated.set_connected_gamepads(console.connected_gamepads());

            InteractiveDesktop::new(console, gated, clock, audio).run()
        },
    );
    crate::CpuHalt::new().forever()
}
