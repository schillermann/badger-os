use core::fmt;
use core::num::NonZeroU16;

use crate::capabilities::{DriverAdmissionPolicy, HardwareCapabilities};
use crate::captable::{
    CapKind, Capability, ChannelCap, ChannelRights, DmaCap, DmaStreamId, EndpointId, IrqCap,
    MmioCap, SandboxProfile, TimerCap, TimerRights,
};
use crate::console::{Console, Scribe, TaggedConsole};
use crate::context::{ContextFault, TaskBootstrap};
use crate::domain::{CapSlot, DomainId};
use crate::fdt::{BoardInventory, DeviceKind, PeripheralEntry};
use crate::platform::Platform;
use crate::process::{
    ProcessBlueprint, ProcessCapOp, ProcessCapOutcome, ProcessFault, ProcessSpace, ProcessStep,
};
use crate::quota::{CpuQuota, ProcessQuota, RamQuota};
use crate::schedule::{ExitReason, ProcessSpec, ScheduleFault, TaskTransition};
use crate::timer::TimerQuantum;

/// Maximum UTF-8 byte length of a [`ServiceLabel`].
pub const MAX_SERVICE_LABEL_BYTES: usize = 32;

/// Maximum declarative capability grants permitted in a single [`ServiceManifest`].
pub const MAX_MANIFEST_GRANTS: usize = 8;

/// Maximum services supported in a default [`BootManifest`].
pub const DEFAULT_MAX_BOOT_SERVICES: usize = 8;

const STACK_ALIGNMENT_MASK: u64 = 0xf;

/// Typed failure produced when constructing or parsing declarative service manifests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestFault {
    /// Service label was empty.
    EmptyLabel,
    /// Service label exceeded [`MAX_SERVICE_LABEL_BYTES`].
    LabelTooLong,
    /// Service label contained an illegal character (must be ASCII `[A-Za-z0-9._-]`).
    InvalidLabelChar,
    /// Entry instruction pointer was null, stack pointer was null, or stack was not 16-byte aligned.
    InvalidEntrySeed,
    /// `cap_quota`, CPU budget/period, RAM pages, or DMA max pages was zero or invalid.
    InvalidQuota,
    /// Manifest requested a capability kind forbidden by its [`ServiceRole`]'s [`SandboxProfile`].
    GrantForbiddenByRole,
    /// Manifest requested a kernel-owned peripheral (`GicV2` or `ArmGenericTimer`).
    KernelPeripheralForbidden,
    /// Manifest declared a duplicate or conflicting capability grant within the same service.
    DuplicateGrant,
    /// Manifest exceeded [`MAX_MANIFEST_GRANTS`] or its own `cap_quota`.
    GrantCapacityExceeded,
    /// Declarative manifest text failed syntax or required-field validation.
    MalformedSyntax,
    /// [`BootManifest`] reached its fixed service capacity.
    ManifestCapacityExceeded,
    /// Two manifests in a [`BootManifest`] declared the same [`ServiceLabel`].
    DuplicateServiceLabel,
    /// Two manifests in a [`BootManifest`] claimed the same exclusive hardware resource.
    ConflictingHardwareClaim,
}

impl fmt::Display for ManifestFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyLabel => f.write_str("service label must not be empty"),
            Self::LabelTooLong => f.write_str("service label exceeds maximum length"),
            Self::InvalidLabelChar => f.write_str("service label contains invalid character"),
            Self::InvalidEntrySeed => {
                f.write_str("entry seed requires non-null entry and 16-byte aligned stack")
            }
            Self::InvalidQuota => f.write_str("manifest quota values are zero or inconsistent"),
            Self::GrantForbiddenByRole => {
                f.write_str("requested capability grant is forbidden by service role")
            }
            Self::KernelPeripheralForbidden => {
                f.write_str("kernel-owned peripheral cannot be granted to user space")
            }
            Self::DuplicateGrant => {
                f.write_str("duplicate or conflicting capability grant in manifest")
            }
            Self::GrantCapacityExceeded => f.write_str("manifest grant count exceeds capacity"),
            Self::MalformedSyntax => f.write_str("malformed declarative manifest syntax"),
            Self::ManifestCapacityExceeded => {
                f.write_str("boot manifest service capacity exceeded")
            }
            Self::DuplicateServiceLabel => f.write_str("duplicate service label in boot manifest"),
            Self::ConflictingHardwareClaim => {
                f.write_str("conflicting exclusive hardware claim across services")
            }
        }
    }
}

/// Typed failure returned by [`RootAuthority`] and [`BootSequence`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InitFault {
    /// Declarative manifest validation failed.
    Manifest(ManifestFault),
    /// Bus-master driver lacked safe-Rust verification on a board without a hardware IOMMU.
    UnsafeBusMasterRejected,
    /// Requested hardware peripheral `(kind, index)` was not found in [`BoardInventory`].
    PeripheralNotFound { kind: DeviceKind, index: u8 },
    /// Discovered hardware peripheral had no valid 4 KiB-aligned MMIO aperture.
    PeripheralLacksMmio { kind: DeviceKind, index: u8 },
    /// Discovered hardware peripheral had no interrupt line in [`BoardInventory`].
    PeripheralLacksIrq { kind: DeviceKind, index: u8 },
    /// Requested exclusive hardware resource (MMIO, IRQ, or DMA stream) is held by a live service.
    HardwareAlreadyClaimed,
    /// A live service with the same [`ServiceLabel`] is already admitted.
    DuplicateServiceLabel,
    /// Target [`DomainId`] is not tracked as a live service in this authority.
    ServiceNotFound(DomainId),
    /// Monotonic user [`DomainId`] space is exhausted.
    DomainExhausted,
    /// Fixed-capacity service table in [`TableRootAuthority`] is full.
    AuthorityFull,
    /// Authority has been sealed against post-boot admissions by [`SealedRootAuthority`].
    AuthoritySealed,
    /// Active service count reached [`CappedRootAuthority`]'s configured ceiling.
    QuotaExceeded,
    /// [`RoleFilteredRootAuthority`] rejected this [`ServiceRole`].
    RoleForbidden,
    /// Underlying [`ProcessSpace`] rejected spawn, capability grant, or termination.
    Process(ProcessFault),
}

impl fmt::Display for InitFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Manifest(fault) => write!(f, "manifest fault: {fault}"),
            Self::UnsafeBusMasterRejected => {
                f.write_str("unverified bus-master driver rejected on IOMMU-less board")
            }
            Self::PeripheralNotFound { kind, index } => {
                write!(f, "peripheral {kind:?}[{index}] not found in board FDT")
            }
            Self::PeripheralLacksMmio { kind, index } => {
                write!(
                    f,
                    "peripheral {kind:?}[{index}] lacks a 4 KiB-aligned MMIO span"
                )
            }
            Self::PeripheralLacksIrq { kind, index } => {
                write!(f, "peripheral {kind:?}[{index}] lacks an IRQ line in FDT")
            }
            Self::HardwareAlreadyClaimed => {
                f.write_str("exclusive hardware resource is already claimed by a live service")
            }
            Self::DuplicateServiceLabel => {
                f.write_str("service label is already active in root authority")
            }
            Self::ServiceNotFound(domain) => {
                write!(
                    f,
                    "domain {} is not registered in root authority",
                    domain.raw()
                )
            }
            Self::DomainExhausted => f.write_str("user domain identifier space exhausted"),
            Self::AuthorityFull => f.write_str("root authority service table is full"),
            Self::AuthoritySealed => f.write_str("root authority is sealed against new admissions"),
            Self::QuotaExceeded => f.write_str("root authority active service ceiling exceeded"),
            Self::RoleForbidden => f.write_str("service role is forbidden by authority policy"),
            Self::Process(fault) => write!(f, "process space fault: {fault:?}"),
        }
    }
}

/// Validated, immutable ASCII service identifier (`1..=32` bytes, `[A-Za-z0-9._-]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ServiceLabel {
    bytes: [u8; MAX_SERVICE_LABEL_BYTES],
    len: u8,
}

impl ServiceLabel {
    const fn from_parts(bytes: [u8; MAX_SERVICE_LABEL_BYTES], len: u8) -> Self {
        Self { bytes, len }
    }

    /// Validates and constructs a [`ServiceLabel`] from `text`.
    pub fn new(text: &str) -> Result<Self, ManifestFault> {
        let raw = text.as_bytes();
        if raw.is_empty() {
            return Err(ManifestFault::EmptyLabel);
        }
        if raw.len() > MAX_SERVICE_LABEL_BYTES {
            return Err(ManifestFault::LabelTooLong);
        }
        let mut bytes = [0_u8; MAX_SERVICE_LABEL_BYTES];
        let mut i = 0;
        while i < raw.len() {
            let b = raw[i];
            let valid = b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.';
            if !valid {
                return Err(ManifestFault::InvalidLabelChar);
            }
            bytes[i] = b;
            i += 1;
        }
        Ok(Self::from_parts(bytes, raw.len() as u8))
    }

    /// Returns the validated service name as `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("")
    }
}

impl fmt::Display for ServiceLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Least-privilege trust class declared by a [`ServiceManifest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceRole {
    /// Deterministic pure-computation / media-decoder app (`PageCap` + `ChannelCap` only; no clock).
    PureApp,
    /// Standard user-space application (`PageCap` + `ChannelCap` + optional `TimerCap`).
    Application,
    /// Isolated MMIO + IRQ peripheral driver (e.g. PL011 UART, GPIO, I2C, SPI; no `DmaCap`).
    MmioDriver,
    /// Controlled SoC DMA peripheral driver (validated `DmaCap` + `PageCap`).
    SocDmaDriver,
    /// Bus-master DMA driver (PCIe, NVMe, USB xHCI); requires IOMMU or verified safe Rust.
    BusMasterDriver { safe_rust_verified: bool },
}

impl ServiceRole {
    /// Derives the strict least-privilege [`SandboxProfile`] for this role.
    #[must_use]
    pub const fn profile(self) -> SandboxProfile {
        match self {
            Self::PureApp => SandboxProfile::PURE_COMPUTATION,
            Self::Application => SandboxProfile::APPLICATION,
            Self::MmioDriver => SandboxProfile::MMIO_DRIVER,
            Self::SocDmaDriver | Self::BusMasterDriver { .. } => SandboxProfile::DMA_DRIVER,
        }
    }

    /// Verifies that this role is admissible under the board's [`DriverAdmissionPolicy`]
    /// (*Tell, Don't Ask*).
    pub const fn validate_admission(self, policy: DriverAdmissionPolicy) -> Result<(), InitFault> {
        match (self, policy) {
            (
                Self::BusMasterDriver {
                    safe_rust_verified: false,
                },
                DriverAdmissionPolicy::RequireVerifiedSafeRust,
            ) => Err(InitFault::UnsafeBusMasterRejected),
            _ => Ok(()),
        }
    }

    /// Returns `true` when this role is a hardware device driver class.
    #[must_use]
    pub const fn is_driver(self) -> bool {
        matches!(
            self,
            Self::MmioDriver | Self::SocDmaDriver | Self::BusMasterDriver { .. }
        )
    }

    fn parse(raw: &str) -> Result<Self, ManifestFault> {
        match raw {
            "pure-app" => Ok(Self::PureApp),
            "app" | "application" => Ok(Self::Application),
            "mmio-driver" => Ok(Self::MmioDriver),
            "soc-dma-driver" => Ok(Self::SocDmaDriver),
            "bus-master-driver" => Ok(Self::BusMasterDriver {
                safe_rust_verified: false,
            }),
            "bus-master-safe-driver" => Ok(Self::BusMasterDriver {
                safe_rust_verified: true,
            }),
            _ => Err(ManifestFault::MalformedSyntax),
        }
    }
}

impl fmt::Display for ServiceRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PureApp => f.write_str("pure-app"),
            Self::Application => f.write_str("application"),
            Self::MmioDriver => f.write_str("mmio-driver"),
            Self::SocDmaDriver => f.write_str("soc-dma-driver"),
            Self::BusMasterDriver {
                safe_rust_verified: true,
            } => f.write_str("bus-master-safe-driver"),
            Self::BusMasterDriver {
                safe_rust_verified: false,
            } => f.write_str("bus-master-driver"),
        }
    }
}

/// Domain-independent initial execution seed (`entry_pc`, 16-byte aligned `stack_top`, `arg0`).
///
/// Declarative manifests never embed raw kernel [`DomainId`]s; [`RootAuthority`] assigns a fresh
/// isolated [`DomainId`] at admission time and binds this seed via [`Self::bind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntrySeed {
    entry_pc: u64,
    stack_top: u64,
    arg0: u64,
}

impl EntrySeed {
    const fn from_parts(entry_pc: u64, stack_top: u64, arg0: u64) -> Self {
        Self {
            entry_pc,
            stack_top,
            arg0,
        }
    }

    /// Validates and constructs an [`EntrySeed`] (`entry_pc != 0`, `stack_top != 0`, 16-byte aligned).
    pub const fn new(entry_pc: u64, stack_top: u64, arg0: u64) -> Result<Self, ManifestFault> {
        if entry_pc == 0 || stack_top == 0 || (stack_top & STACK_ALIGNMENT_MASK) != 0 {
            return Err(ManifestFault::InvalidEntrySeed);
        }
        Ok(Self::from_parts(entry_pc, stack_top, arg0))
    }

    /// Binds this seed to an authority-allocated user `domain`, producing a [`TaskBootstrap`].
    pub const fn bind(self, domain: DomainId) -> Result<TaskBootstrap, ContextFault> {
        TaskBootstrap::new(domain, self.entry_pc, self.stack_top, self.arg0)
    }

    /// Returns the initial instruction pointer.
    #[must_use]
    pub const fn entry_pc(self) -> u64 {
        self.entry_pc
    }

    /// Returns the 16-byte-aligned initial stack pointer.
    #[must_use]
    pub const fn stack_top(self) -> u64 {
        self.stack_top
    }

    /// Returns the initial ABI argument word (`x0` / `a0`).
    #[must_use]
    pub const fn arg0(self) -> u64 {
        self.arg0
    }
}

/// Declarative least-privilege capability grant requested inside a [`ServiceManifest`].
///
/// Hardware capabilities (`DeviceMmio`, `DeviceIrq`) reference logical FDT peripheral classes
/// rather than raw physical addresses or IRQ numbers; [`RootAuthority`] resolves them dynamically
/// against [`BoardInventory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapGrantSpec {
    /// IPC endpoint communication capability with explicit directional [`ChannelRights`].
    Channel {
        endpoint: EndpointId,
        rights: ChannelRights,
    },
    /// Exclusive peripheral MMIO aperture resolved from `index`-th FDT `kind` peripheral.
    DeviceMmio { kind: DeviceKind, index: u8 },
    /// Exclusive peripheral interrupt line resolved from `index`-th FDT `kind` peripheral.
    DeviceIrq { kind: DeviceKind, index: u8 },
    /// Exclusive controlled SoC DMA stream with maximum concurrent DMA page ceiling.
    SocDma {
        stream: DmaStreamId,
        max_pages: NonZeroU16,
    },
    /// Clock read or timer alarm capability with minimum quantum floor.
    Timer {
        rights: TimerRights,
        min_quantum: TimerQuantum,
    },
}

impl CapGrantSpec {
    /// Returns the coarse [`CapKind`] enforced against [`SandboxProfile`].
    #[must_use]
    pub const fn kind(self) -> CapKind {
        match self {
            Self::Channel { .. } => CapKind::Channel,
            Self::DeviceMmio { .. } => CapKind::Mmio,
            Self::DeviceIrq { .. } => CapKind::Irq,
            Self::SocDma { .. } => CapKind::Dma,
            Self::Timer { .. } => CapKind::Timer,
        }
    }

    /// Rejects kernel-owned hardware peripherals (`GicV2`, `ArmGenericTimer`).
    pub const fn validate_peripheral(self) -> Result<(), ManifestFault> {
        match self {
            Self::DeviceMmio {
                kind: DeviceKind::GicV2 | DeviceKind::ArmGenericTimer,
                ..
            }
            | Self::DeviceIrq {
                kind: DeviceKind::GicV2 | DeviceKind::ArmGenericTimer,
                ..
            } => Err(ManifestFault::KernelPeripheralForbidden),
            _ => Ok(()),
        }
    }

    /// Returns `true` when `self` and `other` claim the same exclusive hardware resource across
    /// different services (including split-brain MMIO vs. IRQ claims on the same peripheral).
    #[must_use]
    pub const fn conflicts_exclusively_with(self, other: Self) -> bool {
        match (self, other) {
            (
                Self::DeviceMmio {
                    kind: k1,
                    index: i1,
                }
                | Self::DeviceIrq {
                    kind: k1,
                    index: i1,
                },
                Self::DeviceMmio {
                    kind: k2,
                    index: i2,
                }
                | Self::DeviceIrq {
                    kind: k2,
                    index: i2,
                },
            ) => device_kind_eq(k1, k2) && i1 == i2,
            (Self::SocDma { stream: s1, .. }, Self::SocDma { stream: s2, .. }) => {
                s1.raw() == s2.raw()
            }
            _ => false,
        }
    }

    /// Returns `true` when `self` and `other` are duplicate or conflicting within one manifest.
    ///
    /// A single driver manifest may hold both `DeviceMmio` and `DeviceIrq` for the same peripheral,
    /// but cannot duplicate identical hardware claims, the same IPC endpoint, or multiple timers.
    #[must_use]
    const fn duplicates_in_manifest(self, other: Self) -> bool {
        match (self, other) {
            (
                Self::DeviceMmio {
                    kind: k1,
                    index: i1,
                },
                Self::DeviceMmio {
                    kind: k2,
                    index: i2,
                },
            )
            | (
                Self::DeviceIrq {
                    kind: k1,
                    index: i1,
                },
                Self::DeviceIrq {
                    kind: k2,
                    index: i2,
                },
            ) => device_kind_eq(k1, k2) && i1 == i2,
            (Self::SocDma { stream: s1, .. }, Self::SocDma { stream: s2, .. }) => {
                s1.raw() == s2.raw()
            }
            (Self::Channel { endpoint: e1, .. }, Self::Channel { endpoint: e2, .. }) => {
                e1.raw() == e2.raw()
            }
            (Self::Timer { .. }, Self::Timer { .. }) => true,
            _ => false,
        }
    }

    /// Resolves this declarative grant against `inventory` into a concrete kernel [`Capability`].
    pub fn resolve(self, inventory: &BoardInventory) -> Result<Capability, InitFault> {
        self.validate_peripheral().map_err(InitFault::Manifest)?;
        match self {
            Self::Channel { endpoint, rights } => {
                Ok(Capability::Channel(ChannelCap::new(endpoint, rights)))
            }
            Self::DeviceMmio { kind, index } => {
                let entry = find_nth_peripheral(inventory, kind, index)
                    .ok_or(InitFault::PeripheralNotFound { kind, index })?;
                let span = entry
                    .mmio()
                    .and_then(|phys| phys.to_frame_span())
                    .ok_or(InitFault::PeripheralLacksMmio { kind, index })?;
                let cap =
                    MmioCap::new(span).ok_or(InitFault::PeripheralLacksMmio { kind, index })?;
                Ok(Capability::Mmio(cap))
            }
            Self::DeviceIrq { kind, index } => {
                let entry = find_nth_peripheral(inventory, kind, index)
                    .ok_or(InitFault::PeripheralNotFound { kind, index })?;
                let line = entry
                    .irq()
                    .ok_or(InitFault::PeripheralLacksIrq { kind, index })?;
                Ok(Capability::Irq(IrqCap::new(line)))
            }
            Self::SocDma { stream, max_pages } => {
                Ok(Capability::Dma(DmaCap::new(stream, max_pages)))
            }
            Self::Timer {
                rights,
                min_quantum,
            } => Ok(Capability::Timer(TimerCap::new(rights, min_quantum))),
        }
    }

    fn parse(raw: &str) -> Result<Self, ManifestFault> {
        let mut parts = raw.split(':');
        let kind = parts.next().ok_or(ManifestFault::MalformedSyntax)?;
        let a = parts.next().ok_or(ManifestFault::MalformedSyntax)?;
        let b = parts.next().ok_or(ManifestFault::MalformedSyntax)?;
        if parts.next().is_some() {
            return Err(ManifestFault::MalformedSyntax);
        }
        match kind {
            "channel" => {
                let ep = parse_u32(a)?;
                let rights = match b {
                    "send" => ChannelRights::SendOnly,
                    "recv" => ChannelRights::ReceiveOnly,
                    "rw" => ChannelRights::Bidirectional,
                    _ => return Err(ManifestFault::MalformedSyntax),
                };
                Ok(Self::Channel {
                    endpoint: EndpointId::new(ep),
                    rights,
                })
            }
            "mmio" => {
                let dev = parse_device_kind(a)?;
                let index = parse_u8(b)?;
                let spec = Self::DeviceMmio { kind: dev, index };
                spec.validate_peripheral()?;
                Ok(spec)
            }
            "irq" => {
                let dev = parse_device_kind(a)?;
                let index = parse_u8(b)?;
                let spec = Self::DeviceIrq { kind: dev, index };
                spec.validate_peripheral()?;
                Ok(spec)
            }
            "dma" => {
                let stream = parse_u16(a)?;
                let pages = NonZeroU16::new(parse_u16(b)?).ok_or(ManifestFault::InvalidQuota)?;
                Ok(Self::SocDma {
                    stream: DmaStreamId::new(stream),
                    max_pages: pages,
                })
            }
            "timer" => {
                let rights = match a {
                    "read" => TimerRights::ReadClock,
                    "arm" => TimerRights::ArmAndRead,
                    _ => return Err(ManifestFault::MalformedSyntax),
                };
                let micros = parse_u64(b)?;
                let min_quantum =
                    TimerQuantum::from_micros(micros).ok_or(ManifestFault::InvalidQuota)?;
                Ok(Self::Timer {
                    rights,
                    min_quantum,
                })
            }
            _ => Err(ManifestFault::MalformedSyntax),
        }
    }
}

impl fmt::Display for CapGrantSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Channel { endpoint, rights } => write!(f, "channel({endpoint}, {rights})"),
            Self::DeviceMmio { kind, index } => write!(f, "mmio({kind:?}[{index}])"),
            Self::DeviceIrq { kind, index } => write!(f, "irq({kind:?}[{index}])"),
            Self::SocDma { stream, max_pages } => {
                write!(f, "dma(stream={}, max={}p)", stream.raw(), max_pages.get())
            }
            Self::Timer {
                rights,
                min_quantum,
            } => write!(f, "timer({rights}, floor={min_quantum})"),
        }
    }
}

/// Immutable, least-privilege declarative manifest describing one isolated driver or application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceManifest {
    label: ServiceLabel,
    role: ServiceRole,
    seed: EntrySeed,
    quota: ProcessQuota,
    cap_quota: u16,
    grants: [Option<CapGrantSpec>; MAX_MANIFEST_GRANTS],
    grant_count: usize,
}

impl ServiceManifest {
    const fn from_parts(
        label: ServiceLabel,
        role: ServiceRole,
        seed: EntrySeed,
        quota: ProcessQuota,
        cap_quota: u16,
        grants: [Option<CapGrantSpec>; MAX_MANIFEST_GRANTS],
        grant_count: usize,
    ) -> Self {
        Self {
            label,
            role,
            seed,
            quota,
            cap_quota,
            grants,
            grant_count,
        }
    }

    /// Validates and constructs an empty-grant [`ServiceManifest`] (`cap_quota >= 1`).
    pub const fn new(
        label: ServiceLabel,
        role: ServiceRole,
        seed: EntrySeed,
        quota: ProcessQuota,
        cap_quota: u16,
    ) -> Result<Self, ManifestFault> {
        if cap_quota == 0 {
            return Err(ManifestFault::InvalidQuota);
        }
        Ok(Self::from_parts(
            label,
            role,
            seed,
            quota,
            cap_quota,
            [None; MAX_MANIFEST_GRANTS],
            0,
        ))
    }

    /// Returns a new [`ServiceManifest`] with `grant` appended after validating least-privilege
    /// role rules, kernel-peripheral exclusions, duplicate prevention, and `cap_quota`.
    pub const fn with_grant(mut self, grant: CapGrantSpec) -> Result<Self, ManifestFault> {
        if let Err(fault) = grant.validate_peripheral() {
            return Err(fault);
        }
        if !self.role.profile().permits(grant.kind()) {
            return Err(ManifestFault::GrantForbiddenByRole);
        }
        if self.grant_count >= MAX_MANIFEST_GRANTS || self.grant_count >= (self.cap_quota as usize)
        {
            return Err(ManifestFault::GrantCapacityExceeded);
        }
        let mut i = 0;
        while i < self.grant_count {
            if let Some(existing) = self.grants[i] {
                if existing.duplicates_in_manifest(grant) {
                    return Err(ManifestFault::DuplicateGrant);
                }
            }
            i += 1;
        }
        self.grants[self.grant_count] = Some(grant);
        self.grant_count += 1;
        Ok(self)
    }

    /// Parses a single declarative `[service]` manifest text block without heap allocation.
    pub fn parse(text: &str) -> Result<Self, ManifestFault> {
        let mut seen_header = false;
        let mut draft = ManifestDraft::empty();
        for raw_line in text.lines() {
            let line = strip_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line == "[service]" {
                if seen_header {
                    return Err(ManifestFault::MalformedSyntax);
                }
                seen_header = true;
                continue;
            }
            if !seen_header {
                return Err(ManifestFault::MalformedSyntax);
            }
            draft.apply_line(line)?;
        }
        if !seen_header {
            return Err(ManifestFault::MalformedSyntax);
        }
        draft.finish()
    }

    /// Returns the service's [`ServiceLabel`].
    #[must_use]
    pub const fn label(&self) -> ServiceLabel {
        self.label
    }

    /// Returns the service's [`ServiceRole`].
    #[must_use]
    pub const fn role(&self) -> ServiceRole {
        self.role
    }

    /// Returns the service's [`EntrySeed`].
    #[must_use]
    pub const fn seed(&self) -> EntrySeed {
        self.seed
    }

    /// Returns the service's CPU/RAM [`ProcessQuota`].
    #[must_use]
    pub const fn quota(&self) -> ProcessQuota {
        self.quota
    }

    /// Returns the service's maximum simultaneous `CapTable` slot ceiling.
    #[must_use]
    pub const fn cap_quota(&self) -> u16 {
        self.cap_quota
    }

    /// Returns the number of declared capability grants.
    #[must_use]
    pub const fn grant_count(&self) -> usize {
        self.grant_count
    }

    /// Returns the `index`-th declared [`CapGrantSpec`], if present.
    #[must_use]
    pub const fn grant(&self, index: usize) -> Option<CapGrantSpec> {
        if index < self.grant_count {
            self.grants[index]
        } else {
            None
        }
    }

    /// Constructs the [`ProcessBlueprint`] for spawning this service under `domain`.
    pub const fn blueprint(&self, domain: DomainId) -> Result<ProcessBlueprint, ContextFault> {
        match self.seed.bind(domain) {
            Ok(bootstrap) => Ok(ProcessBlueprint::new(
                self.role.profile(),
                self.cap_quota,
                ProcessSpec::new(bootstrap, self.quota),
            )),
            Err(fault) => Err(fault),
        }
    }

    /// Returns `true` when `self` and `other` claim any conflicting exclusive hardware resource.
    #[must_use]
    pub const fn conflicts_hardware_with(&self, other: &Self) -> bool {
        let mut i = 0;
        while i < self.grant_count {
            if let Some(left) = self.grants[i] {
                let mut j = 0;
                while j < other.grant_count {
                    if let Some(right) = other.grants[j] {
                        if left.conflicts_exclusively_with(right) {
                            return true;
                        }
                    }
                    j += 1;
                }
            }
            i += 1;
        }
        false
    }
}

impl fmt::Display for ServiceManifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "service({}, role={}, grants={}/{})",
            self.label, self.role, self.grant_count, self.cap_quota
        )
    }
}

/// Immutable, validated boot bundle of [`ServiceManifest`]s with zero duplicate labels and zero
/// conflicting exclusive hardware claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootManifest<const MAX_SERVICES: usize = DEFAULT_MAX_BOOT_SERVICES> {
    services: [Option<ServiceManifest>; MAX_SERVICES],
    count: usize,
}

impl<const MAX_SERVICES: usize> BootManifest<MAX_SERVICES> {
    const fn from_parts(services: [Option<ServiceManifest>; MAX_SERVICES], count: usize) -> Self {
        Self { services, count }
    }

    /// Constructs an empty [`BootManifest`].
    #[must_use]
    pub const fn empty() -> Self {
        Self::from_parts([None; MAX_SERVICES], 0)
    }

    /// Appends `manifest` after verifying capacity, label uniqueness, and exclusive hardware
    /// non-overlap against all previously added services.
    pub fn with_service(mut self, manifest: ServiceManifest) -> Result<Self, ManifestFault> {
        if self.count >= MAX_SERVICES {
            return Err(ManifestFault::ManifestCapacityExceeded);
        }
        let mut i = 0;
        while i < self.count {
            if let Some(existing) = &self.services[i] {
                if existing.label() == manifest.label() {
                    return Err(ManifestFault::DuplicateServiceLabel);
                }
                if existing.conflicts_hardware_with(&manifest) {
                    return Err(ManifestFault::ConflictingHardwareClaim);
                }
            }
            i += 1;
        }
        self.services[self.count] = Some(manifest);
        self.count += 1;
        Ok(self)
    }

    /// Parses a multi-`[service]` declarative boot manifest text into a validated [`BootManifest`].
    pub fn parse(text: &str) -> Result<Self, ManifestFault> {
        let mut bundle = Self::empty();
        let mut current: Option<ManifestDraft> = None;

        for raw_line in text.lines() {
            let line = strip_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line == "[service]" {
                if let Some(draft) = current.take() {
                    bundle = bundle.with_service(draft.finish()?)?;
                }
                current = Some(ManifestDraft::empty());
                continue;
            }
            match current.as_mut() {
                Some(draft) => draft.apply_line(line)?,
                None => return Err(ManifestFault::MalformedSyntax),
            }
        }

        if let Some(draft) = current {
            bundle = bundle.with_service(draft.finish()?)?;
        }
        Ok(bundle)
    }

    /// Number of validated services in this boot manifest.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Returns `true` when no services are declared.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Returns the `index`-th [`ServiceManifest`], if present.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&ServiceManifest> {
        if index < self.count {
            self.services[index].as_ref()
        } else {
            None
        }
    }
}

/// Pair associating a declarative [`CapGrantSpec`] with the process-local [`CapSlot`] assigned
/// inside the newly spawned service's `CapTable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrantedCap {
    spec: CapGrantSpec,
    slot: CapSlot,
}

impl GrantedCap {
    /// Primary code-free constructor binding `spec` and `slot`.
    #[must_use]
    pub const fn new(spec: CapGrantSpec, slot: CapSlot) -> Self {
        Self { spec, slot }
    }

    /// Returns the declarative [`CapGrantSpec`].
    #[must_use]
    pub const fn spec(self) -> CapGrantSpec {
        self.spec
    }

    /// Returns the process-local [`CapSlot`].
    #[must_use]
    pub const fn slot(self) -> CapSlot {
        self.slot
    }
}

/// Immutable receipt returned by [`RootAuthority::admit`] upon successfully spawning a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpawnReceipt {
    label: ServiceLabel,
    domain: DomainId,
    role: ServiceRole,
    grants: [Option<GrantedCap>; MAX_MANIFEST_GRANTS],
    grant_count: usize,
}

impl SpawnReceipt {
    const fn from_parts(
        label: ServiceLabel,
        domain: DomainId,
        role: ServiceRole,
        grants: [Option<GrantedCap>; MAX_MANIFEST_GRANTS],
        grant_count: usize,
    ) -> Self {
        Self {
            label,
            domain,
            role,
            grants,
            grant_count,
        }
    }

    /// Constructs a [`SpawnReceipt`] with explicit initial grants.
    #[must_use]
    pub const fn new(
        label: ServiceLabel,
        domain: DomainId,
        role: ServiceRole,
        grants: [Option<GrantedCap>; MAX_MANIFEST_GRANTS],
        grant_count: usize,
    ) -> Self {
        Self::from_parts(label, domain, role, grants, grant_count)
    }

    /// Returns the admitted service's [`ServiceLabel`].
    #[must_use]
    pub const fn label(&self) -> ServiceLabel {
        self.label
    }

    /// Returns the authority-assigned isolated user [`DomainId`].
    #[must_use]
    pub const fn domain(&self) -> DomainId {
        self.domain
    }

    /// Returns the service's [`ServiceRole`].
    #[must_use]
    pub const fn role(&self) -> ServiceRole {
        self.role
    }

    /// Returns the number of granted capabilities.
    #[must_use]
    pub const fn grant_count(&self) -> usize {
        self.grant_count
    }

    /// Returns the `index`-th [`GrantedCap`], if present.
    #[must_use]
    pub const fn grant(&self, index: usize) -> Option<GrantedCap> {
        if index < self.grant_count {
            self.grants[index]
        } else {
            None
        }
    }

    /// Resolves the assigned [`CapSlot`] matching `spec`, if present.
    #[must_use]
    pub fn slot_for(&self, spec: CapGrantSpec) -> Option<CapSlot> {
        let mut i = 0;
        while i < self.grant_count {
            if let Some(granted) = self.grants[i] {
                if granted.spec() == spec {
                    return Some(granted.slot());
                }
            }
            i += 1;
        }
        None
    }
}

impl fmt::Display for SpawnReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "admitted({}, dom={}, role={}, grants={})",
            self.label,
            self.domain.raw(),
            self.role,
            self.grant_count
        )
    }
}

/// Immutable receipt collection returned by [`BootSequence::launch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BundleReceipt<const MAX_SERVICES: usize = DEFAULT_MAX_BOOT_SERVICES> {
    receipts: [Option<SpawnReceipt>; MAX_SERVICES],
    count: usize,
}

impl<const MAX_SERVICES: usize> BundleReceipt<MAX_SERVICES> {
    const fn empty() -> Self {
        Self {
            receipts: [None; MAX_SERVICES],
            count: 0,
        }
    }

    fn push(&mut self, receipt: SpawnReceipt) {
        if self.count < MAX_SERVICES {
            self.receipts[self.count] = Some(receipt);
            self.count += 1;
        }
    }

    /// Number of services spawned in the bundle.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Returns `true` when zero services were spawned.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Returns the `index`-th [`SpawnReceipt`], if present.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&SpawnReceipt> {
        if index < self.count {
            self.receipts[index].as_ref()
        } else {
            None
        }
    }

    /// Resolves the [`SpawnReceipt`] matching `label`, if present.
    #[must_use]
    pub fn find(&self, label: ServiceLabel) -> Option<&SpawnReceipt> {
        let mut i = 0;
        while i < self.count {
            if let Some(receipt) = &self.receipts[i] {
                if receipt.label() == label {
                    return Some(receipt);
                }
            }
            i += 1;
        }
        None
    }
}

/// Immutable receipt returned by [`RootAuthority::revoke`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RevokedService {
    label: ServiceLabel,
    domain: DomainId,
    released_grants: usize,
}

impl RevokedService {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(label: ServiceLabel, domain: DomainId, released_grants: usize) -> Self {
        Self {
            label,
            domain,
            released_grants,
        }
    }

    /// Returns the revoked service's [`ServiceLabel`].
    #[must_use]
    pub const fn label(self) -> ServiceLabel {
        self.label
    }

    /// Returns the revoked [`DomainId`].
    #[must_use]
    pub const fn domain(self) -> DomainId {
        self.domain
    }

    /// Returns how many capability grants (including hardware claims) were released.
    #[must_use]
    pub const fn released_grants(self) -> usize {
        self.released_grants
    }
}

/// Telemetry counters recorded by [`CountedRootAuthority`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AuthorityCounts {
    admitted: u64,
    revoked: u64,
    rejected: u64,
}

impl AuthorityCounts {
    /// Total services successfully admitted.
    #[must_use]
    pub const fn admitted(self) -> u64 {
        self.admitted
    }

    /// Total services cleanly revoked.
    #[must_use]
    pub const fn revoked(self) -> u64 {
        self.revoked
    }

    /// Total admission or revocation attempts rejected.
    #[must_use]
    pub const fn rejected(self) -> u64 {
        self.rejected
    }
}

/// Minimal 3-method Root Capability Authority (`init`) contract (`< 5` methods per *Elegant Objects*
/// §3.1).
///
/// Spawns isolated drivers and applications from declarative [`ServiceManifest`]s with strict
/// least-privilege `CapTable` grants, dynamic FDT hardware resolution, and exclusive hardware
/// ownership tracking. Composes cleanly with [`CappedRootAuthority`],
/// [`RoleFilteredRootAuthority`], [`SealedRootAuthority`], [`CountedRootAuthority`],
/// [`TracedRootAuthority`], [`SafeRootAuthority`], and [`BootSequence`].
pub trait RootAuthority {
    /// Admits `manifest` into `processes` on `platform`, resolving declared hardware capabilities
    /// against board inventory and rolling back atomically if any grant fails.
    fn admit<P: ProcessSpace, H: Platform>(
        &mut self,
        manifest: &ServiceManifest,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<SpawnReceipt, InitFault>;

    /// Terminates `domain` via `processes`, releasing its exclusive hardware claims so a restarted
    /// driver instance may reclaim them.
    fn revoke<P: ProcessSpace, H: Platform>(
        &mut self,
        domain: DomainId,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<RevokedService, InitFault>;

    /// Resolves the live [`DomainId`] currently bound to `label`, if any.
    fn resolve_domain(&self, label: ServiceLabel) -> Option<DomainId>;
}

impl<A: RootAuthority + ?Sized> RootAuthority for &mut A {
    fn admit<P: ProcessSpace, H: Platform>(
        &mut self,
        manifest: &ServiceManifest,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<SpawnReceipt, InitFault> {
        (**self).admit(manifest, processes, platform)
    }

    fn revoke<P: ProcessSpace, H: Platform>(
        &mut self,
        domain: DomainId,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<RevokedService, InitFault> {
        (**self).revoke(domain, processes, platform)
    }

    fn resolve_domain(&self, label: ServiceLabel) -> Option<DomainId> {
        (**self).resolve_domain(label)
    }
}

#[derive(Clone, Copy)]
struct LiveService {
    label: ServiceLabel,
    domain: DomainId,
    grants: [Option<CapGrantSpec>; MAX_MANIFEST_GRANTS],
    grant_count: usize,
}

impl LiveService {
    const fn new(
        label: ServiceLabel,
        domain: DomainId,
        grants: [Option<CapGrantSpec>; MAX_MANIFEST_GRANTS],
        grant_count: usize,
    ) -> Self {
        Self {
            label,
            domain,
            grants,
            grant_count,
        }
    }

    const fn conflicts_with_grant(&self, grant: CapGrantSpec) -> bool {
        let mut i = 0;
        while i < self.grant_count {
            if let Some(existing) = self.grants[i] {
                if existing.conflicts_exclusively_with(grant) {
                    return true;
                }
            }
            i += 1;
        }
        false
    }
}

/// Primary fixed-capacity [`RootAuthority`] backed by FDT [`BoardInventory`] and
/// [`HardwareCapabilities`].
pub struct TableRootAuthority<const MAX_SERVICES: usize = DEFAULT_MAX_BOOT_SERVICES> {
    inventory: BoardInventory,
    hardware_caps: HardwareCapabilities,
    next_domain: u16,
    services: [Option<LiveService>; MAX_SERVICES],
}

impl<const MAX_SERVICES: usize> TableRootAuthority<MAX_SERVICES> {
    /// Primary constructor binding discovered `inventory` and `hardware_caps`.
    #[must_use]
    pub const fn new(inventory: BoardInventory, hardware_caps: HardwareCapabilities) -> Self {
        Self {
            inventory,
            hardware_caps,
            next_domain: 1,
            services: [None; MAX_SERVICES],
        }
    }

    /// Returns the number of currently active services.
    #[must_use]
    pub fn active_count(&self) -> usize {
        let mut count = 0;
        let mut i = 0;
        while i < MAX_SERVICES {
            if self.services[i].is_some() {
                count += 1;
            }
            i += 1;
        }
        count
    }

    fn find_free_slot(&self) -> Option<usize> {
        let mut i = 0;
        while i < MAX_SERVICES {
            if self.services[i].is_none() {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    fn allocate_domain(&mut self) -> Result<DomainId, InitFault> {
        if self.next_domain == 0 {
            return Err(InitFault::DomainExhausted);
        }
        let id = DomainId::new(self.next_domain);
        self.next_domain = self.next_domain.checked_add(1).unwrap_or(0);
        Ok(id)
    }

    fn verify_exclusive_claims(&self, manifest: &ServiceManifest) -> Result<(), InitFault> {
        let mut i = 0;
        while i < MAX_SERVICES {
            if let Some(live) = &self.services[i] {
                if live.label == manifest.label() {
                    return Err(InitFault::DuplicateServiceLabel);
                }
                let mut g = 0;
                while g < manifest.grant_count() {
                    if let Some(spec) = manifest.grant(g) {
                        if live.conflicts_with_grant(spec) {
                            return Err(InitFault::HardwareAlreadyClaimed);
                        }
                    }
                    g += 1;
                }
            }
            i += 1;
        }
        Ok(())
    }

    fn resolve_all_grants(
        &self,
        manifest: &ServiceManifest,
    ) -> Result<[Option<Capability>; MAX_MANIFEST_GRANTS], InitFault> {
        let mut resolved = [None; MAX_MANIFEST_GRANTS];
        let mut i = 0;
        while i < manifest.grant_count() {
            if let Some(spec) = manifest.grant(i) {
                resolved[i] = Some(spec.resolve(&self.inventory)?);
            }
            i += 1;
        }
        Ok(resolved)
    }
}

impl<const MAX_SERVICES: usize> RootAuthority for TableRootAuthority<MAX_SERVICES> {
    fn admit<P: ProcessSpace, H: Platform>(
        &mut self,
        manifest: &ServiceManifest,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<SpawnReceipt, InitFault> {
        manifest
            .role()
            .validate_admission(self.hardware_caps.bus_master_policy())?;
        self.verify_exclusive_claims(manifest)?;
        let slot_idx = self.find_free_slot().ok_or(InitFault::AuthorityFull)?;
        let resolved = self.resolve_all_grants(manifest)?;
        let domain = self.allocate_domain()?;
        let blueprint = manifest
            .blueprint(domain)
            .map_err(|_| InitFault::Manifest(ManifestFault::InvalidEntrySeed))?;

        processes
            .spawn(blueprint, platform)
            .map_err(InitFault::Process)?;

        let mut granted_caps = [None; MAX_MANIFEST_GRANTS];
        let mut i = 0;
        while i < manifest.grant_count() {
            if let (Some(spec), Some(cap)) = (manifest.grant(i), resolved[i]) {
                match processes.apply_capability(ProcessCapOp::Grant { domain, cap }, platform) {
                    Ok(ProcessCapOutcome::Granted(cap_slot)) => {
                        granted_caps[i] = Some(GrantedCap::new(spec, cap_slot));
                    }
                    Ok(_) => {
                        let _ = processes.advance(
                            ProcessStep::Transition {
                                domain,
                                action: TaskTransition::Terminate(ExitReason::Killed),
                            },
                            platform,
                        );
                        return Err(InitFault::Process(ProcessFault::Schedule(
                            ScheduleFault::UnknownDomain,
                        )));
                    }
                    Err(fault) => {
                        let _ = processes.advance(
                            ProcessStep::Transition {
                                domain,
                                action: TaskTransition::Terminate(ExitReason::Killed),
                            },
                            platform,
                        );
                        return Err(InitFault::Process(fault));
                    }
                }
            }
            i += 1;
        }

        self.services[slot_idx] = Some(LiveService::new(
            manifest.label(),
            domain,
            manifest.grants,
            manifest.grant_count(),
        ));

        Ok(SpawnReceipt::new(
            manifest.label(),
            domain,
            manifest.role(),
            granted_caps,
            manifest.grant_count(),
        ))
    }

    fn revoke<P: ProcessSpace, H: Platform>(
        &mut self,
        domain: DomainId,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<RevokedService, InitFault> {
        let mut found = None;
        let mut i = 0;
        while i < MAX_SERVICES {
            if let Some(live) = &self.services[i] {
                if live.domain == domain {
                    found = Some((i, live.label, live.grant_count));
                    break;
                }
            }
            i += 1;
        }
        let (idx, label, grant_count) = found.ok_or(InitFault::ServiceNotFound(domain))?;
        processes
            .advance(
                ProcessStep::Transition {
                    domain,
                    action: TaskTransition::Terminate(ExitReason::Killed),
                },
                platform,
            )
            .map_err(InitFault::Process)?;
        self.services[idx] = None;
        Ok(RevokedService::new(label, domain, grant_count))
    }

    fn resolve_domain(&self, label: ServiceLabel) -> Option<DomainId> {
        let mut i = 0;
        while i < MAX_SERVICES {
            if let Some(live) = &self.services[i] {
                if live.label == label {
                    return Some(live.domain);
                }
            }
            i += 1;
        }
        None
    }
}

/// Transactional launcher that admits an entire [`BootManifest`] through any [`RootAuthority`],
/// rolling back all previously admitted services in reverse order if any manifest fails.
pub struct BootSequence<A> {
    authority: A,
}

impl<A> BootSequence<A> {
    /// Primary code-free constructor wrapping `authority`.
    #[must_use]
    pub const fn new(authority: A) -> Self {
        Self { authority }
    }

    /// Consumes the launcher and returns the underlying `authority`.
    #[must_use]
    pub fn into_inner(self) -> A {
        self.authority
    }

    /// Borrows the underlying `authority`.
    #[must_use]
    pub const fn inner(&self) -> &A {
        &self.authority
    }

    /// Mutably borrows the underlying `authority` (e.g. to seal after boot).
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut A {
        &mut self.authority
    }
}

impl<A: RootAuthority> BootSequence<A> {
    /// Launches all services declared in `bundle` atomically; on any failure, revokes every
    /// earlier service in reverse order so zero partial boot state leaks.
    pub fn launch<P: ProcessSpace, H: Platform, const N: usize>(
        &mut self,
        bundle: &BootManifest<N>,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<BundleReceipt<N>, InitFault> {
        let mut receipts = BundleReceipt::<N>::empty();
        let mut i = 0;
        while i < bundle.len() {
            if let Some(manifest) = bundle.get(i) {
                match self.authority.admit(manifest, processes, platform) {
                    Ok(receipt) => receipts.push(receipt),
                    Err(fault) => {
                        let mut rollback = receipts.len();
                        while rollback > 0 {
                            rollback -= 1;
                            if let Some(prior) = receipts.get(rollback) {
                                let _ = self.authority.revoke(prior.domain(), processes, platform);
                            }
                        }
                        return Err(fault);
                    }
                }
            }
            i += 1;
        }
        Ok(receipts)
    }
}

/// Decorator enforcing a hard ceiling on simultaneous live services admitted by `origin`.
pub struct CappedRootAuthority<A> {
    max_active: usize,
    active: usize,
    origin: A,
}

impl<A> CappedRootAuthority<A> {
    /// Primary code-free constructor bounding active services to `max_active`.
    #[must_use]
    pub const fn new(max_active: usize, origin: A) -> Self {
        Self {
            max_active,
            active: 0,
            origin,
        }
    }

    /// Returns the number of currently active services tracked by this decorator.
    #[must_use]
    pub const fn active(&self) -> usize {
        self.active
    }

    /// Borrows the wrapped `origin`.
    #[must_use]
    pub const fn inner(&self) -> &A {
        &self.origin
    }
}

impl<A: RootAuthority> RootAuthority for CappedRootAuthority<A> {
    fn admit<P: ProcessSpace, H: Platform>(
        &mut self,
        manifest: &ServiceManifest,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<SpawnReceipt, InitFault> {
        if self.active >= self.max_active {
            return Err(InitFault::QuotaExceeded);
        }
        let receipt = self.origin.admit(manifest, processes, platform)?;
        self.active += 1;
        Ok(receipt)
    }

    fn revoke<P: ProcessSpace, H: Platform>(
        &mut self,
        domain: DomainId,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<RevokedService, InitFault> {
        let revoked = self.origin.revoke(domain, processes, platform)?;
        self.active = self.active.saturating_sub(1);
        Ok(revoked)
    }

    fn resolve_domain(&self, label: ServiceLabel) -> Option<DomainId> {
        self.origin.resolve_domain(label)
    }
}

/// Decorator restricting which [`ServiceRole`] classes an authority realm may admit (e.g. an
/// app-only launcher that is structurally incapable of admitting hardware drivers).
pub struct RoleFilteredRootAuthority<A> {
    allow_drivers: bool,
    origin: A,
}

impl<A> RoleFilteredRootAuthority<A> {
    /// Primary code-free constructor binding `allow_drivers` and `origin`.
    #[must_use]
    pub const fn new(allow_drivers: bool, origin: A) -> Self {
        Self {
            allow_drivers,
            origin,
        }
    }

    /// Secondary constructor creating an application-only authority (all driver roles forbidden).
    #[must_use]
    pub const fn apps_only(origin: A) -> Self {
        Self::new(false, origin)
    }
}

impl<A: RootAuthority> RootAuthority for RoleFilteredRootAuthority<A> {
    fn admit<P: ProcessSpace, H: Platform>(
        &mut self,
        manifest: &ServiceManifest,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<SpawnReceipt, InitFault> {
        if !self.allow_drivers && manifest.role().is_driver() {
            return Err(InitFault::RoleForbidden);
        }
        self.origin.admit(manifest, processes, platform)
    }

    fn revoke<P: ProcessSpace, H: Platform>(
        &mut self,
        domain: DomainId,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<RevokedService, InitFault> {
        self.origin.revoke(domain, processes, platform)
    }

    fn resolve_domain(&self, label: ServiceLabel) -> Option<DomainId> {
        self.origin.resolve_domain(label)
    }
}

/// Decorator allowing post-boot lockdown: once [`Self::seal`] is invoked, all future `admit` calls
/// fail with [`InitFault::AuthoritySealed`] while `revoke` and `resolve_domain` remain available.
pub struct SealedRootAuthority<A> {
    sealed: bool,
    origin: A,
}

impl<A> SealedRootAuthority<A> {
    /// Primary code-free constructor starting unsealed.
    #[must_use]
    pub const fn new(origin: A) -> Self {
        Self {
            sealed: false,
            origin,
        }
    }

    /// Irreversibly seals this authority against future service admissions.
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    /// Returns `true` when sealed.
    #[must_use]
    pub const fn is_sealed(&self) -> bool {
        self.sealed
    }

    /// Borrows the wrapped `origin`.
    #[must_use]
    pub const fn inner(&self) -> &A {
        &self.origin
    }
}

impl<A: RootAuthority> RootAuthority for SealedRootAuthority<A> {
    fn admit<P: ProcessSpace, H: Platform>(
        &mut self,
        manifest: &ServiceManifest,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<SpawnReceipt, InitFault> {
        if self.sealed {
            return Err(InitFault::AuthoritySealed);
        }
        self.origin.admit(manifest, processes, platform)
    }

    fn revoke<P: ProcessSpace, H: Platform>(
        &mut self,
        domain: DomainId,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<RevokedService, InitFault> {
        self.origin.revoke(domain, processes, platform)
    }

    fn resolve_domain(&self, label: ServiceLabel) -> Option<DomainId> {
        self.origin.resolve_domain(label)
    }
}

/// Decorator recording [`AuthorityCounts`] telemetry across admissions, revocations, and rejections.
pub struct CountedRootAuthority<A> {
    counts: AuthorityCounts,
    origin: A,
}

impl<A> CountedRootAuthority<A> {
    /// Primary code-free constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: A) -> Self {
        Self {
            counts: AuthorityCounts {
                admitted: 0,
                revoked: 0,
                rejected: 0,
            },
            origin,
        }
    }

    /// Returns immutable [`AuthorityCounts`].
    #[must_use]
    pub const fn counts(&self) -> AuthorityCounts {
        self.counts
    }
}

impl<A: RootAuthority> RootAuthority for CountedRootAuthority<A> {
    fn admit<P: ProcessSpace, H: Platform>(
        &mut self,
        manifest: &ServiceManifest,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<SpawnReceipt, InitFault> {
        match self.origin.admit(manifest, processes, platform) {
            Ok(receipt) => {
                self.counts.admitted = self.counts.admitted.saturating_add(1);
                Ok(receipt)
            }
            Err(fault) => {
                self.counts.rejected = self.counts.rejected.saturating_add(1);
                Err(fault)
            }
        }
    }

    fn revoke<P: ProcessSpace, H: Platform>(
        &mut self,
        domain: DomainId,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<RevokedService, InitFault> {
        match self.origin.revoke(domain, processes, platform) {
            Ok(revoked) => {
                self.counts.revoked = self.counts.revoked.saturating_add(1);
                Ok(revoked)
            }
            Err(fault) => {
                self.counts.rejected = self.counts.rejected.saturating_add(1);
                Err(fault)
            }
        }
    }

    fn resolve_domain(&self, label: ServiceLabel) -> Option<DomainId> {
        self.origin.resolve_domain(label)
    }
}

/// Decorator logging admission and revocation audit lines onto `console` with an `[INIT]` tag.
pub struct TracedRootAuthority<A, C> {
    origin: A,
    console: C,
}

impl<A, C> TracedRootAuthority<A, C> {
    /// Primary code-free constructor pairing `origin` with `console`.
    #[must_use]
    pub const fn new(origin: A, console: C) -> Self {
        Self { origin, console }
    }

    /// Borrows the underlying `console`.
    #[must_use]
    pub const fn console(&self) -> &C {
        &self.console
    }
}

impl<A: RootAuthority, C: Console> RootAuthority for TracedRootAuthority<A, C> {
    fn admit<P: ProcessSpace, H: Platform>(
        &mut self,
        manifest: &ServiceManifest,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<SpawnReceipt, InitFault> {
        let result = self.origin.admit(manifest, processes, platform);
        let mut scribe = Scribe::new(TaggedConsole::new(&mut self.console, "[INIT] "));
        match &result {
            Ok(receipt) => scribe.inscribe_line(format_args!("{receipt}")),
            Err(fault) => scribe.inscribe_line(format_args!("{fault}")),
        }
        result
    }

    fn revoke<P: ProcessSpace, H: Platform>(
        &mut self,
        domain: DomainId,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<RevokedService, InitFault> {
        let result = self.origin.revoke(domain, processes, platform);
        let mut scribe = Scribe::new(TaggedConsole::new(&mut self.console, "[INIT] "));
        match &result {
            Ok(revoked) => {
                scribe.inscribe_line(format_args!(
                    "revoked({}, dom={})",
                    revoked.label(),
                    revoked.domain().raw()
                ));
            }
            Err(fault) => scribe.inscribe_line(format_args!("{fault}")),
        }
        result
    }

    fn resolve_domain(&self, label: ServiceLabel) -> Option<DomainId> {
        self.origin.resolve_domain(label)
    }
}

/// Opinionated *Elegant Objects* envelope composing [`SealedRootAuthority`] over
/// [`CappedRootAuthority`].
pub struct SafeRootAuthority<A> {
    inner: SealedRootAuthority<CappedRootAuthority<A>>,
}

impl<A> SafeRootAuthority<A> {
    /// Primary constructor bounding active services to `max_active` with post-boot seal support.
    #[must_use]
    pub const fn new(max_active: usize, origin: A) -> Self {
        Self {
            inner: SealedRootAuthority::new(CappedRootAuthority::new(max_active, origin)),
        }
    }

    /// Irreversibly seals this authority against future admissions after boot completes.
    pub fn seal(&mut self) {
        self.inner.seal();
    }

    /// Returns `true` when sealed.
    #[must_use]
    pub const fn is_sealed(&self) -> bool {
        self.inner.is_sealed()
    }

    /// Returns the number of currently active services.
    #[must_use]
    pub const fn active(&self) -> usize {
        self.inner.inner().active()
    }
}

impl<A: RootAuthority> RootAuthority for SafeRootAuthority<A> {
    fn admit<P: ProcessSpace, H: Platform>(
        &mut self,
        manifest: &ServiceManifest,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<SpawnReceipt, InitFault> {
        self.inner.admit(manifest, processes, platform)
    }

    fn revoke<P: ProcessSpace, H: Platform>(
        &mut self,
        domain: DomainId,
        processes: &mut P,
        platform: &mut H,
    ) -> Result<RevokedService, InitFault> {
        self.inner.revoke(domain, processes, platform)
    }

    fn resolve_domain(&self, label: ServiceLabel) -> Option<DomainId> {
        self.inner.resolve_domain(label)
    }
}

/// Deterministic fail-fast [`RootAuthority`] test double for unit-testing callers and decorators.
pub struct FakeRootAuthority<const N: usize = 8> {
    admits: [Option<ServiceLabel>; N],
    admit_count: usize,
    revokes: [Option<DomainId>; N],
    revoke_count: usize,
    next_domain: u16,
    fail_on_admit: Option<InitFault>,
    fail_after: Option<usize>,
}

impl<const N: usize> FakeRootAuthority<N> {
    /// Constructs an empty [`FakeRootAuthority`] that succeeds on every admission.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            admits: [None; N],
            admit_count: 0,
            revokes: [None; N],
            revoke_count: 0,
            next_domain: 1,
            fail_on_admit: None,
            fail_after: None,
        }
    }

    /// Configures this fake to fail every admission with `fault`.
    #[must_use]
    pub const fn failing_with(mut self, fault: InitFault) -> Self {
        self.fail_on_admit = Some(fault);
        self.fail_after = Some(0);
        self
    }

    /// Configures this fake to fail once `succeeded` admissions have already completed.
    #[must_use]
    pub const fn failing_after(mut self, succeeded: usize, fault: InitFault) -> Self {
        self.fail_on_admit = Some(fault);
        self.fail_after = Some(succeeded);
        self
    }

    /// Total admissions recorded.
    #[must_use]
    pub const fn admit_count(&self) -> usize {
        self.admit_count
    }

    /// Total revocations recorded.
    #[must_use]
    pub const fn revoke_count(&self) -> usize {
        self.revoke_count
    }
}

impl<const N: usize> Default for FakeRootAuthority<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> RootAuthority for FakeRootAuthority<N> {
    fn admit<P: ProcessSpace, H: Platform>(
        &mut self,
        manifest: &ServiceManifest,
        _processes: &mut P,
        _platform: &mut H,
    ) -> Result<SpawnReceipt, InitFault> {
        if let (Some(limit), Some(fault)) = (self.fail_after, self.fail_on_admit) {
            if self.admit_count >= limit {
                return Err(fault);
            }
        }
        assert!(
            self.admit_count < N,
            "FakeRootAuthority admit log capacity exceeded"
        );
        let domain = DomainId::new(self.next_domain);
        self.next_domain = self.next_domain.saturating_add(1);
        self.admits[self.admit_count] = Some(manifest.label());
        self.admit_count += 1;
        Ok(SpawnReceipt::new(
            manifest.label(),
            domain,
            manifest.role(),
            [None; MAX_MANIFEST_GRANTS],
            0,
        ))
    }

    fn revoke<P: ProcessSpace, H: Platform>(
        &mut self,
        domain: DomainId,
        _processes: &mut P,
        _platform: &mut H,
    ) -> Result<RevokedService, InitFault> {
        assert!(
            self.revoke_count < N,
            "FakeRootAuthority revoke log capacity exceeded"
        );
        self.revokes[self.revoke_count] = Some(domain);
        self.revoke_count += 1;
        let label = ServiceLabel::new("fk-revoked").expect("valid static label");
        Ok(RevokedService::new(label, domain, 0))
    }

    fn resolve_domain(&self, _label: ServiceLabel) -> Option<DomainId> {
        None
    }
}

// ---------------------------------------------------------------------------
// Internal declarative manifest parser helpers (zero heap, no unsafe)
// ---------------------------------------------------------------------------

struct ManifestDraft {
    label: Option<ServiceLabel>,
    role: Option<ServiceRole>,
    entry_pc: Option<u64>,
    stack_top: Option<u64>,
    arg0: Option<u64>,
    slice_us: Option<u64>,
    cpu_budget_us: Option<u64>,
    cpu_period_us: Option<u64>,
    ram_pages: Option<u16>,
    cap_quota: Option<u16>,
    grants: [Option<CapGrantSpec>; MAX_MANIFEST_GRANTS],
    grant_count: usize,
}

impl ManifestDraft {
    const fn empty() -> Self {
        Self {
            label: None,
            role: None,
            entry_pc: None,
            stack_top: None,
            arg0: None,
            slice_us: None,
            cpu_budget_us: None,
            cpu_period_us: None,
            ram_pages: None,
            cap_quota: None,
            grants: [None; MAX_MANIFEST_GRANTS],
            grant_count: 0,
        }
    }

    fn set_once<T>(slot: &mut Option<T>, value: T) -> Result<(), ManifestFault> {
        if slot.is_some() {
            return Err(ManifestFault::MalformedSyntax);
        }
        *slot = Some(value);
        Ok(())
    }

    fn apply_line(&mut self, line: &str) -> Result<(), ManifestFault> {
        let (key_raw, val_raw) = line.split_once('=').ok_or(ManifestFault::MalformedSyntax)?;
        let key = key_raw.trim();
        let val = val_raw.trim();
        match key {
            "name" => Self::set_once(&mut self.label, ServiceLabel::new(unquote(val)?)?)?,
            "role" => Self::set_once(&mut self.role, ServiceRole::parse(unquote(val)?)?)?,
            "entry" => Self::set_once(&mut self.entry_pc, parse_u64(val)?)?,
            "stack" => Self::set_once(&mut self.stack_top, parse_u64(val)?)?,
            "arg0" => Self::set_once(&mut self.arg0, parse_u64(val)?)?,
            "slice_us" => Self::set_once(&mut self.slice_us, parse_u64(val)?)?,
            "cpu_budget_us" => Self::set_once(&mut self.cpu_budget_us, parse_u64(val)?)?,
            "cpu_period_us" => Self::set_once(&mut self.cpu_period_us, parse_u64(val)?)?,
            "ram_pages" => Self::set_once(&mut self.ram_pages, parse_u16(val)?)?,
            "cap_quota" => Self::set_once(&mut self.cap_quota, parse_u16(val)?)?,
            "grant" => {
                if self.grant_count >= MAX_MANIFEST_GRANTS {
                    return Err(ManifestFault::GrantCapacityExceeded);
                }
                self.grants[self.grant_count] = Some(CapGrantSpec::parse(unquote(val)?)?);
                self.grant_count += 1;
            }
            _ => return Err(ManifestFault::MalformedSyntax),
        }
        Ok(())
    }

    fn finish(self) -> Result<ServiceManifest, ManifestFault> {
        let label = self.label.ok_or(ManifestFault::MalformedSyntax)?;
        let role = self.role.ok_or(ManifestFault::MalformedSyntax)?;
        let entry_pc = self.entry_pc.ok_or(ManifestFault::MalformedSyntax)?;
        let stack_top = self.stack_top.ok_or(ManifestFault::MalformedSyntax)?;
        let budget_us = self.cpu_budget_us.ok_or(ManifestFault::MalformedSyntax)?;
        let period_us = self.cpu_period_us.ok_or(ManifestFault::MalformedSyntax)?;
        let slice_us = self.slice_us.unwrap_or(budget_us);
        let ram_pages = self.ram_pages.ok_or(ManifestFault::MalformedSyntax)?;
        let cap_quota = self.cap_quota.ok_or(ManifestFault::MalformedSyntax)?;

        let seed = EntrySeed::new(entry_pc, stack_top, self.arg0.unwrap_or(0))?;
        let slice = TimerQuantum::from_micros(slice_us).ok_or(ManifestFault::InvalidQuota)?;
        let budget = TimerQuantum::from_micros(budget_us).ok_or(ManifestFault::InvalidQuota)?;
        let period = TimerQuantum::from_micros(period_us).ok_or(ManifestFault::InvalidQuota)?;
        let cpu = CpuQuota::new(budget, period).ok_or(ManifestFault::InvalidQuota)?;
        let ram = RamQuota::from_pages(ram_pages).ok_or(ManifestFault::InvalidQuota)?;
        let quota = ProcessQuota::new(slice, cpu, ram).ok_or(ManifestFault::InvalidQuota)?;

        let mut manifest = ServiceManifest::new(label, role, seed, quota, cap_quota)?;
        let mut i = 0;
        while i < self.grant_count {
            if let Some(grant) = self.grants[i] {
                manifest = manifest.with_grant(grant)?;
            }
            i += 1;
        }
        Ok(manifest)
    }
}

const fn device_kind_eq(a: DeviceKind, b: DeviceKind) -> bool {
    matches!(
        (a, b),
        (DeviceKind::Pl011Uart, DeviceKind::Pl011Uart)
            | (DeviceKind::GicV2, DeviceKind::GicV2)
            | (DeviceKind::ArmGenericTimer, DeviceKind::ArmGenericTimer)
            | (DeviceKind::VirtioMmio, DeviceKind::VirtioMmio)
    )
}

fn find_nth_peripheral(
    inventory: &BoardInventory,
    kind: DeviceKind,
    target_index: u8,
) -> Option<PeripheralEntry> {
    let mut seen: u8 = 0;
    let mut i = 0;
    while i < inventory.peripherals().len() {
        if let Some(entry) = inventory.peripherals().get(i) {
            if entry.kind() == kind {
                if seen == target_index {
                    return Some(entry);
                }
                seen = seen.saturating_add(1);
            }
        }
        i += 1;
    }
    None
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (idx, b) in line.bytes().enumerate() {
        if b == b'"' {
            in_quotes = !in_quotes;
        } else if b == b'#' && !in_quotes {
            return &line[..idx];
        }
    }
    line
}

fn unquote(raw: &str) -> Result<&str, ManifestFault> {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"' {
        Ok(&raw[1..raw.len() - 1])
    } else {
        Err(ManifestFault::MalformedSyntax)
    }
}

fn parse_device_kind(raw: &str) -> Result<DeviceKind, ManifestFault> {
    match raw {
        "pl011" => Ok(DeviceKind::Pl011Uart),
        "virtio" => Ok(DeviceKind::VirtioMmio),
        "gicv2" => Ok(DeviceKind::GicV2),
        "timer" => Ok(DeviceKind::ArmGenericTimer),
        _ => Err(ManifestFault::MalformedSyntax),
    }
}

fn parse_u64(raw: &str) -> Result<u64, ManifestFault> {
    if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).map_err(|_| ManifestFault::MalformedSyntax)
    } else {
        raw.parse::<u64>()
            .map_err(|_| ManifestFault::MalformedSyntax)
    }
}

fn parse_u32(raw: &str) -> Result<u32, ManifestFault> {
    let val = parse_u64(raw)?;
    u32::try_from(val).map_err(|_| ManifestFault::MalformedSyntax)
}

fn parse_u16(raw: &str) -> Result<u16, ManifestFault> {
    let val = parse_u64(raw)?;
    u16::try_from(val).map_err(|_| ManifestFault::MalformedSyntax)
}

fn parse_u8(raw: &str) -> Result<u8, ManifestFault> {
    let val = parse_u64(raw)?;
    u8::try_from(val).map_err(|_| ManifestFault::MalformedSyntax)
}

#[cfg(test)]
mod tests {
    use core::num::NonZeroU16;

    use super::*;
    use crate::capabilities::{AsidSupport, IommuSupport, PacSupport};
    use crate::console::FakeConsole;
    use crate::domain::IrqLine;
    use crate::fdt::{BoardLabel, PeripheralList, PhysicalSpan, SpanList};
    use crate::frame::{ContiguousFramePool, FrameSpan};
    use crate::ownership::OwnedPageSpace;
    use crate::platform::FakePlatform;
    use crate::process::{FakeProcessSpace, ProcessTable};
    use crate::schedule::RoundRobinSchedule;
    use crate::FrameAddress;

    fn sample_inventory() -> BoardInventory {
        let mut ram = SpanList::new();
        ram.push(PhysicalSpan::new(0x4000_0000, 0x0400_0000).unwrap())
            .unwrap();
        let reserved = SpanList::new();
        let mut peripherals = PeripheralList::new();
        peripherals
            .record(PeripheralEntry::new(
                DeviceKind::Pl011Uart,
                PhysicalSpan::new(0x0900_0000, 0x1000),
                None,
                Some(IrqLine::new(33)),
            ))
            .unwrap();
        peripherals
            .record(PeripheralEntry::new(
                DeviceKind::VirtioMmio,
                PhysicalSpan::new(0x0a00_0000, 0x1000),
                None,
                Some(IrqLine::new(48)),
            ))
            .unwrap();
        peripherals
            .record(PeripheralEntry::new(
                DeviceKind::GicV2,
                PhysicalSpan::new(0x0800_0000, 0x10000),
                PhysicalSpan::new(0x0801_0000, 0x10000),
                None,
            ))
            .unwrap();
        BoardInventory::new(
            BoardLabel::from_str_truncating("qemu-virt"),
            4,
            ram,
            reserved,
            peripherals,
        )
    }

    fn sample_process_table(
    ) -> ProcessTable<RoundRobinSchedule<8>, OwnedPageSpace<ContiguousFramePool<1>, 32>, 8, 16>
    {
        let pool = ContiguousFramePool::<1>::new(FrameSpan::new(
            FrameAddress::from_aligned(0x4100_0000).unwrap(),
            32,
        ));
        let pages = OwnedPageSpace::<ContiguousFramePool<1>, 32>::new(pool);
        let schedule = RoundRobinSchedule::<8>::new();
        ProcessTable::new(schedule, pages)
    }

    #[test]
    fn declarative_manifest_parses_drivers_and_apps_and_rejects_privilege_escalation() {
        let text = r#"
            # Badger OS boot manifest
            [service]
            name = "pl011-uart"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 2000
            cpu_period_us = 10000
            ram_pages = 8
            cap_quota = 6
            grant = "mmio:pl011:0"
            grant = "irq:pl011:0"
            grant = "channel:1:rw"

            [service]
            name = "decoder-pure"
            role = "pure-app"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "channel:1:send"
        "#;

        let bundle = BootManifest::<4>::parse(text).expect("valid boot manifest");
        assert_eq!(bundle.len(), 2);
        assert_eq!(bundle.get(0).unwrap().label().as_str(), "pl011-uart");
        assert_eq!(bundle.get(0).unwrap().grant_count(), 3);
        assert_eq!(bundle.get(1).unwrap().role(), ServiceRole::PureApp);

        // PureApp requesting TimerCap must fail fast (timing side-channel prevention).
        let bad_pure = r#"
            [service]
            name = "leaky-decoder"
            role = "pure-app"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "timer:read:1000"
        "#;
        assert_eq!(
            ServiceManifest::parse(bad_pure),
            Err(ManifestFault::GrantForbiddenByRole)
        );

        // Requesting kernel-owned GicV2 MMIO must fail fast.
        let bad_gic = r#"
            [service]
            name = "rogue-gic"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "mmio:gicv2:0"
        "#;
        assert_eq!(
            ServiceManifest::parse(bad_gic),
            Err(ManifestFault::KernelPeripheralForbidden)
        );

        // Two drivers claiming the same PL011 MMIO must fail bundle validation.
        let conflict = r#"
            [service]
            name = "uart-a"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "mmio:pl011:0"

            [service]
            name = "uart-b"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "mmio:pl011:0"
        "#;
        assert_eq!(
            BootManifest::<4>::parse(conflict),
            Err(ManifestFault::ConflictingHardwareClaim)
        );
    }

    #[test]
    fn root_authority_admits_resolves_fdt_enforces_iommu_policy_and_reclaims_on_revoke() {
        let caps_no_iommu = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut authority = TableRootAuthority::<4>::new(sample_inventory(), caps_no_iommu);
        let mut processes = sample_process_table();
        let mut platform = FakePlatform::<8, 64>::new("sim", "EL1", caps_no_iommu);

        let uart_manifest = ServiceManifest::parse(
            r#"
            [service]
            name = "pl011-drv"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 2000
            cpu_period_us = 10000
            ram_pages = 8
            cap_quota = 6
            grant = "mmio:pl011:0"
            grant = "irq:pl011:0"
            grant = "channel:7:rw"
            "#,
        )
        .unwrap();

        let receipt = authority
            .admit(&uart_manifest, &mut processes, &mut platform)
            .expect("admit pl011 driver");
        assert_eq!(receipt.domain(), DomainId::new(1));
        assert_eq!(receipt.grant_count(), 3);
        assert!(receipt
            .slot_for(CapGrantSpec::DeviceMmio {
                kind: DeviceKind::Pl011Uart,
                index: 0,
            })
            .is_some());
        assert_eq!(
            authority.resolve_domain(ServiceLabel::new("pl011-drv").unwrap()),
            Some(DomainId::new(1))
        );

        // Second driver trying to steal live PL011 MMIO is rejected.
        let thief = ServiceManifest::parse(
            r#"
            [service]
            name = "pl011-thief"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "mmio:pl011:0"
            "#,
        )
        .unwrap();
        assert_eq!(
            authority.admit(&thief, &mut processes, &mut platform),
            Err(InitFault::HardwareAlreadyClaimed)
        );

        // Unverified binary bus-master driver is rejected on IOMMU-less board.
        let unsafe_nvme = ServiceManifest::parse(
            r#"
            [service]
            name = "nvme-raw"
            role = "bus-master-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 2000
            cpu_period_us = 10000
            ram_pages = 8
            cap_quota = 4
            grant = "dma:2:4"
            "#,
        )
        .unwrap();
        assert_eq!(
            authority.admit(&unsafe_nvme, &mut processes, &mut platform),
            Err(InitFault::UnsafeBusMasterRejected)
        );

        // Safe-Rust verified bus-master driver IS admitted on IOMMU-less board.
        let safe_nvme = ServiceManifest::parse(
            r#"
            [service]
            name = "nvme-safe"
            role = "bus-master-safe-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 2000
            cpu_period_us = 10000
            ram_pages = 8
            cap_quota = 4
            grant = "dma:2:4"
            "#,
        )
        .unwrap();
        let nvme_receipt = authority
            .admit(&safe_nvme, &mut processes, &mut platform)
            .expect("safe rust bus-master admitted");
        assert_eq!(nvme_receipt.domain(), DomainId::new(2));

        // Revoking pl011-drv releases its MMIO+IRQ claim so a restarted driver can reclaim it.
        let revoked = authority
            .revoke(receipt.domain(), &mut processes, &mut platform)
            .expect("revoke pl011-drv");
        assert_eq!(revoked.released_grants(), 3);
        assert_eq!(
            authority.resolve_domain(ServiceLabel::new("pl011-drv").unwrap()),
            None
        );

        let restarted = authority
            .admit(&uart_manifest, &mut processes, &mut platform)
            .expect("restarted pl011-drv reclaims hardware");
        assert_eq!(restarted.domain(), DomainId::new(3));
    }

    #[test]
    fn boot_launcher_rolls_back_atomically_on_partial_bundle_failure() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut launcher =
            BootSequence::new(TableRootAuthority::<4>::new(sample_inventory(), caps));
        let mut processes = sample_process_table();
        let mut platform = FakePlatform::<8, 64>::new("sim", "EL1", caps);

        // Service 1 is valid; Service 2 references a missing VirtIO[5] peripheral.
        let bundle = BootManifest::<4>::parse(
            r#"
            [service]
            name = "good-app"
            role = "application"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "channel:1:rw"

            [service]
            name = "missing-virtio"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "mmio:virtio:5"
            "#,
        )
        .unwrap();

        assert_eq!(
            launcher.launch(&bundle, &mut processes, &mut platform),
            Err(InitFault::PeripheralNotFound {
                kind: DeviceKind::VirtioMmio,
                index: 5,
            })
        );
        // Service 1 must have been rolled back completely!
        assert_eq!(launcher.inner().active_count(), 0);
        assert_eq!(
            launcher
                .inner()
                .resolve_domain(ServiceLabel::new("good-app").unwrap()),
            None
        );
    }

    #[test]
    fn safe_role_filtered_counted_and_traced_authority_decorators_compose() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::HardwareIsolated,
            PacSupport::Absent,
        );
        let mut processes = FakeProcessSpace::<4, 8, 16>::new(FrameSpan::new(
            FrameAddress::from_aligned(0x4100_0000).unwrap(),
            16,
        ));
        let mut platform = FakePlatform::<8, 64>::new("sim", "EL1", caps);

        let mut safe = SafeRootAuthority::new(1, FakeRootAuthority::<4>::new());
        let slice = TimerQuantum::from_millis(5).unwrap();
        let driver = ServiceManifest::new(
            ServiceLabel::new("blk-drv").unwrap(),
            ServiceRole::SocDmaDriver,
            EntrySeed::new(0x400000, 0x501000, 0).unwrap(),
            ProcessQuota::new(
                slice,
                CpuQuota::unbounded(slice),
                RamQuota::from_pages(4).unwrap(),
            )
            .unwrap(),
            4,
        )
        .unwrap()
        .with_grant(CapGrantSpec::SocDma {
            stream: DmaStreamId::new(0),
            max_pages: NonZeroU16::new(2).unwrap(),
        })
        .unwrap();

        let app = ServiceManifest::new(
            ServiceLabel::new("editor").unwrap(),
            ServiceRole::Application,
            EntrySeed::new(0x400000, 0x501000, 0).unwrap(),
            ProcessQuota::new(
                slice,
                CpuQuota::unbounded(slice),
                RamQuota::from_pages(4).unwrap(),
            )
            .unwrap(),
            4,
        )
        .unwrap();

        {
            let filtered = RoleFilteredRootAuthority::apps_only(&mut safe);
            let mut traced = TracedRootAuthority::new(filtered, FakeConsole::<256>::new());

            // Apps-only realm blocks hardware driver admission.
            assert_eq!(
                traced.admit(&driver, &mut processes, &mut platform),
                Err(InitFault::RoleForbidden)
            );

            let receipt = traced
                .admit(&app, &mut processes, &mut platform)
                .expect("app admitted");
            // Second app hits CappedRootAuthority ceiling of 1.
            assert_eq!(
                traced.admit(&app, &mut processes, &mut platform),
                Err(InitFault::QuotaExceeded)
            );

            traced
                .revoke(receipt.domain(), &mut processes, &mut platform)
                .expect("revoke app");
            assert!(traced.console().text().unwrap().contains("[INIT] "));
        }

        // CountedRootAuthority observes admission and revocation counts over SafeRootAuthority.
        let mut counted = CountedRootAuthority::new(&mut safe);
        let receipt = counted
            .admit(&app, &mut processes, &mut platform)
            .expect("app re-admitted after revoke");
        counted
            .revoke(receipt.domain(), &mut processes, &mut platform)
            .expect("revoke counted app");
        assert_eq!(counted.counts().admitted(), 1);
        assert_eq!(counted.counts().revoked(), 1);
    }

    #[test]
    fn safe_root_authority_seals_after_boot_and_preserves_revoke() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::HardwareIsolated,
            PacSupport::Absent,
        );
        let mut authority =
            SafeRootAuthority::new(4, TableRootAuthority::<4>::new(sample_inventory(), caps));
        let mut processes = sample_process_table();
        let mut platform = FakePlatform::<8, 64>::new("sim", "EL1", caps);

        let app = ServiceManifest::parse(
            r#"
            [service]
            name = "shell"
            role = "application"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "channel:1:rw"
            "#,
        )
        .unwrap();

        let receipt = authority
            .admit(&app, &mut processes, &mut platform)
            .expect("admit before seal");
        authority.seal();
        assert!(authority.is_sealed());
        assert_eq!(
            authority.admit(&app, &mut processes, &mut platform),
            Err(InitFault::AuthoritySealed)
        );
        assert!(authority
            .revoke(receipt.domain(), &mut processes, &mut platform)
            .is_ok());
        assert_eq!(authority.active(), 0);
    }

    #[test]
    fn manifest_parser_rejects_duplicate_scalar_keys_split_brain_hardware_and_duplicate_endpoints()
    {
        // Duplicate scalar key (`role` silently overridden) must fail fast!
        let dup_role = r#"
            [service]
            name = "sneaky-app"
            role = "pure-app"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
        "#;
        assert_eq!(
            ServiceManifest::parse(dup_role),
            Err(ManifestFault::MalformedSyntax)
        );

        // Duplicate endpoint with different rights inside the same manifest must fail fast!
        let dup_ep = r#"
            [service]
            name = "dup-chan"
            role = "application"
            entry = 0x400000
            stack = 0x501000
            slice_us = 500
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "channel:9:send"
            grant = "channel:9:recv"
        "#;
        assert_eq!(
            ServiceManifest::parse(dup_ep),
            Err(ManifestFault::DuplicateGrant)
        );

        // Split-brain peripheral claim (service A takes MMIO, service B takes IRQ of same PL011) must fail!
        let split_brain = r#"
            [service]
            name = "uart-mmio"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "mmio:pl011:0"

            [service]
            name = "uart-irq"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "irq:pl011:0"
        "#;
        assert_eq!(
            BootManifest::<4>::parse(split_brain),
            Err(ManifestFault::ConflictingHardwareClaim)
        );
    }

    #[test]
    fn admit_rolls_back_half_spawned_process_when_capability_grant_fails_midway() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut authority = TableRootAuthority::<4>::new(sample_inventory(), caps);
        // ProcessTable with MAX_CAPS = 1 will admit spawn, accept grant #1, and fail grant #2!
        let pool = ContiguousFramePool::<1>::new(FrameSpan::new(
            FrameAddress::from_aligned(0x4100_0000).unwrap(),
            16,
        ));
        let pages = OwnedPageSpace::<ContiguousFramePool<1>, 16>::new(pool);
        let mut tiny_processes = ProcessTable::<
            RoundRobinSchedule<4>,
            OwnedPageSpace<ContiguousFramePool<1>, 16>,
            4,
            1,
        >::new(RoundRobinSchedule::<4>::new(), pages);
        let mut platform = FakePlatform::<8, 64>::new("sim", "EL1", caps);

        let two_grant_drv = ServiceManifest::parse(
            r#"
            [service]
            name = "pl011-two-grants"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "mmio:pl011:0"
            grant = "irq:pl011:0"
            "#,
        )
        .unwrap();

        assert!(authority
            .admit(&two_grant_drv, &mut tiny_processes, &mut platform)
            .is_err());
        // Authority must have rolled back completely: zero live services, hardware claim still free.
        assert_eq!(authority.active_count(), 0);
        assert_eq!(
            authority.resolve_domain(ServiceLabel::new("pl011-two-grants").unwrap()),
            None
        );

        // A single-grant driver claiming pl011:0 succeeds right after, proving rollback left no leaked claim!
        let one_grant_drv = ServiceManifest::parse(
            r#"
            [service]
            name = "pl011-one-grant"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 1
            grant = "mmio:pl011:0"
            "#,
        )
        .unwrap();
        assert!(authority
            .admit(&one_grant_drv, &mut tiny_processes, &mut platform)
            .is_ok());
        assert_eq!(authority.active_count(), 1);
    }
}
