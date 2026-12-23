//! Hardware-blind UEFI x86_64 bootloader protocol layer (`#![no_std]`, `#![forbid(unsafe_code)]`,
//! zero-heap) implementing the complete pre-kernel UEFI boot sequence in *Elegant Objects* style:
//! - [`UefiFirmware`]: small polymorphic firmware contract (ACPI RSDP lookup, GOP mode query &
//!   selection, UEFI memory map capture, and `ExitBootServices` with stale-`MapKey` retry).
//! - [`FakeUefiFirmware`]: deterministic zero-heap firmware fake for host simulation and unit tests.
//! - Composable [`UefiFirmware`] decorators:
//!   - [`PreferredResolutionGop`]: ranks and promotes the best 32-bit `BGRX`/`RGBX` linear GOP mode.
//!   - [`ValidatedAcpiHandoff`]: verifies ACPI `RSDP v2` signature, v1+v2 checksums, and XSDT
//!     pointer *before* `ExitBootServices` is invoked.
//!   - [`AuditedUefiBoot`]: zero-heap ring-buffer audit log recording every UEFI boot phase.
//! - [`UefiBootSequence`] / [`UefiBootStage`]: normalizes UEFI memory descriptors into
//!   [`UefiMemoryKind`] (`ConventionalRam` / `AcpiTable` / `Reserved`), retries `ExitBootServices`
//!   on stale map keys, enforces ADR-005 (`Desktop` GOP vs. `Headless` graphics-free), and emits
//!   an immutable [`UefiBoot`] for `adapter-x86_64::badger_uefi_entry`.

#![forbid(unsafe_code)]

use core::fmt;

use badger_core::FrameAddress;

use crate::acpi::{AcpiChecksum, AcpiMemory, RSDP_SIGNATURE, RSDP_V1_LEN, RSDP_V2_LEN};
use crate::uefi::{GopPixelFormat, UefiBoot, UefiFramebuffer, UefiMemoryKind, UefiMemoryRegion};

/// Maximum number of GOP modes queried in a single zero-heap snapshot.
pub const MAX_GOP_MODES: usize = 8;

/// Maximum number of raw UEFI memory descriptors captured per `GetMemoryMap` snapshot.
pub const MAX_UEFI_MEMORY_DESCRIPTORS: usize = 32;

/// Default maximum `ExitBootServices` attempts when firmware invalidates the `MapKey`.
pub const DEFAULT_EXIT_RETRIES: u8 = 4;

/// Typed fault emitted during hardware-blind UEFI boot orchestration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UefiLoaderFault {
    /// Firmware Configuration Table did not expose an ACPI 2.0 RSDP pointer.
    RsdpMissing,
    /// ACPI RSDP failed signature, revision, checksum, or XSDT pointer validation.
    InvalidRsdp,
    /// UEFI Graphics Output Protocol (GOP) is unavailable on this firmware.
    GopUnavailable,
    /// Firmware exposed no compatible 32-bit linear framebuffer GOP mode.
    NoCompatibleGopMode,
    /// Requested GOP mode identifier does not exist.
    UnknownGopMode { mode_id: u32 },
    /// Firmware could not supply a valid UEFI memory map.
    MemoryMapUnavailable,
    /// Firmware rejected `ExitBootServices` across all permitted `MapKey` retries.
    ExitBootServicesRejected { attempts: u8 },
    /// Caller attempted a Boot Services call after `ExitBootServices` already succeeded.
    BootServicesAlreadyExited,
}

impl fmt::Display for UefiLoaderFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RsdpMissing => f.write_str("UEFI configuration table missing ACPI 2.0 RSDP"),
            Self::InvalidRsdp => f.write_str("ACPI RSDP v2 failed pre-ExitBootServices validation"),
            Self::GopUnavailable => f.write_str("UEFI Graphics Output Protocol unavailable"),
            Self::NoCompatibleGopMode => {
                f.write_str("no compatible 32-bit linear UEFI GOP mode available")
            }
            Self::UnknownGopMode { mode_id } => {
                write!(f, "unknown UEFI GOP mode id {mode_id}")
            }
            Self::MemoryMapUnavailable => f.write_str("UEFI memory map unavailable"),
            Self::ExitBootServicesRejected { attempts } => {
                write!(
                    f,
                    "UEFI ExitBootServices rejected after {attempts} attempt(s)"
                )
            }
            Self::BootServicesAlreadyExited => {
                f.write_str("UEFI Boot Services have already been exited")
            }
        }
    }
}

/// Standard UEFI 2.x `EFI_MEMORY_TYPE` classification normalized into [`UefiMemoryKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UefiMemoryType {
    /// `EfiReservedMemoryType` (0).
    Reserved,
    /// `EfiLoaderCode` (1).
    LoaderCode,
    /// `EfiLoaderData` (2).
    LoaderData,
    /// `EfiBootServicesCode` (3) — reclaimable conventional RAM after `ExitBootServices`.
    BootServicesCode,
    /// `EfiBootServicesData` (4) — reclaimable conventional RAM after `ExitBootServices`.
    BootServicesData,
    /// `EfiRuntimeServicesCode` (5).
    RuntimeServicesCode,
    /// `EfiRuntimeServicesData` (6).
    RuntimeServicesData,
    /// `EfiConventionalMemory` (7).
    ConventionalMemory,
    /// `EfiUnusableMemory` (8).
    UnusableMemory,
    /// `EfiACPIReclaimMemory` (9).
    AcpiReclaimMemory,
    /// `EfiACPIMemoryNVS` (10).
    AcpiMemoryNvs,
    /// `EfiMemoryMappedIO` (11).
    MemoryMappedIo,
    /// `EfiMemoryMappedIOPortSpace` (12).
    MemoryMappedIoPortSpace,
    /// `EfiPalCode` (13).
    PalCode,
    /// `EfiPersistentMemory` (14).
    PersistentMemory,
    /// Any vendor-defined or unrecognized UEFI memory type.
    Unknown(u32),
}

impl UefiMemoryType {
    /// Decodes a raw 32-bit UEFI `EFI_MEMORY_TYPE` discriminant.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::Reserved,
            1 => Self::LoaderCode,
            2 => Self::LoaderData,
            3 => Self::BootServicesCode,
            4 => Self::BootServicesData,
            5 => Self::RuntimeServicesCode,
            6 => Self::RuntimeServicesData,
            7 => Self::ConventionalMemory,
            8 => Self::UnusableMemory,
            9 => Self::AcpiReclaimMemory,
            10 => Self::AcpiMemoryNvs,
            11 => Self::MemoryMappedIo,
            12 => Self::MemoryMappedIoPortSpace,
            13 => Self::PalCode,
            14 => Self::PersistentMemory,
            other => Self::Unknown(other),
        }
    }

    /// Normalizes this UEFI memory type into Badger OS's [`UefiMemoryKind`].
    #[must_use]
    pub const fn normalize(self) -> UefiMemoryKind {
        match self {
            Self::ConventionalMemory | Self::BootServicesCode | Self::BootServicesData => {
                UefiMemoryKind::ConventionalRam
            }
            Self::AcpiReclaimMemory | Self::AcpiMemoryNvs => UefiMemoryKind::AcpiTable,
            Self::Reserved
            | Self::LoaderCode
            | Self::LoaderData
            | Self::RuntimeServicesCode
            | Self::RuntimeServicesData
            | Self::UnusableMemory
            | Self::MemoryMappedIo
            | Self::MemoryMappedIoPortSpace
            | Self::PalCode
            | Self::PersistentMemory
            | Self::Unknown(_) => UefiMemoryKind::Reserved,
        }
    }
}

/// Immutable raw UEFI `EFI_MEMORY_DESCRIPTOR` value object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawUefiMemoryDescriptor {
    memory_type: UefiMemoryType,
    phys_start: u64,
    page_count: u64,
    attribute: u64,
}

impl RawUefiMemoryDescriptor {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(
        memory_type: UefiMemoryType,
        phys_start: u64,
        page_count: u64,
        attribute: u64,
    ) -> Self {
        Self {
            memory_type,
            phys_start,
            page_count,
            attribute,
        }
    }

    /// UEFI memory type.
    #[must_use]
    pub const fn memory_type(self) -> UefiMemoryType {
        self.memory_type
    }

    /// Physical base address reported by UEFI.
    #[must_use]
    pub const fn phys_start(self) -> u64 {
        self.phys_start
    }

    /// Number of 4 KiB pages.
    #[must_use]
    pub const fn page_count(self) -> u64 {
        self.page_count
    }

    /// UEFI memory attribute bitmask.
    #[must_use]
    pub const fn attribute(self) -> u64 {
        self.attribute
    }

    /// Normalizes this descriptor into a page-aligned [`UefiMemoryRegion`].
    #[must_use]
    pub fn to_region(self) -> Option<UefiMemoryRegion> {
        if self.page_count == 0 {
            return None;
        }
        let base = FrameAddress::from_aligned(self.phys_start)?;
        Some(UefiMemoryRegion::new(
            base,
            self.page_count,
            self.memory_type.normalize(),
        ))
    }
}

/// Opaque UEFI memory map key returned by `GetMemoryMap` and required by `ExitBootServices`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UefiMapKey {
    raw: usize,
}

impl UefiMapKey {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(raw: usize) -> Self {
        Self { raw }
    }

    /// Underlying opaque UEFI key value.
    #[must_use]
    pub const fn raw(self) -> usize {
        self.raw
    }
}

/// Immutable zero-heap snapshot of the UEFI memory map and its [`UefiMapKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UefiMemoryMap<const MAX_DESCRIPTORS: usize = MAX_UEFI_MEMORY_DESCRIPTORS> {
    map_key: UefiMapKey,
    descriptors: [Option<RawUefiMemoryDescriptor>; MAX_DESCRIPTORS],
    count: usize,
}

impl<const MAX_DESCRIPTORS: usize> UefiMemoryMap<MAX_DESCRIPTORS> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn from_parts(
        map_key: UefiMapKey,
        descriptors: [Option<RawUefiMemoryDescriptor>; MAX_DESCRIPTORS],
        count: usize,
    ) -> Self {
        Self {
            map_key,
            descriptors,
            count,
        }
    }

    /// Secondary constructor creating an empty map bound to `map_key`.
    #[must_use]
    pub const fn empty(map_key: UefiMapKey) -> Self {
        Self::from_parts(map_key, [None; MAX_DESCRIPTORS], 0)
    }

    /// Returns a new [`UefiMemoryMap`] with `descriptor` appended if capacity permits.
    #[must_use]
    pub const fn with_descriptor(mut self, descriptor: RawUefiMemoryDescriptor) -> Self {
        if self.count < MAX_DESCRIPTORS {
            self.descriptors[self.count] = Some(descriptor);
            self.count += 1;
        }
        self
    }

    /// Map key associated with this snapshot.
    #[must_use]
    pub const fn map_key(&self) -> UefiMapKey {
        self.map_key
    }

    /// Number of captured descriptors.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.count
    }

    /// Returns descriptor at `index`, if present.
    #[must_use]
    pub const fn descriptor(&self, index: usize) -> Option<RawUefiMemoryDescriptor> {
        if index < self.count {
            self.descriptors[index]
        } else {
            None
        }
    }
}

/// Immutable UEFI GOP video mode candidate binding a firmware `mode_id` to its framebuffer geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GopModeDescriptor {
    mode_id: u32,
    framebuffer: UefiFramebuffer,
}

impl GopModeDescriptor {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(mode_id: u32, framebuffer: UefiFramebuffer) -> Self {
        Self {
            mode_id,
            framebuffer,
        }
    }

    /// Firmware GOP mode identifier passed to `SetMode`.
    #[must_use]
    pub const fn mode_id(self) -> u32 {
        self.mode_id
    }

    /// Framebuffer geometry and pixel format for this mode.
    #[must_use]
    pub const fn framebuffer(self) -> UefiFramebuffer {
        self.framebuffer
    }
}

/// Immutable zero-heap list of compatible 32-bit UEFI GOP modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GopModeList<const MAX_MODES: usize = MAX_GOP_MODES> {
    modes: [Option<GopModeDescriptor>; MAX_MODES],
    count: usize,
}

impl<const MAX_MODES: usize> GopModeList<MAX_MODES> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn from_parts(modes: [Option<GopModeDescriptor>; MAX_MODES], count: usize) -> Self {
        Self { modes, count }
    }

    /// Secondary constructor creating an empty mode list.
    #[must_use]
    pub const fn empty() -> Self {
        Self::from_parts([None; MAX_MODES], 0)
    }

    /// Returns a new [`GopModeList`] with `mode` appended if capacity remains.
    #[must_use]
    pub const fn with_mode(mut self, mode: GopModeDescriptor) -> Self {
        if self.count < MAX_MODES {
            self.modes[self.count] = Some(mode);
            self.count += 1;
        }
        self
    }

    /// Number of available modes.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.count
    }

    /// Returns mode at `index`, if present.
    #[must_use]
    pub const fn mode(&self, index: usize) -> Option<GopModeDescriptor> {
        if index < self.count {
            self.modes[index]
        } else {
            None
        }
    }

    /// Returns the primary (highest-priority) mode, if any.
    #[must_use]
    pub const fn primary(&self) -> Option<GopModeDescriptor> {
        self.mode(0)
    }
}

/// Typed outcome of `ExitBootServices` avoiding naked `bool` return flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitBootServicesStatus {
    /// Boot services terminated cleanly; kernel now owns physical memory and hardware.
    Exited,
    /// Firmware returned `EFI_INVALID_PARAMETER` because the `MapKey` changed; caller must retry.
    StaleMapKey,
}

/// ADR-005 UEFI boot profile selector avoiding naked `bool` graphics flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UefiBootProfile {
    /// Classic PC graphical profile: queries and activates a 32-bit linear GOP framebuffer.
    Desktop,
    /// Strictly graphics-free serial profile: bypasses GOP completely (`framebuffer = None`).
    Headless,
}

/// Polymorphic hardware-blind UEFI firmware contract (`<= 5` cohesive methods).
pub trait UefiFirmware {
    /// Locates the ACPI 2.0 RSDP physical address from the UEFI Configuration Table.
    fn acpi_rsdp_phys(&mut self) -> Result<u64, UefiLoaderFault>;

    /// Queries compatible 32-bit linear UEFI GOP modes.
    fn query_gop_modes(&mut self) -> Result<GopModeList<MAX_GOP_MODES>, UefiLoaderFault>;

    /// Activates the selected GOP mode and returns its live [`UefiFramebuffer`].
    fn select_gop_mode(&mut self, mode_id: u32) -> Result<UefiFramebuffer, UefiLoaderFault>;

    /// Captures the current UEFI memory map and its [`UefiMapKey`].
    fn memory_map(&mut self)
        -> Result<UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>, UefiLoaderFault>;

    /// Invokes UEFI `ExitBootServices(image_handle, map_key)`.
    fn exit_boot_services(
        &mut self,
        map_key: UefiMapKey,
    ) -> Result<ExitBootServicesStatus, UefiLoaderFault>;
}

impl<F: UefiFirmware + ?Sized> UefiFirmware for &mut F {
    fn acpi_rsdp_phys(&mut self) -> Result<u64, UefiLoaderFault> {
        (**self).acpi_rsdp_phys()
    }

    fn query_gop_modes(&mut self) -> Result<GopModeList<MAX_GOP_MODES>, UefiLoaderFault> {
        (**self).query_gop_modes()
    }

    fn select_gop_mode(&mut self, mode_id: u32) -> Result<UefiFramebuffer, UefiLoaderFault> {
        (**self).select_gop_mode(mode_id)
    }

    fn memory_map(
        &mut self,
    ) -> Result<UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>, UefiLoaderFault> {
        (**self).memory_map()
    }

    fn exit_boot_services(
        &mut self,
        map_key: UefiMapKey,
    ) -> Result<ExitBootServicesStatus, UefiLoaderFault> {
        (**self).exit_boot_services(map_key)
    }
}

/// Polymorphic UEFI boot sequence contract producing an immutable [`UefiBoot`] handoff.
pub trait UefiBootSequence<const MAX_REGIONS: usize = 16> {
    /// Executes RSDP lookup, optional GOP setup, memory map normalization, and `ExitBootServices`.
    fn prepare_handoff(&mut self) -> Result<UefiBoot<MAX_REGIONS>, UefiLoaderFault>;
}

/// Encapsulated GOP mode fitness comparator preferring exact resolution matches and native
/// `Bgrx8888` (`0xAARRGGBB`, zero-swizzle) scanout over `Rgbx8888`.
struct GopModeFitness {
    target_width: u32,
    target_height: u32,
}

impl GopModeFitness {
    const fn new(target_width: u32, target_height: u32) -> Self {
        Self {
            target_width,
            target_height,
        }
    }

    const fn penalty(&self, mode: GopModeDescriptor) -> u64 {
        let fb = mode.framebuffer();
        let dw = self.target_width.abs_diff(fb.width()) as u64;
        let dh = self.target_height.abs_diff(fb.height()) as u64;
        let format_penalty = match fb.format() {
            GopPixelFormat::Bgrx8888 => 0,
            GopPixelFormat::Rgbx8888 => 1,
        };
        // Weight resolution distance above format so exact target resolution wins,
        // while `Bgrx8888` always beats `Rgbx8888` at equal resolution.
        (dw + dh) * 4 + format_penalty
    }

    fn promote_best(
        &self,
        raw: GopModeList<MAX_GOP_MODES>,
    ) -> Result<GopModeList<MAX_GOP_MODES>, UefiLoaderFault> {
        let mut best_idx = 0usize;
        let mut best_mode = raw.mode(0).ok_or(UefiLoaderFault::NoCompatibleGopMode)?;
        let mut best_penalty = self.penalty(best_mode);

        let mut idx = 1usize;
        while idx < raw.count() {
            if let Some(candidate) = raw.mode(idx) {
                let penalty = self.penalty(candidate);
                if penalty < best_penalty {
                    best_idx = idx;
                    best_mode = candidate;
                    best_penalty = penalty;
                }
            }
            idx += 1;
        }

        let mut ordered = GopModeList::empty().with_mode(best_mode);
        let mut i = 0usize;
        while i < raw.count() {
            if i != best_idx {
                if let Some(mode) = raw.mode(i) {
                    ordered = ordered.with_mode(mode);
                }
            }
            i += 1;
        }
        Ok(ordered)
    }
}

/// [`UefiFirmware`] decorator promoting the best-matching 32-bit `BGRX`/`RGBX` linear GOP mode
/// for `(target_width, target_height)` to slot 0 of [`GopModeList`].
pub struct PreferredResolutionGop<F> {
    origin: F,
    target_width: u32,
    target_height: u32,
}

impl<F> PreferredResolutionGop<F> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: F, target_width: u32, target_height: u32) -> Self {
        Self {
            origin,
            target_width,
            target_height,
        }
    }

    /// Borrows the wrapped [`UefiFirmware`].
    #[must_use]
    pub const fn inner(&self) -> &F {
        &self.origin
    }
}

impl<F: UefiFirmware> UefiFirmware for PreferredResolutionGop<F> {
    fn acpi_rsdp_phys(&mut self) -> Result<u64, UefiLoaderFault> {
        self.origin.acpi_rsdp_phys()
    }

    fn query_gop_modes(&mut self) -> Result<GopModeList<MAX_GOP_MODES>, UefiLoaderFault> {
        let raw = self.origin.query_gop_modes()?;
        GopModeFitness::new(self.target_width, self.target_height).promote_best(raw)
    }

    fn select_gop_mode(&mut self, mode_id: u32) -> Result<UefiFramebuffer, UefiLoaderFault> {
        self.origin.select_gop_mode(mode_id)
    }

    fn memory_map(
        &mut self,
    ) -> Result<UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>, UefiLoaderFault> {
        self.origin.memory_map()
    }

    fn exit_boot_services(
        &mut self,
        map_key: UefiMapKey,
    ) -> Result<ExitBootServicesStatus, UefiLoaderFault> {
        self.origin.exit_boot_services(map_key)
    }
}

/// Encapsulated GOP mode comparator ranking modes by total pixel area (`width * height`, largest
/// first) and breaking equal-resolution ties in favor of zero-swizzle `Bgrx8888` over `Rgbx8888`.
struct NativeGopRanking;

impl NativeGopRanking {
    const fn new() -> Self {
        Self
    }

    const fn is_better(&self, candidate: GopModeDescriptor, current: GopModeDescriptor) -> bool {
        let cand_fb = candidate.framebuffer();
        let curr_fb = current.framebuffer();
        let cand_area = (cand_fb.width() as u64) * (cand_fb.height() as u64);
        let curr_area = (curr_fb.width() as u64) * (curr_fb.height() as u64);
        if cand_area != curr_area {
            return cand_area > curr_area;
        }
        matches!(
            (cand_fb.format(), curr_fb.format()),
            (GopPixelFormat::Bgrx8888, GopPixelFormat::Rgbx8888)
        )
    }

    fn promote_native(
        &self,
        raw: GopModeList<MAX_GOP_MODES>,
    ) -> Result<GopModeList<MAX_GOP_MODES>, UefiLoaderFault> {
        let mut best_idx = 0usize;
        let mut best_mode = raw.mode(0).ok_or(UefiLoaderFault::NoCompatibleGopMode)?;

        let mut idx = 1usize;
        while idx < raw.count() {
            if let Some(candidate) = raw.mode(idx) {
                if self.is_better(candidate, best_mode) {
                    best_idx = idx;
                    best_mode = candidate;
                }
            }
            idx += 1;
        }

        let mut ordered = GopModeList::empty().with_mode(best_mode);
        let mut i = 0usize;
        while i < raw.count() {
            if i != best_idx {
                if let Some(mode) = raw.mode(i) {
                    ordered = ordered.with_mode(mode);
                }
            }
            i += 1;
        }
        Ok(ordered)
    }
}

/// [`UefiFirmware`] decorator promoting the highest-resolution 32-bit `BGRX`/`RGBX` linear GOP
/// mode offered by firmware to slot 0 of [`GopModeList`] without any hardcoded legacy resolution.
pub struct NativeResolutionGop<F> {
    origin: F,
}

impl<F> NativeResolutionGop<F> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: F) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`UefiFirmware`].
    #[must_use]
    pub const fn inner(&self) -> &F {
        &self.origin
    }
}

impl<F: UefiFirmware> UefiFirmware for NativeResolutionGop<F> {
    fn acpi_rsdp_phys(&mut self) -> Result<u64, UefiLoaderFault> {
        self.origin.acpi_rsdp_phys()
    }

    fn query_gop_modes(&mut self) -> Result<GopModeList<MAX_GOP_MODES>, UefiLoaderFault> {
        let raw = self.origin.query_gop_modes()?;
        NativeGopRanking::new().promote_native(raw)
    }

    fn select_gop_mode(&mut self, mode_id: u32) -> Result<UefiFramebuffer, UefiLoaderFault> {
        self.origin.select_gop_mode(mode_id)
    }

    fn memory_map(
        &mut self,
    ) -> Result<UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>, UefiLoaderFault> {
        self.origin.memory_map()
    }

    fn exit_boot_services(
        &mut self,
        map_key: UefiMapKey,
    ) -> Result<ExitBootServicesStatus, UefiLoaderFault> {
        self.origin.exit_boot_services(map_key)
    }
}

/// Encapsulated ACPI RSDP v2 structural & checksum verifier used before `ExitBootServices`.
struct VerifiedRsdpV2<'a, M> {
    memory: &'a M,
}

impl<'a, M: AcpiMemory> VerifiedRsdpV2<'a, M> {
    const fn new(memory: &'a M) -> Self {
        Self { memory }
    }

    fn verify(&self, rsdp_phys: u64) -> Result<(), UefiLoaderFault> {
        if rsdp_phys == 0 {
            return Err(UefiLoaderFault::RsdpMissing);
        }
        let mut raw = [0u8; RSDP_V2_LEN];
        self.memory
            .read_bytes(rsdp_phys, &mut raw)
            .map_err(|_| UefiLoaderFault::InvalidRsdp)?;
        if raw[0..8] != RSDP_SIGNATURE {
            return Err(UefiLoaderFault::InvalidRsdp);
        }
        let revision = raw[15];
        if revision < 2 {
            return Err(UefiLoaderFault::InvalidRsdp);
        }
        AcpiChecksum::of_bytes(&raw[..RSDP_V1_LEN])
            .verify(rsdp_phys, RSDP_V1_LEN)
            .map_err(|_| UefiLoaderFault::InvalidRsdp)?;
        AcpiChecksum::of_bytes(&raw)
            .verify(rsdp_phys, RSDP_V2_LEN)
            .map_err(|_| UefiLoaderFault::InvalidRsdp)?;
        let length = u32::from_le_bytes([raw[20], raw[21], raw[22], raw[23]]) as usize;
        let xsdt_phys = u64::from_le_bytes([
            raw[24], raw[25], raw[26], raw[27], raw[28], raw[29], raw[30], raw[31],
        ]);
        if length < RSDP_V2_LEN || xsdt_phys == 0 {
            return Err(UefiLoaderFault::InvalidRsdp);
        }
        Ok(())
    }
}

/// [`UefiFirmware`] decorator verifying the ACPI 2.0 RSDP signature, revision, v1+v2 checksums,
/// and non-zero XSDT physical pointer *before* allowing `ExitBootServices` to commit.
pub struct ValidatedAcpiHandoff<F, M> {
    origin: F,
    memory: M,
    verified_rsdp: Option<u64>,
}

impl<F, M> ValidatedAcpiHandoff<F, M> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: F, memory: M) -> Self {
        Self {
            origin,
            memory,
            verified_rsdp: None,
        }
    }

    /// Borrows the wrapped [`UefiFirmware`].
    #[must_use]
    pub const fn inner(&self) -> &F {
        &self.origin
    }
}

impl<F: UefiFirmware, M: AcpiMemory> UefiFirmware for ValidatedAcpiHandoff<F, M> {
    fn acpi_rsdp_phys(&mut self) -> Result<u64, UefiLoaderFault> {
        let rsdp_phys = self.origin.acpi_rsdp_phys()?;
        VerifiedRsdpV2::new(&self.memory).verify(rsdp_phys)?;
        self.verified_rsdp = Some(rsdp_phys);
        Ok(rsdp_phys)
    }

    fn query_gop_modes(&mut self) -> Result<GopModeList<MAX_GOP_MODES>, UefiLoaderFault> {
        self.origin.query_gop_modes()
    }

    fn select_gop_mode(&mut self, mode_id: u32) -> Result<UefiFramebuffer, UefiLoaderFault> {
        self.origin.select_gop_mode(mode_id)
    }

    fn memory_map(
        &mut self,
    ) -> Result<UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>, UefiLoaderFault> {
        self.origin.memory_map()
    }

    fn exit_boot_services(
        &mut self,
        map_key: UefiMapKey,
    ) -> Result<ExitBootServicesStatus, UefiLoaderFault> {
        let rsdp_phys = match self.verified_rsdp {
            Some(phys) => phys,
            None => self.acpi_rsdp_phys()?,
        };
        VerifiedRsdpV2::new(&self.memory).verify(rsdp_phys)?;
        self.origin.exit_boot_services(map_key)
    }
}

/// Immutable audit event recorded by [`AuditedUefiBoot`] for every UEFI boot phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UefiBootAuditEvent {
    /// ACPI RSDP v2 physical address located.
    RsdpLocated { phys: u64 },
    /// GOP modes enumerated.
    GopModesQueried { count: usize },
    /// GOP mode activated.
    GopModeSelected {
        mode_id: u32,
        width: u32,
        height: u32,
        format: GopPixelFormat,
    },
    /// UEFI memory map captured.
    MemoryMapCaptured { map_key: usize, descriptors: usize },
    /// `ExitBootServices` invoked with explicit outcome.
    ExitBootServicesAttempt {
        map_key: usize,
        status: ExitBootServicesStatus,
    },
    /// Any UEFI boot phase returned a fault.
    PhaseFault { fault: UefiLoaderFault },
}

/// Zero-heap ring-buffer [`UefiFirmware`] decorator recording every UEFI boot phase
/// (`RsdpLocated`, `GopModesQueried`, `GopModeSelected`, `MemoryMapCaptured`,
/// `ExitBootServicesAttempt`, `PhaseFault`).
pub struct AuditedUefiBoot<F, const LOG_CAP: usize = 16> {
    origin: F,
    events: [Option<UefiBootAuditEvent>; LOG_CAP],
    head: usize,
    total_events: usize,
}

impl<F, const LOG_CAP: usize> AuditedUefiBoot<F, LOG_CAP> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: F) -> Self {
        Self {
            origin,
            events: [None; LOG_CAP],
            head: 0,
            total_events: 0,
        }
    }

    /// Borrows the wrapped [`UefiFirmware`].
    #[must_use]
    pub const fn inner(&self) -> &F {
        &self.origin
    }

    /// Total number of audit events recorded (including wrapped ring overwrites).
    #[must_use]
    pub const fn total_events(&self) -> usize {
        self.total_events
    }

    /// Returns the audit event at ring slot `index`.
    #[must_use]
    pub const fn event(&self, index: usize) -> Option<UefiBootAuditEvent> {
        if index < LOG_CAP {
            self.events[index]
        } else {
            None
        }
    }

    fn record(&mut self, event: UefiBootAuditEvent) {
        if LOG_CAP > 0 {
            self.events[self.head] = Some(event);
            self.head = (self.head + 1) % LOG_CAP;
        }
        self.total_events = self.total_events.saturating_add(1);
    }
}

impl<F: UefiFirmware, const LOG_CAP: usize> UefiFirmware for AuditedUefiBoot<F, LOG_CAP> {
    fn acpi_rsdp_phys(&mut self) -> Result<u64, UefiLoaderFault> {
        match self.origin.acpi_rsdp_phys() {
            Ok(phys) => {
                self.record(UefiBootAuditEvent::RsdpLocated { phys });
                Ok(phys)
            }
            Err(fault) => {
                self.record(UefiBootAuditEvent::PhaseFault { fault });
                Err(fault)
            }
        }
    }

    fn query_gop_modes(&mut self) -> Result<GopModeList<MAX_GOP_MODES>, UefiLoaderFault> {
        match self.origin.query_gop_modes() {
            Ok(list) => {
                self.record(UefiBootAuditEvent::GopModesQueried {
                    count: list.count(),
                });
                Ok(list)
            }
            Err(fault) => {
                self.record(UefiBootAuditEvent::PhaseFault { fault });
                Err(fault)
            }
        }
    }

    fn select_gop_mode(&mut self, mode_id: u32) -> Result<UefiFramebuffer, UefiLoaderFault> {
        match self.origin.select_gop_mode(mode_id) {
            Ok(fb) => {
                self.record(UefiBootAuditEvent::GopModeSelected {
                    mode_id,
                    width: fb.width(),
                    height: fb.height(),
                    format: fb.format(),
                });
                Ok(fb)
            }
            Err(fault) => {
                self.record(UefiBootAuditEvent::PhaseFault { fault });
                Err(fault)
            }
        }
    }

    fn memory_map(
        &mut self,
    ) -> Result<UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>, UefiLoaderFault> {
        match self.origin.memory_map() {
            Ok(map) => {
                self.record(UefiBootAuditEvent::MemoryMapCaptured {
                    map_key: map.map_key().raw(),
                    descriptors: map.count(),
                });
                Ok(map)
            }
            Err(fault) => {
                self.record(UefiBootAuditEvent::PhaseFault { fault });
                Err(fault)
            }
        }
    }

    fn exit_boot_services(
        &mut self,
        map_key: UefiMapKey,
    ) -> Result<ExitBootServicesStatus, UefiLoaderFault> {
        match self.origin.exit_boot_services(map_key) {
            Ok(status) => {
                self.record(UefiBootAuditEvent::ExitBootServicesAttempt {
                    map_key: map_key.raw(),
                    status,
                });
                Ok(status)
            }
            Err(fault) => {
                self.record(UefiBootAuditEvent::PhaseFault { fault });
                Err(fault)
            }
        }
    }
}

/// Hardware-blind UEFI bootloader orchestrator converting any [`UefiFirmware`] stack into
/// an immutable [`UefiBoot`] handoff ready for `adapter-x86_64::badger_uefi_entry`.
pub struct UefiBootStage<F> {
    firmware: F,
    profile: UefiBootProfile,
    max_exit_retries: u8,
}

impl<F> UefiBootStage<F> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn with_retries(firmware: F, profile: UefiBootProfile, max_exit_retries: u8) -> Self {
        Self {
            firmware,
            profile,
            max_exit_retries,
        }
    }

    /// Secondary constructor for the Classic PC desktop profile (GOP enabled).
    #[must_use]
    pub const fn desktop(firmware: F) -> Self {
        Self::with_retries(firmware, UefiBootProfile::Desktop, DEFAULT_EXIT_RETRIES)
    }

    /// Secondary constructor for the ADR-005 headless profile (strictly graphics-free).
    #[must_use]
    pub const fn headless(firmware: F) -> Self {
        Self::with_retries(firmware, UefiBootProfile::Headless, DEFAULT_EXIT_RETRIES)
    }

    /// Borrows the underlying (possibly decorated) [`UefiFirmware`].
    #[must_use]
    pub const fn firmware(&self) -> &F {
        &self.firmware
    }
}

impl<F: UefiFirmware, const MAX_REGIONS: usize> UefiBootSequence<MAX_REGIONS> for UefiBootStage<F> {
    fn prepare_handoff(&mut self) -> Result<UefiBoot<MAX_REGIONS>, UefiLoaderFault> {
        let rsdp_phys = self.firmware.acpi_rsdp_phys()?;
        if rsdp_phys == 0 {
            return Err(UefiLoaderFault::RsdpMissing);
        }

        let framebuffer = match self.profile {
            UefiBootProfile::Desktop => {
                let modes = self.firmware.query_gop_modes()?;
                let primary = modes
                    .primary()
                    .ok_or(UefiLoaderFault::NoCompatibleGopMode)?;
                Some(self.firmware.select_gop_mode(primary.mode_id())?)
            }
            UefiBootProfile::Headless => None,
        };

        let limit = if self.max_exit_retries == 0 {
            1
        } else {
            self.max_exit_retries
        };
        let mut attempt = 0u8;
        while attempt < limit {
            attempt = attempt.saturating_add(1);
            let map = self.firmware.memory_map()?;
            let mut boot_info = UefiBoot::<MAX_REGIONS>::new(rsdp_phys, framebuffer);
            let mut i = 0usize;
            while i < map.count() {
                if let Some(desc) = map.descriptor(i) {
                    if let Some(region) = desc.to_region() {
                        boot_info = boot_info.with_region(region);
                    }
                }
                i += 1;
            }
            match self.firmware.exit_boot_services(map.map_key())? {
                ExitBootServicesStatus::Exited => return Ok(boot_info),
                ExitBootServicesStatus::StaleMapKey => {}
            }
        }

        Err(UefiLoaderFault::ExitBootServicesRejected { attempts: limit })
    }
}

/// Lifecycle state of [`FakeUefiFirmware`] Boot Services (no naked `bool` flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootServicesState {
    /// UEFI Boot Services are currently active.
    Active,
    /// `ExitBootServices` has succeeded; further Boot Services calls fail.
    Exited,
}

/// Deterministic zero-heap [`UefiFirmware`] fake for unit tests and host simulation,
/// supporting configurable ACPI RSDP, GOP mode tables, UEFI memory maps, and simulated
/// stale `MapKey` retries during `ExitBootServices`.
pub struct FakeUefiFirmware {
    rsdp_phys: Option<u64>,
    gop_modes: Option<GopModeList<MAX_GOP_MODES>>,
    selected_mode: Option<u32>,
    memory_map: Option<UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>>,
    current_map_key: usize,
    remaining_stale_exits: u8,
    state: BootServicesState,
    exit_attempts: u8,
}

impl FakeUefiFirmware {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn from_parts(
        rsdp_phys: Option<u64>,
        gop_modes: Option<GopModeList<MAX_GOP_MODES>>,
        memory_map: Option<UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>>,
        initial_map_key: usize,
        stale_exit_count: u8,
    ) -> Self {
        Self {
            rsdp_phys,
            gop_modes,
            selected_mode: None,
            memory_map,
            current_map_key: initial_map_key,
            remaining_stale_exits: stale_exit_count,
            state: BootServicesState::Active,
            exit_attempts: 0,
        }
    }

    /// Secondary constructor for a standard fake firmware with RSDP, GOP modes, and memory map.
    #[must_use]
    pub const fn new(
        rsdp_phys: u64,
        gop_modes: GopModeList<MAX_GOP_MODES>,
        memory_map: UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>,
    ) -> Self {
        Self::from_parts(
            Some(rsdp_phys),
            Some(gop_modes),
            Some(memory_map),
            memory_map.map_key().raw(),
            0,
        )
    }

    /// Returns a new [`FakeUefiFirmware`] configured to reject `count` `ExitBootServices` calls
    /// with [`ExitBootServicesStatus::StaleMapKey`] before succeeding.
    #[must_use]
    pub const fn with_stale_exits(mut self, count: u8) -> Self {
        self.remaining_stale_exits = count;
        self
    }

    /// Current Boot Services lifecycle state.
    #[must_use]
    pub const fn state(&self) -> BootServicesState {
        self.state
    }

    /// Active GOP mode identifier chosen via `select_gop_mode`, if any.
    #[must_use]
    pub const fn selected_mode(&self) -> Option<u32> {
        self.selected_mode
    }

    /// Total `ExitBootServices` invocations observed.
    #[must_use]
    pub const fn exit_attempts(&self) -> u8 {
        self.exit_attempts
    }

    const fn require_active(&self) -> Result<(), UefiLoaderFault> {
        match self.state {
            BootServicesState::Active => Ok(()),
            BootServicesState::Exited => Err(UefiLoaderFault::BootServicesAlreadyExited),
        }
    }
}

impl UefiFirmware for FakeUefiFirmware {
    fn acpi_rsdp_phys(&mut self) -> Result<u64, UefiLoaderFault> {
        self.require_active()?;
        self.rsdp_phys.ok_or(UefiLoaderFault::RsdpMissing)
    }

    fn query_gop_modes(&mut self) -> Result<GopModeList<MAX_GOP_MODES>, UefiLoaderFault> {
        self.require_active()?;
        self.gop_modes.ok_or(UefiLoaderFault::GopUnavailable)
    }

    fn select_gop_mode(&mut self, mode_id: u32) -> Result<UefiFramebuffer, UefiLoaderFault> {
        self.require_active()?;
        let modes = self.gop_modes.ok_or(UefiLoaderFault::GopUnavailable)?;
        let mut i = 0usize;
        while i < modes.count() {
            if let Some(mode) = modes.mode(i) {
                if mode.mode_id() == mode_id {
                    self.selected_mode = Some(mode_id);
                    return Ok(mode.framebuffer());
                }
            }
            i += 1;
        }
        Err(UefiLoaderFault::UnknownGopMode { mode_id })
    }

    fn memory_map(
        &mut self,
    ) -> Result<UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>, UefiLoaderFault> {
        self.require_active()?;
        let template = self
            .memory_map
            .ok_or(UefiLoaderFault::MemoryMapUnavailable)?;
        let mut snapshot = UefiMemoryMap::empty(UefiMapKey::new(self.current_map_key));
        let mut i = 0usize;
        while i < template.count() {
            if let Some(desc) = template.descriptor(i) {
                snapshot = snapshot.with_descriptor(desc);
            }
            i += 1;
        }
        Ok(snapshot)
    }

    fn exit_boot_services(
        &mut self,
        map_key: UefiMapKey,
    ) -> Result<ExitBootServicesStatus, UefiLoaderFault> {
        self.require_active()?;
        self.exit_attempts = self.exit_attempts.saturating_add(1);
        if map_key.raw() != self.current_map_key || self.remaining_stale_exits > 0 {
            self.remaining_stale_exits = self.remaining_stale_exits.saturating_sub(1);
            self.current_map_key = self.current_map_key.wrapping_add(1);
            return Ok(ExitBootServicesStatus::StaleMapKey);
        }
        self.state = BootServicesState::Exited;
        Ok(ExitBootServicesStatus::Exited)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acpi::FakeAcpiMemory;

    fn valid_rsdp_memory(rsdp_phys: u64, xsdt_phys: u64) -> FakeAcpiMemory<256> {
        let mut mem = FakeAcpiMemory::<256>::new(rsdp_phys);
        let mut raw = [0u8; RSDP_V2_LEN];
        raw[0..8].copy_from_slice(&RSDP_SIGNATURE);
        raw[9..15].copy_from_slice(b"BADGER");
        raw[15] = 2;
        raw[8] = AcpiChecksum::of_bytes(&raw[..RSDP_V1_LEN]).complement();
        raw[20..24].copy_from_slice(&(RSDP_V2_LEN as u32).to_le_bytes());
        raw[24..32].copy_from_slice(&xsdt_phys.to_le_bytes());
        raw[32] = AcpiChecksum::of_bytes(&raw).complement();
        mem.write_bytes(rsdp_phys, &raw).unwrap();
        mem
    }

    fn sample_modes() -> GopModeList<MAX_GOP_MODES> {
        GopModeList::empty()
            .with_mode(GopModeDescriptor::new(
                0,
                UefiFramebuffer::with_format(0xE000_0000, 640, 480, 640, GopPixelFormat::Rgbx8888),
            ))
            .with_mode(GopModeDescriptor::new(
                1,
                UefiFramebuffer::with_format(
                    0xE000_0000,
                    1280,
                    720,
                    1280,
                    GopPixelFormat::Rgbx8888,
                ),
            ))
            .with_mode(GopModeDescriptor::new(
                2,
                UefiFramebuffer::with_format(
                    0xE000_0000,
                    1280,
                    720,
                    1344,
                    GopPixelFormat::Bgrx8888,
                ),
            ))
    }

    fn sample_memory_map() -> UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS> {
        UefiMemoryMap::empty(UefiMapKey::new(42))
            .with_descriptor(RawUefiMemoryDescriptor::new(
                UefiMemoryType::ConventionalMemory,
                0x0010_0000,
                256,
                0,
            ))
            .with_descriptor(RawUefiMemoryDescriptor::new(
                UefiMemoryType::BootServicesData,
                0x0020_0000,
                64,
                0,
            ))
            .with_descriptor(RawUefiMemoryDescriptor::new(
                UefiMemoryType::AcpiReclaimMemory,
                0x000E_0000,
                4,
                0,
            ))
            .with_descriptor(RawUefiMemoryDescriptor::new(
                UefiMemoryType::MemoryMappedIo,
                0xFEE0_0000,
                1,
                0,
            ))
    }

    #[test]
    fn decorated_uefi_loader_selects_preferred_bgrx_mode_retries_exit_and_audits_phases() {
        let rsdp_phys = 0x000E_0000;
        let acpi_mem = valid_rsdp_memory(rsdp_phys, 0x000E_0100);
        let fk = FakeUefiFirmware::new(rsdp_phys, sample_modes(), sample_memory_map())
            .with_stale_exits(2);

        let decorated = AuditedUefiBoot::<_, 16>::new(ValidatedAcpiHandoff::new(
            PreferredResolutionGop::new(fk, 1280, 720),
            &acpi_mem,
        ));
        let mut loader = UefiBootStage::desktop(decorated);
        let boot_info: UefiBoot<16> = loader.prepare_handoff().unwrap();

        assert_eq!(boot_info.rsdp_phys(), rsdp_phys);
        let fb = boot_info.framebuffer().unwrap();
        assert_eq!(fb.width(), 1280);
        assert_eq!(fb.height(), 720);
        assert_eq!(fb.stride_pixels(), 1344);
        assert_eq!(fb.format(), GopPixelFormat::Bgrx8888);
        assert_eq!(boot_info.region_count(), 4);
        assert_eq!(boot_info.conventional_pages(), 320);
        assert_eq!(boot_info.pages_of_kind(UefiMemoryKind::AcpiTable), 4);
        assert_eq!(boot_info.pages_of_kind(UefiMemoryKind::Reserved), 1);

        let audit = loader.firmware();
        assert_eq!(
            audit.inner().inner().inner().state(),
            BootServicesState::Exited
        );
        assert_eq!(audit.inner().inner().inner().exit_attempts(), 3);
        assert_eq!(
            audit.event(0),
            Some(UefiBootAuditEvent::RsdpLocated { phys: rsdp_phys })
        );
        assert_eq!(
            audit.event(1),
            Some(UefiBootAuditEvent::GopModesQueried { count: 3 })
        );
        assert_eq!(
            audit.event(2),
            Some(UefiBootAuditEvent::GopModeSelected {
                mode_id: 2,
                width: 1280,
                height: 720,
                format: GopPixelFormat::Bgrx8888,
            })
        );
        assert_eq!(
            audit.event(4),
            Some(UefiBootAuditEvent::ExitBootServicesAttempt {
                map_key: 42,
                status: ExitBootServicesStatus::StaleMapKey,
            })
        );
        assert_eq!(
            audit.event(8),
            Some(UefiBootAuditEvent::ExitBootServicesAttempt {
                map_key: 44,
                status: ExitBootServicesStatus::Exited,
            })
        );
    }

    #[test]
    fn validated_acpi_handoff_rejects_corrupt_rsdp_before_exit_boot_services() {
        let rsdp_phys = 0x000E_0000;
        let mut corrupt_mem = valid_rsdp_memory(rsdp_phys, 0x000E_0100);
        corrupt_mem.write_bytes(rsdp_phys + 32, &[0xFF]).unwrap();

        let fk = FakeUefiFirmware::new(rsdp_phys, sample_modes(), sample_memory_map());
        let decorated = ValidatedAcpiHandoff::new(fk, &corrupt_mem);
        let mut loader = UefiBootStage::desktop(decorated);

        let outcome: Result<UefiBoot<16>, UefiLoaderFault> = loader.prepare_handoff();
        assert_eq!(outcome, Err(UefiLoaderFault::InvalidRsdp));
        assert_eq!(loader.firmware().inner().state(), BootServicesState::Active);
        assert_eq!(loader.firmware().inner().exit_attempts(), 0);
    }

    #[test]
    fn headless_profile_skips_gop_completely_per_adr005() {
        let rsdp_phys = 0x000E_0000;
        let acpi_mem = valid_rsdp_memory(rsdp_phys, 0x000E_0100);
        let fk = FakeUefiFirmware::from_parts(
            Some(rsdp_phys),
            None, // GOP completely absent on headless firmware!
            Some(sample_memory_map()),
            7,
            0,
        );
        let decorated = AuditedUefiBoot::<_, 8>::new(ValidatedAcpiHandoff::new(fk, &acpi_mem));
        let mut loader = UefiBootStage::headless(decorated);
        let boot_info: UefiBoot<16> = loader.prepare_handoff().unwrap();

        assert_eq!(boot_info.framebuffer(), None);
        assert_eq!(boot_info.conventional_pages(), 320);
        assert_eq!(loader.firmware().total_events(), 3); // RSDP + MemoryMap + ExitBootServices
    }

    #[test]
    fn exit_boot_services_retry_limit_fails_deterministically() {
        let rsdp_phys = 0x000E_0000;
        let fk = FakeUefiFirmware::new(rsdp_phys, sample_modes(), sample_memory_map())
            .with_stale_exits(5);
        let mut loader = UefiBootStage::with_retries(fk, UefiBootProfile::Headless, 2);
        let outcome: Result<UefiBoot<16>, UefiLoaderFault> = loader.prepare_handoff();
        assert_eq!(
            outcome,
            Err(UefiLoaderFault::ExitBootServicesRejected { attempts: 2 })
        );
        assert_eq!(loader.firmware().state(), BootServicesState::Active);
    }

    #[test]
    fn native_resolution_gop_promotes_largest_bgrx_mode_without_hardcoded_dimensions() {
        let rsdp_phys = 0x000E_0000;
        let acpi_mem = valid_rsdp_memory(rsdp_phys, 0x000E_0100);
        let modes = GopModeList::empty()
            .with_mode(GopModeDescriptor::new(
                0,
                UefiFramebuffer::with_format(
                    0xE000_0000,
                    1280,
                    720,
                    1280,
                    GopPixelFormat::Bgrx8888,
                ),
            ))
            .with_mode(GopModeDescriptor::new(
                1,
                UefiFramebuffer::with_format(
                    0xE100_0000,
                    1920,
                    1080,
                    1920,
                    GopPixelFormat::Rgbx8888,
                ),
            ))
            .with_mode(GopModeDescriptor::new(
                2,
                UefiFramebuffer::with_format(
                    0xE200_0000,
                    1920,
                    1080,
                    1920,
                    GopPixelFormat::Bgrx8888,
                ),
            ));
        let fk = FakeUefiFirmware::new(rsdp_phys, modes, sample_memory_map());
        let decorated = ValidatedAcpiHandoff::new(NativeResolutionGop::new(fk), &acpi_mem);
        let mut loader = UefiBootStage::desktop(decorated);
        let boot_info: UefiBoot<16> = loader.prepare_handoff().unwrap();

        let fb = boot_info.framebuffer().expect("desktop GOP framebuffer");
        assert_eq!(fb.width(), 1920);
        assert_eq!(fb.height(), 1080);
        assert_eq!(fb.format(), GopPixelFormat::Bgrx8888);
    }
}
