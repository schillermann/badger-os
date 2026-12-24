//! Bare-metal AArch64 QEMU graphical bring-up wiring the unmodified `badger-compositor`,
//! `badger-workspace`, and `badger-intent` crates onto live QEMU `virtio-gpu-device` (dirty-rect
//! scanout) and `virtio-keyboard-device` (layout-aware modeless `Alt+...` semantic input) via
//! composable Elegant Objects decorators.

use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use badger_abi::{
    CapSlot, ChannelHandle, DefaultLocalized, LanguageEntry, LanguageTag, TaskStatus,
};
use badger_calc::{BudgetedCalcAnswer, BudgetedEvaluator, CalcSession, ParsedEvaluator};
use badger_compositor::{
    AbsentControls, AppCommandSpec, AppHost, AppInput, AutoSaveHost, CardBody,
    CardHeaderPointerControls, CardTags, Chrome, ClampedListNav, CyclicListNav, DesktopCommand,
    DesktopCompositor, DesktopControls, DesktopKeyControls, DesktopLayoutMetrics, DesktopScene,
    DesktopStrings, ErrorModalControls, ErrorModalState, ErrorNoticeKind, Font, GateChrome,
    GateControls, GateFocus, GateGeometry, GateKeyControls, GatePointerControls,
    GatePowerMenuControls, GatePowerMenuState, GatePowerOption, HeaderItem, HeaderLayout,
    HitRegion, InputEvent, IntentOverlay, KeyCode, KeyHint, NavDirection, NavFocus, PixelChecksum,
    PointerControls, PowerAction, PowerModalControls, PowerModalPointerControls, PowerModalState,
    RailPeek, RailView, RealmGateCommand, RealmGateCompositor, RealmGateScene, RealmGateStatus,
    Rect, ResponsiveSplitLayout, SearchVisibility, SettingsControls, SharedClock,
    ShortcutPopupControls, ShortcutPopupState, ShortcutSheet, SliceFramebuffer, SplitFocusControls,
    StatusPillAction, StatusTelemetry, UiFault, UiFrame, UiGeometry, UiLayout, UiNode, UiTree,
    UiTreeSource, VerifiedAppHost, VerticalDirection, VerticalStep, VisualPreferences,
    DEFAULT_RAIL_PEEK_MS,
};
use badger_core::{
    Console, FakeMachinePower, IrqLine, Kernel, KernelEvent, KernelIntent, LiveKernel,
    MachinePower, MonotonicClock, Platform, PowerTransition, Reaction, Scribe, TaggedConsole,
    TimeSource,
};
use badger_dma::CoherentCache;
use badger_intent::{
    text_matches_needle, AppCommandLookup, CommandText, ContentBodySearch, ContentSearchLookup,
    ContentTarget, DesktopCommands, FixedStr, InlineAnswerLookup, IntentCommandLookup, IntentKind,
    IntentLookup, IntentPrompt, Intents, LanguagePack, OpenTaskLookup, OpenTaskRef,
    PromptCommandKind, ProposalList, QuickAction, RenameContentLookup,
    ResolvedAction, StandardVerb, StickyIntentLookup, SystemLanguagePack, TagContentLookup,
    TagEdit, MAX_PROPOSAL_TITLE_BYTES,
};
use badger_privacy::{
    AuditedConsole, AuthFault, LockoutConsole, OperatorConsole, RingAuditLog, SecureAttentionKey,
    SessionAuthority, UserId, UserSession,
};
use badger_storage::{
    CatalogFault, ContentCatalog, ContentHash, ContentIndex, ContentKind, ContentTag,
    ContentTagStore, ContentTitle, ContentTitleStore, ObjectStore, QuotaLimit, RealmId,
    RetainedVersionStore, RootId, SharedObjectStore, StorageFault, StoreContentIndex,
    StoreVersionedObjects, TitleBinding, VersionHistory, VersionKind, VersionedObjects,
};
use badger_store::{
    BlockDevice as StoreBlockDevice, BlockId, DeviceFault, FakeRamDisk, LogStore, StoreFault,
    SuperblockPair, BLOCK_SIZE as STORE_BLOCK_SIZE,
};
use badger_text::{
    ClampedLens, Clipboard, DiagnosticList, DocumentFaultKind, DocumentKind, DocumentStoreFault,
    DualModeKeymap, EditorAction, EditorCommands, EditorSession, GuardedNoteArchive, Keymap,
    ModeHudUi, NoteArchive, NoteSnapshot, NullDiagnostics, PersistedNotesHost, ProseLens,
    RingDocumentLog, SaveChromeHost, SaveStatus, TextBuffer, TextDocumentHost, TextKey,
    TextViewportUi, VersionedNoteArchive, ViewState, DEFAULT_NOTE_AUTOSAVE_RETENTION,
    DEFAULT_VIEWPORT_LINES,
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
    evdev, EvdevInputSource, FakeRawEventSource, InputFault, InputSource, KeyboardLayout,
    LayoutInput, LocalizedInput, LocalizedKeymap, NoToggleRepeatRawSource, ObservedInputSource,
    PointerBounds, RawEventSource, RawInputEvent, ResizableInput, RingInputLog, VirtioInput,
    VirtioInputMemory,
};
use badger_workspace::{
    RailMode, SplitSlot, TaskId, TaskKind, Workspace, WorkspaceLayout, MAX_WORKSPACE_TASKS,
};

use crate::fdt::VirtioBusDevice;
use crate::gic::GicSpiGate;
use crate::library::{
    ContentLibraryUi, ContentOpenRequest, LibraryAction, LibraryBrowser, LibraryNotice,
    LibraryUiStrings,
};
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
/// host display scanout (no legacy `640×480` VGA default).
const FALLBACK_DESKTOP_WIDTH: u32 = 1280;
const FALLBACK_DESKTOP_HEIGHT: u32 = 720;

/// Page-aligned ARGB8888 scanout framebuffer pool pinned in `.bss` for VirtIO-GPU DMA, dynamically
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

/// Combined archive capability for the bare-metal desktop (versioned notes + OS-wide tag/title stores).
trait DesktopArchive: NoteArchive + ContentTagStore + ContentTitleStore {}

impl<T: NoteArchive + ContentTagStore + ContentTitleStore + ?Sized> DesktopArchive for T {}

/// Deterministic `badger-store` catalog root ID for user notes persisted across reboots.
const NOTE_CATALOG_ROOT: RootId = RootId::new(0x0002_0001);
/// Deterministic `badger-store` OS-wide version registry root ID persisted across reboots.
const NOTE_VERSION_ROOT: RootId = RootId::new(0x0002_0002);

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

type LiveLogStore = LogStore<&'static mut dyn StoreBlockDevice, 512, 64, 4, 8>;
type VerifyRamDisk = FakeRamDisk<64>;
type VerifyLogStore = LogStore<&'static mut dyn StoreBlockDevice, 64, 32, 4, 8>;
type SharedStore = SharedObjectStore<'static, dyn ObjectStore>;
type DesktopVersionStore = RetainedVersionStore<StoreVersionedObjects<SharedStore>>;
type DesktopContentIndex = StoreContentIndex<SharedStore>;
type DesktopVersionedArchive =
    VersionedNoteArchive<&'static mut dyn VersionedObjects, &'static mut dyn ContentIndex>;
type DesktopNoteArchive = GuardedNoteArchive<&'static mut dyn DesktopArchive, RingDocumentLog<16>>;

/// Zero-heap [`ContentBodySearch`] scanning persisted UTF-8 note objects in `badger-store`
/// strictly on explicit `search <text>` / `suche <text>` queries (100% offline).
#[derive(Clone, Copy)]
struct StoreBodySearch {
    store: SharedStore,
}

impl StoreBodySearch {
    const fn new(store: &'static RefCell<dyn ObjectStore>) -> Self {
        Self {
            store: SharedObjectStore::new(store),
        }
    }
}

impl ContentBodySearch for StoreBodySearch {
    fn body_matches(&self, hash: ContentHash, needle: &str) -> bool {
        let mut store = self.store;
        let mut buf = [0u8; 1024];
        let Ok(len) = store.read_object(hash, &mut buf) else {
            return false;
        };
        core::str::from_utf8(&buf[..len]).is_ok_and(|text| text_matches_needle(text, needle))
    }
}

/// Mounted bare-metal desktop host paired with its injected monotonic clock, shared settings, and
/// offline full-text body search handle.
struct MountedDesktop {
    host: &'static mut AutoSavedHost,
    clock: &'static SharedClock,
    settings: &'static SharedSettings,
    body_search: StoreBodySearch,
}

impl MountedDesktop {
    const fn new(
        host: &'static mut AutoSavedHost,
        clock: &'static SharedClock,
        settings: &'static SharedSettings,
        body_search: StoreBodySearch,
    ) -> Self {
        Self {
            host,
            clock,
            settings,
            body_search,
        }
    }
}

/// Mounted verification desktop exposing the underlying `RefCell<VerifyLogStore>` for direct
/// cold-reboot simulation without digging through decorator chains.
struct MountedVerifyDesktop {
    desktop: MountedDesktop,
    store: &'static RefCell<VerifyLogStore>,
}

impl MountedVerifyDesktop {
    const fn new(desktop: MountedDesktop, store: &'static RefCell<VerifyLogStore>) -> Self {
        Self { desktop, store }
    }
}

/// Fixed `.bss` storage bank backing one mounted desktop runtime (live or verification) without
/// duplicating host monomorphizations across storage backends (`R15`).
struct DesktopRuntimeSlots {
    version_store: OnceDmaSlot<Option<DesktopVersionStore>>,
    content_index: OnceDmaSlot<Option<DesktopContentIndex>>,
    versioned_archive: OnceDmaSlot<Option<DesktopVersionedArchive>>,
    note_archive: OnceDmaSlot<Option<DesktopNoteArchive>>,
    settings: OnceDmaSlot<SharedSettings>,
    clock: OnceDmaSlot<SharedClock>,
    app_slots: OnceDmaSlot<[Option<AppSlot>; MAX_WORKSPACE_TASKS]>,
    persisted_host: OnceDmaSlot<Option<AutoSavedHost>>,
}

impl DesktopRuntimeSlots {
    const fn new() -> Self {
        Self {
            version_store: OnceDmaSlot::new(None),
            content_index: OnceDmaSlot::new(None),
            versioned_archive: OnceDmaSlot::new(None),
            note_archive: OnceDmaSlot::new(None),
            settings: OnceDmaSlot::new(SharedSettings::standard()),
            clock: OnceDmaSlot::new(SharedClock::new(0)),
            app_slots: OnceDmaSlot::new([None; MAX_WORKSPACE_TASKS]),
            persisted_host: OnceDmaSlot::new(None),
        }
    }

    #[inline(never)]
    fn mount_host(&'static self, store: &'static RefCell<dyn ObjectStore>) -> MountedDesktop {
        let raw_versions =
            StoreVersionedObjects::open(SharedObjectStore::new(store), NOTE_VERSION_ROOT)
                .expect("open desktop StoreVersionedObjects");
        let versions: &'static mut dyn VersionedObjects = self.version_store.take().insert(
            RetainedVersionStore::new(raw_versions, DEFAULT_NOTE_AUTOSAVE_RETENTION),
        );
        let index: &'static mut dyn ContentIndex = self.content_index.take().insert(
            StoreContentIndex::new(SharedObjectStore::new(store), NOTE_CATALOG_ROOT),
        );
        let versioned: &'static mut dyn DesktopArchive = self.versioned_archive.take().insert(
            VersionedNoteArchive::open(versions, index).expect("open desktop VersionedNoteArchive"),
        );
        let archive: &'static mut dyn DesktopArchive = self.note_archive.take().insert(
            GuardedNoteArchive::new(versioned, 1024, RingDocumentLog::empty()),
        );
        let settings: &'static SharedSettings = self.settings.take();
        let clock: &'static SharedClock = self.clock.take();
        let local = LocalAppHost::standard(settings, self.app_slots.take());
        let persisted = PersistedNotesHost::with_clock(local, archive, clock);
        let host = self
            .persisted_host
            .take()
            .insert(AutoSaveHost::new(ChromedNoteHost::new(persisted), clock));
        MountedDesktop::new(host, clock, settings, StoreBodySearch::new(store))
    }
}

static DESKTOP_FB: OnceDmaSlot<DesktopFramebuffer> = OnceDmaSlot::new(DesktopFramebuffer::new());
static VIRTIO_GPU_MEM: OnceDmaSlot<VirtioGpuMemory> = OnceDmaSlot::new(VirtioGpuMemory::new());
static VIRTIO_INPUT_MEM: OnceDmaSlot<VirtioInputMemory> =
    OnceDmaSlot::new(VirtioInputMemory::new());
static LIVE_CLIPPED_GPU: OnceDmaSlot<Option<BoundedVirtioGpu>> = OnceDmaSlot::new(None);
static LIVE_DECODED_INPUT: OnceDmaSlot<Option<DecodedVirtioInput>> = OnceDmaSlot::new(None);
static DESKTOP_BLK_MEM: OnceDmaSlot<VirtioBlkMemory> = OnceDmaSlot::new(VirtioBlkMemory::new());
static LIVE_BLK_DEV: OnceDmaSlot<Option<LiveVirtioBlock>> = OnceDmaSlot::new(None);
static LIVE_LOG_STORE: OnceDmaSlot<Option<RefCell<LiveLogStore>>> = OnceDmaSlot::new(None);
static LIVE_SLOTS: DesktopRuntimeSlots = DesktopRuntimeSlots::new();

static VERIFY_RAM_DISK: OnceDmaSlot<VerifyRamDisk> = OnceDmaSlot::new(FakeRamDisk::new());
static VERIFY_LOG_STORE: OnceDmaSlot<Option<RefCell<VerifyLogStore>>> = OnceDmaSlot::new(None);
static VERIFY_SLOTS: DesktopRuntimeSlots = DesktopRuntimeSlots::new();

#[inline(never)]
fn mount_live_log_store(bus: &FdtVirtioBus) -> &'static RefCell<LiveLogStore> {
    let blk_slot = bus
        .find_slot(VirtioDeviceKind::Block)
        .expect("no VirtIO-Blk MMIO v2 device found for durable desktop storage");
    let raw_blk = VirtioBlock::initialize(
        VirtioMmioTransport::new(bus.slot(blk_slot)),
        DESKTOP_BLK_MEM.take(),
        CoherentCache::new(),
        LinearOffsetMap::new(KERNEL_VA_OFFSET),
    )
    .expect("desktop VirtIO-Blk initialization failed");
    // Reserve the final sector for `VirtioSelfTest` so boot probes never touch `LogStore`.
    let usable_sectors = raw_blk.sector_count().saturating_sub(1).min(512);
    let blk_dev: &'static mut dyn StoreBlockDevice = LIVE_BLK_DEV
        .take()
        .insert(LiveVirtioBlock::new(raw_blk, usable_sectors));
    let has_store = SuperblockPair::new(&mut *blk_dev).load().is_ok();
    let store = if has_store {
        LiveLogStore::mount(blk_dev).expect("mount desktop badger-store")
    } else {
        LiveLogStore::format(blk_dev, 8).expect("format desktop badger-store")
    };
    LIVE_LOG_STORE.take().insert(RefCell::new(store))
}

#[inline(never)]
fn mount_live_persisted_host(bus: &FdtVirtioBus) -> MountedDesktop {
    let store: &'static RefCell<dyn ObjectStore> = mount_live_log_store(bus);
    LIVE_SLOTS.mount_host(store)
}

#[inline(never)]
fn mount_verify_log_store(
    disk: &'static mut dyn StoreBlockDevice,
) -> &'static RefCell<VerifyLogStore> {
    let store = VerifyLogStore::format(disk, 6).expect("format verify badger-store");
    VERIFY_LOG_STORE.take().insert(RefCell::new(store))
}

#[inline(never)]
fn mount_verify_persisted_host(disk: &'static mut VerifyRamDisk) -> MountedVerifyDesktop {
    let store = mount_verify_log_store(disk);
    let dyn_store: &'static RefCell<dyn ObjectStore> = store;
    MountedVerifyDesktop::new(VERIFY_SLOTS.mount_host(dyn_store), store)
}

type RawVirtioGpu = VirtioGpu<'static, Aarch64VirtioBus, CoherentCache, LinearOffsetMap>;
type RawVirtioInput = VirtioInput<'static, Aarch64VirtioBus, CoherentCache, LinearOffsetMap>;

/// Named envelope encapsulating the clipped VirtIO-GPU display (`R15`).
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

/// Combined dyn-compatible display contract decoupling `LiveGpu` from concrete `VirtioGpu` (`R15`).
trait DesktopGpu: GpuDisplay + ResizableDisplay {}
impl<D: GpuDisplay + ResizableDisplay + ?Sized> DesktopGpu for D {}

/// Combined dyn-compatible input contract decoupling `LiveInput` from concrete `VirtioInput` (`R15`).
trait DesktopInput: InputSource + ResizableInput + LocalizedInput + LayoutInput {}
impl<S: InputSource + ResizableInput + LocalizedInput + LayoutInput + ?Sized> DesktopInput for S {}

/// Named envelope encapsulating the counted + audited VirtIO-GPU display over `&'static mut dyn
/// DesktopGpu` (`R15`, zero transitive generic tower).
struct LiveGpu {
    inner: ObservedDisplay<&'static mut dyn DesktopGpu, RingGpuLog<8>>,
}

impl LiveGpu {
    const fn from_inner(
        inner: ObservedDisplay<&'static mut dyn DesktopGpu, RingGpuLog<8>>,
    ) -> Self {
        Self { inner }
    }

    const fn new(gpu: &'static mut dyn DesktopGpu) -> Self {
        Self::from_inner(ObservedDisplay::new(gpu, RingGpuLog::new()))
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

/// Named envelope encapsulating toggle-repeat filtering + localized evdev decoding (`R15`).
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
    fn set_layout(&mut self, layout: KeyboardLayout) {
        self.inner.set_layout(layout);
    }
}

/// Named envelope encapsulating decoded VirtIO-Input events (`R15`).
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
    fn set_layout(&mut self, layout: KeyboardLayout) {
        self.inner.set_layout(layout);
    }
}

type LiveInput = ObservedInputSource<&'static mut dyn DesktopInput, RingInputLog<8>>;

/// Encapsulated in-place Intent Search bar state (visibility, query buffer, selected proposal).
struct IntentBar {
    selected: usize,
    query: [u8; 64],
    len: usize,
}

impl IntentBar {
    const fn empty() -> Self {
        Self {
            selected: 0,
            query: [0; 64],
            len: 0,
        }
    }

    const fn selected(&self) -> usize {
        self.selected
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.query[..self.len]).unwrap_or("")
    }

    fn clear(&mut self) {
        self.len = 0;
        self.selected = 0;
    }

    fn set_str(&mut self, text: &str) {
        self.clear();
        for ch in text.chars() {
            if !self.push_char(ch) {
                break;
            }
        }
    }

    fn step_selection(&mut self, direction: VerticalDirection, count: usize) -> bool {
        let nav = CyclicListNav::new(ClampedListNav::new());
        let Some(next) = nav.step(self.selected, direction, count) else {
            return false;
        };
        if next == self.selected {
            return false;
        }
        self.selected = next;
        true
    }

    fn push_char(&mut self, ch: char) -> bool {
        if ch.is_control() {
            return false;
        }
        let mut encoded = [0u8; 4];
        let bytes = ch.encode_utf8(&mut encoded).as_bytes();
        if self.len + bytes.len() > self.query.len() {
            return false;
        }
        self.query[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        self.selected = 0;
        true
    }

    fn pop(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        let mut next = self.len - 1;
        while next > 0 && (self.query[next] & 0xC0) == 0x80 {
            next -= 1;
        }
        self.len = next;
        true
    }
}

/// Immutable mapping from a semantic [`IntentKind`] to its workspace [`TaskKind`].
#[derive(Clone, Copy)]
struct IntentTaskKind {
    intent: IntentKind,
}

impl IntentTaskKind {
    const fn new(intent: IntentKind) -> Self {
        Self { intent }
    }

    const fn as_task_kind(self) -> TaskKind {
        match self.intent {
            IntentKind::SpreadsheetCreate => TaskKind::Spreadsheet,
            IntentKind::NoteCreate => TaskKind::Note,
            IntentKind::CalculatorOpen => TaskKind::Calculator,
            IntentKind::SystemSettings => TaskKind::Settings,
            IntentKind::ContentLibrary => TaskKind::Library,
            IntentKind::WebSearch => TaskKind::WebResults,
        }
    }
}

/// Derived search-bar visibility: an empty workspace is always ready for intent typing,
/// eliminating dead empty-screen states without a duplicate `auto_opened: bool` flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EffectiveSearchVisibility {
    explicit: SearchVisibility,
    workspace_empty: bool,
}

impl EffectiveSearchVisibility {
    const fn new(explicit: SearchVisibility, workspace_empty: bool) -> Self {
        Self {
            explicit,
            workspace_empty,
        }
    }

    const fn resolved(self) -> SearchVisibility {
        if self.workspace_empty || matches!(self.explicit, SearchVisibility::Open) {
            SearchVisibility::Open
        } else {
            SearchVisibility::Closed
        }
    }

    const fn is_open(self) -> bool {
        matches!(self.resolved(), SearchVisibility::Open)
    }
}

/// Algebraic origin describing how Intent Search was opened (eliminating loose `Option` context
/// flags and keeping prefill text + tag-replacement semantics self-contained).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SearchOrigin {
    /// Opened directly via `Alt+Space` or clicking the search bar.
    #[default]
    Fresh,
    /// Opened by activating `+ Tag` / `+` in a saved card header (prefills `"tag "`).
    AddingTag,
    /// Opened by activating an existing `#tag` chip (prefills `"tag <name>"` and enables atomic
    /// `#old -> #new` replacement).
    EditingTag(ContentTag),
    /// Opened by activating the saved card's title (prefills `"titel <title>"` / `"title <title>"`).
    RenamingTitle,
}

impl SearchOrigin {
    const fn for_header_item(item: HeaderItem, tags: CardTags) -> Self {
        match item {
            HeaderItem::Title => Self::RenamingTitle,
            HeaderItem::Tag(idx) => match tags.get(idx) {
                Some(tag) => Self::EditingTag(tag),
                None => Self::AddingTag,
            },
            HeaderItem::AddTag => Self::AddingTag,
        }
    }

    const fn replacing_tag(self) -> Option<ContentTag> {
        match self {
            Self::EditingTag(tag) => Some(tag),
            Self::Fresh | Self::AddingTag | Self::RenamingTitle => None,
        }
    }

    fn prefill(self, title: &str, pack: SystemLanguagePack, bar: &mut IntentBar) {
        bar.clear();
        match self {
            Self::Fresh => {}
            Self::AddingTag => bar.set_str("tag "),
            Self::EditingTag(tag) => {
                bar.set_str("tag ");
                for ch in tag.as_str().chars() {
                    let _ = bar.push_char(ch);
                }
            }
            Self::RenamingTitle => {
                let cmd = pack.proposal_prefixes().rename_command();
                bar.set_str(cmd);
                let _ = bar.push_char(' ');
                for ch in title.chars() {
                    let _ = bar.push_char(ch);
                }
            }
        }
    }
}

/// Algebraic outcome emitted by executing a confirmed Intent Search proposal (eliminating
/// silent `let _ = ...` failure swallowing on `Save`, `Rename`, `Tag`, and `Open`, and
/// distinguishing newly spawned tasks from focusing an already-open task).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProposalOutcome {
    Done,
    Spawned(TaskId),
    OpenedContent(TaskId, ContentHash),
    PrefillSearch(FixedStr<MAX_PROPOSAL_TITLE_BYTES>),
    Failed(ErrorNoticeKind),
}

/// Immutable value object translating storage & catalog faults into a typed compositor
/// [`ErrorNoticeKind`] without free utility functions (`R14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StorageErrorNotice {
    kind: ErrorNoticeKind,
}

impl StorageErrorNotice {
    const fn new(kind: ErrorNoticeKind) -> Self {
        Self { kind }
    }

    const fn from_catalog(fault: CatalogFault, fallback: ErrorNoticeKind) -> Self {
        let kind = match fault {
            CatalogFault::CatalogFull => ErrorNoticeKind::RegistryFull,
            CatalogFault::Storage(StorageFault::Store(StoreFault::ReserveExhausted)) => {
                ErrorNoticeKind::StorageFull
            }
            CatalogFault::Storage(StorageFault::Store(store)) => match store.device_fault() {
                Some(DeviceFault::Timeout) => ErrorNoticeKind::DiskTimeout,
                Some(
                    DeviceFault::IoError
                    | DeviceFault::PowerLoss
                    | DeviceFault::OutOfBounds { .. }
                    | DeviceFault::CacheFull,
                ) => ErrorNoticeKind::DiskIoError,
                _ => fallback,
            },
            _ => fallback,
        };
        Self::new(kind)
    }

    const fn from_document(fault: DocumentStoreFault, fallback: ErrorNoticeKind) -> Self {
        let kind = match fault.kind() {
            DocumentFaultKind::RegistryFull => ErrorNoticeKind::RegistryFull,
            DocumentFaultKind::StorageFull => ErrorNoticeKind::StorageFull,
            DocumentFaultKind::DiskTimeout => ErrorNoticeKind::DiskTimeout,
            DocumentFaultKind::IoError => ErrorNoticeKind::DiskIoError,
            _ => fallback,
        };
        Self::new(kind)
    }

    const fn kind(self) -> ErrorNoticeKind {
        self.kind
    }
}

/// Immutable command object executing a resolved Intent Search proposal against a [`Workspace`].
struct ProposalExecution<'a> {
    action: ResolvedAction,
    query: &'a str,
}

impl<'a> ProposalExecution<'a> {
    const fn new(action: ResolvedAction, query: &'a str) -> Self {
        Self { action, query }
    }

    fn apply(
        &self,
        workspace: &mut Workspace,
        visual: &mut VisualPreferences,
        apps: &mut HostedApps<'_>,
    ) -> ProposalOutcome {
        match self.action {
            ResolvedAction::SwitchTask { task_id, .. } => {
                let _ = workspace.focus_task(TaskId::new(task_id));
                ProposalOutcome::Done
            }
            ResolvedAction::AppCommand {
                task_id, action_id, ..
            } => {
                let id = TaskId::new(task_id);
                let _ = workspace.focus_task(id);
                let _ = apps.deliver(id, AppInput::Action(action_id));
                if let Some(SaveStatus::Failed(fault)) = apps.save_status(id) {
                    return ProposalOutcome::Failed(
                        StorageErrorNotice::from_document(fault, ErrorNoticeKind::SaveFailed)
                            .kind(),
                    );
                }
                ProposalOutcome::Done
            }
            ResolvedAction::TagContent { target, edit } => {
                let hash = match apps.resolve_target_hash(target, ErrorNoticeKind::TagFailed) {
                    Ok(h) => h,
                    Err(kind) => return ProposalOutcome::Failed(kind),
                };
                let res = match edit {
                    TagEdit::Attach(tag) => apps.add_tag(hash, tag),
                    TagEdit::Detach(tag) => apps.remove_tag(hash, tag).map(|_| ()),
                    TagEdit::Replace { from, to } => apps.replace_tag(hash, from, to),
                };
                match res {
                    Ok(()) => ProposalOutcome::Done,
                    Err(err) => ProposalOutcome::Failed(
                        StorageErrorNotice::from_catalog(err, ErrorNoticeKind::TagFailed).kind(),
                    ),
                }
            }
            ResolvedAction::RenameContent { target, title } => {
                let hash = match apps.resolve_target_hash(target, ErrorNoticeKind::RenameFailed) {
                    Ok(h) => h,
                    Err(kind) => return ProposalOutcome::Failed(kind),
                };
                match apps.rename(hash, title) {
                    Ok(()) => {
                        if let Some(id) = workspace
                            .focused_id()
                            .filter(|&id| apps.content_hash(id) == Some(hash))
                        {
                            workspace.rename_task(id, title.as_str());
                        }
                        ProposalOutcome::Done
                    }
                    Err(err) => ProposalOutcome::Failed(
                        StorageErrorNotice::from_catalog(err, ErrorNoticeKind::RenameFailed).kind(),
                    ),
                }
            }
            ResolvedAction::InlineAnswer(answer) => {
                let task_kind = IntentTaskKind::new(answer.intent()).as_task_kind();
                match workspace.open_task(
                    task_kind,
                    task_kind.label(),
                    answer.payload(),
                    TaskStatus::Idle,
                    true,
                ) {
                    Ok(id) => ProposalOutcome::Spawned(id),
                    Err(_) => ProposalOutcome::Done,
                }
            }
            ResolvedAction::BuiltIn(kind) => {
                let task_kind = IntentTaskKind::new(kind).as_task_kind();
                if matches!(task_kind, TaskKind::Library | TaskKind::Settings) {
                    let existing = workspace
                        .tasks()
                        .find(|task| task.kind() == task_kind)
                        .map(|task| task.id());
                    if let Some(existing) = existing {
                        let _ = workspace.focus_task(existing);
                        return ProposalOutcome::Done;
                    }
                }
                let detail = match kind {
                    IntentKind::WebSearch => self.query,
                    _ => "",
                };
                match workspace.open_task(
                    task_kind,
                    task_kind.label(),
                    detail,
                    TaskStatus::Idle,
                    true,
                ) {
                    Ok(id) => ProposalOutcome::Spawned(id),
                    Err(_) => ProposalOutcome::Done,
                }
            }
            ResolvedAction::LaunchApp { intent, label, .. } => {
                match workspace.open_task(
                    IntentTaskKind::new(intent).as_task_kind(),
                    label.as_str(),
                    "",
                    TaskStatus::Idle,
                    true,
                ) {
                    Ok(id) => ProposalOutcome::Spawned(id),
                    Err(_) => ProposalOutcome::Done,
                }
            }
            ResolvedAction::OpenContent { hash, kind, title } => {
                if let Some(existing) = apps.open_task_for_hash(workspace, hash) {
                    let _ = workspace.focus_task(existing);
                    return ProposalOutcome::Done;
                }
                let task_kind = match kind {
                    ContentKind::Spreadsheet => TaskKind::Spreadsheet,
                    _ => TaskKind::Note,
                };
                match workspace.open_task(task_kind, title.as_str(), "", TaskStatus::Idle, true) {
                    Ok(id) if task_kind == TaskKind::Note => {
                        ProposalOutcome::OpenedContent(id, hash)
                    }
                    Ok(id) => ProposalOutcome::Spawned(id),
                    Err(_) => ProposalOutcome::Done,
                }
            }
            ResolvedAction::WebQuery(query) => {
                let detail = if query.as_str().is_empty() {
                    self.query
                } else {
                    query.as_str()
                };
                match workspace.open_task(
                    TaskKind::WebResults,
                    TaskKind::WebResults.label(),
                    detail,
                    TaskStatus::Idle,
                    true,
                ) {
                    Ok(id) => ProposalOutcome::Spawned(id),
                    Err(_) => ProposalOutcome::Done,
                }
            }
            ResolvedAction::SearchFiles(query) => ProposalOutcome::PrefillSearch(query),
            ResolvedAction::QuickSystem(QuickAction::ToggleDarkMode) => {
                *visual = visual.cycle_theme();
                ProposalOutcome::Done
            }
            ResolvedAction::QuickSystem(_) => ProposalOutcome::Done,
        }
    }
}

/// Typed outcome emitted by [`DesktopSession`] so the outer [`GatedDesktop`] can handle
/// residue-free session teardown (`LogOut`) and hardware [`MachinePower`] transitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopOutcome {
    Unchanged,
    Changed,
    LogOut,
    Power(PowerTransition),
}

impl DesktopOutcome {
    const fn from_changed(changed: bool) -> Self {
        if changed {
            Self::Changed
        } else {
            Self::Unchanged
        }
    }
}

/// Encapsulated fixed-capacity passphrase buffer that zeroizes its memory on clear and [`Drop`].
struct PassphraseBuffer {
    bytes: [u8; 64],
    len: usize,
}

impl PassphraseBuffer {
    const fn empty() -> Self {
        Self {
            bytes: [0; 64],
            len: 0,
        }
    }

    const fn len(&self) -> usize {
        self.len
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    fn push_ascii(&mut self, ch: char) -> bool {
        if ch.is_ascii() && !ch.is_ascii_control() && self.len < self.bytes.len() {
            self.bytes[self.len] = ch as u8;
            self.len += 1;
            true
        } else {
            false
        }
    }

    fn pop(&mut self) -> bool {
        if self.len > 0 {
            self.len -= 1;
            self.bytes[self.len] = 0;
            true
        } else {
            false
        }
    }

    fn zeroize(&mut self) {
        self.bytes.fill(0);
        self.len = 0;
    }
}

impl Drop for PassphraseBuffer {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// Immutable descriptor binding a user account to its display label and session IPC channel.
#[derive(Clone, Copy)]
struct DesktopAccount {
    user_id: UserId,
    label: &'static str,
    channel: ChannelHandle,
}

impl DesktopAccount {
    const fn new(user_id: UserId, label: &'static str, channel: ChannelHandle) -> Self {
        Self {
            user_id,
            label,
            channel,
        }
    }

    fn mario() -> Self {
        Self::new(
            UserId::new(2).expect("mario user id"),
            "MARIO",
            ChannelHandle::new(CapSlot::new(1)),
        )
    }
}

/// Typed outcome produced when applying an [`InputEvent`] to [`RealmGate`].
enum GateOutcome {
    Unchanged,
    Changed,
    Unlocked(UserSession),
    Power(PowerTransition),
}

/// Encapsulated Sign-In / Realm Gate state held while no user session is active: zero
/// workspace, zero applications, and zero ambient capabilities exist in this state (strictly 5
/// cohesive attributes).
struct RealmGate {
    account: DesktopAccount,
    passphrase: PassphraseBuffer,
    status: RealmGateStatus,
    chrome: GateChrome,
    visual: VisualPreferences,
}

impl RealmGate {
    const fn from_parts(
        account: DesktopAccount,
        passphrase: PassphraseBuffer,
        status: RealmGateStatus,
        chrome: GateChrome,
        visual: VisualPreferences,
    ) -> Self {
        Self {
            account,
            passphrase,
            status,
            chrome,
            visual,
        }
    }

    const fn ready(account: DesktopAccount, visual: VisualPreferences) -> Self {
        Self::from_parts(
            account,
            PassphraseBuffer::empty(),
            RealmGateStatus::Ready,
            GateChrome::new(GateFocus::Passphrase, GatePowerMenuState::Closed),
            visual,
        )
    }

    const fn status(&self) -> RealmGateStatus {
        self.status
    }

    fn apply<A: SessionAuthority>(
        &mut self,
        event: InputEvent,
        authority: &mut A,
        geometry: DisplayGeometry,
    ) -> GateOutcome {
        let screen = geometry.bounds();
        let menu = self.chrome.power_menu();
        let controls = GatePointerControls::new(
            GatePowerMenuControls::new(GateKeyControls::new(), menu),
            GateGeometry::compute(screen),
            menu,
        );
        let Some(command) = controls.command(self.chrome.focus(), event) else {
            return GateOutcome::Unchanged;
        };
        match command {
            RealmGateCommand::TypeChar(ch) => {
                if self.passphrase.push_ascii(ch) {
                    if self.status == RealmGateStatus::Rejected {
                        self.status = RealmGateStatus::Ready;
                    }
                    GateOutcome::Changed
                } else {
                    GateOutcome::Unchanged
                }
            }
            RealmGateCommand::Backspace => {
                if self.passphrase.pop() {
                    GateOutcome::Changed
                } else {
                    GateOutcome::Unchanged
                }
            }
            RealmGateCommand::Clear => {
                let had_input = self.passphrase.len() > 0;
                self.passphrase.zeroize();
                let reset_status = self.status == RealmGateStatus::Rejected;
                if reset_status {
                    self.status = RealmGateStatus::Ready;
                }
                if had_input || reset_status {
                    GateOutcome::Changed
                } else {
                    GateOutcome::Unchanged
                }
            }
            RealmGateCommand::CycleFocus => self.update_chrome(self.chrome.next_focus()),
            RealmGateCommand::ToggleRegion => self.update_chrome(self.chrome.toggle_region()),
            RealmGateCommand::FocusPassphrase => self.update_chrome(self.chrome.focus_passphrase()),
            RealmGateCommand::OpenPowerMenu => self.update_chrome(self.chrome.open_power_menu()),
            RealmGateCommand::StepPowerMenu(direction) => {
                self.update_chrome(self.chrome.step_power_menu(direction))
            }
            RealmGateCommand::DismissPowerMenu => {
                self.update_chrome(self.chrome.close_power_menu())
            }
            RealmGateCommand::ConfirmPowerMenu => {
                let Some(option) = self.chrome.power_menu().selected_option() else {
                    return GateOutcome::Unchanged;
                };
                self.resolve_power_option(option)
            }
            RealmGateCommand::SelectPowerOption(option) => self.resolve_power_option(option),
            RealmGateCommand::Submit => self.submit(authority),
        }
    }

    fn update_chrome(&mut self, next: GateChrome) -> GateOutcome {
        let changed = next != self.chrome;
        self.chrome = next;
        if changed {
            GateOutcome::Changed
        } else {
            GateOutcome::Unchanged
        }
    }

    fn submit<A: SessionAuthority>(&mut self, authority: &mut A) -> GateOutcome {
        let outcome = authority.login_user(
            self.account.user_id,
            self.passphrase.as_bytes(),
            self.account.channel,
        );
        self.passphrase.zeroize();
        match outcome {
            Ok(session) => GateOutcome::Unlocked(session),
            Err(AuthFault::AuthenticationLocked { .. }) => {
                self.status = RealmGateStatus::LockedOut;
                GateOutcome::Changed
            }
            Err(_) => {
                self.status = RealmGateStatus::Rejected;
                GateOutcome::Changed
            }
        }
    }

    fn resolve_power_option(&mut self, option: GatePowerOption) -> GateOutcome {
        self.chrome = self.chrome.close_power_menu();
        match option {
            GatePowerOption::Cancel => GateOutcome::Changed,
            GatePowerOption::Restart => GateOutcome::Power(PowerTransition::Restart),
            GatePowerOption::ShutDown => GateOutcome::Power(PowerTransition::PowerOff),
        }
    }
}

impl RenderableFrame for RealmGate {
    #[inline(never)]
    fn render_into(&self, fb: &mut DesktopFramebuffer, geometry: DisplayGeometry) -> Option<Rect> {
        let scene = RealmGateScene::from_parts(
            self.account.label,
            self.passphrase.len(),
            self.status,
            self.chrome,
            self.visual.resolved_theme(),
        );
        let mut surface = SliceFramebuffer::new(
            fb.active_pixels_mut(geometry),
            geometry.width(),
            geometry.height(),
        )
        .expect("desktop framebuffer dimensions valid");
        RealmGateCompositor::new()
            .render(&scene, &mut surface)
            .dirty()
    }
}

/// Composed Trusted-Path [`SessionAuthority`] decorator stack: lockout protection wrapping
/// audit logging wrapping the `sudo`-free multi-user [`OperatorConsole`].
type LiveSessionAuthority = LockoutConsole<AuditedConsole<OperatorConsole<2, 2>, RingAuditLog<8>>>;

/// Pre-provisioned multi-user desktop [`LiveSessionAuthority`] (Owner + Mario) consuming itself
/// into the composed `LockoutConsole -> AuditedConsole -> OperatorConsole` decorator stack.
struct ProvisionedAuthority {
    authority_seed: u64,
}

impl ProvisionedAuthority {
    const fn new(authority_seed: u64) -> Self {
        Self { authority_seed }
    }

    #[inline(never)]
    fn into_authority(self) -> LiveSessionAuthority {
        let owner_user = UserId::new(1).expect("owner user id");
        let owner_realm = RealmId::new(1).expect("owner realm id");
        let mario_user = UserId::new(2).expect("mario user id");
        let mario_realm = RealmId::new(2).expect("mario realm id");
        let mut op = OperatorConsole::<2, 2>::bootstrap(
            self.authority_seed,
            owner_user,
            owner_realm,
            b"owner-pass",
            QuotaLimit::new(16384, 32),
        )
        .expect("bootstrap operator console");
        let mut sak = SecureAttentionKey::new(self.authority_seed);
        let admin = op
            .enter_operator_console(sak.press(), b"owner-pass")
            .expect("enter operator console");
        op.create_user(
            &admin,
            mario_user,
            mario_realm,
            b"password",
            QuotaLimit::new(16384, 32),
        )
        .expect("create mario");
        op.exit_operator_console(admin)
            .expect("exit operator console");
        LockoutConsole::new(AuditedConsole::new(op, RingAuditLog::<8>::new()), 3)
    }
}

/// Immutable snapshot of the [`WorkspaceLayout`] captured before live-previewing tasks inside
/// `NavTasks`, so browsing never corrupts the partner split half and `Escape` reverts cleanly.
#[derive(Clone, Copy)]
struct RailPreviewOrigin {
    layout: WorkspaceLayout,
}

impl RailPreviewOrigin {
    const fn capture(layout: WorkspaceLayout) -> Option<Self> {
        match layout {
            WorkspaceLayout::Empty => None,
            _ => Some(Self { layout }),
        }
    }

    fn contains(self, id: TaskId) -> bool {
        match self.layout {
            WorkspaceLayout::SingleFocus(t) | WorkspaceLayout::Fullscreen(t) => t == id,
            WorkspaceLayout::Split { left, right, .. } => left == id || right == id,
            WorkspaceLayout::Empty => false,
        }
    }

    fn preview(self, workspace: &mut Workspace, target: TaskId) {
        match self.layout {
            WorkspaceLayout::Split {
                left,
                right,
                active,
            } => {
                if target == left {
                    let _ = workspace.focus_pair(left, right, SplitSlot::Left);
                } else if target == right {
                    let _ = workspace.focus_pair(left, right, SplitSlot::Right);
                } else {
                    match active {
                        SplitSlot::Left => {
                            let _ = workspace.focus_pair(target, right, SplitSlot::Left);
                        }
                        SplitSlot::Right => {
                            let _ = workspace.focus_pair(left, target, SplitSlot::Right);
                        }
                    }
                }
            }
            WorkspaceLayout::SingleFocus(_)
            | WorkspaceLayout::Fullscreen(_)
            | WorkspaceLayout::Empty => {
                let _ = workspace.focus_task(target);
            }
        }
    }

    fn restore(self, workspace: &mut Workspace) {
        match self.layout {
            WorkspaceLayout::Split {
                left,
                right,
                active,
            } => {
                let _ = workspace.focus_pair(left, right, active);
            }
            WorkspaceLayout::SingleFocus(id) => {
                let _ = workspace.focus_single(id);
            }
            WorkspaceLayout::Fullscreen(id) => {
                let _ = workspace.focus_task(id);
            }
            WorkspaceLayout::Empty => {}
        }
    }
}

/// Snapshot of an active Live-Split-Picker session (`Alt+T` on a single task in Typing mode):
/// keeps `anchor_id` pinned on the left while `W`/`S` or `1`–`9` live-preview any partner on the
/// right until `Enter`/`T` commits or `Escape` cancels.
#[derive(Clone, Copy)]
struct SplitPickerState {
    anchor_id: TaskId,
    rail_was_hidden: bool,
}

/// Mutually exclusive transient session active inside the right-side Active Tasks rail,
/// preventing impossible combinations of live preview and Live-Split-Picker.
#[derive(Clone, Copy)]
enum RailSession {
    Idle,
    Preview(RailPreviewOrigin),
    SplitPicker(SplitPickerState),
}

/// Non-modal region focus restored when dismissing the Trusted-Path Power modal or `?` popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReturnFocus {
    App,
    StatusPill(StatusPillAction),
    CardHeader(HeaderItem),
    TaskRail,
}

impl ReturnFocus {
    const fn into_focus(self) -> DesktopFocus {
        match self {
            Self::App => DesktopFocus::App,
            Self::StatusPill(action) => DesktopFocus::StatusPill(action),
            Self::CardHeader(item) => DesktopFocus::CardHeader(item),
            Self::TaskRail => DesktopFocus::TaskRail(RailSession::Idle),
        }
    }
}

/// Active Trusted-Path Power modal paired with the region focus to restore on dismiss.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PowerModalSession {
    state: PowerModalState,
    return_to: ReturnFocus,
}

impl PowerModalSession {
    const fn open(return_to: ReturnFocus) -> Self {
        Self {
            state: PowerModalState::open(),
            return_to,
        }
    }
}

/// Single closed state machine for desktop keyboard & overlay focus, making impossible
/// combinations (e.g. open Search + active SplitPicker, or stale `NavApp`) unrepresentable.
#[derive(Clone, Copy)]
enum DesktopFocus {
    /// Active workspace app has direct modeless keyboard focus (`NavFocus::Typing`).
    App,
    /// Central Intent Search bar is open and owns keyboard focus.
    Search,
    /// Top-left Status Pill is focused with its highlighted trigger.
    StatusPill(StatusPillAction),
    /// Active saved card's interactive title/tag header is focused (`Alt+I`).
    CardHeader(HeaderItem),
    /// Right-side Active Tasks Rail is focused with its mutually exclusive [`RailSession`].
    TaskRail(RailSession),
    /// Centered, focus-locked Trusted-Path Power modal is open.
    PowerModal(PowerModalSession),
    /// Centered `?` shortcut reference popup is open for the active mode.
    ShortcutPopup(ReturnFocus),
}

impl DesktopFocus {
    const fn nav_focus(self) -> NavFocus {
        match self {
            Self::App | Self::Search | Self::PowerModal(_) | Self::ShortcutPopup(_) => {
                NavFocus::Typing
            }
            Self::StatusPill(_) => NavFocus::NavStatus,
            Self::CardHeader(_) => NavFocus::NavHeader,
            Self::TaskRail(_) => NavFocus::NavTasks,
        }
    }

    const fn search_visibility(self) -> SearchVisibility {
        match self {
            Self::Search => SearchVisibility::Open,
            Self::App
            | Self::StatusPill(_)
            | Self::CardHeader(_)
            | Self::TaskRail(_)
            | Self::PowerModal(_)
            | Self::ShortcutPopup(_) => SearchVisibility::Closed,
        }
    }

    const fn power_modal_state(self) -> PowerModalState {
        match self {
            Self::PowerModal(session) => session.state,
            Self::App
            | Self::Search
            | Self::StatusPill(_)
            | Self::CardHeader(_)
            | Self::TaskRail(_)
            | Self::ShortcutPopup(_) => PowerModalState::Closed,
        }
    }

    const fn pill_action(self) -> StatusPillAction {
        match self {
            Self::StatusPill(action) => action,
            Self::App
            | Self::Search
            | Self::CardHeader(_)
            | Self::TaskRail(_)
            | Self::PowerModal(_)
            | Self::ShortcutPopup(_) => StatusPillAction::initial(),
        }
    }

    const fn header_item(self) -> HeaderItem {
        match self {
            Self::CardHeader(item) => item,
            Self::App
            | Self::Search
            | Self::StatusPill(_)
            | Self::TaskRail(_)
            | Self::PowerModal(_)
            | Self::ShortcutPopup(_) => HeaderItem::initial(),
        }
    }

    const fn return_target(self) -> ReturnFocus {
        match self {
            Self::StatusPill(action) => ReturnFocus::StatusPill(action),
            Self::CardHeader(item) => ReturnFocus::CardHeader(item),
            Self::TaskRail(_) => ReturnFocus::TaskRail,
            Self::PowerModal(session) => session.return_to,
            Self::ShortcutPopup(return_to) => return_to,
            Self::App | Self::Search => ReturnFocus::App,
        }
    }
}

/// Encapsulated navigation cursor combining the single [`DesktopFocus`] state machine, picked
/// rail slot, and hidden-rail peek timer (strictly 3 orthogonal attributes).
struct NavCursor {
    focus: DesktopFocus,
    rail_selected: usize,
    rail_peek: RailPeek,
}

impl NavCursor {
    const fn new(focus: DesktopFocus, rail_selected: usize, rail_peek: RailPeek) -> Self {
        Self {
            focus,
            rail_selected,
            rail_peek,
        }
    }

    const fn nav_focus(&self) -> NavFocus {
        self.focus.nav_focus()
    }

    const fn search_visibility(&self) -> SearchVisibility {
        self.focus.search_visibility()
    }

    const fn power_modal_state(&self) -> PowerModalState {
        self.focus.power_modal_state()
    }

    const fn pill_action(&self) -> StatusPillAction {
        self.focus.pill_action()
    }

    const fn header_item(&self) -> HeaderItem {
        self.focus.header_item()
    }

    const fn is_app_focused(&self) -> bool {
        matches!(self.focus, DesktopFocus::App)
    }

    const fn is_status_pill(&self) -> bool {
        matches!(self.focus, DesktopFocus::StatusPill(_))
    }

    const fn is_card_header(&self) -> bool {
        matches!(self.focus, DesktopFocus::CardHeader(_))
    }

    const fn is_task_rail(&self) -> bool {
        matches!(self.focus, DesktopFocus::TaskRail(_))
    }

    const fn rail_selected(&self) -> usize {
        self.rail_selected
    }

    const fn view_state(&self) -> RailView {
        RailView::with_peek_percent(Some(self.rail_selected), self.rail_peek.peek_percent())
    }

    fn focus_app(&mut self) {
        self.focus = DesktopFocus::App;
    }

    fn focus_search(&mut self) {
        self.focus = DesktopFocus::Search;
    }

    fn focus_status_pill(&mut self) {
        self.focus = DesktopFocus::StatusPill(StatusPillAction::initial());
    }

    fn focus_card_header(&mut self) {
        self.focus = DesktopFocus::CardHeader(HeaderItem::initial());
    }

    fn step_card_header(&mut self, direction: NavDirection, tag_count: usize) -> bool {
        let DesktopFocus::CardHeader(current) = self.focus else {
            return false;
        };
        let next = current.clamped(tag_count).step(direction, tag_count);
        if next == current {
            return false;
        }
        self.focus = DesktopFocus::CardHeader(next);
        true
    }

    fn focus_task_rail(&mut self, workspace: &Workspace) {
        let session = match RailPreviewOrigin::capture(workspace.layout()) {
            Some(origin) => RailSession::Preview(origin),
            None => RailSession::Idle,
        };
        self.focus = DesktopFocus::TaskRail(session);
        self.sync_rail(workspace);
    }

    fn set_rail_selected(&mut self, idx: usize) {
        self.rail_selected = idx;
    }

    fn step_pill(&mut self, direction: NavDirection) -> bool {
        let DesktopFocus::StatusPill(current) = self.focus else {
            return false;
        };
        let next = current.step(direction);
        if next == current {
            return false;
        }
        self.focus = DesktopFocus::StatusPill(next);
        true
    }

    fn open_power_modal(&mut self) -> bool {
        let return_to = self.focus.return_target();
        self.focus = DesktopFocus::PowerModal(PowerModalSession::open(return_to));
        true
    }

    fn step_power_modal(&mut self, direction: VerticalDirection) -> bool {
        let DesktopFocus::PowerModal(mut session) = self.focus else {
            return false;
        };
        let next = session.state.step(direction);
        if next == session.state {
            return false;
        }
        session.state = next;
        self.focus = DesktopFocus::PowerModal(session);
        true
    }

    fn confirm_power_modal(&mut self) -> Option<PowerAction> {
        let DesktopFocus::PowerModal(session) = self.focus else {
            return None;
        };
        let action = session.state.selected_action()?;
        self.focus = session.return_to.into_focus();
        Some(action)
    }

    fn dismiss_power_modal(&mut self) -> bool {
        let DesktopFocus::PowerModal(session) = self.focus else {
            return false;
        };
        self.focus = session.return_to.into_focus();
        true
    }

    fn close_power_modal(&mut self) {
        if let DesktopFocus::PowerModal(session) = self.focus {
            self.focus = session.return_to.into_focus();
        }
    }

    const fn shortcut_popup_origin(&self) -> Option<ReturnFocus> {
        match self.focus {
            DesktopFocus::ShortcutPopup(return_to) => Some(return_to),
            _ => None,
        }
    }

    fn open_shortcut_popup(&mut self) -> bool {
        let return_to = self.focus.return_target();
        self.focus = DesktopFocus::ShortcutPopup(return_to);
        true
    }

    fn dismiss_shortcut_popup(&mut self) -> bool {
        let DesktopFocus::ShortcutPopup(return_to) = self.focus else {
            return false;
        };
        self.focus = return_to.into_focus();
        true
    }

    fn observe_peek(&mut self, workspace: &Workspace, now_ms: u64) -> bool {
        let next = self.rail_peek.next(workspace, now_ms);
        let changed = next.peek_percent() != self.rail_peek.peek_percent();
        self.rail_peek = next;
        changed
    }

    fn sync_rail(&mut self, workspace: &Workspace) {
        let focused = workspace.focused_id();
        self.rail_selected = workspace
            .tasks()
            .position(|task| Some(task.id()) == focused)
            .unwrap_or(0);
    }

    fn capture_rail_preview(&mut self, workspace: &Workspace) {
        if matches!(self.focus, DesktopFocus::TaskRail(RailSession::Idle)) {
            if let Some(origin) = RailPreviewOrigin::capture(workspace.layout()) {
                self.focus = DesktopFocus::TaskRail(RailSession::Preview(origin));
            }
        }
    }

    fn clear_rail_session(&mut self) {
        if matches!(self.focus, DesktopFocus::TaskRail(_)) {
            self.focus = DesktopFocus::TaskRail(RailSession::Idle);
        }
    }

    fn take_rail_preview(&mut self) -> Option<RailPreviewOrigin> {
        match self.focus {
            DesktopFocus::TaskRail(RailSession::Preview(origin)) => {
                self.focus = DesktopFocus::TaskRail(RailSession::Idle);
                Some(origin)
            }
            _ => None,
        }
    }

    const fn rail_preview_origin(&self) -> Option<RailPreviewOrigin> {
        match self.focus {
            DesktopFocus::TaskRail(RailSession::Preview(origin)) => Some(origin),
            _ => None,
        }
    }

    const fn is_split_picker_active(&self) -> bool {
        matches!(
            self.focus,
            DesktopFocus::TaskRail(RailSession::SplitPicker(_))
        )
    }

    const fn split_picker_anchor(&self) -> Option<TaskId> {
        match self.focus {
            DesktopFocus::TaskRail(RailSession::SplitPicker(state)) => Some(state.anchor_id),
            _ => None,
        }
    }

    fn begin_split_picker(&mut self, anchor_id: TaskId, rail_was_hidden: bool) {
        self.focus = DesktopFocus::TaskRail(RailSession::SplitPicker(SplitPickerState {
            anchor_id,
            rail_was_hidden,
        }));
    }

    fn take_split_picker(&mut self) -> Option<SplitPickerState> {
        match self.focus {
            DesktopFocus::TaskRail(RailSession::SplitPicker(state)) => {
                self.focus = DesktopFocus::TaskRail(RailSession::Idle);
                Some(state)
            }
            _ => None,
        }
    }

    fn step_rail(&mut self, workspace: &Workspace, direction: VerticalDirection) -> bool {
        let count = workspace.tasks().count();
        let nav = CyclicListNav::new(ClampedListNav::new());
        let Some(next) = nav.step(self.rail_selected, direction, count) else {
            return false;
        };
        if next == self.rail_selected {
            return false;
        }
        self.rail_selected = next;
        true
    }
}

/// Memoized desktop intent lookup stacking [`StickyIntentLookup`] over [`InlineAnswerLookup`]
/// (isolated `badger-calc` previews via [`BudgetedCalcAnswer`]) over [`Intents`].
type DesktopIntentEngine = StickyIntentLookup<InlineAnswerLookup<Intents, BudgetedCalcAnswer>>;

/// Encapsulated Central Intent Surface pairing [`DesktopIntentEngine`], `IntentBar`, and
/// [`SearchOrigin`] so repeated navigation/render frames avoid redundant scoring while
/// preserving interactive tag-chip replacement context.
struct IntentSurface {
    engine: DesktopIntentEngine,
    bar: IntentBar,
    origin: SearchOrigin,
}

impl IntentSurface {
    const fn new(engine: DesktopIntentEngine, bar: IntentBar) -> Self {
        Self {
            engine,
            bar,
            origin: SearchOrigin::Fresh,
        }
    }

    fn language_pack(&self) -> SystemLanguagePack {
        *self.engine.inner().origin().language_pack()
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.engine.inner_mut().origin_mut().set_language(language);
        self.engine.invalidate();
    }

    fn clear(&mut self) {
        self.bar.clear();
        self.origin = SearchOrigin::Fresh;
    }

    fn open_with(&mut self, origin: SearchOrigin, title: &str) {
        self.origin = origin;
        let pack = self.language_pack();
        origin.prefill(title, pack, &mut self.bar);
    }

    fn push_char(&mut self, ch: char) -> bool {
        self.bar.push_char(ch)
    }

    fn pop(&mut self) -> bool {
        self.bar.pop()
    }

    fn step_selection(
        &mut self,
        workspace: &Workspace,
        apps: &HostedApps<'_>,
        direction: VerticalDirection,
    ) -> bool {
        let count = self.resolve(workspace, apps).len();
        self.bar.step_selection(direction, count)
    }

    fn resolve(&self, workspace: &Workspace, apps: &HostedApps<'_>) -> badger_intent::ProposalList {
        let mut open_tasks = OpenTaskLookup::<_, 8>::new(&self.engine as &dyn IntentLookup);
        let mut open_hashes = [ContentHash::ZERO; MAX_WORKSPACE_TASKS];
        let mut open_hash_len = 0usize;
        for task in workspace.tasks() {
            open_tasks.add_task(OpenTaskRef::new(
                task.id().raw(),
                task.title(),
                task.status().needs_attention(),
            ));
            if let Some(hash) = apps.content_hash(task.id()) {
                if open_hash_len < open_hashes.len() {
                    open_hashes[open_hash_len] = hash;
                    open_hash_len += 1;
                }
            }
        }
        let with_content = ContentSearchLookup::with_open_hashes(
            &open_tasks as &dyn IntentLookup,
            apps.catalog(),
            &open_hashes[..open_hash_len],
        );
        let focused_target = workspace
            .focused_id()
            .and_then(|id| apps.content_target(id));
        let with_tags = match self.origin.replacing_tag() {
            Some(from) => TagContentLookup::replacing(
                &with_content as &dyn IntentLookup,
                focused_target,
                from,
                apps.catalog(),
            ),
            None => TagContentLookup::new(
                &with_content as &dyn IntentLookup,
                focused_target,
                apps.catalog(),
            ),
        };
        let pack = self.language_pack();
        let with_rename = RenameContentLookup::for_language(
            &with_tags as &dyn IntentLookup,
            focused_target,
            apps.catalog(),
            &pack,
        );
        let (task_id, commands) = workspace
            .focused_id()
            .map_or((0, &[][..]), |id| (id.raw(), apps.commands(id)));
        let with_app_cmds = AppCommandLookup::for_language(
            &with_rename as &dyn IntentLookup,
            task_id,
            commands,
            pack,
        );
        IntentCommandLookup::for_language(
            &with_app_cmds as &dyn IntentLookup,
            apps.catalog(),
            apps.body_search(),
            &pack,
        )
        .resolve(self.bar.as_str())
    }

    fn confirm(
        &mut self,
        workspace: &mut Workspace,
        visual: &mut VisualPreferences,
        apps: &mut HostedApps<'_>,
    ) -> ProposalOutcome {
        let proposals = self.resolve(workspace, apps);
        let outcome = proposals
            .get(self.bar.selected())
            .or_else(|| proposals.get(0))
            .map_or(ProposalOutcome::Done, |proposal| {
                ProposalExecution::new(proposal.action(), self.bar.as_str())
                    .apply(workspace, visual, apps)
            });
        if let ProposalOutcome::PrefillSearch(query) = outcome {
            let cmd = self
                .language_pack()
                .command_vocabulary()
                .display_token(PromptCommandKind::Search);
            self.bar.clear();
            self.origin = SearchOrigin::Fresh;
            for ch in cmd.chars() {
                let _ = self.bar.push_char(ch);
            }
            let _ = self.bar.push_char(' ');
            for ch in query.as_str().chars() {
                let _ = self.bar.push_char(ch);
            }
            return outcome;
        }
        self.clear();
        outcome
    }

    fn overlay_state(
        &self,
        workspace: &Workspace,
        apps: &HostedApps<'_>,
        visibility: SearchVisibility,
    ) -> IntentOverlay<'_> {
        let proposals = if matches!(visibility, SearchVisibility::Open) {
            self.resolve(workspace, apps)
        } else {
            ProposalList::empty()
        };
        let has_content_target = workspace
            .focused_id()
            .and_then(|id| apps.content_target(id))
            .is_some();
        let pack = self.language_pack();
        let desktop_commands = if has_content_target {
            DesktopCommands::with_content(&pack)
        } else {
            DesktopCommands::global_only(&pack)
        };
        let prompt = IntentPrompt::recognize(self.bar.as_str(), &desktop_commands);
        IntentOverlay::with_prompt(proposals, prompt, visibility, self.bar.selected())
    }
}

/// Selectable setting row inside the live System Settings card (`Theme`, `TextSize`, `Language`,
/// `Keyboard`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsItem {
    Theme,
    TextSize,
    Language,
    Keyboard,
}

impl SettingsItem {
    const ALL: [Self; 4] = [Self::Theme, Self::TextSize, Self::Language, Self::Keyboard];

    const fn index(self) -> usize {
        match self {
            Self::Theme => 0,
            Self::TextSize => 1,
            Self::Language => 2,
            Self::Keyboard => 3,
        }
    }

    const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Theme,
            1 => Self::TextSize,
            2 => Self::Language,
            _ => Self::Keyboard,
        }
    }

    fn step(self, direction: VerticalDirection) -> Self {
        let nav = CyclicListNav::new(ClampedListNav::new());
        let next = nav
            .step(self.index(), direction, Self::ALL.len())
            .unwrap_or(self.index());
        Self::from_index(next)
    }
}

/// Immutable localized strings for the System Settings card and hosted app shortcut sheets,
/// resolved once at the language boundary.
#[derive(Clone, Copy)]
struct HostUiStrings {
    settings_heading: &'static str,
    theme_prefix: &'static str,
    scale_prefix: &'static str,
    language_prefix: &'static str,
    language_value: &'static str,
    keyboard_layout_prefix: &'static str,
    keyboard_heading: &'static str,
    key_select: &'static str,
    key_change: &'static str,
    key_shortcuts: &'static str,
    calc_sheet: ShortcutSheet,
    settings_sheet: ShortcutSheet,
}

const EN_CALC_SHEET: [KeyHint; 5] = [
    KeyHint::new("0 - 9 / .", "ENTER NUMBER"),
    KeyHint::new("+ - * / ( )", "OPERATORS"),
    KeyHint::new("ENTER / =", "EVALUATE"),
    KeyHint::new("BACKSPACE", "DELETE CHAR"),
    KeyHint::new("C", "CLEAR ALL"),
];
const EN_SETTINGS_SHEET: [KeyHint; 3] = [
    KeyHint::new("W / S", "SELECT SETTING"),
    KeyHint::new("A / D / ENTER", "CYCLE VALUE"),
    KeyHint::new("ALT+A / R / S", "SWITCH REGION"),
];
const DE_CALC_SHEET: [KeyHint; 5] = [
    KeyHint::new("0 - 9 / .", "ZAHL EINGEBEN"),
    KeyHint::new("+ - * / ( )", "OPERATOREN"),
    KeyHint::new("ENTER / =", "BERECHNEN"),
    KeyHint::new("BACKSPACE", "ZEICHEN LÖSCHEN"),
    KeyHint::new("C", "ALLES LÖSCHEN"),
];
const DE_SETTINGS_SHEET: [KeyHint; 3] = [
    KeyHint::new("W / S", "EINSTELLUNG WÄHLEN"),
    KeyHint::new("A / D / ENTER", "WERT WECHSELN"),
    KeyHint::new("ALT+A / R / S", "BEREICH WECHSELN"),
];

impl HostUiStrings {
    const EN: Self = Self {
        settings_heading: "ACCESSIBILITY & DISPLAY",
        theme_prefix: "THEME: ",
        scale_prefix: "TEXT SIZE: ",
        language_prefix: "LANGUAGE: ",
        language_value: "ENGLISH (US)",
        keyboard_layout_prefix: "KEYBOARD: ",
        keyboard_heading: "SHORTCUTS",
        key_select: "W/S OR ARROWS: SELECT",
        key_change: "ENTER OR A/D: CHANGE",
        key_shortcuts: "CTRL+H: THEME | CTRL+=: SIZE",
        calc_sheet: ShortcutSheet::new("CALCULATOR", &EN_CALC_SHEET),
        settings_sheet: ShortcutSheet::new("SETTINGS", &EN_SETTINGS_SHEET),
    };

    const DE: Self = Self {
        settings_heading: "BARRIEREFREIHEIT & ANZEIGE",
        theme_prefix: "DESIGN: ",
        scale_prefix: "TEXTGRÖSSE: ",
        language_prefix: "SPRACHE: ",
        language_value: "DEUTSCH (DE)",
        keyboard_layout_prefix: "TASTATUR: ",
        keyboard_heading: "TASTENKÜRZEL",
        key_select: "W/S ODER PFEILE: WÄHLEN",
        key_change: "ENTER ODER A/D: ÄNDERN",
        key_shortcuts: "CTRL+H: DESIGN | CTRL++: GRÖSSE",
        calc_sheet: ShortcutSheet::new("RECHNER", &DE_CALC_SHEET),
        settings_sheet: ShortcutSheet::new("EINSTELLUNGEN", &DE_SETTINGS_SHEET),
    };

    fn for_language(language: LanguageTag) -> Self {
        DefaultLocalized::new(LanguageEntry::new(LanguageTag::DE, Self::DE), Self::EN)
            .resolve(language)
    }
}

/// Immutable zero-heap stack label joining a static `prefix` and `value` (eliminating enum
/// match duplication when presenting [`VisualPreferences`] rows).
#[derive(Clone, Copy)]
struct PrefixedLabel<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> PrefixedLabel<N> {
    fn new(prefix: &str, value: &str) -> Self {
        let mut bytes = [0u8; N];
        let mut len = 0usize;
        for &b in prefix.as_bytes().iter().chain(value.as_bytes()) {
            if len >= N {
                break;
            }
            bytes[len] = b;
            len += 1;
        }
        Self { bytes, len }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

/// Immutable System Settings state pairing active [`VisualPreferences`], UI [`LanguageTag`],
/// independent physical [`KeyboardLayout`], and the highlighted [`SettingsItem`] (strictly 4
/// cohesive attributes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SettingsState {
    visual: VisualPreferences,
    language: LanguageTag,
    keyboard: KeyboardLayout,
    selected: SettingsItem,
}

impl SettingsState {
    const fn from_parts(
        visual: VisualPreferences,
        language: LanguageTag,
        keyboard: KeyboardLayout,
        selected: SettingsItem,
    ) -> Self {
        Self {
            visual,
            language,
            keyboard,
            selected,
        }
    }

    const fn standard() -> Self {
        Self::from_parts(
            VisualPreferences::standard(),
            LanguageTag::EN,
            KeyboardLayout::UsQwerty,
            SettingsItem::Theme,
        )
    }

    const fn visual(self) -> VisualPreferences {
        self.visual
    }

    const fn language(self) -> LanguageTag {
        self.language
    }

    const fn keyboard(self) -> KeyboardLayout {
        self.keyboard
    }

    const fn selected(self) -> SettingsItem {
        self.selected
    }

    const fn with_visual(self, visual: VisualPreferences) -> Self {
        Self::from_parts(visual, self.language, self.keyboard, self.selected)
    }

    const fn with_language(self, language: LanguageTag) -> Self {
        Self::from_parts(self.visual, language, self.keyboard, self.selected)
    }

    const fn with_keyboard(self, keyboard: KeyboardLayout) -> Self {
        Self::from_parts(self.visual, self.language, keyboard, self.selected)
    }

    fn step(self, direction: VerticalDirection) -> Self {
        Self::from_parts(
            self.visual,
            self.language,
            self.keyboard,
            self.selected.step(direction),
        )
    }

    const fn cycle_theme(self) -> Self {
        Self::from_parts(
            self.visual.cycle_theme(),
            self.language,
            self.keyboard,
            self.selected,
        )
    }

    const fn cycle_text_scale(self) -> Self {
        Self::from_parts(
            self.visual.cycle_text_scale(),
            self.language,
            self.keyboard,
            self.selected,
        )
    }

    fn cycle_language(self) -> Self {
        let supported = SystemLanguagePack::SUPPORTED;
        let current = supported
            .iter()
            .position(|tag| tag.matches_base(self.language))
            .unwrap_or(0);
        let nav = CyclicListNav::new(ClampedListNav::new());
        let next_idx = nav
            .step(current, VerticalDirection::Down, supported.len())
            .unwrap_or(0);
        let next_lang = supported[next_idx];
        Self::from_parts(
            self.visual,
            next_lang,
            KeyboardLayout::for_language(next_lang),
            self.selected,
        )
    }

    const fn cycle_keyboard(self) -> Self {
        self.with_keyboard(self.keyboard.cycle())
    }

    fn toggle_selected(self) -> Self {
        match self.selected {
            SettingsItem::Theme => self.cycle_theme(),
            SettingsItem::TextSize => self.cycle_text_scale(),
            SettingsItem::Language => self.cycle_language(),
            SettingsItem::Keyboard => self.cycle_keyboard(),
        }
    }
}

/// Interior-mutable shared [`SettingsState`] injected into [`LocalAppHost`], [`DesktopSession`],
/// and [`GatedDesktop`] so layers never dig through nested decorator `.inner()` chains.
struct SharedSettings {
    state: Cell<SettingsState>,
}

impl SharedSettings {
    const fn new(initial: SettingsState) -> Self {
        Self {
            state: Cell::new(initial),
        }
    }

    const fn standard() -> Self {
        Self::new(SettingsState::standard())
    }

    fn get(&self) -> SettingsState {
        self.state.get()
    }

    fn set(&self, next: SettingsState) {
        self.state.set(next);
    }

    fn reset(&self) {
        self.state.set(SettingsState::standard());
    }
}

/// Immutable ADR-001 [`UiTreeSource`] presenting live visual, accessibility, language, and
/// physical keyboard preferences inside the System Settings card (`TaskKind::Settings`).
#[derive(Clone, Copy)]
struct AccessibilitySettingsUi {
    settings: SettingsState,
}

impl AccessibilitySettingsUi {
    const fn new(settings: SettingsState) -> Self {
        Self { settings }
    }

    fn row_node(&self, item: SettingsItem, label: &str, id: u16) -> Result<UiNode, UiFault> {
        if self.settings.selected() == item {
            UiNode::action(label, id)
        } else {
            UiNode::text(label)
        }
    }
}

impl UiTreeSource for AccessibilitySettingsUi {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let visual = self.settings.visual();
        let strings = HostUiStrings::for_language(self.settings.language());
        let theme_label = PrefixedLabel::<48>::new(strings.theme_prefix, visual.theme().label());
        let scale_label =
            PrefixedLabel::<48>::new(strings.scale_prefix, visual.text_scale().label());
        let lang_label = PrefixedLabel::<48>::new(strings.language_prefix, strings.language_value);
        let kb_label = PrefixedLabel::<48>::new(
            strings.keyboard_layout_prefix,
            self.settings.keyboard().label(),
        );
        let entries = [
            (0, UiNode::heading(strings.settings_heading)?),
            (
                0,
                self.row_node(SettingsItem::Theme, theme_label.as_str(), 1)?,
            ),
            (
                0,
                self.row_node(SettingsItem::TextSize, scale_label.as_str(), 2)?,
            ),
            (
                0,
                self.row_node(SettingsItem::Language, lang_label.as_str(), 3)?,
            ),
            (
                0,
                self.row_node(SettingsItem::Keyboard, kb_label.as_str(), 4)?,
            ),
            (0, UiNode::list(strings.keyboard_heading)?),
            (1, UiNode::text(strings.key_select)?),
            (1, UiNode::text(strings.key_change)?),
            (1, UiNode::text(strings.key_shortcuts)?),
        ];
        let mut tree = UiTree::empty();
        for (depth, node) in entries {
            tree = tree.with(depth, node)?;
        }
        Ok(tree)
    }
}

/// Full bare-metal text editor session hosted in `.bss`-backed [`LocalAppHost`] (zero kernel
/// stack cost regardless of `MAX_SLOTS`).
type BareMetalTextSession = EditorSession<ClampedLens<ProseLens>, NullDiagnostics, 1024, 8>;

/// One isolated app instance hosted in [`LocalAppHost`].
#[derive(Clone, Copy)]
#[allow(clippy::large_enum_variant)]
enum LocalApp {
    Settings,
    Calculator(CalcSession<BudgetedEvaluator<ParsedEvaluator>, 4>),
    Text(BareMetalTextSession),
}

/// Fixed-capacity slot binding one [`TaskId`] to its isolated [`LocalApp`] instance.
#[derive(Clone, Copy)]
struct AppSlot {
    task_id: TaskId,
    app: LocalApp,
}

impl AppSlot {
    /// Code-free primary constructor.
    const fn new(task_id: TaskId, app: LocalApp) -> Self {
        Self { task_id, app }
    }
}

/// Replaceable in-process [`AppHost`] isolating one [`LocalApp`] instance per [`TaskId`].
///
/// Borrows its slot storage from a `.bss` [`OnceDmaSlot`] (zero kernel stack footprint) and is
/// always wrapped in [`VerifiedAppHost`] so every published [`UiTree`] traverses the ADR-001
/// frozen-page, budget, and capability gate. When `EL0` app processes arrive via `ChannelCap`,
/// this struct is deleted and replaced by an `El0AppHost` without touching [`DesktopSession`] or
/// the compositor.
struct LocalAppHost<'a, const MAX_SLOTS: usize = MAX_WORKSPACE_TASKS> {
    settings: &'a SharedSettings,
    clipboard: Clipboard,
    slots: &'a mut [Option<AppSlot>; MAX_SLOTS],
}

impl<'a, const MAX_SLOTS: usize> LocalAppHost<'a, MAX_SLOTS> {
    /// Code-free primary constructor.
    const fn new(
        settings: &'a SharedSettings,
        clipboard: Clipboard,
        slots: &'a mut [Option<AppSlot>; MAX_SLOTS],
    ) -> Self {
        Self {
            settings,
            clipboard,
            slots,
        }
    }

    /// Secondary constructor initializing empty clipboard over `.bss`-backed `slots`.
    const fn standard(
        settings: &'a SharedSettings,
        slots: &'a mut [Option<AppSlot>; MAX_SLOTS],
    ) -> Self {
        Self::new(settings, Clipboard::empty(), slots)
    }

    /// Deterministically clears every hosted app slot, clipboard, and settings (residue-free logout).
    fn reset(&mut self) {
        self.settings.reset();
        self.clipboard = Clipboard::empty();
        self.slots.fill(None);
    }

    fn broadcast_clipboard(&mut self, clipboard: Clipboard) {
        self.clipboard = clipboard;
        for slot in self.slots.iter_mut().flatten() {
            if let LocalApp::Text(session) = &mut slot.app {
                session.sync_clipboard(clipboard);
            }
        }
    }

    fn find_slot(&self, task_id: TaskId) -> Option<&AppSlot> {
        self.slots
            .iter()
            .flatten()
            .find(|slot| slot.task_id == task_id)
    }

    fn find_slot_mut(&mut self, task_id: TaskId) -> Option<&mut AppSlot> {
        self.slots
            .iter_mut()
            .flatten()
            .find(|slot| slot.task_id == task_id)
    }
}

impl<const MAX_SLOTS: usize> AppHost for LocalAppHost<'_, MAX_SLOTS> {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        let app = match kind {
            TaskKind::Settings => LocalApp::Settings,
            TaskKind::Calculator => LocalApp::Calculator(CalcSession::seeded(
                seed,
                BudgetedEvaluator::new(ParsedEvaluator::new(), 1024),
            )),
            TaskKind::Note => {
                let buf = TextBuffer::<1024>::parse(seed).unwrap_or_else(|_| TextBuffer::empty());
                let mut session = EditorSession::new(
                    buf,
                    ViewState::initial(DocumentKind::Prose),
                    ClampedLens::new(ProseLens::new()),
                    NullDiagnostics::new(),
                    DiagnosticList::empty(),
                );
                session.sync_clipboard(self.clipboard);
                session.set_language(self.settings.get().language());
                LocalApp::Text(session)
            }
            _ => return,
        };
        if let Some(existing) = self.find_slot_mut(task_id) {
            existing.app = app;
            return;
        }
        if let Some(empty) = self.slots.iter_mut().find(|slot| slot.is_none()) {
            *empty = Some(AppSlot::new(task_id, app));
        }
    }

    fn despawn(&mut self, task_id: TaskId) {
        for slot in self.slots.iter_mut() {
            if slot.is_some_and(|s| s.task_id == task_id) {
                *slot = None;
            }
        }
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        let Some(slot) = self.find_slot_mut(task_id) else {
            return false;
        };
        match &mut slot.app {
            LocalApp::Calculator(calc) => match input {
                AppInput::Action(id) => calc.apply_action(id),
                AppInput::Char('c' | 'C') => {
                    calc.clear();
                    true
                }
                AppInput::Char(ch) => calc.push_char(ch),
                AppInput::Backspace | AppInput::Delete => calc.backspace(),
                AppInput::Enter => {
                    let _ = calc.commit();
                    true
                }
                AppInput::Escape
                | AppInput::Home
                | AppInput::End
                | AppInput::ArrowUp
                | AppInput::ArrowDown
                | AppInput::ArrowLeft
                | AppInput::ArrowRight => false,
            },
            LocalApp::Text(session) => {
                let text_key = match input {
                    AppInput::Char(ch) => TextKey::Char(ch),
                    AppInput::Backspace => TextKey::Backspace,
                    AppInput::Delete => TextKey::Delete,
                    AppInput::Enter => TextKey::Enter,
                    AppInput::Escape => TextKey::Escape,
                    AppInput::Home => TextKey::Home,
                    AppInput::End => TextKey::End,
                    AppInput::ArrowUp => TextKey::Up,
                    AppInput::ArrowDown => TextKey::Down,
                    AppInput::ArrowLeft => TextKey::Left,
                    AppInput::ArrowRight => TextKey::Right,
                    AppInput::Action(action_id) => {
                        let before_clip = session.clipboard();
                        let handled =
                            EditorCommands::new(session.doc_kind()).dispatch(session, action_id);
                        let after_clip = session.clipboard();
                        if after_clip != before_clip {
                            self.broadcast_clipboard(after_clip);
                        }
                        return handled;
                    }
                };
                if let Some(action) = DualModeKeymap::new().translate(session.mode(), text_key) {
                    if matches!(action, EditorAction::Save) {
                        return false;
                    }
                    let before_clip = session.clipboard();
                    let applied = session.apply(action).is_ok();
                    let after_clip = session.clipboard();
                    if after_clip != before_clip {
                        self.broadcast_clipboard(after_clip);
                    }
                    applied
                } else {
                    false
                }
            }
            LocalApp::Settings => match input {
                AppInput::Action(1) => {
                    self.settings.set(self.settings.get().cycle_theme());
                    true
                }
                AppInput::Action(2) => {
                    self.settings.set(self.settings.get().cycle_text_scale());
                    true
                }
                AppInput::Action(3) => {
                    let next = self.settings.get().cycle_language();
                    self.settings.set(next);
                    self.set_language(next.language());
                    true
                }
                AppInput::Action(4) => {
                    self.settings.set(self.settings.get().cycle_keyboard());
                    true
                }
                _ => false,
            },
        }
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        let slot = self.find_slot(task_id)?;
        match &slot.app {
            LocalApp::Settings => Some(AccessibilitySettingsUi::new(self.settings.get()).ui_tree()),
            LocalApp::Calculator(calc) => {
                let mut copy = *calc;
                Some(copy.ui_tree())
            }
            LocalApp::Text(session) => {
                let hud = session.hud();
                Some(
                    ModeHudUi::new(TextViewportUi::new(session, DEFAULT_VIEWPORT_LINES), hud)
                        .ui_tree(),
                )
            }
        }
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        let Some(slot) = self.find_slot(task_id) else {
            return &[];
        };
        let strings = HostUiStrings::for_language(self.settings.get().language());
        match &slot.app {
            LocalApp::Text(session) => session.command_hints(),
            LocalApp::Calculator(_) => strings.calc_sheet.entries(),
            LocalApp::Settings => strings.settings_sheet.entries(),
        }
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        let strings = HostUiStrings::for_language(self.settings.get().language());
        let slot = self.find_slot(task_id)?;
        match &slot.app {
            LocalApp::Text(session) => Some(session.shortcut_sheet()),
            LocalApp::Calculator(_) => Some(strings.calc_sheet),
            LocalApp::Settings => Some(strings.settings_sheet),
        }
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        let Some(slot) = self.find_slot(task_id) else {
            return &[];
        };
        match &slot.app {
            LocalApp::Text(session) => EditorCommands::new(session.doc_kind()).specs(),
            LocalApp::Calculator(_) | LocalApp::Settings => &[],
        }
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.settings
            .set(self.settings.get().with_language(language));
        for slot in self.slots.iter_mut().flatten() {
            if let LocalApp::Text(session) = &mut slot.app {
                session.set_language(language);
            }
        }
    }
}

impl<const MAX_SLOTS: usize> TextDocumentHost for LocalAppHost<'_, MAX_SLOTS> {
    fn note_snapshot(&self, task_id: TaskId) -> Option<NoteSnapshot<'_>> {
        let slot = self.find_slot(task_id)?;
        match &slot.app {
            LocalApp::Text(session) => Some(NoteSnapshot::new(
                session.text(),
                session.mode(),
                session.doc_kind(),
                session.strings(),
            )),
            LocalApp::Calculator(_) | LocalApp::Settings => None,
        }
    }

    fn load_text(&mut self, task_id: TaskId, text: &str) -> bool {
        if !self
            .find_slot(task_id)
            .is_some_and(|slot| matches!(slot.app, LocalApp::Text(_)))
        {
            return false;
        }
        self.spawn(task_id, TaskKind::Note, text);
        true
    }
}

/// ADR-001 verified, auto-saved, ADR-002 versioned app-host stack borrowing
/// `.bss`-resident `AutoSaveHost<ChromedNoteHost>` over `&'static mut dyn
/// DesktopArchive` (zero kernel stack copies, zero per-storage monomorphization, `R15`).
type PersistedNoteHost = PersistedNotesHost<
    LocalAppHost<'static>,
    &'static mut dyn DesktopArchive,
    &'static SharedClock,
    MAX_WORKSPACE_TASKS,
>;

/// Named envelope encapsulating [`SaveChromeHost`] over [`PersistedNoteHost`] (`R15`) with
/// cohesive domain methods so callers never chain `.inner().inner()`.
struct ChromedNoteHost {
    inner: SaveChromeHost<PersistedNoteHost>,
}

impl ChromedNoteHost {
    const fn from_inner(inner: SaveChromeHost<PersistedNoteHost>) -> Self {
        Self { inner }
    }

    const fn new(persisted: PersistedNoteHost) -> Self {
        Self::from_inner(SaveChromeHost::new(persisted))
    }

    fn save_status(&self, task_id: TaskId) -> Option<SaveStatus> {
        self.inner.inner().save_status(task_id)
    }

    fn content_hash(&self, task_id: TaskId) -> Option<ContentHash> {
        self.inner.inner().content_hash(task_id)
    }

    fn note_text(&self, task_id: TaskId) -> Option<&str> {
        self.inner
            .inner()
            .inner()
            .note_snapshot(task_id)
            .map(NoteSnapshot::text)
    }

    fn catalog(&self) -> &ContentCatalog {
        self.inner.inner().catalog()
    }

    fn history(&self, task_id: TaskId) -> VersionHistory {
        self.inner.inner().history(task_id)
    }

    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        self.inner.inner_mut().add_tag(hash, tag)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        self.inner.inner_mut().remove_tag(hash, tag)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.inner.inner_mut().replace_tag(hash, from, to)
    }

    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        self.inner.inner_mut().rename(hash, title)
    }

    fn open_saved_note<const CAP: usize>(
        &mut self,
        task_id: TaskId,
        hash: ContentHash,
    ) -> Result<(), DocumentStoreFault> {
        self.inner.inner_mut().open_saved_note::<CAP>(task_id, hash)
    }

    fn reset_notes(&mut self) {
        let persisted = self.inner.inner_mut();
        persisted.clear_bindings();
        persisted.inner_mut().reset();
    }
}

impl AppHost for ChromedNoteHost {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        self.inner.spawn(task_id, kind, seed);
    }

    fn despawn(&mut self, task_id: TaskId) {
        self.inner.despawn(task_id);
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        self.inner.deliver(task_id, input)
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        self.inner.ui_tree(task_id)
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        self.inner.command_hints(task_id)
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        self.inner.shortcut_sheet(task_id)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        self.inner.commands(task_id)
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.inner.set_language(language);
    }

    fn auto_save(&mut self, task_id: TaskId, now_ms: u64) -> bool {
        self.inner.auto_save(task_id, now_ms)
    }
}

type AutoSavedHost = AutoSaveHost<ChromedNoteHost, &'static SharedClock, MAX_WORKSPACE_TASKS>;

/// Encapsulated desktop app-host facade hiding persistence and UI verification behind domain
/// operations while always enforcing [`VerifiedAppHost`] on every published [`UiTree`].
struct HostedApps<'a> {
    host: &'a mut AutoSavedHost,
    settings: &'static SharedSettings,
    library: LibraryBrowser,
    body_search: StoreBodySearch,
}

impl<'a> HostedApps<'a> {
    const fn new(
        host: &'a mut AutoSavedHost,
        settings: &'static SharedSettings,
        library: LibraryBrowser,
        body_search: StoreBodySearch,
    ) -> Self {
        Self {
            host,
            settings,
            library,
            body_search,
        }
    }

    const fn declarative_default(
        host: &'a mut AutoSavedHost,
        settings: &'static SharedSettings,
        body_search: StoreBodySearch,
    ) -> Self {
        Self::new(host, settings, LibraryBrowser::empty(), body_search)
    }

    fn body_search(&self) -> &dyn ContentBodySearch {
        &self.body_search
    }

    fn verify_tree(raw: Result<UiTree, UiFault>) -> Result<UiTree, UiFault> {
        VerifiedAppHost::declarative_default(()).verify_tree(raw)
    }

    fn language(&self) -> LanguageTag {
        self.settings.get().language()
    }

    fn save_status(&self, task_id: TaskId) -> Option<SaveStatus> {
        self.host.inner().save_status(task_id)
    }

    fn content_hash(&self, task_id: TaskId) -> Option<ContentHash> {
        self.host.inner().content_hash(task_id)
    }

    fn open_task_for_hash(&self, workspace: &Workspace, hash: ContentHash) -> Option<TaskId> {
        workspace
            .tasks()
            .map(|task| task.id())
            .find(|&id| self.content_hash(id) == Some(hash))
    }

    fn note_text(&self, task_id: TaskId) -> Option<&str> {
        self.host.inner().note_text(task_id)
    }

    fn take_pending_open(&mut self) -> Option<ContentOpenRequest> {
        self.library.take_pending_open()
    }

    fn reset_session(&mut self) {
        self.library = LibraryBrowser::empty();
        self.host.clear_pending();
        self.host.inner_mut().reset_notes();
    }

    fn catalog(&self) -> &ContentCatalog {
        self.host.inner().catalog()
    }

    fn history(&self, task_id: TaskId) -> VersionHistory {
        self.host.inner().history(task_id)
    }

    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        self.host.inner_mut().add_tag(hash, tag)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        self.host.inner_mut().remove_tag(hash, tag)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.host.inner_mut().replace_tag(hash, from, to)
    }

    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        self.host.inner_mut().rename(hash, title)
    }

    fn content_target(&self, task_id: TaskId) -> Option<ContentTarget> {
        if let Some(hash) = self
            .content_hash(task_id)
            .filter(|&hash| self.catalog().get(hash).is_some())
        {
            return Some(ContentTarget::Saved(hash));
        }
        self.save_status(task_id)
            .map(|_| ContentTarget::Draft(task_id.raw()))
    }

    fn resolve_target_hash(
        &mut self,
        target: ContentTarget,
        fallback: ErrorNoticeKind,
    ) -> Result<ContentHash, ErrorNoticeKind> {
        match target {
            ContentTarget::Saved(hash) => Ok(hash),
            ContentTarget::Draft(raw_id) => {
                let id = TaskId::new(raw_id);
                if let Some(hash) = self.content_hash(id) {
                    return Ok(hash);
                }
                let save_action = self
                    .commands(id)
                    .iter()
                    .find_map(|spec| {
                        matches!(spec.text(), CommandText::Verb(StandardVerb::Save))
                            .then_some(spec.action_id())
                    })
                    .ok_or(fallback)?;
                let _ = self.deliver(id, AppInput::Action(save_action));
                if let Some(hash) = self.content_hash(id) {
                    return Ok(hash);
                }
                if let Some(SaveStatus::Failed(fault)) = self.save_status(id) {
                    return Err(StorageErrorNotice::from_document(fault, fallback).kind());
                }
                Err(fallback)
            }
        }
    }

    fn card_tags(&self, task_id: TaskId) -> CardTags {
        if let Some(rec) = self
            .content_hash(task_id)
            .and_then(|hash| self.catalog().get(hash))
        {
            return CardTags::saved(rec.tags());
        }
        if self.save_status(task_id).is_some() {
            return CardTags::saved(core::iter::empty());
        }
        CardTags::transient()
    }

    fn saved_title(&self, task_id: TaskId) -> Option<&str> {
        self.content_hash(task_id)
            .and_then(|hash| self.catalog().get(hash))
            .map(|rec| rec.title().as_str())
    }

    fn open_saved_note<const CAP: usize>(
        &mut self,
        task_id: TaskId,
        hash: ContentHash,
    ) -> Result<(), DocumentStoreFault> {
        self.host.inner_mut().open_saved_note::<CAP>(task_id, hash)
    }

    fn flush_task(&mut self, task_id: TaskId) -> bool {
        self.host.flush_task(task_id)
    }

    fn flush_all(&mut self) -> bool {
        self.host.flush_all()
    }

    fn tick(&mut self) -> bool {
        self.host.tick()
    }
}

impl AppHost for HostedApps<'_> {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        if kind == TaskKind::Library {
            self.library.attach(task_id);
            return;
        }
        self.host.spawn(task_id, kind, seed);
    }

    fn despawn(&mut self, task_id: TaskId) {
        if self.library.owns(task_id) {
            self.library.detach(task_id);
            return;
        }
        self.host.despawn(task_id);
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        if self.library.owns(task_id) {
            let action = self
                .library
                .handle_input(input, self.host.inner().catalog());
            return match action {
                LibraryAction::Unchanged => false,
                LibraryAction::Changed => true,
                LibraryAction::AddTag(hash, tag) => {
                    let notice = match self.add_tag(hash, tag) {
                        Ok(()) => LibraryNotice::TagAdded,
                        Err(CatalogFault::TooManyTags) => LibraryNotice::TagsFull,
                        Err(CatalogFault::ReadOnly) => LibraryNotice::ReadOnly,
                        Err(_) => LibraryNotice::TagInvalid,
                    };
                    self.library.set_notice(notice);
                    true
                }
                LibraryAction::RemoveTag(hash, tag) => {
                    let notice = match self.remove_tag(hash, tag) {
                        Ok(true) => LibraryNotice::TagRemoved,
                        Ok(false) => LibraryNotice::None,
                        Err(CatalogFault::ReadOnly) => LibraryNotice::ReadOnly,
                        Err(_) => LibraryNotice::None,
                    };
                    self.library.set_notice(notice);
                    true
                }
            };
        }
        self.host.deliver(task_id, input)
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        if self.library.owns(task_id) {
            let mut source = ContentLibraryUi::new(self.catalog(), &self.library, self.language());
            return Some(Self::verify_tree(source.ui_tree()));
        }
        self.host.ui_tree(task_id).map(Self::verify_tree)
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        if self.library.owns(task_id) {
            return LibraryUiStrings::for_language(self.language())
                .sheet
                .entries();
        }
        self.host.command_hints(task_id)
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        if self.library.owns(task_id) {
            return Some(LibraryUiStrings::for_language(self.language()).sheet);
        }
        self.host.shortcut_sheet(task_id)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        if self.library.owns(task_id) {
            return &[];
        }
        self.host.commands(task_id)
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.host.set_language(language);
    }

    fn auto_save(&mut self, task_id: TaskId, now_ms: u64) -> bool {
        if self.library.owns(task_id) {
            return false;
        }
        self.host.auto_save(task_id, now_ms)
    }
}

/// Hardware-blind desktop session combining unmodified `badger-workspace`, `badger-intent`,
/// and `badger-compositor` under Badger OS's uniform navigation model (strictly 5 cohesive
/// attributes; app host storage lives in `.bss` via [`HostedApps`]).
struct DesktopSession {
    workspace: Workspace,
    nav: NavCursor,
    intent: IntentSurface,
    error_modal: ErrorModalState,
    settings: &'static SharedSettings,
}

impl DesktopSession {
    /// Code-free primary constructor.
    const fn new(
        workspace: Workspace,
        nav: NavCursor,
        intent: IntentSurface,
        settings: &'static SharedSettings,
    ) -> Self {
        Self {
            workspace,
            nav,
            intent,
            error_modal: ErrorModalState::Closed,
            settings,
        }
    }

    const fn error_modal(&self) -> ErrorModalState {
        self.error_modal
    }

    fn show_error(&mut self, kind: ErrorNoticeKind) {
        self.error_modal = ErrorModalState::open(kind);
    }

    fn dismiss_error(&mut self) -> bool {
        if self.error_modal.is_open() {
            self.error_modal = ErrorModalState::Closed;
            true
        } else {
            false
        }
    }

    /// Secondary constructor seeding a Calm Light workspace with live background tasks at `focus`.
    fn seeded_with_focus(focus: DesktopFocus, settings: &'static SharedSettings) -> Self {
        let mut workspace = Workspace::new();
        let _ = workspace.open_task(
            TaskKind::Spreadsheet,
            "Budget Q4",
            "Monthly expenses & totals",
            TaskStatus::Idle,
            true,
        );
        let _ = workspace.open_task(
            TaskKind::BackgroundJob,
            "Build Badger OS",
            "cargo xtask build",
            TaskStatus::InProgress { done: 4, total: 5 },
            false,
        );
        let _ = workspace.open_task(
            TaskKind::BackgroundJob,
            "Sync Realm",
            "Waiting for confirmation",
            TaskStatus::PendingInput,
            false,
        );
        let rail_peek = RailPeek::seeded(&workspace, DEFAULT_RAIL_PEEK_MS);
        let inline = InlineAnswerLookup::new(Intents::new(), BudgetedCalcAnswer::new(1024));
        Self::new(
            workspace,
            NavCursor::new(focus, 0, rail_peek),
            IntentSurface::new(StickyIntentLookup::new(inline), IntentBar::empty()),
            settings,
        )
    }

    /// Secondary constructor seeding a Calm Light workspace in [`DesktopFocus::App`] for boot self-tests.
    fn seeded(settings: &'static SharedSettings) -> Self {
        Self::seeded_with_focus(DesktopFocus::App, settings)
    }

    fn observe_peek(&mut self, now_ms: u64) -> bool {
        self.nav.observe_peek(&self.workspace, now_ms)
    }

    fn is_settings_focused(&self) -> bool {
        self.workspace
            .focused_id()
            .and_then(|id| self.workspace.tasks().find(|task| task.id() == id))
            .is_some_and(|task| task.kind() == TaskKind::Settings)
    }

    fn visible_stage_ids(&self) -> [Option<TaskId>; 2] {
        match self.workspace.layout() {
            WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id) => [Some(id), None],
            WorkspaceLayout::Split { left, right, .. } => [Some(left), Some(right)],
            WorkspaceLayout::Empty => [None, None],
        }
    }

    fn focused_header_layout(
        &self,
        metrics: &DesktopLayoutMetrics,
        apps: &HostedApps<'_>,
    ) -> HeaderLayout {
        let Some(id) = self.workspace.focused_id() else {
            return HeaderLayout::empty();
        };
        let Some(header) = CardBody::header_for_task(&self.workspace, metrics, id) else {
            return HeaderLayout::empty();
        };
        let Some(task) = self.workspace.task(id) else {
            return HeaderLayout::empty();
        };
        let tags = apps.card_tags(id);
        if !tags.is_saved() {
            return HeaderLayout::empty();
        }
        let theme = self.settings.get().visual().resolved_theme();
        let font = theme.body_font();
        let meta_w = apps
            .ui_tree(id)
            .and_then(Result::ok)
            .and_then(|tree| {
                tree.elements().find_map(|el| match el.node() {
                    UiNode::HeaderMeta(meta) => Some(font.measure_width(meta.as_str())),
                    _ => None,
                })
            })
            .unwrap_or(0);
        let strings = DesktopStrings::for_language(self.settings.get().language());
        HeaderLayout::compute(
            header,
            task.title(),
            tags,
            meta_w,
            strings.add_tag_label(),
            font,
        )
    }

    fn sync_focused_title(&mut self, apps: &HostedApps<'_>) {
        if let Some(id) = self.workspace.focused_id() {
            if let Some(saved_title) = apps.saved_title(id) {
                self.workspace.rename_task(id, saved_title);
            }
        }
    }

    fn activate_header_item(&mut self, item: HeaderItem, apps: &HostedApps<'_>) -> bool {
        let Some(id) = self.workspace.focused_id() else {
            return false;
        };
        let tags = apps.card_tags(id);
        if !tags.is_saved() {
            return false;
        }
        let title = self.workspace.task(id).map_or("", |task| task.title());
        let origin = SearchOrigin::for_header_item(item.clamped(tags.len()), tags);
        self.intent.open_with(origin, title);
        self.nav.focus_search();
        true
    }

    fn handle_app_input(
        &mut self,
        event: InputEvent,
        metrics: &DesktopLayoutMetrics,
        apps: &mut HostedApps<'_>,
    ) -> bool {
        if self.effective_search().is_open() {
            return false;
        }
        let app_focused = self.nav.is_app_focused();
        match event {
            InputEvent::PointerClick { x, y } => {
                let mut focused_changed = false;
                if let Some(target_slot) = match metrics.hit_region(x, y, false) {
                    HitRegion::PrimaryCard | HitRegion::PrimaryResizeGrip => Some(SplitSlot::Left),
                    HitRegion::SplitRightCard | HitRegion::SplitRightResizeGrip => {
                        Some(SplitSlot::Right)
                    }
                    _ => None,
                } {
                    if self.workspace.active_split_slot().is_some()
                        && self.workspace.focus_split_slot(target_slot)
                    {
                        self.nav.sync_rail(&self.workspace);
                        focused_changed = true;
                    }
                    // Let CardHeaderPointerControls handle clicks on interactive header slots.
                    if self
                        .focused_header_layout(metrics, apps)
                        .item_at(x, y)
                        .is_some()
                    {
                        return false;
                    }
                    if !self.nav.is_app_focused() {
                        self.nav.focus_app();
                        focused_changed = true;
                    }
                }
                let scale = self.settings.get().visual().text_scale();
                for task_id in self.visible_stage_ids().into_iter().flatten() {
                    let Some(body) = CardBody::for_task(&self.workspace, metrics, scale, task_id)
                    else {
                        continue;
                    };
                    if !body.contains(x, y) {
                        continue;
                    }
                    let Some(Ok(tree)) = apps.ui_tree(task_id) else {
                        continue;
                    };
                    let rects = ResponsiveSplitLayout::new(
                        UiLayout::with_scale(&tree, body, scale),
                        &tree,
                        body,
                        scale,
                    )
                    .rects();
                    for (i, element) in tree.elements().enumerate() {
                        if let UiNode::Action { action, .. } = element.node() {
                            if rects.get(i).is_some_and(|r| r.contains(x, y)) {
                                return apps.deliver(task_id, AppInput::Action(action))
                                    || focused_changed;
                            }
                        }
                    }
                }
                focused_changed
            }
            InputEvent::Key(stroke) if app_focused && stroke.modifiers().is_plain() => {
                let Some(id) = self.workspace.focused_id() else {
                    return false;
                };
                if let Some(ch) = stroke.text() {
                    return apps.deliver(id, AppInput::Char(ch));
                }
                let app_key = match stroke.code() {
                    KeyCode::Backspace => Some(AppInput::Backspace),
                    KeyCode::Delete => Some(AppInput::Delete),
                    KeyCode::Enter => Some(AppInput::Enter),
                    KeyCode::Escape => Some(AppInput::Escape),
                    KeyCode::Home => Some(AppInput::Home),
                    KeyCode::End => Some(AppInput::End),
                    KeyCode::ArrowUp => Some(AppInput::ArrowUp),
                    KeyCode::ArrowDown => Some(AppInput::ArrowDown),
                    KeyCode::ArrowLeft => Some(AppInput::ArrowLeft),
                    KeyCode::ArrowRight => Some(AppInput::ArrowRight),
                    _ => None,
                };
                app_key.is_some_and(|key| apps.deliver(id, key))
            }
            _ => false,
        }
    }

    fn effective_search(&self) -> EffectiveSearchVisibility {
        EffectiveSearchVisibility::new(
            self.nav.search_visibility(),
            self.workspace.focused_id().is_none(),
        )
    }

    const fn nav_focus(&self) -> NavFocus {
        self.nav.nav_focus()
    }

    const fn rail_selected(&self) -> usize {
        self.nav.rail_selected()
    }

    const fn layout(&self) -> WorkspaceLayout {
        self.workspace.layout()
    }

    fn apply(
        &mut self,
        event: InputEvent,
        geometry: DisplayGeometry,
        apps: &mut HostedApps<'_>,
    ) -> DesktopOutcome {
        let metrics =
            DesktopLayoutMetrics::compute(geometry.width(), geometry.height(), &self.workspace);
        let power = self.nav.power_modal_state();
        let error_modal = self.error_modal;
        let popup_open = self.nav.shortcut_popup_origin().is_some();
        if power.is_open() || error_modal.is_open() || popup_open {
            let popup = ShortcutPopupControls::new(AbsentControls::new(), popup_open);
            let error = ErrorModalControls::new(&popup as &dyn DesktopControls, error_modal);
            let modal = PowerModalControls::new(&error as &dyn DesktopControls, power);
            let modal_controls =
                PowerModalPointerControls::new(&modal as &dyn DesktopControls, power, metrics);
            let Some(command) = modal_controls.command(self.nav.nav_focus(), event) else {
                return DesktopOutcome::Unchanged;
            };
            return self.execute(command, apps);
        }

        let before_lang = self.settings.get().language();
        if self.handle_app_input(event, &metrics, apps) {
            let after_lang = self.settings.get().language();
            if after_lang != before_lang {
                self.sync_language(after_lang, apps);
            }
            if let Some(SaveStatus::Failed(fault)) = self
                .workspace
                .focused_id()
                .and_then(|id| apps.save_status(id))
            {
                self.show_error(
                    StorageErrorNotice::from_document(fault, ErrorNoticeKind::SaveFailed).kind(),
                );
            }
            self.sync_focused_title(apps);
            if let Some(req) = apps.take_pending_open() {
                self.open_content_request(req, apps);
            }
            return DesktopOutcome::Changed;
        }

        let search = self.effective_search();
        let header_layout = if search.is_open() {
            HeaderLayout::empty()
        } else {
            self.focused_header_layout(&metrics, apps)
        };
        let app_ready = self.nav.is_app_focused() && !search.is_open();
        let keys = DesktopKeyControls::new(search.resolved());
        let split = SplitFocusControls::new(
            &keys as &dyn DesktopControls,
            app_ready && self.workspace.active_split_slot().is_some(),
        );
        let settings_ctrl = SettingsControls::new(
            &split as &dyn DesktopControls,
            app_ready && self.is_settings_focused(),
        );
        let pointer = PointerControls::new(
            &settings_ctrl as &dyn DesktopControls,
            metrics,
            search.is_open(),
        );
        let header_ptr = CardHeaderPointerControls::new(
            &pointer as &dyn DesktopControls,
            header_layout,
            search.is_open(),
        );
        let controls = ShortcutPopupControls::new(&header_ptr as &dyn DesktopControls, false);
        let Some(command) = controls.command(self.nav.nav_focus(), event) else {
            return DesktopOutcome::Unchanged;
        };
        self.execute(command, apps)
    }

    fn open_content_request(&mut self, req: ContentOpenRequest, apps: &mut HostedApps<'_>) {
        if let Some(existing) = apps.open_task_for_hash(&self.workspace, req.hash) {
            let _ = self.workspace.focus_task(existing);
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
            return;
        }
        let task_kind = match req.kind {
            ContentKind::Spreadsheet => TaskKind::Spreadsheet,
            _ => TaskKind::Note,
        };
        if let Ok(id) =
            self.workspace
                .open_task(task_kind, req.title.as_str(), "", TaskStatus::Idle, true)
        {
            apps.spawn(id, task_kind, "");
            if task_kind == TaskKind::Note {
                if let Err(fault) = apps.open_saved_note::<1024>(id, req.hash) {
                    self.show_error(
                        StorageErrorNotice::from_document(fault, ErrorNoticeKind::OpenFailed)
                            .kind(),
                    );
                }
            }
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
        }
    }

    fn sync_language(&mut self, language: LanguageTag, apps: &mut HostedApps<'_>) {
        self.intent.set_language(language);
        apps.set_language(language);
    }

    fn execute(&mut self, command: DesktopCommand, apps: &mut HostedApps<'_>) -> DesktopOutcome {
        let before_focused = self.workspace.focused_id();
        let outcome = match command {
            DesktopCommand::StepTaskRail(direction) => {
                DesktopOutcome::from_changed(self.step_task_rail(direction))
            }
            DesktopCommand::OpenPickedTask => {
                DesktopOutcome::from_changed(self.focus_task_at(self.nav.rail_selected()))
            }
            DesktopCommand::CancelTaskRailPreview => {
                DesktopOutcome::from_changed(self.cancel_task_rail_preview())
            }
            DesktopCommand::ClosePickedTask => {
                DesktopOutcome::from_changed(self.close_task_at(self.nav.rail_selected(), apps))
            }
            DesktopCommand::CloseFocusedTask => {
                DesktopOutcome::from_changed(self.close_focused_task(apps))
            }
            DesktopCommand::StepProposal(direction) => DesktopOutcome::from_changed(
                self.intent.step_selection(&self.workspace, apps, direction),
            ),
            DesktopCommand::OpenSearch => {
                self.intent.clear();
                self.nav.focus_search();
                DesktopOutcome::Changed
            }
            DesktopCommand::TypeSearchChar(ch) => {
                DesktopOutcome::from_changed(self.intent.push_char(ch))
            }
            DesktopCommand::BackspaceSearch => DesktopOutcome::from_changed(self.intent.pop()),
            DesktopCommand::ConfirmSearch => {
                let mut visual = self.settings.get().visual();
                let outcome = self.intent.confirm(&mut self.workspace, &mut visual, apps);
                self.settings.set(self.settings.get().with_visual(visual));
                let mut keep_search_open = false;
                let spawned = match outcome {
                    ProposalOutcome::Spawned(id) => Some((id, None)),
                    ProposalOutcome::OpenedContent(id, hash) => Some((id, Some(hash))),
                    ProposalOutcome::PrefillSearch(_) => {
                        keep_search_open = true;
                        None
                    }
                    ProposalOutcome::Failed(kind) => {
                        self.show_error(kind);
                        None
                    }
                    ProposalOutcome::Done => None,
                };
                if let Some((spawn_id, opened_content)) = spawned {
                    let task_spawn =
                        self.workspace
                            .tasks()
                            .find(|t| t.id() == spawn_id)
                            .map(|task| {
                                let detail = task.detail();
                                let mut end = detail.len().min(64);
                                while !detail.is_char_boundary(end) {
                                    end -= 1;
                                }
                                let mut seed = [0u8; 64];
                                seed[..end].copy_from_slice(&detail.as_bytes()[..end]);
                                (task.id(), task.kind(), seed, end)
                            });
                    if let Some((id, kind, seed, end)) = task_spawn {
                        let seed_str = core::str::from_utf8(&seed[..end]).unwrap_or("");
                        apps.spawn(id, kind, seed_str);
                        if let Some(hash) = opened_content {
                            if let Err(fault) = apps.open_saved_note::<1024>(id, hash) {
                                self.show_error(
                                    StorageErrorNotice::from_document(
                                        fault,
                                        ErrorNoticeKind::OpenFailed,
                                    )
                                    .kind(),
                                );
                            }
                        }
                    }
                }
                self.sync_focused_title(apps);
                self.nav.sync_rail(&self.workspace);
                if keep_search_open {
                    self.nav.focus_search();
                } else {
                    self.nav.focus_app();
                }
                DesktopOutcome::Changed
            }
            DesktopCommand::Dismiss => {
                DesktopOutcome::from_changed(if self.effective_search().is_open() {
                    self.intent.clear();
                    self.nav.focus_app();
                    true
                } else if self.nav.is_status_pill() || self.nav.is_card_header() {
                    self.nav.focus_app();
                    true
                } else if self.workspace.is_fullscreen() {
                    let _ = self.workspace.toggle_fullscreen();
                    true
                } else {
                    false
                })
            }
            DesktopCommand::ToggleFullscreen => {
                let changed = if self.workspace.toggle_fullscreen().is_ok() {
                    if self.workspace.is_fullscreen() && self.nav.is_status_pill() {
                        self.nav.focus_app();
                    }
                    true
                } else {
                    false
                };
                DesktopOutcome::from_changed(changed)
            }
            DesktopCommand::ToggleSplit => DesktopOutcome::from_changed(self.handle_toggle_split()),
            DesktopCommand::CycleRailMode => {
                let next = self.workspace.toggle_rail();
                if next == RailMode::Hidden && self.nav.is_task_rail() {
                    self.nav.focus_app();
                }
                DesktopOutcome::Changed
            }
            DesktopCommand::JumpAttention => {
                self.nav.clear_rail_session();
                DesktopOutcome::from_changed(self.workspace.jump_next_attention().is_some())
            }
            DesktopCommand::JumpTaskIndex(idx) => {
                DesktopOutcome::from_changed(self.focus_task_at(idx))
            }
            DesktopCommand::FocusTaskRail => {
                if self.workspace.is_fullscreen() {
                    let _ = self.workspace.toggle_fullscreen();
                }
                if self.workspace.rail_mode() == RailMode::Hidden {
                    self.workspace.set_rail_mode(RailMode::Expanded);
                }
                self.nav.focus_task_rail(&self.workspace);
                DesktopOutcome::Changed
            }
            DesktopCommand::FocusApp => {
                if self.nav.is_split_picker_active() {
                    return DesktopOutcome::from_changed(self.commit_split_picker(None));
                }
                self.nav.focus_app();
                DesktopOutcome::Changed
            }
            DesktopCommand::ToggleSplitFocus => {
                DesktopOutcome::from_changed(self.toggle_split_focus())
            }
            DesktopCommand::FocusStatusPill => {
                if self.workspace.is_fullscreen() {
                    let _ = self.workspace.toggle_fullscreen();
                }
                self.nav.focus_status_pill();
                DesktopOutcome::Changed
            }
            DesktopCommand::OpenSettings => {
                DesktopOutcome::from_changed(self.open_settings_app(apps))
            }
            DesktopCommand::StepSettings(direction) => {
                self.settings.set(self.settings.get().step(direction));
                DesktopOutcome::Changed
            }
            DesktopCommand::ToggleSelectedSetting => {
                let before_lang = self.settings.get().language();
                let next = self.settings.get().toggle_selected();
                self.settings.set(next);
                if next.language() != before_lang {
                    self.sync_language(next.language(), apps);
                }
                DesktopOutcome::Changed
            }
            DesktopCommand::CycleTheme => {
                self.settings.set(self.settings.get().cycle_theme());
                DesktopOutcome::Changed
            }
            DesktopCommand::CycleTextScale => {
                self.settings.set(self.settings.get().cycle_text_scale());
                DesktopOutcome::Changed
            }
            DesktopCommand::CycleLanguage => {
                let next = self.settings.get().cycle_language();
                self.settings.set(next);
                self.sync_language(next.language(), apps);
                DesktopOutcome::Changed
            }
            DesktopCommand::StepStatusPill(direction) => {
                DesktopOutcome::from_changed(self.nav.step_pill(direction))
            }
            DesktopCommand::ConfirmStatusPill => {
                self.execute(self.nav.pill_action().command(), apps)
            }
            DesktopCommand::OpenPowerModal => {
                DesktopOutcome::from_changed(self.nav.open_power_modal())
            }
            DesktopCommand::StepPowerModal(direction) => {
                DesktopOutcome::from_changed(self.nav.step_power_modal(direction))
            }
            DesktopCommand::ConfirmPowerModal => {
                let Some(action) = self.nav.confirm_power_modal() else {
                    return DesktopOutcome::Unchanged;
                };
                self.resolve_power_action(action, apps)
            }
            DesktopCommand::DismissPowerModal => {
                DesktopOutcome::from_changed(self.nav.dismiss_power_modal())
            }
            DesktopCommand::SelectPowerAction(action) => {
                self.nav.close_power_modal();
                self.resolve_power_action(action, apps)
            }
            DesktopCommand::OpenShortcutPopup => {
                DesktopOutcome::from_changed(self.nav.open_shortcut_popup())
            }
            DesktopCommand::DismissShortcutPopup => {
                DesktopOutcome::from_changed(self.nav.dismiss_shortcut_popup())
            }
            DesktopCommand::DismissErrorModal => DesktopOutcome::from_changed(self.dismiss_error()),
            DesktopCommand::FocusCardHeader => {
                let can_focus = self
                    .workspace
                    .focused_id()
                    .is_some_and(|id| apps.card_tags(id).is_saved());
                if can_focus {
                    self.nav.focus_card_header();
                    DesktopOutcome::Changed
                } else {
                    DesktopOutcome::Unchanged
                }
            }
            DesktopCommand::StepCardHeader(direction) => {
                let tag_count = self
                    .workspace
                    .focused_id()
                    .map_or(0, |id| apps.card_tags(id).len());
                DesktopOutcome::from_changed(self.nav.step_card_header(direction, tag_count))
            }
            DesktopCommand::ConfirmCardHeader => DesktopOutcome::from_changed(
                self.activate_header_item(self.nav.header_item(), apps),
            ),
            DesktopCommand::ActivateHeaderItem(item) => {
                DesktopOutcome::from_changed(self.activate_header_item(item, apps))
            }
            DesktopCommand::ResizeFocused { dw, dh } => {
                DesktopOutcome::from_changed(self.workspace.resize_focused(dw, dh))
            }
        };
        if let Some(prev) = before_focused {
            if self.workspace.focused_id() != Some(prev) {
                let _ = apps.flush_task(prev);
            }
        }
        outcome
    }

    fn resolve_power_action(
        &mut self,
        action: PowerAction,
        apps: &mut HostedApps<'_>,
    ) -> DesktopOutcome {
        match action {
            PowerAction::Cancel => DesktopOutcome::Changed,
            PowerAction::LogOut => {
                let _ = apps.flush_all();
                while let Some(closed) = self.workspace.close_focused() {
                    apps.despawn(closed);
                }
                DesktopOutcome::LogOut
            }
            PowerAction::Restart => {
                let _ = apps.flush_all();
                DesktopOutcome::Power(PowerTransition::Restart)
            }
            PowerAction::ShutDown => {
                let _ = apps.flush_all();
                DesktopOutcome::Power(PowerTransition::PowerOff)
            }
        }
    }

    fn open_settings_app(&mut self, apps: &mut HostedApps<'_>) -> bool {
        let existing = self
            .workspace
            .tasks()
            .find(|task| task.kind() == TaskKind::Settings)
            .map(|task| task.id());
        let opened = match existing {
            Some(id) => self.workspace.focus_task(id).is_ok(),
            None => match self.workspace.open_task(
                TaskKind::Settings,
                "System Settings",
                "Protected Settings Broker",
                TaskStatus::Idle,
                true,
            ) {
                Ok(id) => {
                    apps.spawn(id, TaskKind::Settings, "");
                    true
                }
                Err(_) => false,
            },
        };
        if opened {
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
        }
        opened
    }

    fn toggle_split_focus(&mut self) -> bool {
        let Some(slot) = self.workspace.active_split_slot() else {
            return false;
        };
        let changed = self.workspace.focus_split_slot(slot.opposite());
        if changed {
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
        }
        changed
    }

    fn handle_toggle_split(&mut self) -> bool {
        if self.nav.is_split_picker_active() {
            return self.commit_split_picker(None);
        }
        // In modeless App focus on a single task, Alt+T starts the Live-Split-Picker so the
        // user can pick ANY partner task (even non-adjacent) with W/S or 1-9.
        if self.nav.is_app_focused() {
            if let WorkspaceLayout::SingleFocus(anchor_id)
            | WorkspaceLayout::Fullscreen(anchor_id) = self.workspace.layout()
            {
                return self.start_split_picker(anchor_id);
            }
        }
        self.workspace.toggle_split().is_ok()
    }

    fn start_split_picker(&mut self, anchor_id: TaskId) -> bool {
        let count = self.workspace.tasks().count();
        if count < 2 {
            return false;
        }
        let anchor_idx = self
            .workspace
            .tasks()
            .position(|t| t.id() == anchor_id)
            .unwrap_or(0);
        let partner_idx = (anchor_idx + 1) % count;
        let Some(partner_id) = self.workspace.tasks().nth(partner_idx).map(|t| t.id()) else {
            return false;
        };
        let rail_was_hidden = self.workspace.rail_mode() == RailMode::Hidden;
        if rail_was_hidden {
            self.workspace.set_rail_mode(RailMode::Expanded);
        }
        self.nav.begin_split_picker(anchor_id, rail_was_hidden);
        self.nav.set_rail_selected(partner_idx);
        self.workspace
            .focus_pair(anchor_id, partner_id, SplitSlot::Right)
            .is_ok()
    }

    fn step_split_picker(&mut self, direction: VerticalDirection) -> bool {
        let Some(anchor_id) = self.nav.split_picker_anchor() else {
            return false;
        };
        let count = self.workspace.tasks().count();
        if count < 2 {
            return false;
        }
        // Step through rail tasks, skipping the pinned left anchor task.
        for _ in 0..count {
            if !self.nav.step_rail(&self.workspace, direction) {
                return false;
            }
            let cand = self
                .workspace
                .tasks()
                .nth(self.nav.rail_selected())
                .map(|t| t.id());
            if let Some(partner_id) = cand {
                if partner_id != anchor_id {
                    let _ = self
                        .workspace
                        .focus_pair(anchor_id, partner_id, SplitSlot::Right);
                    return true;
                }
            }
        }
        false
    }

    fn commit_split_picker(&mut self, explicit_partner: Option<TaskId>) -> bool {
        let Some(picker) = self.nav.take_split_picker() else {
            return false;
        };
        let partner = explicit_partner.or_else(|| {
            self.workspace
                .tasks()
                .nth(self.nav.rail_selected())
                .map(|t| t.id())
        });
        if let Some(partner_id) = partner.filter(|&id| id != picker.anchor_id) {
            let _ = self
                .workspace
                .focus_pair(picker.anchor_id, partner_id, SplitSlot::Left);
        } else {
            let _ = self.workspace.focus_single(picker.anchor_id);
        }
        if picker.rail_was_hidden {
            self.workspace.set_rail_mode(RailMode::Hidden);
        }
        self.nav.sync_rail(&self.workspace);
        self.nav.focus_app();
        true
    }

    fn step_task_rail(&mut self, direction: VerticalDirection) -> bool {
        if self.nav.is_split_picker_active() {
            return self.step_split_picker(direction);
        }
        self.nav.capture_rail_preview(&self.workspace);
        if !self.nav.step_rail(&self.workspace, direction) {
            return false;
        }
        let target = self
            .workspace
            .tasks()
            .nth(self.nav.rail_selected())
            .map(|t| t.id());
        if let Some(id) = target {
            match self.nav.rail_preview_origin() {
                Some(origin) => origin.preview(&mut self.workspace, id),
                None => {
                    let _ = self.workspace.focus_task(id);
                }
            }
        }
        true
    }

    fn cancel_task_rail_preview(&mut self) -> bool {
        if let Some(picker) = self.nav.take_split_picker() {
            let _ = self.workspace.focus_single(picker.anchor_id);
            if picker.rail_was_hidden {
                self.workspace.set_rail_mode(RailMode::Hidden);
            }
            self.nav.sync_rail(&self.workspace);
            self.nav.focus_app();
            return true;
        }
        if let Some(origin) = self.nav.take_rail_preview() {
            origin.restore(&mut self.workspace);
        }
        self.nav.sync_rail(&self.workspace);
        self.nav.focus_app();
        true
    }

    fn focus_task_at(&mut self, idx: usize) -> bool {
        if self.nav.is_split_picker_active() {
            let picked = self.workspace.tasks().nth(idx).map(|t| t.id());
            if picked.is_some() && picked != self.nav.split_picker_anchor() {
                return self.commit_split_picker(picked);
            }
            return false;
        }
        let target = self.workspace.tasks().nth(idx).map(|t| t.id());
        if let Some(id) = target {
            match self.nav.rail_preview_origin() {
                Some(origin) => origin.preview(&mut self.workspace, id),
                None => {
                    let _ = self.workspace.focus_task(id);
                }
            }
            self.nav.set_rail_selected(idx);
            self.nav.focus_app();
            true
        } else {
            false
        }
    }

    fn close_task_at(&mut self, idx: usize, apps: &mut HostedApps<'_>) -> bool {
        let target = self.workspace.tasks().nth(idx).map(|t| t.id());
        let Some(id) = target else {
            return false;
        };
        if self.workspace.close_task(id).is_err() {
            return false;
        }
        if self
            .nav
            .rail_preview_origin()
            .is_some_and(|origin| origin.contains(id))
            || self.nav.split_picker_anchor() == Some(id)
        {
            self.nav.clear_rail_session();
        }
        apps.despawn(id);
        let remaining = self.workspace.tasks().count();
        if remaining == 0 {
            self.nav.set_rail_selected(0);
            self.nav.focus_app();
        } else {
            self.nav.set_rail_selected(idx.min(remaining - 1));
        }
        true
    }

    fn close_focused_task(&mut self, apps: &mut HostedApps<'_>) -> bool {
        match self.workspace.close_focused() {
            Some(closed) => {
                apps.despawn(closed);
                self.nav.clear_rail_session();
                self.nav.sync_rail(&self.workspace);
                if self.workspace.focused_id().is_none() {
                    self.nav.focus_app();
                }
                true
            }
            None => false,
        }
    }

    #[inline(never)]
    fn render_into_with_apps(
        &self,
        fb: &mut DesktopFramebuffer,
        geometry: DisplayGeometry,
        apps: &HostedApps<'_>,
    ) -> Option<Rect> {
        let telemetry = StatusTelemetry::new("10:00", "WED 09 DEC", true, 100);
        let visible_ids = self.visible_stage_ids();
        let primary_outcome =
            visible_ids[0].and_then(|id| apps.ui_tree(id).map(|outcome| (id, outcome)));
        let secondary_outcome =
            visible_ids[1].and_then(|id| apps.ui_tree(id).map(|outcome| (id, outcome)));
        let primary_frame = primary_outcome.as_ref().map(|(task_id, outcome)| {
            UiFrame::from_outcome(*task_id, outcome).with_tags(apps.card_tags(*task_id))
        });
        let strings = DesktopStrings::for_language(self.settings.get().language());
        let app_hints = self
            .workspace
            .focused_id()
            .map_or(&[][..], |id| apps.command_hints(id));
        let shortcut_popup = match self.nav.shortcut_popup_origin() {
            None => ShortcutPopupState::Closed,
            Some(ReturnFocus::App) => {
                let sheet = self
                    .workspace
                    .focused_id()
                    .and_then(|id| apps.shortcut_sheet(id))
                    .unwrap_or_else(|| NavFocus::Typing.shortcut_sheet_in(strings));
                ShortcutPopupState::open(sheet)
            }
            Some(ReturnFocus::StatusPill(_)) => {
                ShortcutPopupState::open(NavFocus::NavStatus.shortcut_sheet_in(strings))
            }
            Some(ReturnFocus::CardHeader(_)) => {
                ShortcutPopupState::open(NavFocus::NavHeader.shortcut_sheet_in(strings))
            }
            Some(ReturnFocus::TaskRail) => {
                ShortcutPopupState::open(NavFocus::NavTasks.shortcut_sheet_in(strings))
            }
        };
        let mut scene = DesktopScene::new(
            &self.workspace,
            self.intent
                .overlay_state(&self.workspace, apps, self.effective_search().resolved()),
            Chrome::new(
                self.nav.nav_focus(),
                telemetry,
                self.nav.view_state(),
                self.nav.power_modal_state(),
            )
            .with_pill_action(self.nav.pill_action())
            .with_header_item(self.nav.header_item())
            .with_app_hints(app_hints)
            .with_shortcut_popup(shortcut_popup)
            .with_error_modal(self.error_modal)
            .with_strings(strings),
            self.settings.get().visual().resolved_theme(),
            primary_frame,
        );
        if let Some((task_id, outcome)) = secondary_outcome.as_ref() {
            scene = scene.with_secondary_ui(
                UiFrame::from_outcome(*task_id, outcome).with_tags(apps.card_tags(*task_id)),
            );
        }
        let mut surface = SliceFramebuffer::new(
            fb.active_pixels_mut(geometry),
            geometry.width(),
            geometry.height(),
        )
        .expect("desktop framebuffer dimensions valid");
        DesktopCompositor::new()
            .render(&scene, &mut surface)
            .dirty()
    }
}

/// Typestate lifecycle of the desktop runtime: either locked behind the Trusted-Path
/// [`RealmGate`] (zero workspace, zero apps, zero session capability) or actively holding a
/// linear [`UserSession`] paired with a [`DesktopSession`].
#[allow(clippy::large_enum_variant)]
enum SessionPhase {
    Locked(RealmGate),
    Active {
        user_session: UserSession,
        desktop: DesktopSession,
    },
}

/// Cohesive desktop environment value object pairing the active account identity with the
/// injected monotonic clock and shared accessibility/language settings (keeping [`GatedDesktop`]
/// strictly at 5 fields).
#[derive(Clone, Copy)]
struct DesktopEnvironment {
    account: DesktopAccount,
    clock: &'static SharedClock,
    settings: &'static SharedSettings,
}

impl DesktopEnvironment {
    const fn new(
        account: DesktopAccount,
        clock: &'static SharedClock,
        settings: &'static SharedSettings,
    ) -> Self {
        Self {
            account,
            clock,
            settings,
        }
    }
}

/// Encapsulated desktop runtime gating [`DesktopSession`] behind [`SessionPhase`]
/// (`Active` ↔ `RealmGate`), consuming linear [`UserSession`] tokens via [`SessionAuthority`],
/// borrowing the `.bss`-backed [`HostedApps`] without stack copies, and delegating hardware power
/// transitions to [`MachinePower`] (strictly 5 cohesive attributes).
struct GatedDesktop<'a, P, A> {
    phase: SessionPhase,
    apps: HostedApps<'a>,
    authority: A,
    power: P,
    env: DesktopEnvironment,
}

impl<'a, P, A> GatedDesktop<'a, P, A> {
    const fn from_parts(
        phase: SessionPhase,
        apps: HostedApps<'a>,
        authority: A,
        power: P,
        env: DesktopEnvironment,
    ) -> Self {
        Self {
            phase,
            apps,
            authority,
            power,
            env,
        }
    }

    const fn is_locked(&self) -> bool {
        matches!(self.phase, SessionPhase::Locked(_))
    }

    const fn gate_status(&self) -> Option<RealmGateStatus> {
        match &self.phase {
            SessionPhase::Locked(gate) => Some(gate.status()),
            SessionPhase::Active { .. } => None,
        }
    }

    const fn active_desktop(&self) -> Option<&DesktopSession> {
        match &self.phase {
            SessionPhase::Active { desktop, .. } => Some(desktop),
            SessionPhase::Locked(_) => None,
        }
    }

    const fn power_machine(&self) -> &P {
        &self.power
    }

    fn active_language(&self) -> LanguageTag {
        self.env.settings.get().language()
    }

    fn active_keyboard(&self) -> KeyboardLayout {
        self.env.settings.get().keyboard()
    }
}

impl<'a, P: MachinePower, A: SessionAuthority> GatedDesktop<'a, P, A> {
    fn observe_tick(&mut self, now_ms: u64) -> bool {
        self.env.clock.advance(now_ms);
        match &mut self.phase {
            SessionPhase::Active { desktop, .. } => {
                let peek_changed = desktop.observe_peek(now_ms);
                let saved = self.apps.tick();
                if saved {
                    desktop.sync_focused_title(&self.apps);
                }
                peek_changed || saved
            }
            SessionPhase::Locked(_) => false,
        }
    }

    /// Secondary constructor authenticating `account` through `authority` into a fresh active
    /// desktop session backed by `mounted`.
    fn bootstrap_active(
        mounted: MountedDesktop,
        power: P,
        mut authority: A,
        account: DesktopAccount,
        passphrase: &[u8],
    ) -> Self
    where
        'a: 'static,
    {
        let mut apps = HostedApps::declarative_default(
            mounted.host,
            mounted.settings,
            mounted.body_search,
        );
        apps.reset_session();
        let env = DesktopEnvironment::new(account, mounted.clock, mounted.settings);
        let user_session = authority
            .login_user(account.user_id, passphrase, account.channel)
            .expect("initial desktop user login");
        Self::from_parts(
            SessionPhase::Active {
                user_session,
                desktop: DesktopSession::seeded(env.settings),
            },
            apps,
            authority,
            power,
            env,
        )
    }

    fn apply(&mut self, event: InputEvent, geometry: DisplayGeometry) -> bool {
        match &mut self.phase {
            SessionPhase::Locked(gate) => match gate.apply(event, &mut self.authority, geometry) {
                GateOutcome::Unchanged => false,
                GateOutcome::Changed => true,
                GateOutcome::Power(transition) => {
                    let _ = self.power.transition(transition);
                    true
                }
                GateOutcome::Unlocked(user_session) => {
                    self.apps.reset_session();
                    let mut desktop =
                        DesktopSession::seeded_with_focus(DesktopFocus::App, self.env.settings);
                    desktop.workspace.set_rail_mode(RailMode::Hidden);
                    self.phase = SessionPhase::Active {
                        user_session,
                        desktop,
                    };
                    true
                }
            },
            SessionPhase::Active { desktop, .. } => {
                match desktop.apply(event, geometry, &mut self.apps) {
                    DesktopOutcome::Unchanged => false,
                    DesktopOutcome::Changed => true,
                    DesktopOutcome::Power(transition) => {
                        let _ = self.power.transition(transition);
                        true
                    }
                    DesktopOutcome::LogOut => {
                        let visual = self.env.settings.get().visual();
                        self.apps.reset_session();
                        let previous = core::mem::replace(
                            &mut self.phase,
                            SessionPhase::Locked(RealmGate::ready(self.env.account, visual)),
                        );
                        if let SessionPhase::Active {
                            user_session,
                            desktop: _,
                        } = previous
                        {
                            let _ = self.authority.logout_user(user_session);
                        }
                        true
                    }
                }
            }
        }
    }
}

impl<P, A> RenderableFrame for GatedDesktop<'_, P, A> {
    #[inline(never)]
    fn render_into(&self, fb: &mut DesktopFramebuffer, geometry: DisplayGeometry) -> Option<Rect> {
        match &self.phase {
            SessionPhase::Locked(gate) => gate.render_into(fb, geometry),
            SessionPhase::Active { desktop, .. } => {
                desktop.render_into_with_apps(fb, geometry, &self.apps)
            }
        }
    }
}

/// Minimal 1-method contract rendering a desktop or Realm Gate state into the scanout framebuffer.
trait RenderableFrame {
    /// Paints this frame into `fb` using `geometry` and returns the minimal dirty rectangle written.
    fn render_into(&self, fb: &mut DesktopFramebuffer, geometry: DisplayGeometry) -> Option<Rect>;
}

/// Minimal 1-method contract presenting any [`RenderableFrame`] onto a scanout display.
trait DesktopDisplay {
    /// Renders `frame` and flushes the resulting dirty rectangle to the display.
    fn present(&mut self, frame: &dyn RenderableFrame) -> Result<Option<Rect>, GpuFault>;
}

/// Minimal 1-method contract exposing read-only ARGB8888 scanout pixels for verification decorators.
trait PixelSnapshot {
    /// Read-only view of the currently rendered ARGB8888 scanout framebuffer.
    fn pixels(&self) -> &[u32];
}

/// Scene-blind row-diffing [`PixelScanout`] stack driving live VirtIO-GPU flushes.
type LiveScanout = RowDiffScanout<DirectScanout<LiveGpu>, { MAX_DESKTOP_HEIGHT as usize }>;

/// Zero-overhead live [`DesktopDisplay`] pairing the DMA framebuffer, `LiveScanout`, and its
/// optional GICv2 SPI re-arm gate for interrupt-driven live display resize.
struct LiveDesktopDisplay {
    fb: &'static mut DesktopFramebuffer,
    scanout: LiveScanout,
    resize_gate: Option<GicSpiGate>,
}

impl LiveDesktopDisplay {
    /// Code-free primary constructor.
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

    /// Secondary constructor decorating `gpu` with [`RowDiffScanout`] over [`DirectScanout`].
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

    /// Services a GICv2 VirtIO-GPU config-change interrupt when latched by [`DisplayIrqReaction`],
    /// rebinding the 2D scanout resource if the host reported a new native [`DisplayGeometry`] and
    /// re-arming the level-sensitive SPI afterwards.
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

/// Generic boot-verification [`DesktopDisplay`] decorator computing a deterministic FNV-1a
/// snapshot checksum after each presentation so live interactive frames pay zero hashing overhead.
struct ChecksummedDesktopDisplay<P> {
    origin: P,
    last_checksum: Option<u64>,
}

impl<P> ChecksummedDesktopDisplay<P> {
    const fn from_parts(origin: P, last_checksum: Option<u64>) -> Self {
        Self {
            origin,
            last_checksum,
        }
    }

    const fn new(origin: P) -> Self {
        Self::from_parts(origin, None)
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

/// Scripted boot-time modeless `Alt+T` Live-Split-Picker + `Alt+S/R/A` DirectRegionControls +
/// Active Tasks Rail preview self-test exercising the identical evdev decorator stack against a
/// live [`GatedDesktop`].
struct NavSelfTest;

impl NavSelfTest {
    const fn new() -> Self {
        Self
    }

    fn verify<P: MachinePower, A: SessionAuthority>(
        &self,
        gated: &mut GatedDesktop<P, A>,
        geometry: DisplayGeometry,
    ) {
        assert_eq!(
            gated.active_desktop().map(DesktopSession::nav_focus),
            Some(NavFocus::Typing)
        );

        let mut scripted = FakeRawEventSource::<16>::new();
        // Alt+T starts Live-Split-Picker (pins task 0 left, previews task 1 right); Enter commits.
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_T)));
        assert!(scripted.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_ENTER)));
        // DirectRegionControls: Alt+S -> Status Pill, Alt+R -> Active Tasks Rail.
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_S)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_R)));
        assert!(scripted.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));
        // W/S live-previews tasks in Active Tasks Rail; Alt+A returns straight to Active App.
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_S)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_S)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_W)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(scripted.push(RawInputEvent::key_press(evdev::KEY_A)));
        assert!(scripted.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));

        let decoded = DecodedInput::us_qwerty(
            scripted,
            PointerBounds::new(geometry.width(), geometry.height()),
        );
        let mut source = ObservedInputSource::new(decoded, RingInputLog::<16>::new());
        let mut step = 0usize;
        while let Ok(Some(ev)) = source.poll_event() {
            assert!(
                gated.apply(ev, geometry),
                "expected navigation event to mutate desktop"
            );
            let session = gated
                .active_desktop()
                .expect("desktop must remain active during nav self-test");
            step += 1;
            match step {
                1 => {
                    assert_eq!(session.nav_focus(), NavFocus::NavTasks);
                    assert_eq!(session.rail_selected(), 1);
                }
                2 => {
                    assert_eq!(session.nav_focus(), NavFocus::Typing);
                    assert_eq!(session.layout().active_split_slot(), Some(SplitSlot::Left));
                }
                3 => {
                    assert_eq!(session.nav_focus(), NavFocus::NavStatus);
                }
                4 => {
                    assert_eq!(session.nav_focus(), NavFocus::NavTasks);
                    assert_eq!(session.rail_selected(), 0);
                }
                5 => assert_eq!(session.rail_selected(), 1),
                6 => assert_eq!(session.rail_selected(), 2),
                7 => assert_eq!(session.rail_selected(), 1),
                8 => assert_eq!(session.nav_focus(), NavFocus::Typing),
                _ => {}
            }
        }
        let session = gated
            .active_desktop()
            .expect("desktop must remain active after nav self-test");
        assert_eq!(source.events_polled(), 8);
        assert_eq!(session.nav_focus(), NavFocus::Typing);
        assert_eq!(session.rail_selected(), 1);
        assert!(matches!(
            session.layout(),
            WorkspaceLayout::Split {
                active: SplitSlot::Right,
                ..
            }
        ));

        // Alt+A stays pure FocusApp (does not toggle split); Alt+Tab toggles the active 50/50 split half.
        assert!(gated.apply(InputEvent::alt('a'), geometry));
        assert_eq!(
            gated
                .active_desktop()
                .expect("desktop active")
                .layout()
                .active_split_slot(),
            Some(SplitSlot::Right)
        );
        assert!(gated.apply(InputEvent::alt_code(KeyCode::Tab), geometry));
        let session = gated
            .active_desktop()
            .expect("desktop must remain active after split toggle");
        assert_eq!(session.nav_focus(), NavFocus::Typing);
        assert_eq!(session.layout().active_split_slot(), Some(SplitSlot::Left));
        assert_eq!(session.rail_selected(), 0);

        // While Intent Search is open, Alt+Tab is ignored and Alt+A returns to the same split half.
        assert!(gated.apply(InputEvent::alt(' '), geometry));
        assert!(!gated.apply(InputEvent::alt_code(KeyCode::Tab), geometry));
        assert!(gated.apply(InputEvent::alt('a'), geometry));
        let session = gated
            .active_desktop()
            .expect("desktop must remain active after closing search via Alt+A");
        assert_eq!(session.nav_focus(), NavFocus::Typing);
        assert_eq!(session.layout().active_split_slot(), Some(SplitSlot::Left));

        // Alt+Tab toggles cleanly back to SplitSlot::Right.
        assert!(gated.apply(InputEvent::alt_code(KeyCode::Tab), geometry));
        let session = gated
            .active_desktop()
            .expect("desktop must remain active after toggling back to right split");
        assert_eq!(session.nav_focus(), NavFocus::Typing);
        assert_eq!(session.layout().active_split_slot(), Some(SplitSlot::Right));
        assert_eq!(session.rail_selected(), 1);

        // Outside app focus (e.g. Task Rail), Alt+Tab is ignored; Alt+A returns cleanly.
        assert!(gated.apply(InputEvent::alt('r'), geometry));
        assert!(!gated.apply(InputEvent::alt_code(KeyCode::Tab), geometry));
        assert!(gated.apply(InputEvent::alt('a'), geometry));
        assert_eq!(
            gated
                .active_desktop()
                .expect("desktop active")
                .layout()
                .active_split_slot(),
            Some(SplitSlot::Right)
        );
    }
}

/// Scripted boot-time Power modal & Trusted-Path `RealmGate` self-test verifying `Cancel`,
/// real `LogOut` (consuming [`UserSession`] via [`SessionAuthority::logout_user`], locking into
/// [`RealmGate`], rejecting invalid passphrases, and re-authenticating via `login_user`),
/// `Restart`, and `Shut Down`.
struct PowerSelfTest;

impl PowerSelfTest {
    const fn new() -> Self {
        Self
    }

    fn verify(&self, geometry: DisplayGeometry) {
        let verify_disk = VERIFY_RAM_DISK.take();
        let mounted = mount_verify_persisted_host(verify_disk);
        let verify_store = mounted.store;
        let mut session = GatedDesktop::bootstrap_active(
            mounted.desktop,
            FakeMachinePower::new(),
            ProvisionedAuthority::new(0xBADC_0FFE_E000_0001).into_authority(),
            DesktopAccount::mario(),
            b"password",
        );
        // Modeless Alt+S focuses Status Pill -> Enter opens Power modal -> Cancel (no transition).
        assert!(session.apply(InputEvent::alt('s'), geometry));
        assert_eq!(
            session.active_desktop().map(DesktopSession::nav_focus),
            Some(NavFocus::NavStatus)
        );
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert!(!session.is_locked());
        assert_eq!(session.power_machine().count(), 0);

        // Re-open Power modal -> Log Out (first entry) -> consumes UserSession & enters RealmGate.
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert!(session.is_locked());
        assert_eq!(session.gate_status(), Some(RealmGateStatus::Ready));
        assert_eq!(session.power_machine().count(), 0);

        // Desktop-only shortcuts must be ignored while locked behind Sign-In gate.
        assert!(!session.apply(InputEvent::alt('?'), geometry));
        assert!(!session.apply(InputEvent::ctrl('d'), geometry));
        assert!(session.is_locked());

        // Wrong passphrase must be rejected by SessionAuthority without unlocking.
        for ch in "wrong".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert!(session.is_locked());
        assert_eq!(session.gate_status(), Some(RealmGateStatus::Rejected));

        // OS-wide Alt+A switches straight to the top-left POWER pill -> Restart & Shut Down.
        assert!(session.apply(InputEvent::alt('a'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(
            session.power_machine().last_transition(),
            Some(PowerTransition::Restart)
        );
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(
            session.power_machine().last_transition(),
            Some(PowerTransition::PowerOff)
        );
        assert_eq!(session.power_machine().count(), 2);
        // Alt+D switches cleanly back to the Sign-In card password box.
        assert!(session.apply(InputEvent::alt('d'), geometry));

        // Correct passphrase + Tab to SIGN IN button + Enter re-authenticates into a fresh
        // modeless desktop (NavFocus::Typing) with calm hidden rail (expands via Alt+R / Alt+T).
        for ch in "password".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Tab), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert!(!session.is_locked());
        assert_eq!(session.gate_status(), None);
        assert_eq!(
            session.active_desktop().map(DesktopSession::nav_focus),
            Some(NavFocus::Typing)
        );
        assert_eq!(
            session.active_desktop().map(|d| d.workspace.rail_mode()),
            Some(RailMode::Hidden)
        );

        // Live-Split-Picker: Alt+T expands hidden rail & pins task #0 left, W/S picks partner, Enter pairs & retracts.
        assert!(session.apply(InputEvent::alt('t'), geometry));
        assert_eq!(
            session.active_desktop().map(DesktopSession::nav_focus),
            Some(NavFocus::NavTasks)
        );
        assert_eq!(
            session.active_desktop().map(|d| d.workspace.rail_mode()),
            Some(RailMode::Expanded)
        );
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(
            session.active_desktop().map(DesktopSession::nav_focus),
            Some(NavFocus::Typing)
        );
        assert_eq!(
            session.active_desktop().map(|d| d.workspace.rail_mode()),
            Some(RailMode::Hidden)
        );
        assert!(matches!(
            session.active_desktop().map(DesktopSession::layout),
            Some(WorkspaceLayout::Split {
                active: SplitSlot::Left,
                ..
            })
        ));
        // Alt+T on an active Split unpairs back to SingleFocus.
        assert!(session.apply(InputEvent::alt('t'), geometry));
        assert!(matches!(
            session.active_desktop().map(DesktopSession::layout),
            Some(WorkspaceLayout::SingleFocus(_))
        ));

        // Active Tasks Rail: Alt+R expands hidden rail, S live-previews next task, Alt+A returns to app.
        assert!(session.apply(InputEvent::alt('r'), geometry));
        assert_eq!(
            session.active_desktop().map(DesktopSession::nav_focus),
            Some(NavFocus::NavTasks)
        );
        assert_eq!(
            session.active_desktop().map(|d| d.workspace.rail_mode()),
            Some(RailMode::Expanded)
        );
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert_eq!(
            session.active_desktop().map(DesktopSession::rail_selected),
            Some(1)
        );
        assert!(session.apply(InputEvent::alt('a'), geometry));
        assert_eq!(
            session.active_desktop().map(DesktopSession::nav_focus),
            Some(NavFocus::Typing)
        );

        // Verify live EN <-> DE switching, independent KeyboardLayout, and Text Editor Alt+? popup.
        LanguageSelfTest::new().verify(&mut session, geometry);

        // Verify ADR-002/ADR-004 Text Editor saving (Navigate `F` + Intent Search "save") and
        // reopening via ContentSearchLookup through the PersistedNotesHost decorator stack.
        SaveNoteSelfTest::new().verify(&mut session, geometry);

        // Immediately after sign-in, Alt+P opens the Trusted-Path Power modal without CapsLock.
        assert!(session.apply(InputEvent::alt('p'), geometry));
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(
            session.power_machine().last_transition(),
            Some(PowerTransition::Restart)
        );
        assert_eq!(session.power_machine().count(), 3);

        // Re-open Power modal -> Shut Down -> PowerTransition::PowerOff.
        assert!(session.apply(InputEvent::alt('p'), geometry));
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(
            session.power_machine().last_transition(),
            Some(PowerTransition::PowerOff)
        );
        assert_eq!(session.power_machine().count(), 4);

        // Simulate full cold reboot: drop active session, remount `LogStore` directly from the
        // raw `VerifyRamDisk` blocks, open `StoreVersionedObjects` + `VersionedNoteArchive`, and
        // verify the saved note AND its full version history survived intact without RAM state.
        drop(session);
        let mut store_guard = verify_store.borrow_mut();
        Self::verify_reboot_persistence(store_guard.device_mut());
    }

    #[inline(never)]
    fn verify_reboot_persistence(disk: &mut dyn StoreBlockDevice) {
        let remounted = RefCell::new(
            LogStore::<&mut dyn StoreBlockDevice, 64, 32, 4, 8>::mount(disk)
                .expect("remount badger-store after simulated reboot"),
        );
        let objects =
            StoreVersionedObjects::open(SharedObjectStore::new(&remounted), NOTE_VERSION_ROOT)
                .expect("open StoreVersionedObjects after simulated reboot");
        let index = StoreContentIndex::new(SharedObjectStore::new(&remounted), NOTE_CATALOG_ROOT);
        let mut archive = VersionedNoteArchive::open(objects, index)
            .expect("open VersionedNoteArchive after simulated reboot");
        assert_eq!(archive.catalog().len(), 2);
        let record = archive
            .catalog()
            .records()
            .find(|rec| rec.title().as_str() == "Jahresplan")
            .expect("persisted Jahresplan note record");
        assert_eq!(record.title_binding(), TitleBinding::Pinned);
        assert!(record.has_tag(ContentTag::parse("buero").expect("valid buero tag")));
        assert_eq!(record.revision(), 5);
        let draft_record = archive
            .catalog()
            .records()
            .find(|rec| rec.title().as_str() == "foo")
            .expect("materialized draft note persisted with pinned title `foo`");
        assert_eq!(draft_record.title_binding(), TitleBinding::Pinned);
        assert_eq!(draft_record.revision(), 1);
        let head_hash = record.hash();
        let loaded = archive
            .load_note::<1024>(head_hash)
            .expect("load persisted note blob after reboot");
        assert_eq!(loaded.as_str(), "# Einkaufsliste 2026\n- Milch\n- Brot");

        // Verify OS-wide version history survived the cold reboot intact (including earlier v1!).
        let object_id = archive
            .object_id_for(head_hash)
            .expect("object id for persisted note");
        let history = archive.history(object_id);
        assert!(history.len() >= 3);
        let first_version = history.get(0).expect("initial checkpoint preserved");
        assert_eq!(first_version.kind(), VersionKind::Checkpoint);
        let first_text = archive
            .load_note::<1024>(first_version.hash())
            .expect("load historical checkpoint after reboot");
        assert_eq!(first_text.as_str(), "# Einkaufsliste\n- Milch");
    }
}

/// Scripted boot-time integration test verifying live `EN -> DE -> EN` language switching,
/// independent physical [`KeyboardLayout`] selection (EN UI + DE-QWERTZ), and real `LocalApp::Text`
/// editing + layout-independent `Alt+?` shortcut popup without restarting any task.
struct LanguageSelfTest;

impl LanguageSelfTest {
    const fn new() -> Self {
        Self
    }

    #[inline(never)]
    fn assert_settings_ui(
        apps: &mut HostedApps<'_>,
        settings_id: TaskId,
        expected_heading: &str,
        expected_lang_row: &str,
        expected_kb_row: &str,
    ) {
        let tree = apps
            .ui_tree(settings_id)
            .expect("settings tree")
            .expect("verified settings tree");
        assert_eq!(tree.get(0).unwrap().node().text_str(), expected_heading);
        assert_eq!(tree.get(3).unwrap().node().text_str(), expected_lang_row);
        assert_eq!(tree.get(4).unwrap().node().text_str(), expected_kb_row);
    }

    #[inline(never)]
    fn verify<P: MachinePower, A: SessionAuthority>(
        &self,
        session: &mut GatedDesktop<P, A>,
        geometry: DisplayGeometry,
    ) {
        let mut raw = FakeRawEventSource::<32>::new();
        // 1. EN + US-QWERTY: KEY_Y -> 'y'
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
        // 2. DE + DE-QWERTZ: KEY_Y -> 'z', KEY_APOSTROPHE -> 'ä',
        //    LeftAlt + ß (unshifted) opens Text Editor popup, RightAlt + Shift + ß dismisses it.
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_APOSTROPHE)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_MINUS)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_RIGHTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_MINUS)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_RIGHTALT)));
        // 3. EN UI + independent DE-QWERTZ keyboard: KEY_APOSTROPHE -> 'ä', LeftAlt + ß -> Alt+?.
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_APOSTROPHE)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_MINUS)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));
        // 4. EN + US-QWERTY: KEY_Y -> 'y', LeftAlt + / -> Alt+?
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_SLASH)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));

        let decoded = DecodedInput::with_keymap(
            raw,
            LocalizedKeymap::for_layout(session.active_keyboard()),
            PointerBounds::new(geometry.width(), geometry.height()),
        );
        let mut input = ObservedInputSource::new(decoded, RingInputLog::<8>::new());

        // 1. Start in EN + US-QWERTY: KEY_Y -> 'y'.
        assert_eq!(session.active_language(), LanguageTag::EN);
        assert_eq!(session.active_keyboard(), KeyboardLayout::UsQwerty);
        assert_eq!(
            input
                .poll_event()
                .unwrap()
                .unwrap()
                .as_key()
                .unwrap()
                .text(),
            Some('y')
        );

        // Spawn a real LocalApp::Text (Note) via Intent Search to verify live editor Alt+? & i18n.
        assert!(session.apply(InputEvent::alt(' '), geometry));
        for ch in "note".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        let note_id = session
            .active_desktop()
            .and_then(|d| d.workspace.focused_id())
            .expect("note task focused");
        assert_eq!(
            session
                .apps
                .shortcut_sheet(note_id)
                .map(ShortcutSheet::title),
            Some("TEXT · WRITE")
        );

        // Open Settings via Alt+, and navigate down twice (Theme -> TextSize -> Language).
        assert!(session.apply(InputEvent::alt(','), geometry));
        let settings_id = session
            .active_desktop()
            .and_then(|d| d.workspace.focused_id())
            .expect("settings task focused");
        assert_eq!(
            session
                .apps
                .shortcut_sheet(settings_id)
                .map(ShortcutSheet::title),
            Some("SETTINGS")
        );
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert!(session.apply(InputEvent::typed('s'), geometry));
        // Toggle Language: EN -> DE live (defaults KeyboardLayout to DE-QWERTZ)!
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(session.active_language(), LanguageTag::DE);
        assert_eq!(session.active_keyboard(), KeyboardLayout::DeQwertz);
        input.set_layout(session.active_keyboard());

        // 2. Verify live DE updates across Settings UI, Text Editor sheet, Intent proposals & DE-QWERTZ!
        Self::assert_settings_ui(
            &mut session.apps,
            settings_id,
            "BARRIEREFREIHEIT & ANZEIGE",
            "SPRACHE: DEUTSCH (DE)",
            "TASTATUR: DE-QWERTZ",
        );
        assert_eq!(
            session
                .apps
                .shortcut_sheet(note_id)
                .map(ShortcutSheet::title),
            Some("TEXT · SCHREIBEN")
        );
        {
            let desktop = session.active_desktop().expect("active desktop in DE");
            let de_pack = SystemLanguagePack::for_language(LanguageTag::DE);
            let props = desktop.intent.engine.resolve("neue tabelle");
            let top = props.top().expect("german spreadsheet proposal");
            assert_eq!(
                top.action(),
                ResolvedAction::BuiltIn(IntentKind::SpreadsheetCreate)
            );
            assert_eq!(top.label_for(&de_pack).as_str(), "Neue Tabelle erstellen");
        }
        assert_eq!(
            input
                .poll_event()
                .unwrap()
                .unwrap()
                .as_key()
                .unwrap()
                .text(),
            Some('z')
        );
        // Focus the Note editor via Alt+R -> W/S or direct Alt+Q? Keep Settings open and switch via
        // closing Settings later; focus Note now via Alt+R / TaskRail? Even simpler: focus Note via
        // Alt+Space -> "notiz" would open a 2nd note, so close Settings after checking EN+DE!
        // First test DE typing + Alt+ß / RightAlt+Shift+ß directly on the focused Settings/Note:
        let de_umlaut = input.poll_event().unwrap().unwrap();
        assert_eq!(de_umlaut.as_key().unwrap().text(), Some('ä'));
        let de_open = input.poll_event().unwrap().unwrap();
        assert!(session.apply(de_open, geometry));
        assert!(session
            .active_desktop()
            .is_some_and(|d| d.nav.shortcut_popup_origin().is_some()));
        // Pointer clicks must be blocked while ShortcutPopup is open!
        assert!(!session.apply(InputEvent::click(12, 12), geometry));
        let de_close = input.poll_event().unwrap().unwrap();
        assert!(session.apply(de_close, geometry));
        assert!(session
            .active_desktop()
            .is_some_and(|d| d.nav.shortcut_popup_origin().is_none()));

        // 3. Toggle Language back to EN, then step to Keyboard row and select DE-QWERTZ independently!
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(session.active_language(), LanguageTag::EN);
        assert_eq!(session.active_keyboard(), KeyboardLayout::UsQwerty);
        assert!(session.apply(InputEvent::typed('s'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(session.active_language(), LanguageTag::EN);
        assert_eq!(session.active_keyboard(), KeyboardLayout::DeQwertz);
        input.set_layout(session.active_keyboard());
        Self::assert_settings_ui(
            &mut session.apps,
            settings_id,
            "ACCESSIBILITY & DISPLAY",
            "LANGUAGE: ENGLISH (US)",
            "KEYBOARD: DE-QWERTZ",
        );

        // Close Settings to return focus directly to the live Note text editor!
        assert!(session.apply(InputEvent::alt('q'), geometry));
        assert_eq!(
            session
                .active_desktop()
                .and_then(|d| d.workspace.focused_id()),
            Some(note_id)
        );
        // EN UI + DE-QWERTZ keyboard inside live LocalApp::Text:
        // Typing KEY_APOSTROPHE inserts 'ä', Home/End/Delete edit cleanly, and LeftAlt+ß opens
        // the English "TEXT · WRITE" shortcut popup!
        let mixed_umlaut = input.poll_event().unwrap().unwrap();
        assert!(session.apply(mixed_umlaut, geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Home), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::End), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Home), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Delete), geometry));
        let mixed_open = input.poll_event().unwrap().unwrap();
        assert!(session.apply(mixed_open, geometry));
        assert!(session
            .active_desktop()
            .is_some_and(|d| d.nav.shortcut_popup_origin().is_some()));
        assert_eq!(
            session
                .apps
                .shortcut_sheet(note_id)
                .map(ShortcutSheet::title),
            Some("TEXT · WRITE")
        );
        assert!(session.apply(InputEvent::plain(KeyCode::Escape), geometry));
        assert!(session
            .active_desktop()
            .is_some_and(|d| d.nav.shortcut_popup_origin().is_none()));

        // 4. Restore US-QWERTY via Alt+, -> Keyboard row and verify EN Alt+/ on Note!
        assert!(session.apply(InputEvent::alt(','), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(session.active_keyboard(), KeyboardLayout::UsQwerty);
        input.set_layout(session.active_keyboard());
        assert!(session.apply(InputEvent::alt('q'), geometry));

        assert_eq!(
            input
                .poll_event()
                .unwrap()
                .unwrap()
                .as_key()
                .unwrap()
                .text(),
            Some('y')
        );
        let en_open = input.poll_event().unwrap().unwrap();
        assert!(session.apply(en_open, geometry));
        assert!(session
            .active_desktop()
            .is_some_and(|d| d.nav.shortcut_popup_origin().is_some()));
        assert!(session.apply(InputEvent::plain(KeyCode::Escape), geometry));
        assert!(session
            .active_desktop()
            .is_some_and(|d| d.nav.shortcut_popup_origin().is_none()));

        // Close Note cleanly so subsequent self-tests observe original task layout.
        assert!(session.apply(InputEvent::alt('q'), geometry));
    }
}

/// Scripted boot-time integration test verifying explicit ADR-004 text-editor saving via
/// Navigate-mode `F` and Intent Search (`StandardVerb::Save`), `SavedHudUi` header status updates,
/// `SaveHints` progressive disclosure, closing, and reopening saved notes via
/// `ContentSearchLookup` through the full `VerifiedAppHost(PersistedNotesHost(...))` stack.
struct SaveNoteSelfTest;

impl SaveNoteSelfTest {
    const fn new() -> Self {
        Self
    }

    #[inline(never)]
    fn assert_header_ends_with(apps: &HostedApps<'_>, note_id: TaskId, suffix: &str) {
        let saved_tree = apps
            .ui_tree(note_id)
            .expect("note ui tree")
            .expect("verified note ui tree");
        let saved_header = saved_tree
            .elements()
            .find(|el| matches!(el.node(), UiNode::HeaderMeta(_)))
            .expect("header meta")
            .node();
        assert!(saved_header.text_str().ends_with(suffix));
    }

    #[inline(never)]
    fn verify<P: MachinePower, A: SessionAuthority>(
        &self,
        session: &mut GatedDesktop<P, A>,
        geometry: DisplayGeometry,
    ) {
        // 1. Open a new Note via Intent Search.
        assert!(session.apply(InputEvent::alt(' '), geometry));
        for ch in "note".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        let note_id = session
            .active_desktop()
            .and_then(|d| d.workspace.focused_id())
            .expect("note task focused");
        assert_eq!(session.apps.save_status(note_id), Some(SaveStatus::Unsaved));
        // Switch to Navigate mode -> SaveHints surfaces F SAVE; Esc returns to Write mode.
        assert!(session.apply(InputEvent::plain(KeyCode::Escape), geometry));
        assert!(session
            .apps
            .command_hints(note_id)
            .contains(&KeyHint::new("F", "SAVE")));
        assert!(session.apply(InputEvent::plain(KeyCode::Escape), geometry));

        // 2. Write a titled note -> 3000 ms idle tick auto-saves rev 1 automatically!
        for ch in "# Einkaufsliste".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        for ch in "- Milch".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.observe_tick(3_000));
        let Some(SaveStatus::Saved {
            hash: hash_1,
            revision: 1,
        }) = session.apps.save_status(note_id)
        else {
            panic!("expected note auto-saved at revision 1");
        };
        assert_eq!(
            session.apps.history(note_id).head().map(|v| v.kind()),
            Some(VersionKind::AutoSave)
        );
        // Second idle tick on unchanged text is a no-op (zero duplicate revisions).
        assert!(!session.observe_tick(6_000));
        assert_eq!(session.apps.catalog().len(), 1);
        assert_eq!(
            session
                .apps
                .catalog()
                .get(hash_1)
                .map(|r| r.title().as_str()),
            Some("Einkaufsliste")
        );
        Self::assert_header_ends_with(&session.apps, note_id, "| saved");

        // 3. Explicit Navigate-mode `f` promotes rev 1 to a user-pinned Checkpoint!
        assert!(session.apply(InputEvent::plain(KeyCode::Escape), geometry));
        assert!(session.apply(InputEvent::typed('f'), geometry));
        assert_eq!(
            session.apps.history(note_id).head().map(|v| v.kind()),
            Some(VersionKind::Checkpoint)
        );
        // Return to Write mode at cursor end before continuing to edit.
        assert!(session.apply(InputEvent::plain(KeyCode::Escape), geometry));

        // 4. Edit and save via Intent Search ("save" -> StandardVerb::Save -> rev 2).
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        for ch in "- Brot".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert_eq!(session.apps.save_status(note_id), Some(SaveStatus::Unsaved));
        assert!(session.apply(InputEvent::alt(' '), geometry));
        for ch in "save".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert!(matches!(
            session.apps.save_status(note_id),
            Some(SaveStatus::Saved { revision: 2, .. })
        ));

        // 5. Non-destructive time-travel via Intent Search ("previous version") restores rev 1 as rev 3!
        assert!(session.apply(InputEvent::alt(' '), geometry));
        for ch in "previous version".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(
            session.apps.note_text(note_id),
            Some("# Einkaufsliste\n- Milch")
        );
        assert!(matches!(
            session.apps.save_status(note_id),
            Some(SaveStatus::Saved { revision: 3, .. })
        ));

        // Triggering "previous version" again brings back "- Brot" as rev 4 (nothing lost!).
        assert!(session.apply(InputEvent::alt(' '), geometry));
        for ch in "previous version".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(
            session.apps.note_text(note_id),
            Some("# Einkaufsliste\n- Milch\n- Brot")
        );
        assert!(matches!(
            session.apps.save_status(note_id),
            Some(SaveStatus::Saved { revision: 4, .. })
        ));

        // 6. Edit title without saving manually and close (Alt+Q) -> AutoSaveHost saves on close (rev 5)!
        assert!(session.apply(InputEvent::plain(KeyCode::End), geometry));
        for ch in " 2026".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::alt('q'), geometry));

        // 7. Reopen via Intent Search ("Einkaufsliste" -> ContentSearchLookup) -> rev 5 + history intact!
        assert!(session.apply(InputEvent::alt(' '), geometry));
        for ch in "Einkaufsliste".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        let reopened_id = session
            .active_desktop()
            .and_then(|d| d.workspace.focused_id())
            .expect("reopened note focused");
        assert_eq!(
            session.apps.note_text(reopened_id),
            Some("# Einkaufsliste 2026\n- Milch\n- Brot")
        );
        assert!(matches!(
            session.apps.save_status(reopened_id),
            Some(SaveStatus::Saved { revision: 5, .. })
        ));
        assert!(session.apps.history(reopened_id).len() >= 3);

        // 8. Interactive trusted card header: `Alt+I` -> `D` (`+ Tag`) -> `Enter` prefills `"tag "`
        //    in Intent Search; typing `"arbeit"` + `Enter` attaches `#arbeit` as a compositor chip!
        assert!(session.apps.card_tags(reopened_id).is_saved());
        assert!(session.apps.card_tags(reopened_id).is_empty());
        assert!(session.apply(InputEvent::alt('i'), geometry));
        assert_eq!(
            session.active_desktop().map(DesktopSession::nav_focus),
            Some(NavFocus::NavHeader)
        );
        assert!(session.apply(InputEvent::typed('d'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        for ch in "arbeit".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        let arbeit_tag = ContentTag::parse("arbeit").expect("valid arbeit tag");
        let tagged_hash = session
            .apps
            .content_hash(reopened_id)
            .expect("reopened note has saved hash");
        assert!(session
            .apps
            .catalog()
            .get(tagged_hash)
            .is_some_and(|rec| rec.has_tag(arbeit_tag)));
        assert_eq!(session.apps.card_tags(reopened_id).get(0), Some(arbeit_tag));

        // Clicking the `#arbeit` header chip prefills `"tag arbeit"` in replacement mode;
        // editing to `"tag buero"` + `Enter` atomically replaces `#arbeit` -> `#buero`!
        let metrics = DesktopLayoutMetrics::compute(
            geometry.width(),
            geometry.height(),
            &session.active_desktop().expect("desktop active").workspace,
        );
        let header_layout = session
            .active_desktop()
            .expect("desktop active")
            .focused_header_layout(&metrics, &session.apps);
        let chip_rect = header_layout
            .rect_of(HeaderItem::Tag(0))
            .expect("tag chip rect laid out");
        assert!(session.apply(
            InputEvent::click(chip_rect.x() + 2, chip_rect.y() + 2),
            geometry
        ));
        for _ in 0.."arbeit".len() {
            assert!(session.apply(InputEvent::plain(KeyCode::Backspace), geometry));
        }
        for ch in "buero".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        let buero_tag = ContentTag::parse("buero").expect("valid buero tag");
        assert!(session
            .apps
            .catalog()
            .get(tagged_hash)
            .is_some_and(|rec| rec.has_tag(buero_tag) && !rec.has_tag(arbeit_tag)));
        assert_eq!(session.apps.card_tags(reopened_id).get(0), Some(buero_tag));

        // `Alt+I` -> `Enter` on `Title` prefills `"titel ..."` and surfaces a Rename command badge;
        // clearing past `"titel "` cleanly dissolves the badge back to plain text, and manually
        // typing `"titel Jahresplan"` snaps the badge back and pins the title!
        assert!(session.apply(InputEvent::alt('i'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        {
            let d = session.active_desktop().expect("desktop active");
            let overlay =
                d.intent
                    .overlay_state(&d.workspace, &session.apps, SearchVisibility::Open);
            let cmd = overlay
                .prompt()
                .command()
                .expect("prefilled rename prompt recognized as command badge");
            assert_eq!(cmd.kind(), badger_intent::PromptCommandKind::Rename);
            assert_eq!(cmd.token(), "title");
            assert_eq!(cmd.argument(), "Einkaufsliste 2026");
        }
        // Delete only the parameter -> command badge stays active with empty argument.
        for _ in 0.."Einkaufsliste 2026".len() {
            assert!(session.apply(InputEvent::plain(KeyCode::Backspace), geometry));
        }
        {
            let d = session.active_desktop().expect("desktop active");
            let overlay =
                d.intent
                    .overlay_state(&d.workspace, &session.apps, SearchVisibility::Open);
            let cmd = overlay
                .prompt()
                .command()
                .expect("empty-argument rename command still shows badge");
            assert_eq!(cmd.token(), "title");
            assert_eq!(cmd.argument(), "");
        }
        // One more Backspace deletes the separator space -> cleanly dissolves back to plain text.
        assert!(session.apply(InputEvent::plain(KeyCode::Backspace), geometry));
        {
            let d = session.active_desktop().expect("desktop active");
            let overlay =
                d.intent
                    .overlay_state(&d.workspace, &session.apps, SearchVisibility::Open);
            assert_eq!(overlay.prompt(), IntentPrompt::Plain("title"));
        }
        for _ in 0..16 {
            let _ = session.apply(InputEvent::plain(KeyCode::Backspace), geometry);
        }
        for ch in "title Jahresplan".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        {
            let d = session.active_desktop().expect("desktop active");
            let overlay =
                d.intent
                    .overlay_state(&d.workspace, &session.apps, SearchVisibility::Open);
            let cmd = overlay
                .prompt()
                .command()
                .expect("manually typed rename command snaps into badge");
            assert_eq!(cmd.token(), "title");
            assert_eq!(cmd.argument(), "Jahresplan");
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(session.apps.saved_title(reopened_id), Some("Jahresplan"));
        assert_eq!(
            session
                .active_desktop()
                .and_then(|d| d.workspace.task(reopened_id))
                .map(|t| t.title()),
            Some("Jahresplan")
        );

        // Close reopened note -> with no saved object focused, `"title song"` stays Plain text!
        assert!(session.apply(InputEvent::alt('q'), geometry));
        assert!(session.apply(InputEvent::alt(' '), geometry));
        for ch in "title song".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        {
            let d = session.active_desktop().expect("desktop active");
            let overlay =
                d.intent
                    .overlay_state(&d.workspace, &session.apps, SearchVisibility::Open);
            assert_eq!(overlay.prompt(), IntentPrompt::Plain("title song"));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Escape), geometry));

        // Open Content Library ("files"), filter to #buero (D), open (Enter)!
        assert!(session.apply(InputEvent::alt(' '), geometry));
        for ch in "files".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        let lib_id = session
            .active_desktop()
            .and_then(|d| d.workspace.focused_id())
            .expect("library focused");
        assert!(session
            .apps
            .ui_tree(lib_id)
            .expect("library ui tree present")
            .is_ok());
        // Step tag filter right (`D`) to `#buero`, then confirm (`Enter`) to reopen the note!
        assert!(session.apply(InputEvent::typed('d'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        let lib_opened_id = session
            .active_desktop()
            .and_then(|d| d.workspace.focused_id())
            .expect("note opened from library");
        assert_eq!(
            session.apps.note_text(lib_opened_id),
            Some("# Einkaufsliste 2026\n- Milch\n- Brot")
        );

        // Close note and library cleanly, then verify renaming a brand-new UNSAVED draft note
        // via `title foo` atomically saves & pins `"foo"` (never hijacked by `Heading`!).
        assert!(session.apply(InputEvent::alt('q'), geometry));
        assert!(session.apply(InputEvent::alt('q'), geometry));
        assert!(session.apply(InputEvent::alt(' '), geometry));
        for ch in "new note".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        let draft_id = session
            .active_desktop()
            .and_then(|d| d.workspace.focused_id())
            .expect("fresh draft note focused");
        assert_eq!(session.apps.content_hash(draft_id), None);
        assert!(session.apply(InputEvent::alt(' '), geometry));
        for ch in "title foo".chars() {
            assert!(session.apply(InputEvent::typed(ch), geometry));
        }
        {
            let d = session.active_desktop().expect("desktop active");
            let overlay =
                d.intent
                    .overlay_state(&d.workspace, &session.apps, SearchVisibility::Open);
            let cmd = overlay
                .prompt()
                .command()
                .expect("unsaved draft shows rename command badge");
            assert_eq!(cmd.token(), "title");
            assert_eq!(cmd.argument(), "foo");
        }
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(session.apps.saved_title(draft_id), Some("foo"));
        assert_eq!(
            session
                .active_desktop()
                .and_then(|d| d.workspace.task(draft_id))
                .map(|t| t.title()),
            Some("foo")
        );
        assert_eq!(
            session.active_desktop().map(DesktopSession::error_modal),
            Some(ErrorModalState::Closed)
        );
        // Verify compositor ErrorModal locks focus and dismisses cleanly via Enter/Escape.
        if let SessionPhase::Active { desktop, .. } = &mut session.phase {
            desktop.show_error(ErrorNoticeKind::StorageFull);
        }
        assert_eq!(
            session.active_desktop().map(DesktopSession::error_modal),
            Some(ErrorModalState::open(ErrorNoticeKind::StorageFull))
        );
        assert!(!session.apply(InputEvent::alt('r'), geometry));
        assert!(session.apply(InputEvent::plain(KeyCode::Enter), geometry));
        assert_eq!(
            session.active_desktop().map(DesktopSession::error_modal),
            Some(ErrorModalState::Closed)
        );
        assert!(session.apply(InputEvent::alt('q'), geometry));
    }
}

/// Active graphical runtime held by [`DesktopLive`] when VirtIO-GPU & VirtIO-Input are present.
struct ActiveDesktop<P> {
    presenter: LiveDesktopDisplay,
    input: LiveInput,
    session: GatedDesktop<'static, P, LiveSessionAuthority>,
    active_keyboard: KeyboardLayout,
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
        let geometry = self.presenter.gpu().geometry();
        while let Ok(Some(event)) = self.input.poll_event() {
            if self.session.apply(event, geometry) {
                changed = true;
                let next_kb = self.session.active_keyboard();
                if next_kb != self.active_keyboard {
                    self.active_keyboard = next_kb;
                    self.input.set_layout(next_kb);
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
        // Verify live VirtIO-Input queue polls cleanly with no spurious boot events.
        assert_eq!(input.poll_event(), Ok(None));

        // Decorate presenter with FNV-1a checksum verification exclusively for boot self-test.
        let mut verified =
            ChecksummedDesktopDisplay::new(LiveDesktopDisplay::from_gpu(fb, gpu, resize_gate));

        // 1. Mount durable VirtIO-Blk badger-store + VersionedNoteArchive, render Calm Light desktop.
        let mounted = mount_live_persisted_host(&bus);
        let mut session = GatedDesktop::bootstrap_active(
            mounted,
            self.power,
            ProvisionedAuthority::new(0xBADC_0FFE_E000_0000).into_authority(),
            DesktopAccount::mario(),
            b"password",
        );
        let dirty_1 = verified
            .present(&session)
            .expect("VirtIO-GPU initial dirty-rect scanout failed");
        assert!(
            dirty_1.is_some(),
            "initial desktop render must produce a dirty rect"
        );
        let hash_1 = verified
            .last_checksum()
            .expect("boot presenter must record initial checksum");
        assert_eq!(verified.inner().gpu().flush_count(), 1);

        // 2. Drive Alt+T/Alt+S/Alt+R/Alt+A navigation, Split, and Power modal contracts through the identical stack.
        NavSelfTest::new().verify(&mut session, geometry);
        PowerSelfTest::new().verify(geometry);

        // 3. Re-render updated split desktop and flush dirty rect to live QEMU VirtIO-GPU.
        let dirty_2 = verified
            .present(&session)
            .expect("VirtIO-GPU second dirty-rect scanout failed");
        assert!(
            dirty_2.is_some(),
            "updated desktop render must produce a dirty rect"
        );
        let hash_2 = verified
            .last_checksum()
            .expect("boot presenter must record updated checksum");
        assert_ne!(hash_1, hash_2, "Alt navigation must update pixels");
        assert_eq!(verified.inner().gpu().flush_count(), 2);
        assert_eq!(verified.inner().gpu().sink().total(), 2);

        Scribe::new(TaggedConsole::new(console, "[GFX  ] ")).inscribe_line(format_args!(
            "Self-test ok: VirtIO-GPU ({}x{}, dirty-rect scanout, {} flushes) & VirtIO-Input (Alt shortcuts) verified",
            geometry.width(),
            geometry.height(),
            verified.inner().gpu().flush_count(),
        ));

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
/// and `virtio-keyboard-device` (`Alt+T`/`Alt+S`/`Alt+R`/`Alt+A` semantic input) under the final 4-level
/// `W^X` `TTBR1_EL1` page tables with unmodified `badger-compositor`, `badger-workspace`, and
/// `badger-intent`.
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
