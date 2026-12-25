//! Bare-metal AArch64 QEMU graphical board adapter (`profile-desktop`) wiring VirtIO-GPU
//! (dirty-rect scanout + GICv2 resize SPI), VirtIO-Input (`evdev` layout-aware semantic input),
//! and VirtIO-Blk (`badger-store`) into the unified hardware-blind [`badger_desktop`] engine
//! (`R10`, `R15`, Plan 02).

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use badger_abi::LanguageTag;
use badger_compositor::{
    InputEvent, PixelChecksum, Rect, SliceFramebuffer, StatusTelemetry, VisualPreferences,
};
use badger_core::{
    Console, FakeMachinePower, IrqLine, Kernel, KernelEvent, KernelIntent, LiveKernel,
    MachinePower, MonotonicClock, Platform, Reaction, Scribe, TaggedConsole, TimeSource,
};
use badger_desktop::{
    AccountName, AccountVault, DesktopAuthority, DesktopHostSlot, DesktopStorageSlots,
    FirstBootCredentials, FirstBootGate, FirstBootOutcome, GatedDesktop,
    KeyboardLayout as DesktopKeyboardLayout, MountedDesktop, ScreenSize, WelcomeNote,
};
use badger_dma::CoherentCache;
use badger_storage::{ChaCha20Poly1305, EncryptedRealmVault, ObjectStore, PersistentRealmVault};
use badger_store::{
    BlockDevice as StoreBlockDevice, BlockId, DeviceFault, FakeRamDisk, LogStore, SuperblockPair,
    BLOCK_SIZE as STORE_BLOCK_SIZE,
};
use badger_virtio::{
    BlockDevice as VirtioBlockDevice, BlockFault, BoundedBlock, LinearOffsetMap, SectorId,
    VirtioBlkMemory, VirtioBlock, VirtioDeviceKind, VirtioFault, VirtioMmioTransport,
};
use badger_virtio_gpu::{
    ClippedDisplay, DirectScanout, DisplayGeometry, GpuDisplay, GpuFault, ObservedDisplay,
    PixelScanout, ResizableDisplay, RingGpuLog, RowDiffScanout, VirtioGpu, VirtioGpuMemory,
};
use badger_virtio_input::{
    EvdevInputSource, InputFault, InputSource, KeyboardLayout as VirtioKeyboardLayout, LayoutInput,
    LocalizedInput, LocalizedKeymap, NoToggleRepeatRawSource, ObservedInputSource, PointerBounds,
    RawEventSource, ResizableInput, RingInputLog, VirtioInput, VirtioInputMemory,
};

use crate::fdt::VirtioBusDevice;
use crate::gic::GicSpiGate;
use crate::mmio::MmioRegion;
use crate::virtio::{Aarch64VirtioBus, FdtVirtioBus, OnceDmaSlot, KERNEL_VA_OFFSET};

/// Lock-free interrupt signal bridging the GICv2 VirtIO-GPU SPI handler ([`DisplayIrqReaction`])
/// with [`LiveDesktopDisplay`] so zero MMIO polling occurs while no display resize IRQ has fired.
struct DisplayIrqSignal {
    line: AtomicU32,
    pending: AtomicBool,
}

impl DisplayIrqSignal {
    const fn new() -> Self {
        Self {
            line: AtomicU32::new(0),
            pending: AtomicBool::new(false),
        }
    }

    fn register(&self, irq: IrqLine) {
        self.line.store(irq.raw(), Ordering::Release);
    }

    fn matches(&self, irq: IrqLine) -> bool {
        let registered = self.line.load(Ordering::Acquire);
        registered != 0 && registered == irq.raw()
    }

    fn signal(&self) {
        self.pending.store(true, Ordering::Release);
    }

    fn take_pending(&self) -> bool {
        self.pending.swap(false, Ordering::AcqRel)
    }
}

static DISPLAY_RESIZE_IRQ: DisplayIrqSignal = DisplayIrqSignal::new();

/// [`Reaction`] decorator intercepting the FDT-discovered VirtIO-GPU GICv2 SPI, latching the
/// pending display-change signal, masking the level-sensitive SPI until `VirtioGpu` clears
/// `events_clear` + `INTERRUPT_ACK`, and issuing GIC EOI.
pub struct DisplayIrqReaction<R> {
    origin: R,
}

impl<R> DisplayIrqReaction<R> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }
}

impl<R: Reaction> Reaction for DisplayIrqReaction<R> {
    fn react(&mut self, event: KernelEvent, platform: &mut dyn Platform) {
        if let KernelEvent::Interrupt(irq) = event {
            if DISPLAY_RESIZE_IRQ.matches(irq) {
                DISPLAY_RESIZE_IRQ.signal();
                let _ = platform.apply(KernelIntent::MaskIrq(irq));
                let _ = platform.apply(KernelIntent::AcknowledgeIrq(irq));
                return;
            }
        }
        self.origin.react(event, platform);
    }
}

impl<R: TimeSource> TimeSource for DisplayIrqReaction<R> {
    fn uptime(&self) -> MonotonicClock {
        self.origin.uptime()
    }
}

/// Maximum native scanout capacity reserved in `.bss` (`1920×1080` ARGB8888, ~7.9 MiB).
const MAX_DESKTOP_WIDTH: u32 = 1920;
const MAX_DESKTOP_HEIGHT: u32 = 1080;
const MAX_DESKTOP_PIXELS: usize = (MAX_DESKTOP_WIDTH as usize) * (MAX_DESKTOP_HEIGHT as usize);

/// Fallback scanout geometry used only when `VIRTIO_GPU_CMD_GET_DISPLAY_INFO` reports no active
/// host display scanout.
const FALLBACK_DESKTOP_WIDTH: u32 = 1280;
const FALLBACK_DESKTOP_HEIGHT: u32 = 720;

/// `.bss`-allocated ARGB8888 scanout backing store whose active prefix `0..(w * h)` is dynamically
/// bound to the host-reported native [`DisplayGeometry`] up to `1920×1080`.
#[repr(C, align(4096))]
struct DesktopFramebuffer {
    pixels: [u32; MAX_DESKTOP_PIXELS],
}

impl DesktopFramebuffer {
    const fn new() -> Self {
        Self {
            pixels: [0; MAX_DESKTOP_PIXELS],
        }
    }

    fn active_pixels(&self, geometry: DisplayGeometry) -> &[u32] {
        let count = geometry.pixel_count().unwrap_or(0).min(MAX_DESKTOP_PIXELS);
        &self.pixels[..count]
    }

    fn active_pixels_mut(&mut self, geometry: DisplayGeometry) -> &mut [u32] {
        let count = geometry.pixel_count().unwrap_or(0).min(MAX_DESKTOP_PIXELS);
        &mut self.pixels[..count]
    }
}

/// Thin Elegant Objects adapter bridging any 512-byte [`VirtioBlockDevice`] into
/// `badger-store`'s [`StoreBlockDevice`] contract.
struct VirtioStoreBlock<B> {
    origin: B,
}

impl<B> VirtioStoreBlock<B> {
    const fn new(origin: B) -> Self {
        Self { origin }
    }

    const fn map_fault(err: BlockFault, block: Option<BlockId>) -> DeviceFault {
        match err {
            BlockFault::OutOfBounds { sector, limit } => DeviceFault::OutOfBounds {
                block: match block {
                    Some(id) => id,
                    None => BlockId::new(sector.raw()),
                },
                limit,
            },
            BlockFault::ReadOnly => DeviceFault::ReadOnly,
            BlockFault::Transport(VirtioFault::DeviceTimeout) => DeviceFault::Timeout,
            _ => DeviceFault::IoError,
        }
    }
}

impl<B: VirtioBlockDevice> StoreBlockDevice for VirtioStoreBlock<B> {
    fn block_count(&self) -> u64 {
        self.origin.sector_count()
    }

    fn read_block(
        &mut self,
        id: BlockId,
        buf: &mut [u8; STORE_BLOCK_SIZE],
    ) -> Result<(), DeviceFault> {
        self.origin
            .read_sector(SectorId::new(id.raw()), buf)
            .map_err(|err| Self::map_fault(err, Some(id)))
    }

    fn write_block(
        &mut self,
        id: BlockId,
        buf: &[u8; STORE_BLOCK_SIZE],
    ) -> Result<(), DeviceFault> {
        self.origin
            .write_sector(SectorId::new(id.raw()), buf)
            .map_err(|err| Self::map_fault(err, Some(id)))
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        self.origin
            .flush()
            .map_err(|err| Self::map_fault(err, None))
    }
}

type RawVirtioBlock = VirtioBlock<'static, Aarch64VirtioBus, CoherentCache, LinearOffsetMap>;

/// Named envelope encapsulating the bounded VirtIO-Blk `badger-store` device (`R15`).
struct LiveVirtioBlock {
    inner: VirtioStoreBlock<BoundedBlock<RawVirtioBlock>>,
}

impl LiveVirtioBlock {
    const fn new(raw: RawVirtioBlock, usable_sectors: u64) -> Self {
        Self {
            inner: VirtioStoreBlock::new(BoundedBlock::new(raw, 0, usable_sectors)),
        }
    }
}

impl StoreBlockDevice for LiveVirtioBlock {
    fn block_count(&self) -> u64 {
        self.inner.block_count()
    }

    fn read_block(
        &mut self,
        id: BlockId,
        out: &mut [u8; STORE_BLOCK_SIZE],
    ) -> Result<(), DeviceFault> {
        self.inner.read_block(id, out)
    }

    fn write_block(
        &mut self,
        id: BlockId,
        data: &[u8; STORE_BLOCK_SIZE],
    ) -> Result<(), DeviceFault> {
        self.inner.write_block(id, data)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        self.inner.flush()
    }
}

type LiveLogStore = LogStore<&'static mut dyn StoreBlockDevice, 512, 64, 32, 8>;
type LiveRealmVault = EncryptedRealmVault<LiveLogStore, ChaCha20Poly1305, 8, 8, 4, 8, 1024, 1536>;
type VerifyRamDisk = FakeRamDisk<128>;
type VerifyLogStore = LogStore<&'static mut dyn StoreBlockDevice, 128, 32, 32, 8>;
type VerifyRealmVault =
    EncryptedRealmVault<VerifyLogStore, ChaCha20Poly1305, 8, 8, 4, 8, 1024, 1536>;

static DESKTOP_FB: OnceDmaSlot<DesktopFramebuffer> = OnceDmaSlot::new(DesktopFramebuffer::new());
static VIRTIO_GPU_MEM: OnceDmaSlot<VirtioGpuMemory> = OnceDmaSlot::new(VirtioGpuMemory::new());
static VIRTIO_INPUT_MEM: OnceDmaSlot<VirtioInputMemory> =
    OnceDmaSlot::new(VirtioInputMemory::new());
static LIVE_CLIPPED_GPU: OnceDmaSlot<Option<BoundedVirtioGpu>> = OnceDmaSlot::new(None);
static LIVE_DECODED_INPUT: OnceDmaSlot<Option<DecodedVirtioInput>> = OnceDmaSlot::new(None);
static DESKTOP_BLK_MEM: OnceDmaSlot<VirtioBlkMemory> = OnceDmaSlot::new(VirtioBlkMemory::new());
static LIVE_BLK_DEV: OnceDmaSlot<Option<LiveVirtioBlock>> = OnceDmaSlot::new(None);
static LIVE_REALM_VAULT: OnceDmaSlot<Option<RefCell<LiveRealmVault>>> = OnceDmaSlot::new(None);
static LIVE_STORAGE_SLOTS: OnceDmaSlot<DesktopStorageSlots> =
    OnceDmaSlot::new(DesktopStorageSlots::new());
static LIVE_HOST_SLOT: OnceDmaSlot<DesktopHostSlot<'static>> =
    OnceDmaSlot::new(DesktopHostSlot::new());

static VERIFY_RAM_DISK: OnceDmaSlot<VerifyRamDisk> = OnceDmaSlot::new(FakeRamDisk::new());
static VERIFY_REALM_VAULT: OnceDmaSlot<Option<RefCell<VerifyRealmVault>>> = OnceDmaSlot::new(None);
static VERIFY_STORAGE_SLOTS: OnceDmaSlot<DesktopStorageSlots> =
    OnceDmaSlot::new(DesktopStorageSlots::new());
static VERIFY_HOST_SLOT: OnceDmaSlot<DesktopHostSlot<'static>> =
    OnceDmaSlot::new(DesktopHostSlot::new());

/// Deterministic initial seed for the local AArch64 Trusted-Path Operator Console.
const AARCH64_AUTHORITY_SEED: u64 = 0xBADC_0FFE_E000_0000;
/// Service capability token binding AArch64 [`LiveRealmVault`] to its internal owner admin cap.
const AARCH64_REALM_SERVICE_TOKEN: u64 = 0xAA64_0001;
/// Initial welcome note content shown strictly once right after First-Boot Device Owner setup.
const AARCH64_WELCOME_BODY: &str = "\
# Badger OS (AArch64)

Persistent encrypted VirtIO-Blk storage is active.
- Press Alt+Space for Intent Search
- Press Alt+O for Operator Console (Add / Delete Users)
- Press Alt+T for Split View
- Press Alt+, for Settings (Theme / Language / Keyboard)
- Press Alt+P for Power & Logout (Multi-User Login)";

enum Aarch64FirstBootTarget {
    UnformattedDisk {
        disk: &'static mut dyn StoreBlockDevice,
        vault_slot: &'static mut Option<RefCell<LiveRealmVault>>,
    },
    FormattedVault(&'static RefCell<LiveRealmVault>),
}

struct Aarch64FirstBootResources<P> {
    target: Aarch64FirstBootTarget,
    storage_slots: &'static mut DesktopStorageSlots,
    host_slot: &'static mut DesktopHostSlot<'static>,
    power: P,
}

impl<P: MachinePower> Aarch64FirstBootResources<P> {
    const fn new(
        target: Aarch64FirstBootTarget,
        storage_slots: &'static mut DesktopStorageSlots,
        host_slot: &'static mut DesktopHostSlot<'static>,
        power: P,
    ) -> Self {
        Self {
            target,
            storage_slots,
            host_slot,
            power,
        }
    }

    fn request_power(&mut self, transition: badger_core::PowerTransition) {
        let _ = self.power.transition(transition);
    }

    #[inline(never)]
    fn provision(
        self,
        creds: &FirstBootCredentials,
    ) -> Result<GatedDesktop<'static, P, DesktopAuthority>, Option<Self>> {
        let Self {
            target,
            storage_slots,
            host_slot,
            power,
        } = self;

        let vault_cell: &'static RefCell<LiveRealmVault> = match target {
            Aarch64FirstBootTarget::UnformattedDisk { disk, vault_slot } => {
                let Ok(store) = LiveLogStore::format(disk, 8) else {
                    return Err(None);
                };
                vault_slot.insert(RefCell::new(LiveRealmVault::open(
                    store,
                    ChaCha20Poly1305::new(),
                    AARCH64_REALM_SERVICE_TOKEN,
                )))
            }
            Aarch64FirstBootTarget::FormattedVault(cell) => cell,
        };

        let provisioned = {
            let mut guard = vault_cell.borrow_mut();
            AccountVault::new(&mut *guard).provision(
                AARCH64_AUTHORITY_SEED,
                creds.owner_name(),
                creds.passphrase(),
            )
        };
        let Ok((accounts, authority, owner_session)) = provisioned else {
            return Err(Some(Self::new(
                Aarch64FirstBootTarget::FormattedVault(vault_cell),
                storage_slots,
                host_slot,
                power,
            )));
        };

        let Some(owner) = accounts.get(0) else {
            return Err(Some(Self::new(
                Aarch64FirstBootTarget::FormattedVault(vault_cell),
                storage_slots,
                host_slot,
                power,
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
            WelcomeNote::new("Welcome to Badger OS", owner_label, AARCH64_WELCOME_BODY),
        ))
    }
}

/// Live AArch64 desktop lifecycle: either interactive First-Boot Setup (when VirtIO-Blk has no
/// persisted owner account yet) or a mounted multi-user [`GatedDesktop`] (`G5`).
#[allow(clippy::large_enum_variant)]
enum Aarch64DesktopSession<P> {
    FirstBoot {
        gate: FirstBootGate,
        resources: Option<Aarch64FirstBootResources<P>>,
    },
    Live(GatedDesktop<'static, P, DesktopAuthority>),
}

impl<P: MachinePower> Aarch64DesktopSession<P> {
    fn first_boot(storage_label: &'static str, resources: Aarch64FirstBootResources<P>) -> Self {
        Self::FirstBoot {
            gate: FirstBootGate::new(storage_label, VisualPreferences::standard()),
            resources: Some(resources),
        }
    }

    fn active_keyboard(&self) -> DesktopKeyboardLayout {
        match self {
            Self::FirstBoot { .. } => DesktopKeyboardLayout::UsQwerty,
            Self::Live(gated) => gated.active_keyboard(),
        }
    }

    fn apply(&mut self, event: InputEvent, screen: ScreenSize) -> bool {
        match self {
            Self::Live(gated) => gated.apply(event, screen),
            Self::FirstBoot { gate, resources } => match gate.apply(event, screen) {
                FirstBootOutcome::Unchanged => false,
                FirstBootOutcome::Changed => true,
                FirstBootOutcome::Power(transition) => {
                    if let Some(res) = resources.as_mut() {
                        res.request_power(transition);
                    }
                    false
                }
                FirstBootOutcome::Submitted(creds) => {
                    if let Some(res) = resources.take() {
                        match res.provision(&creds) {
                            Ok(gated) => {
                                *self = Self::Live(gated);
                                return true;
                            }
                            Err(recoverable) => *resources = recoverable,
                        }
                    }
                    gate.report_storage_error();
                    true
                }
            },
        }
    }

    fn observe_tick(&mut self, now_ms: u64) -> bool {
        match self {
            Self::FirstBoot { .. } => false,
            Self::Live(gated) => gated.observe_tick(now_ms),
        }
    }
}

#[inline(never)]
fn mount_live_persisted_host<P: MachinePower>(
    bus: &FdtVirtioBus,
    power: P,
) -> Aarch64DesktopSession<P> {
    let blk_slot = bus
        .find_slot(VirtioDeviceKind::Block)
        .expect("no VirtIO-Blk MMIO v2 device found on FDT VirtIO bus");
    let raw_blk = VirtioBlock::initialize(
        VirtioMmioTransport::new(bus.slot(blk_slot)),
        DESKTOP_BLK_MEM.take(),
        CoherentCache::new(),
        LinearOffsetMap::new(KERNEL_VA_OFFSET),
    )
    .expect("VirtIO-Blk initialization for desktop badger-store failed");
    // Reserve the final sector for `VirtioSelfTest` so boot probes never touch `LogStore`.
    let usable_sectors = raw_blk.sector_count().saturating_sub(1).min(512);
    let dev: &'static mut dyn StoreBlockDevice = LIVE_BLK_DEV
        .take()
        .insert(LiveVirtioBlock::new(raw_blk, usable_sectors));
    let vault_slot = LIVE_REALM_VAULT.take();
    let storage_slots = LIVE_STORAGE_SLOTS.take();
    let host_slot = LIVE_HOST_SLOT.take();
    let storage_label = "STORAGE: VIRTIO-BLK PERSISTENT ENCRYPTED STORE";

    if SuperblockPair::new(&mut *dev).load().is_err() {
        return Aarch64DesktopSession::first_boot(
            storage_label,
            Aarch64FirstBootResources::new(
                Aarch64FirstBootTarget::UnformattedDisk {
                    disk: dev,
                    vault_slot,
                },
                storage_slots,
                host_slot,
                power,
            ),
        );
    }

    let store = LiveLogStore::mount(dev).expect("mount desktop badger-store");
    let vault_cell: &'static RefCell<LiveRealmVault> = vault_slot.insert(RefCell::new(
        LiveRealmVault::open(store, ChaCha20Poly1305::new(), AARCH64_REALM_SERVICE_TOKEN),
    ));
    let restored = AccountVault::new(&mut *vault_cell.borrow_mut())
        .restore()
        .ok()
        .flatten();
    if let Some((accounts, authority)) = restored {
        let obj_store: &'static RefCell<dyn ObjectStore> = vault_cell;
        let realm_vault: &'static RefCell<dyn PersistentRealmVault> = vault_cell;
        let mounted = MountedDesktop::mount(obj_store, storage_slots, host_slot)
            .expect("mount live badger-desktop");
        return Aarch64DesktopSession::Live(GatedDesktop::locked(
            mounted,
            power,
            authority,
            accounts,
            realm_vault,
        ));
    }

    Aarch64DesktopSession::first_boot(
        storage_label,
        Aarch64FirstBootResources::new(
            Aarch64FirstBootTarget::FormattedVault(vault_cell),
            storage_slots,
            host_slot,
            power,
        ),
    )
}

#[inline(never)]
fn mount_verify_persisted_host() -> GatedDesktop<'static, FakeMachinePower, DesktopAuthority> {
    let disk: &'static mut dyn StoreBlockDevice = VERIFY_RAM_DISK.take();
    let store = VerifyLogStore::format(disk, 6).expect("format verify badger-store");
    let vault_cell: &'static RefCell<VerifyRealmVault> =
        VERIFY_REALM_VAULT
            .take()
            .insert(RefCell::new(VerifyRealmVault::open(
                store,
                ChaCha20Poly1305::new(),
                0xAA64_0002,
            )));
    let owner_name = AccountName::parse("Verify").expect("valid verify name");
    let (accounts, authority, session) = AccountVault::new(&mut *vault_cell.borrow_mut())
        .provision(0xBADC_0FFE_E000_0001, owner_name, b"verify-pass")
        .expect("provision verify realm");
    let obj_store: &'static RefCell<dyn ObjectStore> = vault_cell;
    let realm_vault: &'static RefCell<dyn PersistentRealmVault> = vault_cell;
    let mounted = MountedDesktop::mount(
        obj_store,
        VERIFY_STORAGE_SLOTS.take(),
        VERIFY_HOST_SLOT.take(),
    )
    .expect("mount verify badger-desktop");
    GatedDesktop::unlocked_seeded(
        mounted,
        FakeMachinePower::new(),
        authority,
        accounts,
        realm_vault,
        session,
    )
}

type RawVirtioGpu = VirtioGpu<'static, Aarch64VirtioBus, CoherentCache, LinearOffsetMap>;
type RawVirtioInput = VirtioInput<'static, Aarch64VirtioBus, CoherentCache, LinearOffsetMap>;

/// Named envelope encapsulating `ClippedDisplay<RawVirtioGpu>` (`R15`).
struct BoundedVirtioGpu {
    inner: ClippedDisplay<RawVirtioGpu>,
}

impl BoundedVirtioGpu {
    const fn new(raw: RawVirtioGpu) -> Self {
        Self {
            inner: ClippedDisplay::new(raw),
        }
    }
}

impl GpuDisplay for BoundedVirtioGpu {
    fn geometry(&self) -> DisplayGeometry {
        self.inner.geometry()
    }

    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        self.inner.flush_rect(dirty)
    }
}

impl ResizableDisplay for BoundedVirtioGpu {
    fn handle_resize(
        &mut self,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault> {
        self.inner.handle_resize(fallback, framebuffer)
    }
}

trait DesktopGpu: GpuDisplay + ResizableDisplay {}
impl<D: GpuDisplay + ResizableDisplay + ?Sized> DesktopGpu for D {}

trait DesktopInput: InputSource + ResizableInput + LocalizedInput + LayoutInput {}
impl<S: InputSource + ResizableInput + LocalizedInput + LayoutInput + ?Sized> DesktopInput for S {}

/// Named envelope encapsulating `ObservedDisplay` over `&'static mut dyn DesktopGpu` (`R15`).
struct LiveGpu {
    inner: ObservedDisplay<&'static mut dyn DesktopGpu, RingGpuLog<8>>,
}

impl LiveGpu {
    const fn new(gpu: &'static mut dyn DesktopGpu) -> Self {
        Self {
            inner: ObservedDisplay::new(gpu, RingGpuLog::new()),
        }
    }

    const fn flush_count(&self) -> u64 {
        self.inner.flush_count()
    }

    const fn sink(&self) -> &RingGpuLog<8> {
        self.inner.sink()
    }
}

impl GpuDisplay for LiveGpu {
    fn geometry(&self) -> DisplayGeometry {
        self.inner.geometry()
    }

    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        self.inner.flush_rect(dirty)
    }
}

impl ResizableDisplay for LiveGpu {
    fn handle_resize(
        &mut self,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault> {
        self.inner.handle_resize(fallback, framebuffer)
    }
}

type LiveInput = ObservedInputSource<&'static mut dyn DesktopInput, RingInputLog<8>>;

/// Named envelope composing `EvdevInputSource<NoToggleRepeatRawSource<R>, LocalizedKeymap>` (`R15`).
struct DecodedInput<R> {
    inner: EvdevInputSource<NoToggleRepeatRawSource<R>, LocalizedKeymap>,
}

impl<R> DecodedInput<R> {
    const fn with_keymap(raw: R, keymap: LocalizedKeymap, bounds: PointerBounds) -> Self {
        Self {
            inner: EvdevInputSource::with_keymap(NoToggleRepeatRawSource::new(raw), keymap, bounds),
        }
    }

    const fn us_qwerty(raw: R, bounds: PointerBounds) -> Self {
        Self::with_keymap(raw, LocalizedKeymap::us_qwerty(), bounds)
    }
}

impl<R: RawEventSource> InputSource for DecodedInput<R> {
    fn poll_event(&mut self) -> Result<Option<InputEvent>, InputFault> {
        self.inner.poll_event()
    }
}

impl<R> ResizableInput for DecodedInput<R> {
    fn resize(&mut self, bounds: PointerBounds) {
        self.inner.resize(bounds);
    }
}

impl<R> LocalizedInput for DecodedInput<R> {
    fn set_language(&mut self, language: LanguageTag) {
        self.inner.set_language(language);
    }
}

impl<R> LayoutInput for DecodedInput<R> {
    fn set_layout(&mut self, layout: VirtioKeyboardLayout) {
        self.inner.set_layout(layout);
    }
}

/// Named envelope encapsulating `DecodedInput<RawVirtioInput>` (`R15`).
struct DecodedVirtioInput {
    inner: DecodedInput<RawVirtioInput>,
}

impl DecodedVirtioInput {
    const fn us_qwerty(raw: RawVirtioInput, bounds: PointerBounds) -> Self {
        Self {
            inner: DecodedInput::us_qwerty(raw, bounds),
        }
    }
}

impl InputSource for DecodedVirtioInput {
    fn poll_event(&mut self) -> Result<Option<InputEvent>, InputFault> {
        self.inner.poll_event()
    }
}

impl ResizableInput for DecodedVirtioInput {
    fn resize(&mut self, bounds: PointerBounds) {
        self.inner.resize(bounds);
    }
}

impl LocalizedInput for DecodedVirtioInput {
    fn set_language(&mut self, language: LanguageTag) {
        self.inner.set_language(language);
    }
}

impl LayoutInput for DecodedVirtioInput {
    fn set_layout(&mut self, layout: VirtioKeyboardLayout) {
        self.inner.set_layout(layout);
    }
}

const fn to_virtio_layout(layout: DesktopKeyboardLayout) -> VirtioKeyboardLayout {
    match layout {
        DesktopKeyboardLayout::UsQwerty => VirtioKeyboardLayout::UsQwerty,
        DesktopKeyboardLayout::DeQwertz => VirtioKeyboardLayout::DeQwertz,
    }
}

const fn to_screen_size(geometry: DisplayGeometry) -> ScreenSize {
    ScreenSize::new(geometry.width(), geometry.height())
}

/// Minimal 1-method contract rendering a desktop or Realm Gate state into the scanout framebuffer.
trait RenderableFrame {
    fn render_into(&self, fb: &mut DesktopFramebuffer, geometry: DisplayGeometry) -> Option<Rect>;
}

impl<P: MachinePower> RenderableFrame for GatedDesktop<'_, P, DesktopAuthority> {
    #[inline(never)]
    fn render_into(&self, fb: &mut DesktopFramebuffer, geometry: DisplayGeometry) -> Option<Rect> {
        let mut surface = SliceFramebuffer::new(
            fb.active_pixels_mut(geometry),
            geometry.width(),
            geometry.height(),
        )
        .expect("desktop framebuffer dimensions valid");
        let telemetry = StatusTelemetry::without_date("10:00", true, 100);
        self.render_into(&mut surface, telemetry)
    }
}

impl<P: MachinePower> RenderableFrame for Aarch64DesktopSession<P> {
    #[inline(never)]
    fn render_into(&self, fb: &mut DesktopFramebuffer, geometry: DisplayGeometry) -> Option<Rect> {
        match self {
            Self::FirstBoot { gate, .. } => {
                let mut surface = SliceFramebuffer::new(
                    fb.active_pixels_mut(geometry),
                    geometry.width(),
                    geometry.height(),
                )
                .expect("desktop framebuffer dimensions valid");
                gate.render_into(&mut surface)
            }
            Self::Live(gated) => RenderableFrame::render_into(gated, fb, geometry),
        }
    }
}

trait DesktopDisplay {
    fn present(&mut self, frame: &dyn RenderableFrame) -> Result<Option<Rect>, GpuFault>;
}

trait PixelSnapshot {
    fn pixels(&self) -> &[u32];
}

type LiveScanout = RowDiffScanout<DirectScanout<LiveGpu>, { MAX_DESKTOP_HEIGHT as usize }>;

struct LiveDesktopDisplay {
    fb: &'static mut DesktopFramebuffer,
    scanout: LiveScanout,
    resize_gate: Option<GicSpiGate>,
}

impl LiveDesktopDisplay {
    const fn new(
        fb: &'static mut DesktopFramebuffer,
        scanout: LiveScanout,
        resize_gate: Option<GicSpiGate>,
    ) -> Self {
        Self {
            fb,
            scanout,
            resize_gate,
        }
    }

    const fn from_gpu(
        fb: &'static mut DesktopFramebuffer,
        gpu: LiveGpu,
        resize_gate: Option<GicSpiGate>,
    ) -> Self {
        Self::new(
            fb,
            RowDiffScanout::new(DirectScanout::new(gpu)),
            resize_gate,
        )
    }

    const fn gpu(&self) -> &LiveGpu {
        self.scanout.inner().inner()
    }

    fn service_resize_irq(&mut self) -> Result<Option<DisplayGeometry>, GpuFault> {
        if !DISPLAY_RESIZE_IRQ.take_pending() {
            return Ok(None);
        }
        let fallback = DisplayGeometry::new(FALLBACK_DESKTOP_WIDTH, FALLBACK_DESKTOP_HEIGHT);
        let outcome = self
            .scanout
            .inner_mut()
            .inner_mut()
            .handle_resize(fallback, &self.fb.pixels);
        if matches!(outcome, Ok(Some(_))) {
            self.scanout.invalidate();
        }
        if let Some(gate) = self.resize_gate {
            gate.unmask();
        }
        outcome
    }
}

impl PixelSnapshot for LiveDesktopDisplay {
    fn pixels(&self) -> &[u32] {
        self.fb.active_pixels(self.gpu().geometry())
    }
}

impl DesktopDisplay for LiveDesktopDisplay {
    fn present(&mut self, frame: &dyn RenderableFrame) -> Result<Option<Rect>, GpuFault> {
        let geometry = self.gpu().geometry();
        let Some(dirty) = frame.render_into(self.fb, geometry) else {
            return Ok(None);
        };
        let pixels = self.fb.active_pixels(geometry);
        self.scanout.present_pixels(pixels, geometry, dirty)
    }
}

/// Boot-verification [`DesktopDisplay`] decorator computing a deterministic FNV-1a checksum after
/// each presentation so live interactive frames pay zero hashing overhead.
struct ChecksummedDesktopDisplay<P> {
    origin: P,
    last_checksum: Option<u64>,
}

impl<P> ChecksummedDesktopDisplay<P> {
    const fn new(origin: P) -> Self {
        Self {
            origin,
            last_checksum: None,
        }
    }

    const fn last_checksum(&self) -> Option<u64> {
        self.last_checksum
    }

    const fn inner(&self) -> &P {
        &self.origin
    }

    fn into_inner(self) -> P {
        self.origin
    }
}

impl<P: DesktopDisplay + PixelSnapshot> DesktopDisplay for ChecksummedDesktopDisplay<P> {
    fn present(&mut self, frame: &dyn RenderableFrame) -> Result<Option<Rect>, GpuFault> {
        let dirty = self.origin.present(frame)?;
        self.last_checksum = Some(PixelChecksum::new(self.origin.pixels()).value());
        Ok(dirty)
    }
}

/// Active graphical runtime held by [`DesktopLive`] when VirtIO-GPU & VirtIO-Input are present.
struct ActiveDesktop<P> {
    presenter: LiveDesktopDisplay,
    input: LiveInput,
    session: Aarch64DesktopSession<P>,
    active_keyboard: DesktopKeyboardLayout,
    elapsed_ms: u64,
}

impl<P: MachinePower> ActiveDesktop<P> {
    fn poll_and_present(&mut self) {
        self.elapsed_ms = self.elapsed_ms.saturating_add(10);
        let mut changed = false;
        if let Ok(Some(new_geom)) = self.presenter.service_resize_irq() {
            self.input
                .resize(PointerBounds::new(new_geom.width(), new_geom.height()));
            changed = true;
        }
        let screen = to_screen_size(self.presenter.gpu().geometry());
        while let Ok(Some(event)) = self.input.poll_event() {
            if self.session.apply(event, screen) {
                changed = true;
                let next_kb = self.session.active_keyboard();
                if next_kb != self.active_keyboard {
                    self.active_keyboard = next_kb;
                    self.input.set_layout(to_virtio_layout(next_kb));
                }
            }
        }
        if self.session.observe_tick(self.elapsed_ms) {
            changed = true;
        }
        if changed {
            let _ = self.presenter.present(&self.session);
        }
    }
}

/// Unactivated QEMU VirtIO-GPU & VirtIO-Input desktop ready to bind under the active `TTBR1_EL1`.
struct QemuDesktop<P> {
    virtio: VirtioBusDevice,
    gicd: MmioRegion,
    power: P,
}

impl<P: MachinePower> QemuDesktop<P> {
    const fn new(virtio: VirtioBusDevice, gicd: MmioRegion, power: P) -> Self {
        Self {
            virtio,
            gicd,
            power,
        }
    }

    #[inline(never)]
    fn activate(self, console: &mut dyn Console) -> ActiveDesktop<P> {
        let bus = FdtVirtioBus::new(self.virtio);
        let translator = LinearOffsetMap::new(KERNEL_VA_OFFSET);
        let fallback = DisplayGeometry::new(FALLBACK_DESKTOP_WIDTH, FALLBACK_DESKTOP_HEIGHT);
        let fb = DESKTOP_FB.take();

        let gpu_slot = bus
            .find_slot(VirtioDeviceKind::Gpu)
            .expect("no VirtIO-GPU MMIO v2 device found on FDT VirtIO bus");
        let raw_gpu = VirtioGpu::initialize_native(
            VirtioMmioTransport::new(bus.slot(gpu_slot)),
            VIRTIO_GPU_MEM.take(),
            CoherentCache::new(),
            translator,
            fallback,
            &fb.pixels,
        )
        .expect("VirtIO-GPU initialization failed");
        let geometry = raw_gpu.geometry();
        let screen = to_screen_size(geometry);
        let clipped_gpu: &'static mut dyn DesktopGpu = LIVE_CLIPPED_GPU
            .take()
            .insert(BoundedVirtioGpu::new(raw_gpu));
        let gpu = LiveGpu::new(clipped_gpu);
        let resize_gate = self.virtio.slot_irq(gpu_slot).map(|irq| {
            DISPLAY_RESIZE_IRQ.register(irq);
            let gate = GicSpiGate::new(self.gicd, irq);
            gate.unmask();
            gate
        });

        let input_slot = bus
            .find_slot(VirtioDeviceKind::Input)
            .expect("no VirtIO-Input MMIO v2 device found on FDT VirtIO bus");
        let raw_input = VirtioInput::initialize(
            VirtioMmioTransport::new(bus.slot(input_slot)),
            VIRTIO_INPUT_MEM.take(),
            CoherentCache::new(),
            translator,
        )
        .expect("VirtIO-Input initialization failed");
        let decoded_input: &'static mut dyn DesktopInput =
            LIVE_DECODED_INPUT
                .take()
                .insert(DecodedVirtioInput::us_qwerty(
                    raw_input,
                    PointerBounds::new(geometry.width(), geometry.height()),
                ));
        let mut input = ObservedInputSource::new(decoded_input, RingInputLog::<8>::new());
        assert_eq!(input.poll_event(), Ok(None));

        let mut verified =
            ChecksummedDesktopDisplay::new(LiveDesktopDisplay::from_gpu(fb, gpu, resize_gate));

        // 1. Run boot-time dirty-rect & Alt+Space verification on an isolated RAM-backed session
        //    so the live user session boots completely unpolluted (Plan 02, R16).
        {
            let mut verify_session = mount_verify_persisted_host();
            let dirty_1 = verified
                .present(&verify_session)
                .expect("VirtIO-GPU initial dirty-rect scanout failed");
            assert!(dirty_1.is_some());
            let hash_1 = verified.last_checksum().expect("initial checksum");
            assert!(verify_session.apply(InputEvent::alt(' '), screen));
            assert!(verify_session.apply(InputEvent::typed('h'), screen));
            let dirty_2 = verified
                .present(&verify_session)
                .expect("VirtIO-GPU second dirty-rect scanout failed");
            assert!(dirty_2.is_some());
            let hash_2 = verified.last_checksum().expect("updated checksum");
            assert_ne!(hash_1, hash_2, "Alt+Space intent input must update pixels");
        }

        // 2. Mount clean live VirtIO-Blk encrypted badger-store + badger-desktop session.
        let session = mount_live_persisted_host(&bus, self.power);
        let _ = verified
            .present(&session)
            .expect("VirtIO-GPU live desktop scanout failed");

        Scribe::new(TaggedConsole::new(console, "[GFX  ] ")).inscribe_line(format_args!(
            "Self-test ok: VirtIO-GPU ({}x{}, dirty-rect scanout, {} flushes) & VirtIO-Input (Alt shortcuts) verified",
            geometry.width(),
            geometry.height(),
            verified.inner().gpu().flush_count(),
        ));
        assert!(verified.inner().gpu().sink().total() >= 2);

        let active_keyboard = session.active_keyboard();
        ActiveDesktop {
            presenter: verified.into_inner(),
            input,
            session,
            active_keyboard,
            elapsed_ms: 0,
        }
    }
}

/// Post-MMU [`Kernel`] decorator bringing up live QEMU `virtio-gpu-device` (dirty-rect scanout)
/// and `virtio-keyboard-device` over the unified hardware-blind [`badger_desktop`] service.
pub struct VerifiedDesktop<K, P> {
    virtio: VirtioBusDevice,
    gicd: MmioRegion,
    power: P,
    origin: K,
}

impl<K, P> VerifiedDesktop<K, P> {
    /// Code-free primary constructor wrapping `origin` with the FDT-discovered `virtio` bus,
    /// GICv2 distributor aperture `gicd`, and hardware-blind [`MachinePower`] controller.
    #[must_use]
    pub const fn new(virtio: VirtioBusDevice, gicd: MmioRegion, power: P, origin: K) -> Self {
        Self {
            virtio,
            gicd,
            power,
            origin,
        }
    }
}

impl<K: Kernel, P: MachinePower> Kernel for VerifiedDesktop<K, P> {
    type Live = DesktopLive<K::Live, P>;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        let Self {
            virtio,
            gicd,
            power,
            origin,
        } = self;
        let live = origin.boot(console);
        let desktop = QemuDesktop::new(virtio, gicd, power).activate(console);
        DesktopLive::new(desktop, live)
    }
}

/// [`LiveKernel`] decorator polling live QEMU `virtio-keyboard-device` input events and
/// presenting dirty-rect updates onto `virtio-gpu-device` alongside `origin`.
pub struct DesktopLive<L, P> {
    desktop: ActiveDesktop<P>,
    origin: L,
}

impl<L, P> DesktopLive<L, P> {
    const fn new(desktop: ActiveDesktop<P>, origin: L) -> Self {
        Self { desktop, origin }
    }
}

impl<L: LiveKernel, P: MachinePower> LiveKernel for DesktopLive<L, P> {
    fn step(&mut self) {
        self.desktop.poll_and_present();
        self.origin.step();
    }
}
