//! # `badger-virtio-gpu`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap VirtIO 1.2 2D GPU scanout driver
//! (Section 5.7) with dirty-rectangle `TRANSFER_TO_HOST_2D` + `RESOURCE_FLUSH` presentation,
//! composable Elegant Objects decorators, and deterministic fakes:
//! - Immutable value objects: [`DisplayGeometry`], [`GpuFault`], [`GpuAuditEvent`].
//! - Polymorphic contracts: [`GpuDisplay`], [`GpuAuditSink`].
//! - Hardware driver: [`VirtioGpu`] + [`VirtioGpuMemory`] (DMA-safe, cache-coherent).
//! - Composable decorators: [`ClippedDisplay`], [`CountedDisplay`], [`AuditedDisplay`],
//!   [`CoalescedDisplay`], and [`RingGpuLog`].
//! - Test fake: [`FakeDisplay`].

#![no_std]
#![forbid(unsafe_code)]

use core::fmt;
use core::sync::atomic::{fence, Ordering};

use badger_compositor::Rect;
use badger_dma::{CacheCoherency, DmaAddress, DmaDirection, CACHE_LINE_SIZE};
use badger_virtio::{
    AddressMap, DescEntry, MmioRegisterBus, SplitVirtqueue, VirtioDeviceKind, VirtioFault,
    VirtioMmioTransport,
};

/// VirtIO-GPU 2D command: query active host scanouts (`VIRTIO_GPU_CMD_GET_DISPLAY_INFO`).
pub const VIRTIO_GPU_CMD_GET_DISPLAY_INFO: u32 = 0x0100;
/// VirtIO-GPU 2D command: create a 2D host resource (`VIRTIO_GPU_CMD_RESOURCE_CREATE_2D`).
pub const VIRTIO_GPU_CMD_RESOURCE_CREATE_2D: u32 = 0x0101;
/// VirtIO-GPU 2D command: destroy a 2D host resource (`VIRTIO_GPU_CMD_RESOURCE_UNREF`).
pub const VIRTIO_GPU_CMD_RESOURCE_UNREF: u32 = 0x0102;
/// VirtIO-GPU 2D command: bind a resource to a scanout (`VIRTIO_GPU_CMD_SET_SCANOUT`).
pub const VIRTIO_GPU_CMD_SET_SCANOUT: u32 = 0x0103;
/// VirtIO-GPU 2D command: flush a dirty rectangle to screen (`VIRTIO_GPU_CMD_RESOURCE_FLUSH`).
pub const VIRTIO_GPU_CMD_RESOURCE_FLUSH: u32 = 0x0104;
/// VirtIO-GPU 2D command: DMA-transfer a dirty rectangle (`VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D`).
pub const VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D: u32 = 0x0105;
/// VirtIO-GPU 2D command: attach guest DMA backing pages (`VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING`).
pub const VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING: u32 = 0x0106;

/// VirtIO-GPU response: command succeeded with no payload (`VIRTIO_GPU_RESP_OK_NODATA`).
pub const VIRTIO_GPU_RESP_OK_NODATA: u32 = 0x1100;
/// VirtIO-GPU response: display info returned (`VIRTIO_GPU_RESP_OK_DISPLAY_INFO`).
pub const VIRTIO_GPU_RESP_OK_DISPLAY_INFO: u32 = 0x1101;

/// VirtIO-GPU pixel format matching little-endian ARGB8888 (`0xAA_RR_GG_BB` -> `[B, G, R, A]`).
pub const VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM: u32 = 2;

/// Primary scanout ID (`0`) and 2D resource ID (`1`).
const PRIMARY_SCANOUT_ID: u32 = 0;
const PRIMARY_RESOURCE_ID: u32 = 1;
const CONTROL_QUEUE_INDEX: u16 = 0;
const CONTROL_QUEUE_SIZE: usize = 16;
const CTRL_HDR_BYTES: usize = 24;
const DISPLAY_INFO_RESP_BYTES: usize = 408;
const MAX_CMD_BYTES: usize = 64;
const DEFAULT_POLL_BUDGET: u32 = 2_000_000;
/// VirtIO-GPU config space offset for pending host events (`events_read`, VirtIO 1.2 §5.7.4).
const CONFIG_EVENTS_READ: usize = 0x00;
/// VirtIO-GPU config space offset to clear handled host events (`events_clear`, VirtIO 1.2 §5.7.4).
const CONFIG_EVENTS_CLEAR: usize = 0x04;
/// VirtIO-GPU config event bit indicating a host display geometry change.
const VIRTIO_GPU_EVENT_DISPLAY: u32 = 1 << 0;

/// Immutable pixel dimensions of a 2D scanout display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DisplayGeometry {
    width: u32,
    height: u32,
}

impl DisplayGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// Horizontal resolution in pixels.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// Vertical resolution in pixels.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }

    /// Returns `true` if either dimension is zero.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Total pixel count (`width * height`), or `None` on overflow.
    #[must_use]
    pub const fn pixel_count(self) -> Option<usize> {
        let Some(pixels) = (self.width as u64).checked_mul(self.height as u64) else {
            return None;
        };
        if pixels > usize::MAX as u64 {
            return None;
        }
        Some(pixels as usize)
    }

    /// Total ARGB8888 framebuffer byte length (`width * height * 4`), or `None` on overflow.
    #[must_use]
    pub const fn byte_len(self) -> Option<u32> {
        let Some(pixels) = (self.width as u64).checked_mul(self.height as u64) else {
            return None;
        };
        let Some(bytes) = pixels.checked_mul(4) else {
            return None;
        };
        if bytes > u32::MAX as u64 {
            return None;
        }
        Some(bytes as u32)
    }

    /// Full-screen bounding [`Rect`] covering `(0, 0, width, height)`.
    #[must_use]
    pub const fn bounds(self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    /// Returns `true` if `rect` lies strictly within `(0, 0, width, height)` without overflow.
    #[must_use]
    pub const fn contains(self, rect: Rect) -> bool {
        let Some(right) = rect.x().checked_add(rect.width()) else {
            return false;
        };
        let Some(bottom) = rect.y().checked_add(rect.height()) else {
            return false;
        };
        right <= self.width && bottom <= self.height
    }

    /// Intersects `rect` against this display's bounds, returning `None` if empty.
    #[must_use]
    pub const fn clip(self, rect: Rect) -> Option<Rect> {
        let hit = self.bounds().intersect(rect);
        if hit.is_empty() {
            None
        } else {
            Some(hit)
        }
    }
}

/// Polymorphic policy resolving the active scanout [`DisplayGeometry`] from the host-reported
/// `VIRTIO_GPU_CMD_GET_DISPLAY_INFO` geometry and the backing framebuffer pixel capacity.
pub trait ScanoutGeometryPolicy {
    /// Chooses the scanout [`DisplayGeometry`] to activate within `buffer_pixels` available pixels.
    fn choose(
        &self,
        host_preferred: Option<DisplayGeometry>,
        buffer_pixels: usize,
    ) -> Result<DisplayGeometry, GpuFault>;
}

/// [`ScanoutGeometryPolicy`] enforcing one caller-specified [`DisplayGeometry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedGeometry {
    geometry: DisplayGeometry,
}

impl FixedGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(geometry: DisplayGeometry) -> Self {
        Self { geometry }
    }

    /// Configured target geometry.
    #[must_use]
    pub const fn geometry(self) -> DisplayGeometry {
        self.geometry
    }
}

impl ScanoutGeometryPolicy for FixedGeometry {
    fn choose(
        &self,
        _host_preferred: Option<DisplayGeometry>,
        _buffer_pixels: usize,
    ) -> Result<DisplayGeometry, GpuFault> {
        Ok(self.geometry)
    }
}

/// [`ScanoutGeometryPolicy`] adopting the host-reported native display geometry from
/// `VIRTIO_GPU_CMD_GET_DISPLAY_INFO` whenever it is valid and fits within the backing buffer,
/// falling back to `fallback` otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeGeometry {
    fallback: DisplayGeometry,
}

impl NativeGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(fallback: DisplayGeometry) -> Self {
        Self { fallback }
    }

    /// Fallback geometry used when no compatible host scanout is reported.
    #[must_use]
    pub const fn fallback(self) -> DisplayGeometry {
        self.fallback
    }
}

impl ScanoutGeometryPolicy for NativeGeometry {
    fn choose(
        &self,
        host_preferred: Option<DisplayGeometry>,
        buffer_pixels: usize,
    ) -> Result<DisplayGeometry, GpuFault> {
        if let Some(native) = host_preferred {
            if !native.is_empty() && native.byte_len().is_some() {
                if let Some(required) = native.pixel_count() {
                    if required <= buffer_pixels {
                        return Ok(native);
                    }
                }
            }
        }
        Ok(self.fallback)
    }
}

/// Typed failure raised by [`GpuDisplay`] initialization or dirty-rectangle scanout operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuFault {
    /// Requested display geometry has zero width or zero height (or overflows 32-bit byte length).
    InvalidGeometry(DisplayGeometry),
    /// Caller-supplied backing framebuffer slice is smaller than `width * height` pixels.
    BufferTooSmall { required: usize, actual: usize },
    /// Dirty rectangle extends outside the display's active [`DisplayGeometry`].
    OutOfBoundsRect {
        rect: Rect,
        geometry: DisplayGeometry,
    },
    /// Underlying VirtIO MMIO transport, queue, or DMA cache error.
    Transport(VirtioFault),
    /// VirtIO-GPU returned an error response type (`>= 0x1200`).
    DeviceError(u32),
    /// VirtIO-GPU returned a valid response code different from the expected command reply.
    UnexpectedResponse { expected: u32, actual: u32 },
}

impl fmt::Display for GpuFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGeometry(g) => {
                write!(
                    f,
                    "invalid GPU display geometry {}x{}",
                    g.width(),
                    g.height()
                )
            }
            Self::BufferTooSmall { required, actual } => {
                write!(
                    f,
                    "GPU framebuffer too small: need {required} pixels, got {actual}"
                )
            }
            Self::OutOfBoundsRect { rect, geometry } => write!(
                f,
                "dirty rect ({},{} {}x{}) outside {}x{} display",
                rect.x(),
                rect.y(),
                rect.width(),
                rect.height(),
                geometry.width(),
                geometry.height()
            ),
            Self::Transport(err) => write!(f, "virtio-gpu transport fault: {err}"),
            Self::DeviceError(code) => write!(f, "virtio-gpu device error {code:#06x}"),
            Self::UnexpectedResponse { expected, actual } => write!(
                f,
                "virtio-gpu unexpected response {actual:#06x} (expected {expected:#06x})"
            ),
        }
    }
}

/// Minimal 2-method hardware-blind contract for a 2D dirty-rectangle scanout display.
pub trait GpuDisplay {
    /// Active pixel geometry of the scanout surface.
    fn geometry(&self) -> DisplayGeometry;

    /// Transfers and flushes the dirty rectangle `dirty` from the backing framebuffer to screen.
    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault>;
}

impl<D: GpuDisplay + ?Sized> GpuDisplay for &mut D {
    fn geometry(&self) -> DisplayGeometry {
        (**self).geometry()
    }

    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        (**self).flush_rect(dirty)
    }
}

/// Minimal 1-method contract for displays capable of servicing hardware display-change events
/// through composable [`GpuDisplay`] decorators without breaking encapsulation.
pub trait ResizableDisplay {
    /// Services a pending display geometry event using `fallback` when the host reports no
    /// compatible native scanout, returning the new [`DisplayGeometry`] if the scanout changed.
    fn handle_resize(
        &mut self,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault>;
}

impl<D: ResizableDisplay + ?Sized> ResizableDisplay for &mut D {
    fn handle_resize(
        &mut self,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault> {
        (**self).handle_resize(fallback, framebuffer)
    }
}

/// Immutable audit record emitted by [`AuditedDisplay`] on every scanout presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuAuditEvent {
    rect: Rect,
    pixels: u64,
    succeeded: bool,
}

impl GpuAuditEvent {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(rect: Rect, pixels: u64, succeeded: bool) -> Self {
        Self {
            rect,
            pixels,
            succeeded,
        }
    }

    /// Flushed dirty rectangle.
    #[must_use]
    pub const fn rect(self) -> Rect {
        self.rect
    }

    /// Number of pixels covered by the dirty rectangle.
    #[must_use]
    pub const fn pixels(self) -> u64 {
        self.pixels
    }

    /// Whether the underlying display accepted the flush.
    #[must_use]
    pub const fn succeeded(self) -> bool {
        self.succeeded
    }
}

/// Polymorphic audit sink receiving [`GpuAuditEvent`]s from [`AuditedDisplay`].
pub trait GpuAuditSink {
    /// Records a single scanout flush event.
    fn record(&mut self, event: GpuAuditEvent);
}

/// Fixed-capacity zero-heap ring buffer implementing [`GpuAuditSink`].
pub struct RingGpuLog<const N: usize> {
    entries: [Option<GpuAuditEvent>; N],
    cursor: usize,
    total: u64,
}

impl<const N: usize> RingGpuLog<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            cursor: 0,
            total: 0,
        }
    }

    /// Total number of events ever recorded (including overwritten slots).
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.total
    }

    /// Returns the most recently recorded event, if any.
    #[must_use]
    pub fn latest(&self) -> Option<GpuAuditEvent> {
        if N == 0 || self.total == 0 {
            return None;
        }
        let idx = if self.cursor == 0 {
            N - 1
        } else {
            self.cursor - 1
        };
        self.entries[idx]
    }
}

impl<const N: usize> Default for RingGpuLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> GpuAuditSink for RingGpuLog<N> {
    fn record(&mut self, event: GpuAuditEvent) {
        self.total = self.total.saturating_add(1);
        if N > 0 {
            self.entries[self.cursor] = Some(event);
            self.cursor = (self.cursor + 1) % N;
        }
    }
}

/// Cache-line aligned command request DMA buffer.
#[repr(C, align(64))]
struct AlignedCmdBuf {
    bytes: [u8; MAX_CMD_BYTES],
}

impl AlignedCmdBuf {
    const fn new() -> Self {
        Self {
            bytes: [0; MAX_CMD_BYTES],
        }
    }
}

/// Cache-line aligned response DMA buffer (large enough for `VIRTIO_GPU_RESP_OK_DISPLAY_INFO`).
#[repr(C, align(64))]
struct AlignedRespBuf {
    bytes: [u8; DISPLAY_INFO_RESP_BYTES],
}

impl AlignedRespBuf {
    const fn new() -> Self {
        Self {
            bytes: [0; DISPLAY_INFO_RESP_BYTES],
        }
    }
}

/// Page-aligned DMA arena holding the `controlq` Split Virtqueue and command/response buffers.
#[repr(C, align(4096))]
pub struct VirtioGpuMemory {
    controlq: SplitVirtqueue<CONTROL_QUEUE_SIZE>,
    cmd: AlignedCmdBuf,
    resp: AlignedRespBuf,
}

impl VirtioGpuMemory {
    /// Code-free primary constructor for static `.bss` placement.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            controlq: SplitVirtqueue::new(),
            cmd: AlignedCmdBuf::new(),
            resp: AlignedRespBuf::new(),
        }
    }
}

impl Default for VirtioGpuMemory {
    fn default() -> Self {
        Self::new()
    }
}

/// Immutable DMA backing descriptor binding a [`DisplayGeometry`] to a guest physical framebuffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanoutBacking {
    geometry: DisplayGeometry,
    phys: u64,
    byte_len: u32,
}

impl ScanoutBacking {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(geometry: DisplayGeometry, phys: u64, byte_len: u32) -> Self {
        Self {
            geometry,
            phys,
            byte_len,
        }
    }

    /// Validated secondary constructor checking geometry and framebuffer pixel capacity.
    pub fn validated(
        geometry: DisplayGeometry,
        phys: u64,
        framebuffer_pixels: usize,
    ) -> Result<Self, GpuFault> {
        let required_pixels = geometry
            .pixel_count()
            .ok_or(GpuFault::InvalidGeometry(geometry))?;
        let byte_len = geometry
            .byte_len()
            .ok_or(GpuFault::InvalidGeometry(geometry))?;
        if geometry.is_empty() {
            return Err(GpuFault::InvalidGeometry(geometry));
        }
        if framebuffer_pixels < required_pixels {
            return Err(GpuFault::BufferTooSmall {
                required: required_pixels,
                actual: framebuffer_pixels,
            });
        }
        Ok(Self::new(geometry, phys, byte_len))
    }

    /// Active display geometry.
    #[must_use]
    pub const fn geometry(self) -> DisplayGeometry {
        self.geometry
    }

    /// Guest physical DMA base address of the framebuffer.
    #[must_use]
    pub const fn phys(self) -> u64 {
        self.phys
    }

    /// Total framebuffer byte length (`width * height * 4`).
    #[must_use]
    pub const fn byte_len(self) -> u32 {
        self.byte_len
    }
}

/// Encapsulated VirtIO-GPU `controlq` transport channel (`transport`, `memory`, `cache`,
/// `translator`) active prior to scanout binding so `GET_DISPLAY_INFO` can negotiate the native
/// geometry before any backing resource is created.
struct GpuControlChannel<'m, B, C, T> {
    transport: VirtioMmioTransport<B>,
    memory: &'m mut VirtioGpuMemory,
    cache: C,
    translator: T,
}

impl<'m, B, C, T> GpuControlChannel<'m, B, C, T> {
    const fn from_parts(
        transport: VirtioMmioTransport<B>,
        memory: &'m mut VirtioGpuMemory,
        cache: C,
        translator: T,
    ) -> Self {
        Self {
            transport,
            memory,
            cache,
            translator,
        }
    }

    fn into_transport(self) -> VirtioMmioTransport<B> {
        self.transport
    }
}

impl<'m, B: MmioRegisterBus, C: CacheCoherency, T: AddressMap> GpuControlChannel<'m, B, C, T> {
    fn open(
        mut transport: VirtioMmioTransport<B>,
        memory: &'m mut VirtioGpuMemory,
        cache: C,
        translator: T,
    ) -> Result<Self, GpuFault> {
        transport
            .negotiate_features(VirtioDeviceKind::Gpu, 0)
            .map_err(GpuFault::Transport)?;

        let queue_addrs = memory
            .controlq
            .queue_addresses(|virt| translator.virt_to_phys(virt));
        transport
            .configure_queue(CONTROL_QUEUE_INDEX, memory.controlq.capacity(), queue_addrs)
            .map_err(GpuFault::Transport)?;
        transport.finish_init();

        Ok(Self::from_parts(transport, memory, cache, translator))
    }

    fn virt_to_phys(&self, ptr: *const u8) -> u64 {
        self.translator.virt_to_phys(ptr)
    }

    fn prepare_scanout_dma(&mut self, phys: u64, len: usize) -> Result<(), GpuFault> {
        self.cache
            .prepare(DmaAddress::new(phys), len, DmaDirection::ToDevice)
            .map_err(|err| GpuFault::Transport(VirtioFault::Cache(err)))
    }

    fn cmd_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.memory.cmd.bytes
    }

    /// Acknowledges VirtIO MMIO interrupts and consumes a pending `VIRTIO_GPU_EVENT_DISPLAY`
    /// configuration event (`events_read` / `events_clear`).
    fn take_display_event(&mut self) -> bool {
        let events = self.transport.read_config_u32(CONFIG_EVENTS_READ);
        let _ = self.transport.acknowledge_interrupt();
        if (events & VIRTIO_GPU_EVENT_DISPLAY) != 0 {
            self.transport
                .write_config_u32(CONFIG_EVENTS_CLEAR, VIRTIO_GPU_EVENT_DISPLAY);
            true
        } else {
            false
        }
    }

    fn query_display_info(&mut self) -> Result<Option<DisplayGeometry>, GpuFault> {
        self.write_ctrl_hdr(VIRTIO_GPU_CMD_GET_DISPLAY_INFO);
        let resp_type = self.submit_ctrl(CTRL_HDR_BYTES, DISPLAY_INFO_RESP_BYTES)?;
        if resp_type != VIRTIO_GPU_RESP_OK_DISPLAY_INFO {
            return Err(GpuFault::UnexpectedResponse {
                expected: VIRTIO_GPU_RESP_OK_DISPLAY_INFO,
                actual: resp_type,
            });
        }
        // Scanout 0 sits at byte offset 24: rect(x, y, width, height) + enabled(u32) + flags(u32).
        let resp = WireInput::new(&self.memory.resp.bytes);
        let width = resp.u32_at(32);
        let height = resp.u32_at(36);
        let enabled = resp.u32_at(40);
        if enabled != 0 && width > 0 && height > 0 {
            Ok(Some(DisplayGeometry::new(width, height)))
        } else {
            Ok(None)
        }
    }

    fn expect_ok_nodata(&mut self, cmd_len: usize) -> Result<(), GpuFault> {
        let resp_type = self.submit_ctrl(cmd_len, CTRL_HDR_BYTES)?;
        if resp_type != VIRTIO_GPU_RESP_OK_NODATA {
            return Err(GpuFault::UnexpectedResponse {
                expected: VIRTIO_GPU_RESP_OK_NODATA,
                actual: resp_type,
            });
        }
        Ok(())
    }

    fn write_ctrl_hdr(&mut self, cmd_type: u32) {
        self.memory.cmd.bytes.fill(0);
        WireOutput::new(&mut self.memory.cmd.bytes).put_u32(0, cmd_type);
    }

    fn submit_ctrl(&mut self, cmd_len: usize, resp_len: usize) -> Result<u32, GpuFault> {
        self.memory.resp.bytes[..resp_len].fill(0);
        let cmd_phys = self.translator.virt_to_phys(self.memory.cmd.bytes.as_ptr());
        let resp_phys = self
            .translator
            .virt_to_phys(self.memory.resp.bytes.as_ptr());

        self.cache
            .prepare(DmaAddress::new(cmd_phys), cmd_len, DmaDirection::ToDevice)
            .map_err(|err| GpuFault::Transport(VirtioFault::Cache(err)))?;
        self.cache
            .prepare(
                DmaAddress::new(resp_phys),
                resp_len,
                DmaDirection::FromDevice,
            )
            .map_err(|err| GpuFault::Transport(VirtioFault::Cache(err)))?;

        let entries = [
            DescEntry::device_read(cmd_phys, cmd_len as u32),
            DescEntry::device_write(resp_phys, resp_len as u32),
        ];
        self.memory
            .controlq
            .push_chain(&entries)
            .map_err(|err| GpuFault::Transport(VirtioFault::Queue(err)))?;

        fence(Ordering::SeqCst);
        self.transport.notify_queue(CONTROL_QUEUE_INDEX);

        let mut spins = 0_u32;
        loop {
            if self.memory.controlq.pop_used().is_some() {
                break;
            }
            spins = spins.saturating_add(1);
            if spins >= DEFAULT_POLL_BUDGET {
                return Err(GpuFault::Transport(VirtioFault::DeviceTimeout));
            }
            core::hint::spin_loop();
        }

        let _ = self.transport.acknowledge_interrupt();
        self.cache
            .finish(
                DmaAddress::new(resp_phys),
                resp_len,
                DmaDirection::FromDevice,
            )
            .map_err(|err| GpuFault::Transport(VirtioFault::Cache(err)))?;

        let resp_type = WireInput::new(&self.memory.resp.bytes).u32_at(0);
        if resp_type >= 0x1200 {
            return Err(GpuFault::DeviceError(resp_type));
        }
        Ok(resp_type)
    }
}

/// Pure `#![forbid(unsafe_code)]` VirtIO 1.2 2D GPU scanout driver over an abstract
/// [`MmioRegisterBus`], [`CacheCoherency`], and [`AddressMap`].
pub struct VirtioGpu<'m, B, C, T> {
    channel: GpuControlChannel<'m, B, C, T>,
    backing: ScanoutBacking,
    host_preferred: Option<DisplayGeometry>,
}

impl<'m, B, C, T> VirtioGpu<'m, B, C, T> {
    /// Primary code-free constructor from already-configured parts.
    #[must_use]
    const fn from_parts(
        channel: GpuControlChannel<'m, B, C, T>,
        backing: ScanoutBacking,
        host_preferred: Option<DisplayGeometry>,
    ) -> Self {
        Self {
            channel,
            backing,
            host_preferred,
        }
    }

    /// Host-reported preferred display geometry from `GET_DISPLAY_INFO`, if scanout 0 was enabled.
    #[must_use]
    pub const fn host_preferred_geometry(&self) -> Option<DisplayGeometry> {
        self.host_preferred
    }

    /// Physical DMA address of the attached backing framebuffer.
    #[must_use]
    pub const fn framebuffer_phys(&self) -> u64 {
        self.backing.phys()
    }

    /// Releases the underlying [`VirtioMmioTransport`].
    #[must_use]
    pub fn into_transport(self) -> VirtioMmioTransport<B> {
        self.channel.into_transport()
    }
}

impl<'m, B: MmioRegisterBus, C: CacheCoherency, T: AddressMap> VirtioGpu<'m, B, C, T> {
    /// Probes, negotiates, queries `GET_DISPLAY_INFO`, resolves the scanout geometry via `policy`,
    /// creates the 2D resource, attaches `framebuffer` as DMA backing, and binds it to scanout 0.
    pub fn initialize_with_policy<P: ScanoutGeometryPolicy>(
        transport: VirtioMmioTransport<B>,
        memory: &'m mut VirtioGpuMemory,
        cache: C,
        translator: T,
        policy: &P,
        framebuffer: &[u32],
    ) -> Result<Self, GpuFault> {
        let mut channel = GpuControlChannel::open(transport, memory, cache, translator)?;
        let host_preferred = channel.query_display_info()?;
        let geometry = policy.choose(host_preferred, framebuffer.len())?;
        let fb_phys = channel.virt_to_phys(framebuffer.as_ptr().cast::<u8>());
        let backing = ScanoutBacking::validated(geometry, fb_phys, framebuffer.len())?;

        let mut driver = Self::from_parts(channel, backing, host_preferred);
        driver.create_resource_2d()?;
        driver.attach_backing()?;
        driver.set_scanout()?;
        Ok(driver)
    }

    /// Probes, negotiates, creates a 2D scanout resource for `geometry`, attaches `framebuffer` as
    /// DMA backing, and binds it to scanout 0.
    pub fn initialize(
        transport: VirtioMmioTransport<B>,
        memory: &'m mut VirtioGpuMemory,
        cache: C,
        translator: T,
        geometry: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Self, GpuFault> {
        let policy = FixedGeometry::new(geometry);
        Self::initialize_with_policy(transport, memory, cache, translator, &policy, framebuffer)
    }

    /// Probes, negotiates, adopts the host-reported native display geometry from
    /// `GET_DISPLAY_INFO` whenever it fits within `framebuffer` (otherwise falling back to
    /// `fallback`), and binds the 2D scanout resource.
    pub fn initialize_native(
        transport: VirtioMmioTransport<B>,
        memory: &'m mut VirtioGpuMemory,
        cache: C,
        translator: T,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Self, GpuFault> {
        let policy = NativeGeometry::new(fallback);
        Self::initialize_with_policy(transport, memory, cache, translator, &policy, framebuffer)
    }

    /// Handles a hardware VirtIO-GPU configuration interrupt by acknowledging
    /// `VIRTIO_GPU_EVENT_DISPLAY`, querying `GET_DISPLAY_INFO`, and rebinding the 2D scanout
    /// resource whenever `policy` selects a new [`DisplayGeometry`].
    ///
    /// Returns `Ok(Some(new_geometry))` if the active scanout resolution changed, or `Ok(None)` if
    /// no display change was pending or the resolved geometry remained identical.
    pub fn handle_display_event<P: ScanoutGeometryPolicy>(
        &mut self,
        policy: &P,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault> {
        if !self.channel.take_display_event() {
            return Ok(None);
        }
        let host_preferred = self.channel.query_display_info()?;
        self.host_preferred = host_preferred;

        let target = policy.choose(host_preferred, framebuffer.len())?;
        if target == self.backing.geometry() {
            return Ok(None);
        }

        let fb_phys = self.channel.virt_to_phys(framebuffer.as_ptr().cast::<u8>());
        let new_backing = ScanoutBacking::validated(target, fb_phys, framebuffer.len())?;

        self.detach_scanout()?;
        self.resource_unref()?;
        self.backing = new_backing;
        self.create_resource_2d()?;
        self.attach_backing()?;
        self.set_scanout()?;
        Ok(Some(target))
    }

    /// Handles a hardware VirtIO-GPU configuration interrupt using [`NativeGeometry`] with
    /// `fallback`.
    pub fn handle_native_resize(
        &mut self,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault> {
        let policy = NativeGeometry::new(fallback);
        self.handle_display_event(&policy, framebuffer)
    }

    fn detach_scanout(&mut self) -> Result<(), GpuFault> {
        self.channel.write_ctrl_hdr(VIRTIO_GPU_CMD_SET_SCANOUT);
        let mut wire = WireOutput::new(self.channel.cmd_bytes_mut());
        wire.put_rect(24, Rect::new(0, 0, 0, 0));
        wire.put_u32(40, PRIMARY_SCANOUT_ID);
        wire.put_u32(44, 0);
        self.channel.expect_ok_nodata(48)
    }

    fn resource_unref(&mut self) -> Result<(), GpuFault> {
        self.channel.write_ctrl_hdr(VIRTIO_GPU_CMD_RESOURCE_UNREF);
        let mut wire = WireOutput::new(self.channel.cmd_bytes_mut());
        wire.put_u32(24, PRIMARY_RESOURCE_ID);
        wire.put_u32(28, 0);
        self.channel.expect_ok_nodata(32)
    }

    fn create_resource_2d(&mut self) -> Result<(), GpuFault> {
        self.channel
            .write_ctrl_hdr(VIRTIO_GPU_CMD_RESOURCE_CREATE_2D);
        let geom = self.backing.geometry();
        let mut wire = WireOutput::new(self.channel.cmd_bytes_mut());
        wire.put_u32(24, PRIMARY_RESOURCE_ID);
        wire.put_u32(28, VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM);
        wire.put_u32(32, geom.width());
        wire.put_u32(36, geom.height());
        self.channel.expect_ok_nodata(40)
    }

    fn attach_backing(&mut self) -> Result<(), GpuFault> {
        self.channel
            .write_ctrl_hdr(VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING);
        let backing = self.backing;
        let mut wire = WireOutput::new(self.channel.cmd_bytes_mut());
        wire.put_u32(24, PRIMARY_RESOURCE_ID);
        wire.put_u32(28, 1);
        wire.put_u64(32, backing.phys());
        wire.put_u32(40, backing.byte_len());
        wire.put_u32(44, 0);
        self.channel.expect_ok_nodata(48)
    }

    fn set_scanout(&mut self) -> Result<(), GpuFault> {
        self.channel.write_ctrl_hdr(VIRTIO_GPU_CMD_SET_SCANOUT);
        let bounds = self.backing.geometry().bounds();
        let mut wire = WireOutput::new(self.channel.cmd_bytes_mut());
        wire.put_rect(24, bounds);
        wire.put_u32(40, PRIMARY_SCANOUT_ID);
        wire.put_u32(44, PRIMARY_RESOURCE_ID);
        self.channel.expect_ok_nodata(48)
    }

    fn transfer_to_host_2d(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        let offset = (u64::from(dirty.y()) * u64::from(self.backing.geometry().width())
            + u64::from(dirty.x()))
            * 4;
        self.channel
            .write_ctrl_hdr(VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D);
        let mut wire = WireOutput::new(self.channel.cmd_bytes_mut());
        wire.put_rect(24, dirty);
        wire.put_u64(40, offset);
        wire.put_u32(48, PRIMARY_RESOURCE_ID);
        wire.put_u32(52, 0);
        self.channel.expect_ok_nodata(56)
    }

    fn resource_flush(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        self.channel.write_ctrl_hdr(VIRTIO_GPU_CMD_RESOURCE_FLUSH);
        let mut wire = WireOutput::new(self.channel.cmd_bytes_mut());
        wire.put_rect(24, dirty);
        wire.put_u32(40, PRIMARY_RESOURCE_ID);
        wire.put_u32(44, 0);
        self.channel.expect_ok_nodata(48)
    }
}

/// Immutable cache-line-aligned DMA span covering a dirty scanline band inside a backing buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AlignedDmaSpan {
    phys: u64,
    len: usize,
}

impl AlignedDmaSpan {
    const fn from_parts(phys: u64, len: usize) -> Self {
        Self { phys, len }
    }

    /// Computes the minimal 64-byte cache-line-aligned DMA range covering `dirty` inside a
    /// cache-line-aligned `backing_phys` scanout buffer of `width` ARGB8888 pixels per row.
    const fn for_dirty_rows(backing_phys: u64, width: u32, dirty: Rect) -> Self {
        let mask = (CACHE_LINE_SIZE as u64) - 1;
        let row_bytes = (width as usize) * 4;
        let span_offset = (dirty.y() as u64) * (row_bytes as u64);
        let span_len = (dirty.height() as usize) * row_bytes;
        let aligned_offset = span_offset & !mask;
        let lead = (span_offset - aligned_offset) as usize;
        Self::from_parts(
            backing_phys.wrapping_add(aligned_offset),
            span_len.saturating_add(lead),
        )
    }

    const fn phys(self) -> u64 {
        self.phys
    }

    const fn len(self) -> usize {
        self.len
    }
}

impl<B: MmioRegisterBus, C: CacheCoherency, T: AddressMap> GpuDisplay for VirtioGpu<'_, B, C, T> {
    fn geometry(&self) -> DisplayGeometry {
        self.backing.geometry()
    }

    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        if dirty.is_empty() {
            return Ok(());
        }
        let geom = self.backing.geometry();
        if !geom.contains(dirty) {
            return Err(GpuFault::OutOfBoundsRect {
                rect: dirty,
                geometry: geom,
            });
        }
        let span = AlignedDmaSpan::for_dirty_rows(self.backing.phys(), geom.width(), dirty);
        self.channel.prepare_scanout_dma(span.phys(), span.len())?;

        self.transfer_to_host_2d(dirty)?;
        self.resource_flush(dirty)
    }
}

impl<B: MmioRegisterBus, C: CacheCoherency, T: AddressMap> ResizableDisplay
    for VirtioGpu<'_, B, C, T>
{
    fn handle_resize(
        &mut self,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault> {
        self.handle_native_resize(fallback, framebuffer)
    }
}

/// [`GpuDisplay`] decorator clipping every requested dirty rectangle to `origin.geometry()`
/// and turning empty intersections into a clean `Ok(())` no-op.
pub struct ClippedDisplay<D> {
    origin: D,
}

impl<D> ClippedDisplay<D> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self { origin }
    }

    /// Borrows the inner display.
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.origin
    }

    /// Releases the inner display.
    #[must_use]
    pub fn into_inner(self) -> D {
        self.origin
    }
}

impl<D: GpuDisplay> GpuDisplay for ClippedDisplay<D> {
    fn geometry(&self) -> DisplayGeometry {
        self.origin.geometry()
    }

    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        match self.origin.geometry().clip(dirty) {
            Some(clipped) => self.origin.flush_rect(clipped),
            None => Ok(()),
        }
    }
}

impl<D: ResizableDisplay> ResizableDisplay for ClippedDisplay<D> {
    fn handle_resize(
        &mut self,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault> {
        self.origin.handle_resize(fallback, framebuffer)
    }
}

/// [`GpuDisplay`] decorator counting successful scanout flushes and transferred pixels.
pub struct CountedDisplay<D> {
    origin: D,
    flushes: u64,
    flushed_pixels: u64,
    last_rect: Option<Rect>,
}

impl<D> CountedDisplay<D> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self {
            origin,
            flushes: 0,
            flushed_pixels: 0,
            last_rect: None,
        }
    }

    /// Number of successful `flush_rect` calls.
    #[must_use]
    pub const fn flushes(&self) -> u64 {
        self.flushes
    }

    /// Cumulative number of pixels flushed across all successful calls.
    #[must_use]
    pub const fn flushed_pixels(&self) -> u64 {
        self.flushed_pixels
    }

    /// Most recently flushed rectangle, if any.
    #[must_use]
    pub const fn last_rect(&self) -> Option<Rect> {
        self.last_rect
    }

    /// Borrows the inner display.
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.origin
    }

    /// Releases the inner display.
    #[must_use]
    pub fn into_inner(self) -> D {
        self.origin
    }
}

impl<D: GpuDisplay> GpuDisplay for CountedDisplay<D> {
    fn geometry(&self) -> DisplayGeometry {
        self.origin.geometry()
    }

    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        self.origin.flush_rect(dirty)?;
        if !dirty.is_empty() {
            self.flushes = self.flushes.saturating_add(1);
            let pixels = u64::from(dirty.width()).saturating_mul(u64::from(dirty.height()));
            self.flushed_pixels = self.flushed_pixels.saturating_add(pixels);
            self.last_rect = Some(dirty);
        }
        Ok(())
    }
}

impl<D: ResizableDisplay> ResizableDisplay for CountedDisplay<D> {
    fn handle_resize(
        &mut self,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault> {
        self.origin.handle_resize(fallback, framebuffer)
    }
}

/// [`GpuDisplay`] decorator recording every flush attempt into an encapsulated [`GpuAuditSink`].
pub struct AuditedDisplay<D, S> {
    origin: D,
    sink: S,
}

impl<D, S> AuditedDisplay<D, S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: D, sink: S) -> Self {
        Self { origin, sink }
    }

    /// Borrows the audit sink.
    #[must_use]
    pub const fn sink(&self) -> &S {
        &self.sink
    }

    /// Borrows the inner display.
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.origin
    }

    /// Releases the inner display and audit sink.
    #[must_use]
    pub fn into_parts(self) -> (D, S) {
        (self.origin, self.sink)
    }
}

impl<D: GpuDisplay, S: GpuAuditSink> GpuDisplay for AuditedDisplay<D, S> {
    fn geometry(&self) -> DisplayGeometry {
        self.origin.geometry()
    }

    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        let result = self.origin.flush_rect(dirty);
        let pixels = u64::from(dirty.width()).saturating_mul(u64::from(dirty.height()));
        self.sink
            .record(GpuAuditEvent::new(dirty, pixels, result.is_ok()));
        result
    }
}

impl<D: ResizableDisplay, S> ResizableDisplay for AuditedDisplay<D, S> {
    fn handle_resize(
        &mut self,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault> {
        self.origin.handle_resize(fallback, framebuffer)
    }
}

/// Named domain envelope composing [`AuditedDisplay`] and [`CountedDisplay`] around any
/// [`GpuDisplay`] so callers avoid deep generic towers (`R15`).
pub struct ObservedDisplay<D, S> {
    inner: AuditedDisplay<CountedDisplay<D>, S>,
}

impl<D, S> ObservedDisplay<D, S> {
    const fn from_inner(inner: AuditedDisplay<CountedDisplay<D>, S>) -> Self {
        Self { inner }
    }

    /// Secondary constructor layering flush counting and audit logging over `origin`.
    #[must_use]
    pub const fn new(origin: D, sink: S) -> Self {
        Self::from_inner(AuditedDisplay::new(CountedDisplay::new(origin), sink))
    }

    /// Borrows the underlying audit sink.
    #[must_use]
    pub const fn sink(&self) -> &S {
        self.inner.sink()
    }

    /// Total flush requests counted.
    #[must_use]
    pub const fn flush_count(&self) -> u64 {
        self.inner.inner().flushes()
    }
}

impl<D: GpuDisplay, S: GpuAuditSink> GpuDisplay for ObservedDisplay<D, S> {
    fn geometry(&self) -> DisplayGeometry {
        self.inner.geometry()
    }

    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        self.inner.flush_rect(dirty)
    }
}

impl<D: ResizableDisplay, S> ResizableDisplay for ObservedDisplay<D, S> {
    fn handle_resize(
        &mut self,
        fallback: DisplayGeometry,
        framebuffer: &[u32],
    ) -> Result<Option<DisplayGeometry>, GpuFault> {
        self.inner.handle_resize(fallback, framebuffer)
    }
}

/// [`GpuDisplay`] decorator coalescing multiple dirty rectangles into a single bounding-box flush.
pub struct CoalescedDisplay<D> {
    origin: D,
    pending: Option<Rect>,
}

impl<D> CoalescedDisplay<D> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self {
            origin,
            pending: None,
        }
    }

    /// Records `dirty` into the pending bounding box without issuing a hardware flush yet.
    pub fn mark_dirty(&mut self, dirty: Rect) {
        if dirty.is_empty() {
            return;
        }
        self.pending = match self.pending {
            Some(existing) => Some(existing.union(dirty)),
            None => Some(dirty),
        };
    }

    /// Pending coalesced dirty rectangle, if any.
    #[must_use]
    pub const fn pending_rect(&self) -> Option<Rect> {
        self.pending
    }

    /// Releases the inner display.
    #[must_use]
    pub fn into_inner(self) -> D {
        self.origin
    }
}

impl<D: GpuDisplay> CoalescedDisplay<D> {
    /// Flushes the accumulated bounding box (if any) in a single `flush_rect` call.
    pub fn present(&mut self) -> Result<Option<Rect>, GpuFault> {
        let Some(rect) = self.pending.take() else {
            return Ok(None);
        };
        self.origin.flush_rect(rect)?;
        Ok(Some(rect))
    }
}

impl<D: GpuDisplay> GpuDisplay for CoalescedDisplay<D> {
    fn geometry(&self) -> DisplayGeometry {
        self.origin.geometry()
    }

    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        self.mark_dirty(dirty);
        let _ = self.present()?;
        Ok(())
    }
}

/// Deterministic zero-hardware [`GpuDisplay`] fake recording flushed rectangles for tests.
pub struct FakeDisplay<const N: usize> {
    geometry: DisplayGeometry,
    history: [Option<Rect>; N],
    recorded: usize,
    injected_fault: Option<GpuFault>,
}

impl<const N: usize> FakeDisplay<N> {
    /// Code-free primary constructor for a healthy fake display.
    #[must_use]
    pub const fn new(geometry: DisplayGeometry) -> Self {
        Self {
            geometry,
            history: [None; N],
            recorded: 0,
            injected_fault: None,
        }
    }

    /// Secondary constructor for a fake display that always fails with `fault`.
    #[must_use]
    pub const fn failing(geometry: DisplayGeometry, fault: GpuFault) -> Self {
        Self {
            geometry,
            history: [None; N],
            recorded: 0,
            injected_fault: Some(fault),
        }
    }

    /// Total number of recorded flushes.
    #[must_use]
    pub const fn recorded_count(&self) -> usize {
        self.recorded
    }

    /// Returns the `index`-th recorded flushed rectangle.
    #[must_use]
    pub fn flushed(&self, index: usize) -> Option<Rect> {
        if index < N {
            self.history[index]
        } else {
            None
        }
    }
}

impl<const N: usize> GpuDisplay for FakeDisplay<N> {
    fn geometry(&self) -> DisplayGeometry {
        self.geometry
    }

    fn flush_rect(&mut self, dirty: Rect) -> Result<(), GpuFault> {
        if let Some(fault) = self.injected_fault {
            return Err(fault);
        }
        if dirty.is_empty() {
            return Ok(());
        }
        if !self.geometry.contains(dirty) {
            return Err(GpuFault::OutOfBoundsRect {
                rect: dirty,
                geometry: self.geometry,
            });
        }
        if self.recorded < N {
            self.history[self.recorded] = Some(dirty);
        }
        self.recorded = self.recorded.saturating_add(1);
        Ok(())
    }
}

/// Minimal 1-method contract flushing an ARGB8888 pixel buffer's dirty region onto a display.
pub trait PixelScanout {
    /// Flushes `dirty` from `pixels` (`geometry.width() * geometry.height()` ARGB8888 words) and
    /// returns the minimal rectangle actually transferred to hardware (`None` when skipped).
    fn present_pixels(
        &mut self,
        pixels: &[u32],
        geometry: DisplayGeometry,
        dirty: Rect,
    ) -> Result<Option<Rect>, GpuFault>;
}

/// [`PixelScanout`] adapter forwarding every non-empty dirty rectangle straight to a [`GpuDisplay`].
pub struct DirectScanout<D> {
    origin: D,
}

impl<D> DirectScanout<D> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`GpuDisplay`].
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.origin
    }

    /// Mutably borrows the wrapped [`GpuDisplay`].
    pub fn inner_mut(&mut self) -> &mut D {
        &mut self.origin
    }

    /// Releases the wrapped [`GpuDisplay`].
    #[must_use]
    pub fn into_inner(self) -> D {
        self.origin
    }
}

impl<D: GpuDisplay> PixelScanout for DirectScanout<D> {
    fn present_pixels(
        &mut self,
        _pixels: &[u32],
        _geometry: DisplayGeometry,
        dirty: Rect,
    ) -> Result<Option<Rect>, GpuFault> {
        if dirty.is_empty() {
            return Ok(None);
        }
        self.origin.flush_rect(dirty)?;
        Ok(Some(dirty))
    }
}

/// Immutable fast 64-bit FNV-1a digest over one ARGB8888 scanline (processes two pixels per step).
#[derive(Clone, Copy)]
struct RowDigest<'a> {
    row: &'a [u32],
}

impl<'a> RowDigest<'a> {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    const fn new(row: &'a [u32]) -> Self {
        Self { row }
    }

    fn value(self) -> u64 {
        let mut acc = Self::OFFSET_BASIS;
        let (pairs, remainder) = self.row.as_chunks::<2>();
        for &[first, second] in pairs {
            let word = u64::from(first) | (u64::from(second) << 32);
            acc = (acc ^ word).wrapping_mul(Self::PRIME);
        }
        if let Some(&tail) = remainder.first() {
            acc = (acc ^ u64::from(tail)).wrapping_mul(Self::PRIME);
        }
        acc
    }
}

/// Scene-blind Elegant Objects [`PixelScanout`] decorator tracking per-row pixel digests so only
/// the minimal vertically changed band is transferred to hardware (`Ok(None)` when identical).
pub struct RowDiffScanout<S, const MAX_ROWS: usize> {
    origin: S,
    row_hashes: [u64; MAX_ROWS],
    last_geometry: Option<DisplayGeometry>,
}

impl<S, const MAX_ROWS: usize> RowDiffScanout<S, MAX_ROWS> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self {
            origin,
            row_hashes: [0; MAX_ROWS],
            last_geometry: None,
        }
    }

    /// Forces the next presentation to re-sync all row digests and flush the full dirty region.
    pub fn invalidate(&mut self) {
        self.last_geometry = None;
    }

    /// Borrows the wrapped [`PixelScanout`].
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.origin
    }

    /// Mutably borrows the wrapped [`PixelScanout`].
    pub fn inner_mut(&mut self) -> &mut S {
        &mut self.origin
    }

    /// Releases the wrapped [`PixelScanout`].
    #[must_use]
    pub fn into_inner(self) -> S {
        self.origin
    }
}

impl<S: PixelScanout, const MAX_ROWS: usize> PixelScanout for RowDiffScanout<S, MAX_ROWS> {
    fn present_pixels(
        &mut self,
        pixels: &[u32],
        geometry: DisplayGeometry,
        dirty: Rect,
    ) -> Result<Option<Rect>, GpuFault> {
        let Some(clipped) = geometry.clip(dirty) else {
            return Ok(None);
        };
        let width = geometry.width() as usize;
        let height = geometry.height() as usize;
        let expected = width.saturating_mul(height);
        if height > MAX_ROWS || pixels.len() < expected {
            self.last_geometry = None;
            return self.origin.present_pixels(pixels, geometry, clipped);
        }

        if self.last_geometry != Some(geometry) {
            let outcome = self.origin.present_pixels(pixels, geometry, clipped)?;
            for (y, slot) in self.row_hashes.iter_mut().take(height).enumerate() {
                let start = y * width;
                *slot = RowDigest::new(&pixels[start..start + width]).value();
            }
            self.last_geometry = Some(geometry);
            return Ok(outcome);
        }

        let mut min_y: Option<u32> = None;
        let mut max_y: u32 = 0;
        let y_start = clipped.y() as usize;
        let y_end = clipped.bottom() as usize;
        for (y, slot) in self
            .row_hashes
            .iter_mut()
            .enumerate()
            .take(y_end)
            .skip(y_start)
        {
            let start = y * width;
            let digest = RowDigest::new(&pixels[start..start + width]).value();
            if *slot != digest {
                *slot = digest;
                let y_u32 = y as u32;
                if min_y.is_none() {
                    min_y = Some(y_u32);
                }
                max_y = y_u32;
            }
        }

        let Some(top) = min_y else {
            return Ok(None);
        };
        let band = Rect::new(
            clipped.x(),
            top,
            clipped.width(),
            max_y.saturating_sub(top).saturating_add(1),
        );
        match self.origin.present_pixels(pixels, geometry, band) {
            Ok(flushed) => Ok(flushed),
            Err(fault) => {
                self.last_geometry = None;
                Err(fault)
            }
        }
    }
}

/// Encapsulated little-endian wire writer over a command DMA buffer.
struct WireOutput<'a> {
    buf: &'a mut [u8],
}

impl<'a> WireOutput<'a> {
    const fn new(buf: &'a mut [u8]) -> Self {
        Self { buf }
    }

    fn put_u32(&mut self, offset: usize, value: u32) {
        self.buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u64(&mut self, offset: usize, value: u64) {
        self.buf[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn put_rect(&mut self, offset: usize, rect: Rect) {
        self.put_u32(offset, rect.x());
        self.put_u32(offset + 4, rect.y());
        self.put_u32(offset + 8, rect.width());
        self.put_u32(offset + 12, rect.height());
    }
}

/// Encapsulated little-endian wire reader over a response DMA buffer.
struct WireInput<'a> {
    buf: &'a [u8],
}

impl<'a> WireInput<'a> {
    const fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }

    const fn u32_at(&self, offset: usize) -> u32 {
        u32::from_le_bytes([
            self.buf[offset],
            self.buf[offset + 1],
            self.buf[offset + 2],
            self.buf[offset + 3],
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_computes_counts_and_clips_rects() {
        let geom = DisplayGeometry::new(640, 480);
        assert_eq!(geom.pixel_count(), Some(307_200));
        assert_eq!(geom.byte_len(), Some(1_228_800));
        assert!(geom.contains(Rect::new(10, 20, 100, 50)));
        assert!(!geom.contains(Rect::new(600, 0, 100, 10)));
        assert_eq!(
            geom.clip(Rect::new(600, 450, 100, 100)),
            Some(Rect::new(600, 450, 40, 30))
        );
        assert_eq!(geom.clip(Rect::new(700, 0, 20, 20)), None);
    }

    #[test]
    fn clipped_display_confines_dirty_rects_and_skips_offscreen() {
        let mut display =
            ClippedDisplay::new(FakeDisplay::<4>::new(DisplayGeometry::new(320, 240)));
        display
            .flush_rect(Rect::new(300, 220, 100, 50))
            .expect("clipped flush");
        display
            .flush_rect(Rect::new(400, 400, 20, 20))
            .expect("offscreen no-op");
        let fk = display.into_inner();
        assert_eq!(fk.recorded_count(), 1);
        assert_eq!(fk.flushed(0), Some(Rect::new(300, 220, 20, 20)));
    }

    #[test]
    fn counted_and_audited_decorators_compose_cleanly() {
        let fk = FakeDisplay::<4>::new(DisplayGeometry::new(640, 480));
        let mut display = AuditedDisplay::new(CountedDisplay::new(fk), RingGpuLog::<4>::new());
        display
            .flush_rect(Rect::new(10, 10, 100, 50))
            .expect("first flush");
        display
            .flush_rect(Rect::new(0, 0, 20, 10))
            .expect("second flush");

        assert_eq!(display.inner().flushes(), 2);
        assert_eq!(display.inner().flushed_pixels(), 5_200);
        assert_eq!(display.inner().last_rect(), Some(Rect::new(0, 0, 20, 10)));
        assert_eq!(display.sink().total(), 2);
        assert_eq!(
            display.sink().latest(),
            Some(GpuAuditEvent::new(Rect::new(0, 0, 20, 10), 200, true))
        );
    }

    #[test]
    fn coalesced_display_merges_multiple_dirty_rects_into_one_flush() {
        let mut display = CoalescedDisplay::new(CountedDisplay::new(FakeDisplay::<4>::new(
            DisplayGeometry::new(640, 480),
        )));
        display.mark_dirty(Rect::new(10, 20, 30, 40));
        display.mark_dirty(Rect::new(100, 50, 20, 10));
        let flushed = display.present().expect("coalesced present");
        assert_eq!(flushed, Some(Rect::new(10, 20, 110, 40)));
        assert_eq!(display.pending_rect(), None);
        let counted = display.into_inner();
        assert_eq!(counted.flushes(), 1);
        assert_eq!(counted.last_rect(), Some(Rect::new(10, 20, 110, 40)));
    }

    #[test]
    fn audited_display_records_failed_flushes() {
        let failing = FakeDisplay::<2>::failing(
            DisplayGeometry::new(320, 240),
            GpuFault::DeviceError(0x1200),
        );
        let mut display = AuditedDisplay::new(failing, RingGpuLog::<2>::new());
        assert_eq!(
            display.flush_rect(Rect::new(0, 0, 10, 10)),
            Err(GpuFault::DeviceError(0x1200))
        );
        assert_eq!(
            display.sink().latest(),
            Some(GpuAuditEvent::new(Rect::new(0, 0, 10, 10), 100, false))
        );
    }

    #[test]
    fn native_geometry_policy_adopts_host_display_when_within_backing_capacity() {
        let policy = NativeGeometry::new(DisplayGeometry::new(1280, 720));
        let hd_capacity = 1920 * 1080;

        assert_eq!(
            policy.choose(Some(DisplayGeometry::new(1920, 1080)), hd_capacity),
            Ok(DisplayGeometry::new(1920, 1080))
        );
        assert_eq!(
            policy.choose(Some(DisplayGeometry::new(1280, 800)), hd_capacity),
            Ok(DisplayGeometry::new(1280, 800))
        );
        // Oversized host scanout falls back cleanly to configured fallback geometry.
        assert_eq!(
            policy.choose(Some(DisplayGeometry::new(3840, 2160)), hd_capacity),
            Ok(DisplayGeometry::new(1280, 720))
        );
        // Disabled host scanout falls back cleanly.
        assert_eq!(
            policy.choose(None, hd_capacity),
            Ok(DisplayGeometry::new(1280, 720))
        );
        // Zero-dimension host scanout is rejected in favor of fallback.
        assert_eq!(
            policy.choose(Some(DisplayGeometry::new(0, 720)), hd_capacity),
            Ok(DisplayGeometry::new(1280, 720))
        );
    }

    #[test]
    fn fixed_geometry_policy_ignores_host_preferred_and_returns_configured_target() {
        let policy = FixedGeometry::new(DisplayGeometry::new(1024, 768));
        assert_eq!(
            policy.choose(Some(DisplayGeometry::new(1920, 1080)), 1920 * 1080),
            Ok(DisplayGeometry::new(1024, 768))
        );
    }

    #[test]
    fn row_diff_scanout_flushes_only_changed_rows_and_skips_identical_frames() {
        let geom = DisplayGeometry::new(16, 12);
        let full = Rect::new(0, 0, 16, 12);
        let mut pixels = [0xFF10_2030_u32; 16 * 12];
        let mut scanout =
            RowDiffScanout::<_, 16>::new(DirectScanout::new(FakeDisplay::<4>::new(geom)));

        // 1. Initial frame flushes full dirty rect.
        assert_eq!(
            scanout.present_pixels(&pixels, geom, full).unwrap(),
            Some(full)
        );
        assert_eq!(scanout.inner().inner().recorded_count(), 1);

        // 2. Identical pixels skip hardware flush completely.
        assert_eq!(scanout.present_pixels(&pixels, geom, full).unwrap(), None);
        assert_eq!(scanout.inner().inner().recorded_count(), 1);

        // 3. Mutating only rows 4..=6 flushes strictly that 3-row band.
        for y in 4..=6 {
            pixels[y * 16 + 3] = 0xFFFF_0000;
        }
        assert_eq!(
            scanout.present_pixels(&pixels, geom, full).unwrap(),
            Some(Rect::new(0, 4, 16, 3))
        );
        assert_eq!(scanout.inner().inner().recorded_count(), 2);
        assert_eq!(
            scanout.inner().inner().flushed(1),
            Some(Rect::new(0, 4, 16, 3))
        );

        // 4. Invalidating forces a clean full flush on the next frame.
        scanout.invalidate();
        assert_eq!(
            scanout.present_pixels(&pixels, geom, full).unwrap(),
            Some(full)
        );
        assert_eq!(scanout.inner().inner().recorded_count(), 3);
    }

    #[test]
    fn aligned_dma_span_keeps_unaligned_row_offsets_cache_line_aligned() {
        use badger_dma::CoherentCache;

        // 1366 * 4 = 5464 bytes/row (not divisible by 64), y = 15 produces unaligned offset.
        let backing_phys = 0x4000_0000_u64;
        let dirty = Rect::new(0, 15, 1366, 40);
        let span = AlignedDmaSpan::for_dirty_rows(backing_phys, 1366, dirty);
        let raw_start = backing_phys + (15 * 1366 * 4);
        let raw_end = raw_start + (40 * 1366 * 4);

        assert_eq!(span.phys() % (CACHE_LINE_SIZE as u64), 0);
        assert!(span.phys() <= raw_start);
        assert!(span.phys() + (span.len() as u64) >= raw_end);
        CoherentCache::new()
            .prepare(
                DmaAddress::new(span.phys()),
                span.len(),
                DmaDirection::ToDevice,
            )
            .expect("aligned DMA span must pass cache-line alignment verification");
    }
}
