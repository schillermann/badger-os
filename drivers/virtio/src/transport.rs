//! VirtIO 1.2 MMIO v2 transport abstraction, initialization handshake, and fail-fast fake bus.
//!
//! Pure `#![no_std]` and `#![forbid(unsafe_code)]`: hardware adapters supply the concrete
//! [`MmioRegisterBus`] (e.g., over `badger_abi::MappedMmio` in EL0 or a higher-half MMIO window
//! during early bring-up), while this module enforces the VirtIO 1.2 Section 3.1.1 state machine.

use core::fmt;

use badger_dma::DmaFault;

use crate::queue::QueueFault;

/// VirtIO MMIO magic value (`"virt"` in little-endian: `0x7472_6976`).
pub const VIRTIO_MMIO_MAGIC: u32 = 0x7472_6976;
/// Modern VirtIO 1.x MMIO transport version (`2`).
pub const VIRTIO_MMIO_VERSION_MODERN: u32 = 2;

/// VirtIO Device ID for a Network Card (Section 5.1).
pub const VIRTIO_DEVICE_ID_NET: u32 = 1;
/// VirtIO Device ID for a Block Device (Section 5.2).
pub const VIRTIO_DEVICE_ID_BLOCK: u32 = 2;
/// VirtIO Device ID for a GPU Device (Section 5.7).
pub const VIRTIO_DEVICE_ID_GPU: u32 = 16;
/// VirtIO Device ID for an Input Device (Section 5.8).
pub const VIRTIO_DEVICE_ID_INPUT: u32 = 18;

/// VirtIO 1.0+ mandatory transport feature bit (`VIRTIO_F_VERSION_1`, bit 32).
pub const VIRTIO_F_VERSION_1: u64 = 1_u64 << 32;

/// VirtIO MMIO v2 register byte offsets (VirtIO 1.2 Section 4.2.2).
pub mod reg {
    /// Magic value (`0x7472_6976`, R).
    pub const MAGIC_VALUE: usize = 0x000;
    /// Transport version (`2` for modern VirtIO MMIO, R).
    pub const VERSION: usize = 0x004;
    /// VirtIO Subsystem Device ID (`0` = empty slot, `1` = Net, `2` = Block, R).
    pub const DEVICE_ID: usize = 0x008;
    /// VirtIO Subsystem Vendor ID (R).
    pub const VENDOR_ID: usize = 0x00c;
    /// Flags representing features the device supports (R).
    pub const DEVICE_FEATURES: usize = 0x010;
    /// Device feature word selector (`0` = bits 0..31, `1` = bits 32..63, W).
    pub const DEVICE_FEATURES_SEL: usize = 0x014;
    /// Flags representing features understood and activated by the driver (W).
    pub const DRIVER_FEATURES: usize = 0x020;
    /// Driver feature word selector (`0` = bits 0..31, `1` = bits 32..63, W).
    pub const DRIVER_FEATURES_SEL: usize = 0x024;
    /// Virtual queue index selector (W).
    pub const QUEUE_SEL: usize = 0x030;
    /// Maximum virtual queue size supported by the device (`0` = unavailable, R).
    pub const QUEUE_NUM_MAX: usize = 0x034;
    /// Virtual queue size chosen by the driver (W).
    pub const QUEUE_NUM: usize = 0x038;
    /// Virtual queue ready bit (`1` = ready, R/W).
    pub const QUEUE_READY: usize = 0x044;
    /// Queue notifier register (W).
    pub const QUEUE_NOTIFY: usize = 0x050;
    /// Interrupt status bitmask (bit 0 = used buffer, bit 1 = config change, R).
    pub const INTERRUPT_STATUS: usize = 0x060;
    /// Interrupt acknowledge bitmask (W).
    pub const INTERRUPT_ACK: usize = 0x064;
    /// Device status bitfield (R/W).
    pub const STATUS: usize = 0x070;
    /// Descriptor area physical address low 32 bits (W).
    pub const QUEUE_DESC_LOW: usize = 0x080;
    /// Descriptor area physical address high 32 bits (W).
    pub const QUEUE_DESC_HIGH: usize = 0x084;
    /// Driver (available) area physical address low 32 bits (W).
    pub const QUEUE_DRIVER_LOW: usize = 0x090;
    /// Driver (available) area physical address high 32 bits (W).
    pub const QUEUE_DRIVER_HIGH: usize = 0x094;
    /// Device (used) area physical address low 32 bits (W).
    pub const QUEUE_DEVICE_LOW: usize = 0x0a0;
    /// Device (used) area physical address high 32 bits (W).
    pub const QUEUE_DEVICE_HIGH: usize = 0x0a4;
    /// Configuration atomicity generation counter (R).
    pub const CONFIG_GENERATION: usize = 0x0fc;
    /// Base byte offset of device-specific configuration space (R/W).
    pub const CONFIG_BASE: usize = 0x100;
}

/// VirtIO device status bitfield (VirtIO 1.2 Section 2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtioStatus(u32);

impl VirtioStatus {
    /// Reset state (`0`).
    pub const RESET: Self = Self(0);
    /// Guest OS found the device and recognized it as valid VirtIO (`1`).
    pub const ACKNOWLEDGE: Self = Self(1);
    /// Guest OS knows how to drive the device (`2`).
    pub const DRIVER: Self = Self(2);
    /// Driver is set up and ready to drive the device (`4`).
    pub const DRIVER_OK: Self = Self(4);
    /// Driver has acknowledged all understood features (`8`).
    pub const FEATURES_OK: Self = Self(8);
    /// Unrecoverable driver-side error (`128`).
    pub const FAILED: Self = Self(128);

    /// Primary constructor wrapping a raw 32-bit status word.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Raw 32-bit register encoding.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Combines two status bitmasks.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` if every bit in `flag` is set in `self`.
    #[must_use]
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }
}

/// Recognized VirtIO subsystem device classes supported by `badger-virtio`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtioDeviceKind {
    /// VirtIO Network Card (`DeviceID = 1`).
    Network,
    /// VirtIO Block Device (`DeviceID = 2`).
    Block,
    /// VirtIO GPU Device (`DeviceID = 16`).
    Gpu,
    /// VirtIO Input Device (`DeviceID = 18`).
    Input,
}

impl VirtioDeviceKind {
    /// Decodes a raw `DEVICE_ID` register into a [`VirtioDeviceKind`].
    #[must_use]
    pub const fn from_device_id(id: u32) -> Option<Self> {
        match id {
            VIRTIO_DEVICE_ID_NET => Some(Self::Network),
            VIRTIO_DEVICE_ID_BLOCK => Some(Self::Block),
            VIRTIO_DEVICE_ID_GPU => Some(Self::Gpu),
            VIRTIO_DEVICE_ID_INPUT => Some(Self::Input),
            _ => None,
        }
    }

    /// Numeric VirtIO Subsystem Device ID.
    #[must_use]
    pub const fn device_id(self) -> u32 {
        match self {
            Self::Network => VIRTIO_DEVICE_ID_NET,
            Self::Block => VIRTIO_DEVICE_ID_BLOCK,
            Self::Gpu => VIRTIO_DEVICE_ID_GPU,
            Self::Input => VIRTIO_DEVICE_ID_INPUT,
        }
    }
}

/// Typed failure raised by VirtIO MMIO v2 transport probing or setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtioFault {
    /// `MAGIC_VALUE` register did not equal `0x7472_6976` (`"virt"`).
    InvalidMagic(u32),
    /// Transport `VERSION` register is not modern VirtIO MMIO v2 (`2`).
    UnsupportedVersion(u32),
    /// MMIO slot has `DEVICE_ID == 0` (no device attached).
    EmptySlot,
    /// MMIO slot holds a different VirtIO device than expected.
    UnexpectedDevice { expected: u32, actual: u32 },
    /// Device rejected the negotiated feature set (cleared `FEATURES_OK`) or lacked `VERSION_1`.
    FeaturesRejected,
    /// Requested virtqueue index is unavailable (`QUEUE_NUM_MAX == 0`) or too small.
    QueueUnavailable { queue: u16, max_size: u16 },
    /// Virtqueue size is zero, not a power of two, or exceeds device `QUEUE_NUM_MAX`.
    InvalidQueueSize { requested: u16, max_size: u16 },
    /// Virtqueue was already marked ready before configuration.
    QueueAlreadyReady(u16),
    /// Split Virtqueue descriptor allocation or ring failure.
    Queue(QueueFault),
    /// DMA cache coherency maintenance rejected a buffer address or length.
    Cache(DmaFault),
    /// Device did not complete an I/O request within the poll spin budget.
    DeviceTimeout,
}

impl fmt::Display for VirtioFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic(m) => write!(f, "invalid VirtIO MMIO magic {m:#010x}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported VirtIO MMIO version {v}"),
            Self::EmptySlot => f.write_str("empty VirtIO MMIO slot (device_id = 0)"),
            Self::UnexpectedDevice { expected, actual } => {
                write!(
                    f,
                    "unexpected VirtIO device id {actual} (expected {expected})"
                )
            }
            Self::FeaturesRejected => f.write_str("VirtIO device rejected negotiated features"),
            Self::QueueUnavailable { queue, max_size } => {
                write!(f, "VirtIO queue {queue} unavailable (max={max_size})")
            }
            Self::InvalidQueueSize {
                requested,
                max_size,
            } => write!(
                f,
                "invalid VirtIO queue size {requested} (device max={max_size})"
            ),
            Self::QueueAlreadyReady(q) => write!(f, "VirtIO queue {q} already ready"),
            Self::Queue(err) => write!(f, "VirtIO queue fault: {err}"),
            Self::Cache(err) => write!(f, "VirtIO DMA cache coherency fault: {err}"),
            Self::DeviceTimeout => f.write_str("VirtIO device timed out awaiting completion"),
        }
    }
}

/// Physical addresses describing a single configured Split Virtqueue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueAddresses {
    desc_phys: u64,
    driver_phys: u64,
    device_phys: u64,
}

impl QueueAddresses {
    /// Code-free primary constructor binding the 3 Split Virtqueue physical ring addresses.
    #[must_use]
    pub const fn new(desc_phys: u64, driver_phys: u64, device_phys: u64) -> Self {
        Self {
            desc_phys,
            driver_phys,
            device_phys,
        }
    }

    /// Physical address of the Descriptor Table (16-byte aligned).
    #[must_use]
    pub const fn desc_phys(self) -> u64 {
        self.desc_phys
    }

    /// Physical address of the Driver / Available Ring (2-byte aligned).
    #[must_use]
    pub const fn driver_phys(self) -> u64 {
        self.driver_phys
    }

    /// Physical address of the Device / Used Ring (4-byte aligned).
    #[must_use]
    pub const fn device_phys(self) -> u64 {
        self.device_phys
    }
}

/// Minimal 4-method hardware-inversion contract for VirtIO MMIO register access.
pub trait MmioRegisterBus {
    /// Reads a 32-bit little-endian VirtIO MMIO control register at `offset`.
    fn read_u32(&self, offset: usize) -> u32;

    /// Writes a 32-bit little-endian VirtIO MMIO control register at `offset`.
    fn write_u32(&mut self, offset: usize, value: u32);

    /// Reads a single byte from device-specific configuration space at `config_offset`
    /// (relative to `reg::CONFIG_BASE = 0x100`).
    fn read_config_u8(&self, config_offset: usize) -> u8;

    /// Reads a 32-bit little-endian word from device-specific configuration space at
    /// `config_offset` (relative to `reg::CONFIG_BASE = 0x100`).
    fn read_config_u32(&self, config_offset: usize) -> u32;

    /// Writes a 32-bit little-endian word into device-specific configuration space at
    /// `config_offset` (relative to `reg::CONFIG_BASE = 0x100`).
    fn write_config_u32(&mut self, config_offset: usize, value: u32) {
        self.write_u32(reg::CONFIG_BASE + config_offset, value);
    }
}

impl<B: MmioRegisterBus + ?Sized> MmioRegisterBus for &mut B {
    fn read_u32(&self, offset: usize) -> u32 {
        (**self).read_u32(offset)
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        (**self).write_u32(offset, value);
    }

    fn read_config_u8(&self, config_offset: usize) -> u8 {
        (**self).read_config_u8(config_offset)
    }

    fn read_config_u32(&self, config_offset: usize) -> u32 {
        (**self).read_config_u32(config_offset)
    }

    fn write_config_u32(&mut self, config_offset: usize, value: u32) {
        (**self).write_config_u32(config_offset, value);
    }
}

/// VirtIO 1.2 MMIO v2 transport driver over an abstract [`MmioRegisterBus`].
pub struct VirtioMmioTransport<B> {
    bus: B,
}

impl<B> VirtioMmioTransport<B> {
    /// Primary code-free constructor wrapping a register `bus`.
    #[must_use]
    pub const fn new(bus: B) -> Self {
        Self { bus }
    }

    /// Borrows the underlying register bus.
    #[must_use]
    pub const fn bus(&self) -> &B {
        &self.bus
    }

    /// Mutably borrows the underlying register bus.
    pub fn bus_mut(&mut self) -> &mut B {
        &mut self.bus
    }

    /// Unwraps and returns the underlying register bus.
    #[must_use]
    pub fn into_bus(self) -> B {
        self.bus
    }
}

impl<B: MmioRegisterBus> VirtioMmioTransport<B> {
    /// Probes the MMIO slot magic, modern version (`2`), and returns the attached device ID.
    pub fn probe_device(&self) -> Result<VirtioDeviceKind, VirtioFault> {
        let magic = self.bus.read_u32(reg::MAGIC_VALUE);
        if magic != VIRTIO_MMIO_MAGIC {
            return Err(VirtioFault::InvalidMagic(magic));
        }
        let version = self.bus.read_u32(reg::VERSION);
        if version != VIRTIO_MMIO_VERSION_MODERN {
            return Err(VirtioFault::UnsupportedVersion(version));
        }
        let device_id = self.bus.read_u32(reg::DEVICE_ID);
        if device_id == 0 {
            return Err(VirtioFault::EmptySlot);
        }
        VirtioDeviceKind::from_device_id(device_id).ok_or(VirtioFault::UnexpectedDevice {
            expected: VIRTIO_DEVICE_ID_BLOCK,
            actual: device_id,
        })
    }

    /// Probes the MMIO slot and asserts it matches `expected`.
    pub fn probe_expected(&self, expected: VirtioDeviceKind) -> Result<u32, VirtioFault> {
        let magic = self.bus.read_u32(reg::MAGIC_VALUE);
        if magic != VIRTIO_MMIO_MAGIC {
            return Err(VirtioFault::InvalidMagic(magic));
        }
        let version = self.bus.read_u32(reg::VERSION);
        if version != VIRTIO_MMIO_VERSION_MODERN {
            return Err(VirtioFault::UnsupportedVersion(version));
        }
        let device_id = self.bus.read_u32(reg::DEVICE_ID);
        if device_id == 0 {
            return Err(VirtioFault::EmptySlot);
        }
        if device_id != expected.device_id() {
            return Err(VirtioFault::UnexpectedDevice {
                expected: expected.device_id(),
                actual: device_id,
            });
        }
        Ok(self.bus.read_u32(reg::VENDOR_ID))
    }

    /// Resets the device by writing `0` to the `STATUS` register.
    pub fn reset(&mut self) {
        self.bus.write_u32(reg::STATUS, VirtioStatus::RESET.raw());
    }

    /// Reads the current device [`VirtioStatus`].
    #[must_use]
    pub fn status(&self) -> VirtioStatus {
        VirtioStatus::from_raw(self.bus.read_u32(reg::STATUS))
    }

    /// Performs VirtIO 1.2 Section 3.1.1 initialization through `FEATURES_OK`:
    /// `RESET` -> `ACKNOWLEDGE` -> `DRIVER` -> intersect `wanted_features | VIRTIO_F_VERSION_1`
    /// -> write `FEATURES_OK` -> re-read and confirm `FEATURES_OK` remained set.
    ///
    /// Returns the 64-bit negotiated feature mask.
    pub fn negotiate_features(
        &mut self,
        expected: VirtioDeviceKind,
        wanted_features: u64,
    ) -> Result<u64, VirtioFault> {
        let _vendor = self.probe_expected(expected)?;
        self.reset();

        let mut status = VirtioStatus::ACKNOWLEDGE;
        self.bus.write_u32(reg::STATUS, status.raw());

        status = status.union(VirtioStatus::DRIVER);
        self.bus.write_u32(reg::STATUS, status.raw());

        let device_features = self.read_device_features();
        if (device_features & VIRTIO_F_VERSION_1) == 0 {
            self.mark_failed();
            return Err(VirtioFault::FeaturesRejected);
        }

        let negotiated = (device_features & wanted_features) | VIRTIO_F_VERSION_1;
        self.write_driver_features(negotiated);

        status = status.union(VirtioStatus::FEATURES_OK);
        self.bus.write_u32(reg::STATUS, status.raw());

        let confirmed = self.status();
        if !confirmed.contains(VirtioStatus::FEATURES_OK) {
            self.mark_failed();
            return Err(VirtioFault::FeaturesRejected);
        }

        Ok(negotiated)
    }

    /// Configures and activates Split Virtqueue `queue_index` of `queue_size` descriptors.
    pub fn configure_queue(
        &mut self,
        queue_index: u16,
        queue_size: u16,
        addrs: QueueAddresses,
    ) -> Result<(), VirtioFault> {
        self.bus.write_u32(reg::QUEUE_SEL, u32::from(queue_index));

        if self.bus.read_u32(reg::QUEUE_READY) != 0 {
            return Err(VirtioFault::QueueAlreadyReady(queue_index));
        }

        let max_size = self.bus.read_u32(reg::QUEUE_NUM_MAX) as u16;
        if max_size == 0 {
            return Err(VirtioFault::QueueUnavailable {
                queue: queue_index,
                max_size,
            });
        }
        if queue_size == 0 || !queue_size.is_power_of_two() || queue_size > max_size {
            return Err(VirtioFault::InvalidQueueSize {
                requested: queue_size,
                max_size,
            });
        }

        self.bus.write_u32(reg::QUEUE_NUM, u32::from(queue_size));
        self.bus
            .write_u32(reg::QUEUE_DESC_LOW, addrs.desc_phys() as u32);
        self.bus
            .write_u32(reg::QUEUE_DESC_HIGH, (addrs.desc_phys() >> 32) as u32);
        self.bus
            .write_u32(reg::QUEUE_DRIVER_LOW, addrs.driver_phys() as u32);
        self.bus
            .write_u32(reg::QUEUE_DRIVER_HIGH, (addrs.driver_phys() >> 32) as u32);
        self.bus
            .write_u32(reg::QUEUE_DEVICE_LOW, addrs.device_phys() as u32);
        self.bus
            .write_u32(reg::QUEUE_DEVICE_HIGH, (addrs.device_phys() >> 32) as u32);
        self.bus.write_u32(reg::QUEUE_READY, 1);

        Ok(())
    }

    /// Marks the device live (`DRIVER_OK`), completing VirtIO 1.2 initialization.
    pub fn finish_init(&mut self) {
        let next = self.status().union(VirtioStatus::DRIVER_OK);
        self.bus.write_u32(reg::STATUS, next.raw());
    }

    /// Marks the device as `FAILED` per VirtIO 1.2 Section 3.1.1 error handling.
    pub fn mark_failed(&mut self) {
        let next = self.status().union(VirtioStatus::FAILED);
        self.bus.write_u32(reg::STATUS, next.raw());
    }

    /// Rings the device doorbell for `queue_index`.
    pub fn notify_queue(&mut self, queue_index: u16) {
        self.bus
            .write_u32(reg::QUEUE_NOTIFY, u32::from(queue_index));
    }

    /// Reads and acknowledges any pending VirtIO MMIO interrupt bits, returning the latched mask.
    pub fn acknowledge_interrupt(&mut self) -> u32 {
        let status = self.bus.read_u32(reg::INTERRUPT_STATUS);
        if status != 0 {
            self.bus.write_u32(reg::INTERRUPT_ACK, status);
        }
        status
    }

    /// Reads a 32-bit little-endian word from device configuration space at `config_offset`.
    #[must_use]
    pub fn read_config_u32(&self, config_offset: usize) -> u32 {
        self.bus.read_config_u32(config_offset)
    }

    /// Writes a 32-bit little-endian word into device configuration space at `config_offset`.
    pub fn write_config_u32(&mut self, config_offset: usize, value: u32) {
        self.bus.write_config_u32(config_offset, value);
    }

    /// Reads an atomic 64-bit little-endian value from device configuration space using
    /// `CONFIG_GENERATION` retry protection (VirtIO 1.2 Section 2.4).
    #[must_use]
    pub fn read_config_u64(&self, config_offset: usize) -> u64 {
        loop {
            let gen_before = self.bus.read_u32(reg::CONFIG_GENERATION);
            let lo = u64::from(self.bus.read_config_u32(config_offset));
            let hi = u64::from(self.bus.read_config_u32(config_offset + 4));
            let gen_after = self.bus.read_u32(reg::CONFIG_GENERATION);
            if gen_before == gen_after {
                return lo | (hi << 32);
            }
        }
    }

    /// Reads `N` bytes atomically from device configuration space starting at `config_offset`.
    #[must_use]
    pub fn read_config_bytes<const N: usize>(&self, config_offset: usize) -> [u8; N] {
        loop {
            let gen_before = self.bus.read_u32(reg::CONFIG_GENERATION);
            let mut out = [0_u8; N];
            let mut i = 0;
            while i < N {
                out[i] = self.bus.read_config_u8(config_offset + i);
                i += 1;
            }
            let gen_after = self.bus.read_u32(reg::CONFIG_GENERATION);
            if gen_before == gen_after {
                return out;
            }
        }
    }

    fn read_device_features(&mut self) -> u64 {
        self.bus.write_u32(reg::DEVICE_FEATURES_SEL, 0);
        let lo = u64::from(self.bus.read_u32(reg::DEVICE_FEATURES));
        self.bus.write_u32(reg::DEVICE_FEATURES_SEL, 1);
        let hi = u64::from(self.bus.read_u32(reg::DEVICE_FEATURES));
        lo | (hi << 32)
    }

    fn write_driver_features(&mut self, features: u64) {
        self.bus.write_u32(reg::DRIVER_FEATURES_SEL, 0);
        self.bus.write_u32(reg::DRIVER_FEATURES, features as u32);
        self.bus.write_u32(reg::DRIVER_FEATURES_SEL, 1);
        self.bus
            .write_u32(reg::DRIVER_FEATURES, (features >> 32) as u32);
    }
}

/// Composable [`MmioRegisterBus`] decorator counting control writes and queue doorbells.
pub struct CountedBus<B> {
    origin: B,
    writes: u64,
    notifies: u64,
}

impl<B> CountedBus<B> {
    /// Primary code-free constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self {
            origin,
            writes: 0,
            notifies: 0,
        }
    }

    /// Total control register writes observed.
    #[must_use]
    pub const fn writes(&self) -> u64 {
        self.writes
    }

    /// Total `QUEUE_NOTIFY` doorbell writes observed.
    #[must_use]
    pub const fn notifies(&self) -> u64 {
        self.notifies
    }

    /// Borrows the inner bus.
    #[must_use]
    pub const fn inner(&self) -> &B {
        &self.origin
    }
}

impl<B: MmioRegisterBus> MmioRegisterBus for CountedBus<B> {
    fn read_u32(&self, offset: usize) -> u32 {
        self.origin.read_u32(offset)
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        self.writes = self.writes.saturating_add(1);
        if offset == reg::QUEUE_NOTIFY {
            self.notifies = self.notifies.saturating_add(1);
        }
        self.origin.write_u32(offset, value);
    }

    fn read_config_u8(&self, config_offset: usize) -> u8 {
        self.origin.read_config_u8(config_offset)
    }

    fn read_config_u32(&self, config_offset: usize) -> u32 {
        self.origin.read_config_u32(config_offset)
    }

    fn write_config_u32(&mut self, config_offset: usize, value: u32) {
        self.origin.write_config_u32(config_offset, value);
    }
}

/// Deterministic in-memory VirtIO MMIO v2 register bus fake for unit tests and `adapter-linux-sim`.
pub struct FakeVirtioBus {
    magic: u32,
    version: u32,
    device_id: u32,
    vendor_id: u32,
    device_features: u64,
    device_features_sel: u32,
    driver_features: u64,
    driver_features_sel: u32,
    reject_features: bool,
    status: u32,
    queue_sel: u32,
    queue_max: [u16; 4],
    queue_num: [u16; 4],
    queue_ready: [bool; 4],
    queue_desc: [u64; 4],
    queue_driver: [u64; 4],
    queue_device: [u64; 4],
    notify_count: u64,
    last_notified_queue: Option<u16>,
    interrupt_status: u32,
    config: [u8; 64],
}

impl FakeVirtioBus {
    /// Constructs a modern VirtIO MMIO v2 fake device of `kind` with `device_features`.
    #[must_use]
    pub const fn new(kind: VirtioDeviceKind, device_features: u64) -> Self {
        Self {
            magic: VIRTIO_MMIO_MAGIC,
            version: VIRTIO_MMIO_VERSION_MODERN,
            device_id: kind.device_id(),
            vendor_id: 0x554d_4551, // "QEMU"
            device_features: device_features | VIRTIO_F_VERSION_1,
            device_features_sel: 0,
            driver_features: 0,
            driver_features_sel: 0,
            reject_features: false,
            status: 0,
            queue_sel: 0,
            queue_max: [16, 16, 0, 0],
            queue_num: [0; 4],
            queue_ready: [false; 4],
            queue_desc: [0; 4],
            queue_driver: [0; 4],
            queue_device: [0; 4],
            notify_count: 0,
            last_notified_queue: None,
            interrupt_status: 0,
            config: [0; 64],
        }
    }

    /// Overrides the `MAGIC_VALUE` register (for negative probe tests).
    #[must_use]
    pub const fn with_magic(mut self, magic: u32) -> Self {
        self.magic = magic;
        self
    }

    /// Overrides the `VERSION` register (for legacy v1 rejection tests).
    #[must_use]
    pub const fn with_version(mut self, version: u32) -> Self {
        self.version = version;
        self
    }

    /// Overrides `DEVICE_ID` (e.g. `0` for empty slot tests).
    #[must_use]
    pub const fn with_device_id(mut self, device_id: u32) -> Self {
        self.device_id = device_id;
        self
    }

    /// Configures the fake to clear `FEATURES_OK` during negotiation.
    #[must_use]
    pub const fn rejecting_features(mut self) -> Self {
        self.reject_features = true;
        self
    }

    /// Sets the `QUEUE_NUM_MAX` for queue `index`.
    #[must_use]
    pub const fn with_queue_max(mut self, index: usize, max: u16) -> Self {
        self.queue_max[index] = max;
        self
    }

    /// Writes a 64-bit little-endian value into device config space at `offset`.
    pub fn set_config_u64(&mut self, offset: usize, value: u64) {
        let bytes = value.to_le_bytes();
        let mut i = 0;
        while i < 8 {
            self.config[offset + i] = bytes[i];
            i += 1;
        }
    }

    /// Copies `bytes` into device config space at `offset`.
    pub fn set_config_bytes(&mut self, offset: usize, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            self.config[offset + i] = bytes[i];
            i += 1;
        }
    }

    /// Latches `mask` into `INTERRUPT_STATUS`.
    pub fn raise_interrupt(&mut self, mask: u32) {
        self.interrupt_status |= mask;
    }

    /// Returns the negotiated 64-bit driver feature mask written by the driver.
    #[must_use]
    pub const fn driver_features(&self) -> u64 {
        self.driver_features
    }

    /// Total number of `QUEUE_NOTIFY` doorbells received.
    #[must_use]
    pub const fn notify_count(&self) -> u64 {
        self.notify_count
    }

    /// Most recently notified queue index, if any.
    #[must_use]
    pub const fn last_notified_queue(&self) -> Option<u16> {
        self.last_notified_queue
    }

    /// Returns whether queue `index` was configured and marked ready.
    #[must_use]
    pub const fn is_queue_ready(&self, index: usize) -> bool {
        index < 4 && self.queue_ready[index]
    }
}

impl MmioRegisterBus for FakeVirtioBus {
    fn read_u32(&self, offset: usize) -> u32 {
        match offset {
            reg::MAGIC_VALUE => self.magic,
            reg::VERSION => self.version,
            reg::DEVICE_ID => self.device_id,
            reg::VENDOR_ID => self.vendor_id,
            reg::DEVICE_FEATURES => match self.device_features_sel {
                0 => self.device_features as u32,
                1 => (self.device_features >> 32) as u32,
                _ => 0,
            },
            reg::QUEUE_NUM_MAX => {
                let idx = self.queue_sel as usize;
                if idx < self.queue_max.len() {
                    u32::from(self.queue_max[idx])
                } else {
                    0
                }
            }
            reg::QUEUE_READY => {
                let idx = self.queue_sel as usize;
                u32::from(idx < self.queue_ready.len() && self.queue_ready[idx])
            }
            reg::INTERRUPT_STATUS => self.interrupt_status,
            reg::STATUS => self.status,
            reg::CONFIG_GENERATION => 0,
            _ => 0,
        }
    }

    fn write_u32(&mut self, offset: usize, value: u32) {
        let q = self.queue_sel as usize;
        match offset {
            reg::DEVICE_FEATURES_SEL => self.device_features_sel = value,
            reg::DRIVER_FEATURES_SEL => self.driver_features_sel = value,
            reg::DRIVER_FEATURES => match self.driver_features_sel {
                0 => {
                    self.driver_features =
                        (self.driver_features & 0xffff_ffff_0000_0000) | u64::from(value);
                }
                1 => {
                    self.driver_features =
                        (self.driver_features & 0x0000_0000_ffff_ffff) | (u64::from(value) << 32);
                }
                _ => {}
            },
            reg::QUEUE_SEL => self.queue_sel = value,
            reg::QUEUE_NUM if q < self.queue_num.len() => self.queue_num[q] = value as u16,
            reg::QUEUE_READY if q < self.queue_ready.len() => self.queue_ready[q] = value != 0,
            reg::QUEUE_DESC_LOW if q < self.queue_desc.len() => {
                self.queue_desc[q] =
                    (self.queue_desc[q] & 0xffff_ffff_0000_0000) | u64::from(value);
            }
            reg::QUEUE_DESC_HIGH if q < self.queue_desc.len() => {
                self.queue_desc[q] =
                    (self.queue_desc[q] & 0x0000_0000_ffff_ffff) | (u64::from(value) << 32);
            }
            reg::QUEUE_DRIVER_LOW if q < self.queue_driver.len() => {
                self.queue_driver[q] =
                    (self.queue_driver[q] & 0xffff_ffff_0000_0000) | u64::from(value);
            }
            reg::QUEUE_DRIVER_HIGH if q < self.queue_driver.len() => {
                self.queue_driver[q] =
                    (self.queue_driver[q] & 0x0000_0000_ffff_ffff) | (u64::from(value) << 32);
            }
            reg::QUEUE_DEVICE_LOW if q < self.queue_device.len() => {
                self.queue_device[q] =
                    (self.queue_device[q] & 0xffff_ffff_0000_0000) | u64::from(value);
            }
            reg::QUEUE_DEVICE_HIGH if q < self.queue_device.len() => {
                self.queue_device[q] =
                    (self.queue_device[q] & 0x0000_0000_ffff_ffff) | (u64::from(value) << 32);
            }
            reg::QUEUE_NOTIFY => {
                self.notify_count = self.notify_count.saturating_add(1);
                self.last_notified_queue = Some(value as u16);
            }
            reg::INTERRUPT_ACK => {
                self.interrupt_status &= !value;
            }
            reg::STATUS => {
                if value == 0 {
                    self.status = 0;
                    self.driver_features = 0;
                    self.queue_ready = [false; 4];
                } else if self.reject_features && (value & VirtioStatus::FEATURES_OK.raw()) != 0 {
                    self.status = value & !VirtioStatus::FEATURES_OK.raw();
                } else {
                    self.status = value;
                }
            }
            _ => {}
        }
    }

    fn read_config_u8(&self, config_offset: usize) -> u8 {
        self.config[config_offset]
    }

    fn read_config_u32(&self, config_offset: usize) -> u32 {
        u32::from_le_bytes([
            self.config[config_offset],
            self.config[config_offset + 1],
            self.config[config_offset + 2],
            self.config[config_offset + 3],
        ])
    }

    fn write_config_u32(&mut self, config_offset: usize, value: u32) {
        let bytes = value.to_le_bytes();
        let mut i = 0;
        while i < 4 {
            self.config[config_offset + i] = bytes[i];
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_completes_virtio_v2_handshake_and_queue_configuration() {
        let mut bus = FakeVirtioBus::new(VirtioDeviceKind::Block, 0x10);
        bus.set_config_u64(0, 128);
        let mut transport = VirtioMmioTransport::new(CountedBus::new(bus));

        let features = transport
            .negotiate_features(VirtioDeviceKind::Block, 0x10)
            .expect("handshake should succeed");
        assert_eq!(features, VIRTIO_F_VERSION_1 | 0x10);
        assert_eq!(transport.read_config_u64(0), 128);

        transport
            .configure_queue(
                0,
                8,
                QueueAddresses::new(0x4100_0000, 0x4100_1000, 0x4100_2000),
            )
            .expect("queue 0 setup should succeed");
        transport.finish_init();
        transport.notify_queue(0);

        assert!(transport.status().contains(VirtioStatus::DRIVER_OK));
        assert!(transport.bus().inner().is_queue_ready(0));
        assert_eq!(transport.bus().notifies(), 1);
    }

    #[test]
    fn transport_rejects_bad_magic_legacy_version_and_rejected_features() {
        let bad_magic = VirtioMmioTransport::new(
            FakeVirtioBus::new(VirtioDeviceKind::Block, 0).with_magic(0xdead_beef),
        );
        assert_eq!(
            bad_magic.probe_device(),
            Err(VirtioFault::InvalidMagic(0xdead_beef))
        );

        let legacy = VirtioMmioTransport::new(
            FakeVirtioBus::new(VirtioDeviceKind::Block, 0).with_version(1),
        );
        assert_eq!(
            legacy.probe_device(),
            Err(VirtioFault::UnsupportedVersion(1))
        );

        let empty = VirtioMmioTransport::new(
            FakeVirtioBus::new(VirtioDeviceKind::Block, 0).with_device_id(0),
        );
        assert_eq!(empty.probe_device(), Err(VirtioFault::EmptySlot));

        let mut rejected = VirtioMmioTransport::new(
            FakeVirtioBus::new(VirtioDeviceKind::Network, 0).rejecting_features(),
        );
        assert_eq!(
            rejected.negotiate_features(VirtioDeviceKind::Network, 0),
            Err(VirtioFault::FeaturesRejected)
        );
        assert!(rejected.status().contains(VirtioStatus::FAILED));
    }

    #[test]
    fn transport_rejects_non_power_of_two_or_oversized_queues() {
        let mut transport = VirtioMmioTransport::new(
            FakeVirtioBus::new(VirtioDeviceKind::Block, 0).with_queue_max(0, 8),
        );
        let addrs = QueueAddresses::new(0x1000, 0x2000, 0x3000);
        assert_eq!(
            transport.configure_queue(0, 6, addrs),
            Err(VirtioFault::InvalidQueueSize {
                requested: 6,
                max_size: 8
            })
        );
        assert_eq!(
            transport.configure_queue(0, 16, addrs),
            Err(VirtioFault::InvalidQueueSize {
                requested: 16,
                max_size: 8
            })
        );
        assert_eq!(
            transport.configure_queue(2, 4, addrs),
            Err(VirtioFault::QueueUnavailable {
                queue: 2,
                max_size: 0
            })
        );
    }
}
