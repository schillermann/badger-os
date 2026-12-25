//! Thin Classic PC hardware adapter (`profile-desktop`) for `adapter-x86_64`.
//!
//! Wires persistent SATA AHCI Partition 4 (`badger-ahci` + `PartitionedBlockDevice` → `badger-store`
//! → encrypted `EncryptedRealmVault`), `badger-ps2` (i8042 keyboard + Elantech touchpad), CMOS RTC
//! wall clock, ACPI `FACP` power management, APIC 100 Hz ticks, and a double-buffered diff-presenting
//! UEFI GOP / Limine linear framebuffer (+ 12×12 saved-patch software cursor sprite) directly into
//! the unified hardware-blind [`badger_desktop::FirstBootGate`] and [`badger_desktop::GatedDesktop`]
//! engines (`R10`, `R12`, Plan 02 / Eee PC 1015PX Phase 5).

use core::arch::asm;
use core::cell::{RefCell, UnsafeCell};
use core::sync::atomic::{AtomicBool, Ordering};

use badger_ahci::PartitionedBlockDevice;
use badger_compositor::{Color, Framebuffer, InputEvent, Rect, StatusTelemetry, VisualPreferences};
use badger_core::{MachinePower, PowerFault, PowerTransition};
use badger_desktop::{
    AccountRegistry, AccountVault, DesktopAuthority, DesktopHostSlot, DesktopStorageSlots,
    FirstBootCredentials, FirstBootGate, FirstBootOutcome, GatedDesktop, KeyboardLayout,
    MountedDesktop, ScreenSize, UserSession, WelcomeNote,
};
use badger_ps2::{
    I8042Controller, Ps2Event, Ps2InputDevice, Ps2Layout, Ps2PacketByte, PS2_DATA_PORT,
    PS2_STATUS_CMD_PORT,
};
use badger_storage::{ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault};
use badger_store::{
    BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore, SuperblockPair, LOG_START_BLOCK,
};
use badger_x86_64::{
    AcpiBoardTopology, AcpiPowerController, BgrSwizzledFramebuffer, BootSessionMode,
    BoundedPortBus, CmosRtc, DoubleBufferedFramebuffer, FadtPowerDescriptor, GopFramebuffer,
    GopPixelFormat, GptTableCodec, UefiBoot, UefiFramebuffer, RTC_INDEX_PORT, RTC_PORT_SPAN,
};

use crate::ahci_hw::{HardwareAhciPort, SataAhciProbe};
use crate::{trap, CpuHalt, HardwarePortBus};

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
Default account: Demo (password: demo) - discarded on power off.
- Press Alt+Space for Intent Search (e.g. calc 12*8, note, files)
- Press Alt+O for Operator Console (Add / Delete Users, password: demo)
- Press Alt+T for Split View
- Press Alt+, for Settings (Theme / Language / Keyboard)
- Press Alt+P for Log Out (Lockscreen) / Restart / Shut Down
- Press Alt+? for all shortcuts";

/// One-shot `.bss` storage cell guaranteeing exclusive mutable ownership on bare metal (`G2`).
struct OnceSlot<T> {
    taken: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: Single-core bare-metal boot loop; `OnceSlot` hands out `&'static mut T` at most once
// (enforced via atomic `swap`), and ISR handlers never touch desktop storage slots.
unsafe impl<T> Sync for OnceSlot<T> {}

impl<T> OnceSlot<T> {
    const fn new(value: T) -> Self {
        Self {
            taken: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    #[allow(clippy::mut_from_ref)]
    fn take(&'static self) -> &'static mut T {
        assert!(
            !self.taken.swap(true, Ordering::AcqRel),
            "OnceSlot already taken"
        );
        // SAFETY: Atomic `swap` ensures at most one mutable reference is ever created.
        unsafe { &mut *self.value.get() }
    }
}

type SataPartition = PartitionedBlockDevice<HardwareAhciPort>;
type FallbackRamDisk = FakeRamDisk<512>;
type LiveLogStore = LogStore<&'static mut dyn StoreBlockDevice, LIVE_STORE_MAX_BLOCKS, 32, 64, 16>;
type LiveRealmVault = EncryptedRealmVault<LiveLogStore, ChaCha20Poly1305, 8, 8, 4, 8, 1024, 1536>;

/// Maximum resolution backed by `.bss` double-buffered shadow planes (`1920×1080` ≈ 7.9 MiB/plane).
const MAX_SHADOW_WIDTH: u32 = 1920;
const MAX_SHADOW_HEIGHT: u32 = 1080;
const MAX_SHADOW_PIXELS: usize = (MAX_SHADOW_WIDTH as usize) * (MAX_SHADOW_HEIGHT as usize);

/// Page-aligned `.bss` double-buffer pair backing flicker-free offscreen rendering & span-diff
/// presentation (`1920×1080` ≈ 7.9 MiB/plane).
#[repr(C, align(4096))]
struct ShadowBuffers {
    back: [u32; MAX_SHADOW_PIXELS],
    presented: [u32; MAX_SHADOW_PIXELS],
}

impl ShadowBuffers {
    const fn new() -> Self {
        Self {
            back: [0; MAX_SHADOW_PIXELS],
            presented: [0; MAX_SHADOW_PIXELS],
        }
    }

    fn planes_mut(&mut self) -> (&mut [u32], &mut [u32]) {
        (&mut self.back, &mut self.presented)
    }
}

/// Separate `.bss` slot for the double-buffered shadow planes so storage provisioning can take
/// exclusive ownership of `DesktopStorageArena` while `DoubleBufferedFramebuffer` borrows shadows.
static X86_SHADOW_BUFFERS: OnceSlot<ShadowBuffers> = OnceSlot::new(ShadowBuffers::new());

/// Persistent boot storage state discovered on SATA Partition 4 (or volatile RAM Live-Demo).
#[allow(clippy::large_enum_variant)]
enum StorageBootState {
    /// Volatile RAM Live-Demo (explicit `cmdline: badger.mode=live-demo` or no Badger OS GPT
    /// Partition 4 present): boots directly into the interactive desktop with default account
    /// `Demo` (password `demo`, no hard lockout) and zero writes to internal SATA storage.
    LiveDemoReady {
        mounted: MountedDesktop<'static>,
        authority: DesktopAuthority,
        accounts: AccountRegistry,
        vault: &'static RefCell<dyn PersistentRealmVault + 'static>,
        demo_session: UserSession,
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
        let (mut port, _sectors) = SataAhciProbe::new(boot_info, phys_offset, topology)
            .probe()
            .ok()?;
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
        let (accounts, authority, demo_session) = {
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
            authority,
            accounts,
            vault: realm_vault,
            demo_session,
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

/// Narrow 3-method polymorphic presentation contract decoupling desktop rendering from double-
/// buffered vs. direct scanout implementations (`R14`, `R15`, zero enum type-switching).
trait PresentableSurface {
    fn canvas(&mut self) -> &mut dyn Framebuffer;
    fn present_all(&mut self);
    fn present_region(&mut self, region: Rect);
}

impl<F: Framebuffer> PresentableSurface for DoubleBufferedFramebuffer<'_, F> {
    fn canvas(&mut self) -> &mut dyn Framebuffer {
        self
    }

    fn present_all(&mut self) {
        let _ = self.present();
    }

    fn present_region(&mut self, region: Rect) {
        let _ = self.present_region(region);
    }
}

/// Direct hardware scanout fallback implementing [`PresentableSurface`] when display dimensions
/// exceed the `.bss` double-buffer capacity (`> 1920×1080`).
struct DirectSurface<'a> {
    front: &'a mut dyn Framebuffer,
}

impl<'a> DirectSurface<'a> {
    const fn new(front: &'a mut dyn Framebuffer) -> Self {
        Self { front }
    }
}

impl PresentableSurface for DirectSurface<'_> {
    fn canvas(&mut self) -> &mut dyn Framebuffer {
        self.front
    }

    fn present_all(&mut self) {}

    fn present_region(&mut self, _region: Rect) {}
}

/// RAII critical-section guard masking CPU interrupts on entry and restoring the prior
/// `RFLAGS.IF` bit on [`Drop`], preventing fallback i8042 port polls from racing IRQ 1 / IRQ 12.
struct IrqGuard {
    restore_if: bool,
}

impl IrqGuard {
    const RFLAGS_IF: u64 = 1 << 9;

    #[inline]
    fn enter() -> Self {
        let rflags: u64;
        // SAFETY: Ring-0 read of RFLAGS and masking of maskable IRQs preserves stack/memory safety.
        unsafe {
            asm!("pushfq", "pop {}", "cli", out(reg) rflags, options(preserves_flags));
        }
        Self {
            restore_if: (rflags & Self::RFLAGS_IF) != 0,
        }
    }
}

impl Drop for IrqGuard {
    #[inline]
    fn drop(&mut self) {
        if self.restore_if {
            // SAFETY: Re-enables IRQs strictly when they were already enabled prior to `enter()`.
            unsafe {
                asm!("sti", options(nomem, nostack));
            }
        }
    }
}

/// Typed per-iteration update state replacing loose `(frame_dirty, cursor_moved)` booleans.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameDemand {
    Idle,
    CursorOnly,
    FullFrame,
}

impl FrameDemand {
    const fn merge(self, next: Self) -> Self {
        match (self, next) {
            (Self::FullFrame, _) | (_, Self::FullFrame) => Self::FullFrame,
            (Self::CursorOnly, _) | (_, Self::CursorOnly) => Self::CursorOnly,
            (Self::Idle, Self::Idle) => Self::Idle,
        }
    }
}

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

/// Hardware [`MachinePower`] adapter routing Trusted-Path Power modal & emergency shortcuts
/// through ACPI `FACP` S5 shutdown / reset registers.
#[derive(Clone, Copy)]
struct AcpiPowerMachine {
    fadt: Option<FadtPowerDescriptor>,
}

impl AcpiPowerMachine {
    const fn new(fadt: Option<FadtPowerDescriptor>) -> Self {
        Self { fadt }
    }

    fn execute_now(&self, transition: PowerTransition) -> ! {
        let mut power = AcpiPowerController::new(HardwarePortBus, self.fadt);
        match transition {
            PowerTransition::PowerOff => {
                let _ = power.shutdown_s5();
            }
            PowerTransition::Restart => {
                let _ = power.reboot();
            }
        }
        CpuHalt::new().forever()
    }

    fn handle_emergency_shortcut(self, input: InputEvent) {
        if let InputEvent::Key(stroke) = input {
            let mods = stroke.modifiers();
            if mods.ctrl() && mods.alt() {
                match stroke.resolved_char() {
                    Some('p' | 'P') => self.execute_now(PowerTransition::PowerOff),
                    Some('r' | 'R') => self.execute_now(PowerTransition::Restart),
                    _ => {}
                }
            }
        }
    }
}

impl MachinePower for AcpiPowerMachine {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        self.execute_now(request)
    }
}

/// Dimensions of the crisp arrow pointer sprite (`12×12` pixels).
const CURSOR_SIZE: usize = 12;

/// 12×12 crisp arrow pointer mask: `0` = transparent, `1` = black outline, `2` = white fill.
const CURSOR_BITMAP: [[u8; CURSOR_SIZE]; CURSOR_SIZE] = [
    [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [1, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [1, 2, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0],
    [1, 2, 2, 2, 1, 0, 0, 0, 0, 0, 0, 0],
    [1, 2, 2, 2, 2, 1, 0, 0, 0, 0, 0, 0],
    [1, 2, 2, 2, 2, 2, 1, 0, 0, 0, 0, 0],
    [1, 2, 2, 2, 1, 1, 1, 1, 0, 0, 0, 0],
    [1, 2, 1, 2, 1, 0, 0, 0, 0, 0, 0, 0],
    [1, 1, 0, 1, 2, 1, 0, 0, 0, 0, 0, 0],
    [1, 0, 0, 1, 2, 1, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0],
];

/// Saved-patch software cursor sprite avoiding full-screen redraws on pure touchpad movement.
struct CursorOverlay {
    x: u32,
    y: u32,
    saved: [u32; CURSOR_SIZE * CURSOR_SIZE],
    drawn: bool,
}

impl CursorOverlay {
    const fn new(x: u32, y: u32) -> Self {
        Self {
            x,
            y,
            saved: [0; CURSOR_SIZE * CURSOR_SIZE],
            drawn: false,
        }
    }

    const fn has_moved_to(&self, x: u32, y: u32) -> bool {
        self.x != x || self.y != y
    }

    const fn drawn_rect(&self) -> Option<Rect> {
        if self.drawn {
            Some(Rect::new(
                self.x,
                self.y,
                CURSOR_SIZE as u32,
                CURSOR_SIZE as u32,
            ))
        } else {
            None
        }
    }

    fn restore(&mut self, fb: &mut dyn Framebuffer) {
        if !self.drawn {
            return;
        }
        for dy in 0..CURSOR_SIZE {
            for dx in 0..CURSOR_SIZE {
                let px = self.x.saturating_add(dx as u32);
                let py = self.y.saturating_add(dy as u32);
                if px < fb.width() && py < fb.height() {
                    fb.put_pixel(
                        px,
                        py,
                        Color::from_argb_u32(self.saved[dy * CURSOR_SIZE + dx]),
                    );
                }
            }
        }
        self.drawn = false;
    }

    fn paint_at(&mut self, fb: &mut dyn Framebuffer, x: u32, y: u32) {
        self.restore(fb);
        self.x = x;
        self.y = y;
        let outline = Color::rgb(0x10, 0x14, 0x1A);
        let fill = Color::rgb(0xFF, 0xFF, 0xFF);
        for (dy, row) in CURSOR_BITMAP.iter().enumerate() {
            for (dx, &pixel_kind) in row.iter().enumerate() {
                let px = x.saturating_add(dx as u32);
                let py = y.saturating_add(dy as u32);
                let idx = dy * CURSOR_SIZE + dx;
                if px < fb.width() && py < fb.height() {
                    self.saved[idx] = fb.get_pixel(px, py).raw();
                    match pixel_kind {
                        1 => fb.put_pixel(px, py, outline),
                        2 => fb.put_pixel(px, py, fill),
                        _ => {}
                    }
                } else {
                    self.saved[idx] = 0;
                }
            }
        }
        self.drawn = true;
    }

    /// Paints the sprite onto `surface` and flushes the full frame (`Tell, don't ask`).
    fn present_over(&mut self, surface: &mut dyn PresentableSurface, x: u32, y: u32) {
        self.paint_at(surface.canvas(), x, y);
        surface.present_all();
    }

    /// Moves the sprite when `(x, y)` changed and flushes strictly the old and new `12×12`
    /// cursor rects, returning `true` when any scanout region was presented.
    fn move_and_present(&mut self, surface: &mut dyn PresentableSurface, x: u32, y: u32) -> bool {
        if !self.has_moved_to(x, y) {
            return false;
        }
        let prev_rect = self.drawn_rect();
        self.paint_at(surface.canvas(), x, y);
        if let Some(prev) = prev_rect {
            surface.present_region(prev);
        }
        if let Some(next) = self.drawn_rect() {
            surface.present_region(next);
        }
        true
    }
}

/// Low-power Ring-0 CPU sleep waiting until the next APIC timer or PS/2 interrupt wakes the core.
struct IrqIdleSleep;

impl IrqIdleSleep {
    fn wait() {
        let _ = trap::take_pending_irq_mask();
        // SAFETY: Ring-0 low-power sleep until next APIC timer / PS/2 IRQ wakes the CPU.
        unsafe {
            asm!("sti", "hlt", options(nomem, nostack));
        }
    }
}

/// IRQ-buffered PS/2 input source draining ISR ring bytes before falling back to critical-section
/// controller polling, and synchronizing hardware scancode layout with [`KeyboardLayout`].
struct IrqPs2Input<D, C> {
    device: Ps2InputDevice<D, C>,
}

impl<D, C> IrqPs2Input<D, C> {
    const fn new(device: Ps2InputDevice<D, C>) -> Self {
        Self { device }
    }

    const fn cursor(&self) -> (u32, u32) {
        self.device.cursor()
    }

    fn sync_layout(&mut self, layout: KeyboardLayout) {
        let desired = match layout {
            KeyboardLayout::UsQwerty => Ps2Layout::EnUs,
            KeyboardLayout::DeQwertz => Ps2Layout::DeQwertz,
        };
        if self.device.layout() != desired {
            self.device.set_layout(desired);
        }
    }
}

impl<D: badger_x86_64::PortBus, C: badger_x86_64::PortBus> IrqPs2Input<D, C> {
    fn next_event(&mut self) -> Option<Ps2Event> {
        while let Some((is_aux, byte)) = trap::pop_ps2_irq_byte() {
            let packet = if is_aux {
                Ps2PacketByte::AuxMouse(byte)
            } else {
                Ps2PacketByte::Keyboard(byte)
            };
            if let Some(ev) = self.device.feed_packet(packet) {
                return Some(ev);
            }
        }
        let _irq_guard = IrqGuard::enter();
        self.device.poll_next().ok().flatten()
    }
}

/// Cohesive 3-field hardware console bundling framebuffer scanout, IRQ-backed PS/2 input, and the
/// saved-patch software cursor sprite so First-Boot Setup and [`InteractiveDesktop`] share one
/// frame-presentation and idle-sleep path (`R14`).
struct HardwareConsole<'s, D, C> {
    surface: &'s mut dyn PresentableSurface,
    ps2: IrqPs2Input<D, C>,
    cursor: CursorOverlay,
}

impl<'s, D, C> HardwareConsole<'s, D, C> {
    const fn new(
        surface: &'s mut dyn PresentableSurface,
        ps2: IrqPs2Input<D, C>,
        cursor: CursorOverlay,
    ) -> Self {
        Self {
            surface,
            ps2,
            cursor,
        }
    }

    fn screen(&mut self) -> ScreenSize {
        let fb = self.surface.canvas();
        ScreenSize::new(fb.width(), fb.height())
    }

    fn cursor_moved(&self) -> bool {
        let (cx, cy) = self.ps2.cursor();
        self.cursor.has_moved_to(cx, cy)
    }

    fn sync_layout(&mut self, layout: KeyboardLayout) {
        self.ps2.sync_layout(layout);
    }

    fn present_full<F: FnOnce(&mut dyn Framebuffer)>(&mut self, paint: F) {
        let (nx, ny) = self.ps2.cursor();
        self.cursor.restore(self.surface.canvas());
        paint(self.surface.canvas());
        self.cursor.present_over(self.surface, nx, ny);
    }

    fn apply_demand<F: FnOnce(&mut dyn Framebuffer)>(&mut self, demand: FrameDemand, paint: F) {
        let (nx, ny) = self.ps2.cursor();
        match demand {
            FrameDemand::FullFrame => self.present_full(paint),
            FrameDemand::CursorOnly => {
                if !self.cursor.move_and_present(self.surface, nx, ny) {
                    IrqIdleSleep::wait();
                }
            }
            FrameDemand::Idle => IrqIdleSleep::wait(),
        }
    }
}

impl<D: badger_x86_64::PortBus, C: badger_x86_64::PortBus> HardwareConsole<'_, D, C> {
    fn next_event(&mut self) -> Option<Ps2Event> {
        self.ps2.next_event()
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
    let Ok(mut base) = GopFramebuffer::new(fb_info, pixels) else {
        crate::CpuHalt::new().forever()
    };
    let mut swizzled = BgrSwizzledFramebuffer::new(&mut base as &mut dyn Framebuffer);
    let front: &mut dyn Framebuffer = match fb_info.format() {
        GopPixelFormat::Bgrx8888 => swizzled.inner_mut(),
        GopPixelFormat::Rgbx8888 => &mut swizzled,
    };

    let shadows = X86_SHADOW_BUFFERS.take();
    let (back, presented) = shadows.planes_mut();
    let required = (front.width() as usize).saturating_mul(front.height() as usize);
    let (mut buffered_slot, mut direct_slot) = if front.width() > 0
        && front.height() > 0
        && required <= back.len()
        && required <= presented.len()
    {
        (
            Some(
                DoubleBufferedFramebuffer::new(front, back, presented)
                    .expect("validated double-buffer dimensions"),
            ),
            None,
        )
    } else {
        (None, Some(DirectSurface::new(front)))
    };
    let surface: &mut dyn PresentableSurface = match buffered_slot.as_mut() {
        Some(buffered) => buffered,
        None => direct_slot.as_mut().expect("fallback direct surface"),
    };

    let controller = I8042Controller::new(
        BoundedPortBus::new(HardwarePortBus, PS2_DATA_PORT, 1),
        BoundedPortBus::new(HardwarePortBus, PS2_STATUS_CMD_PORT, 1),
    );
    let mut ps2_dev = Ps2InputDevice::new(
        controller,
        Ps2Layout::EnUs,
        fb_info.width(),
        fb_info.height(),
    );
    let _ = ps2_dev.initialize();

    let (cx, cy) = ps2_dev.cursor();
    let mut console = HardwareConsole::new(
        surface,
        IrqPs2Input::new(ps2_dev),
        CursorOverlay::new(cx, cy),
    );
    let power = AcpiPowerMachine::new(topology.fadt());

    let boot_state =
        X86_STORAGE_ARENA
            .take()
            .probe_boot_state(boot_info, phys_offset, topology, boot_mode);

    let gated = match boot_state {
        StorageBootState::LiveDemoReady {
            mounted,
            authority,
            accounts,
            vault,
            demo_session,
        } => GatedDesktop::live_demo_welcome(
            mounted,
            power,
            authority,
            accounts,
            vault,
            demo_session,
            WelcomeNote::new(
                "Badger OS Live-Demo",
                "RAM (ohne Installation)",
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
}
