//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Limine Boot Protocol handoff
//! normalizer ([`LimineBootSnapshot`], [`RawLimineFramebuffer`], [`RawLimineMemoryEntry`],
//! [`LimineMemoryKind`]) translating Limine v7/v8/v9+ responses into Badger OS's immutable
//! [`UefiBoot`] handoff bundle and HHDM `phys_offset`.
//!
//! All `unsafe` Limine static request/response pointer reads remain strictly isolated in
//! `boot/limine-x86_64/src/ffi.rs`; this module performs 100% safe, host-testable validation
//! and ADR-005 device-profile enforcement (`profile-desktop` vs. `profile-headless`).

#![forbid(unsafe_code)]

use core::fmt;

use badger_core::FrameAddress;

use crate::uefi::{
    GopPixelFormat, UefiBoot, UefiFramebuffer, UefiMemoryKind, UefiMemoryRegion, UefiMemoryTable,
};

/// Standard 4 KiB architectural page size used to convert Limine byte lengths to page counts.
const PAGE_SIZE: u64 = 4096;

/// Canonical bootloader command-line token selecting the volatile RAM-only Live-Demo session.
pub const LIVE_DEMO_CMDLINE_ARG: &str = "badger.mode=live-demo";

/// Explicit boot session mode decoded from the bootloader command line (`R10`, `G5`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BootSessionMode {
    /// Standard persistent installation mode: probes SATA Partition 4 and enforces First-Boot
    /// Setup / Multi-User Login (`RealmGate`) without auto-login.
    #[default]
    Persistent,
    /// Ephemeral USB Live-Demo mode (`cmdline: badger.mode=live-demo`): never touches internal
    /// SATA storage, runs strictly in volatile RAM, and boots directly into the interactive
    /// desktop without requiring a username or password.
    LiveDemo,
}

impl BootSessionMode {
    /// Parses a whitespace-delimited bootloader command line into a [`BootSessionMode`].
    #[must_use]
    pub fn from_cmdline(cmdline: &str) -> Self {
        if cmdline
            .split_ascii_whitespace()
            .any(|token| token == LIVE_DEMO_CMDLINE_ARG || token == "live-demo")
        {
            Self::LiveDemo
        } else {
            Self::Persistent
        }
    }

    /// Returns `true` when booted in ephemeral RAM-only Live-Demo mode.
    #[must_use]
    pub const fn is_live_demo(self) -> bool {
        matches!(self, Self::LiveDemo)
    }
}

/// Typed fault emitted when validating or normalizing a Limine bootloader handoff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimineBootFault {
    /// Bootloader did not acknowledge the requested Limine base revision.
    UnsupportedBaseRevision,
    /// Bootloader omitted the mandatory Higher-Half Direct Map (HHDM) response.
    MissingHhdm,
    /// Bootloader returned a framebuffer with unsupported bit depth, pitch, or channel layout.
    InvalidFramebuffer,
    /// Physical/virtual address arithmetic overflowed or produced an invalid pointer.
    InvalidAddress,
}

impl fmt::Display for LimineBootFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedBaseRevision => {
                f.write_str("Limine bootloader does not support the requested base revision")
            }
            Self::MissingHhdm => f.write_str("Limine bootloader omitted HHDM response"),
            Self::InvalidFramebuffer => {
                f.write_str("Limine framebuffer geometry or 32-bit RGB/BGR layout is unsupported")
            }
            Self::InvalidAddress => f.write_str("Limine handoff address translation overflowed"),
        }
    }
}

/// Raw Limine memory map entry classification (`LIMINE_MEMMAP_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimineMemoryKind {
    /// General-purpose usable RAM (`0`).
    Usable,
    /// Firmware or hardware reserved memory (`1`).
    Reserved,
    /// Reclaimable ACPI firmware tables (`2`).
    AcpiReclaimable,
    /// Non-volatile ACPI storage (`3`).
    AcpiNvs,
    /// Defective RAM (`4`).
    BadMemory,
    /// Bootloader page tables and handoff data (`5`).
    BootloaderReclaimable,
    /// Loaded kernel ELF and boot modules (`6`).
    KernelAndModules,
    /// Linear video framebuffer region (`7`).
    Framebuffer,
    /// Unrecognized future Limine memory type.
    Unknown(u64),
}

impl LimineMemoryKind {
    /// Decodes a raw `limine_memmap_entry.type` discriminant.
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        match raw {
            0 => Self::Usable,
            1 => Self::Reserved,
            2 => Self::AcpiReclaimable,
            3 => Self::AcpiNvs,
            4 => Self::BadMemory,
            5 => Self::BootloaderReclaimable,
            6 => Self::KernelAndModules,
            7 => Self::Framebuffer,
            other => Self::Unknown(other),
        }
    }

    /// Normalizes this Limine memory classification into Badger OS's [`UefiMemoryKind`].
    #[must_use]
    pub const fn to_uefi_kind(self) -> UefiMemoryKind {
        match self {
            Self::Usable => UefiMemoryKind::ConventionalRam,
            Self::AcpiReclaimable | Self::AcpiNvs => UefiMemoryKind::AcpiTable,
            Self::Reserved
            | Self::BadMemory
            | Self::BootloaderReclaimable
            | Self::KernelAndModules
            | Self::Framebuffer
            | Self::Unknown(_) => UefiMemoryKind::Reserved,
        }
    }
}

/// Immutable value object mirroring one `limine_memmap_entry`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawLimineMemoryEntry {
    base: u64,
    length: u64,
    kind: LimineMemoryKind,
}

impl RawLimineMemoryEntry {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(base: u64, length: u64, kind: LimineMemoryKind) -> Self {
        Self { base, length, kind }
    }

    /// Physical start address in bytes.
    #[must_use]
    pub const fn base(self) -> u64 {
        self.base
    }

    /// Region length in bytes.
    #[must_use]
    pub const fn length(self) -> u64 {
        self.length
    }

    /// Raw Limine memory classification.
    #[must_use]
    pub const fn kind(self) -> LimineMemoryKind {
        self.kind
    }

    /// Converts a page-aligned non-empty entry into a normalized [`UefiMemoryRegion`].
    #[must_use]
    pub const fn to_uefi_region(self) -> Option<UefiMemoryRegion> {
        let pages = self.length / PAGE_SIZE;
        if pages == 0 {
            return None;
        }
        let Some(frame) = FrameAddress::from_aligned(self.base) else {
            return None;
        };
        Some(UefiMemoryRegion::new(
            frame,
            pages,
            self.kind.to_uefi_kind(),
        ))
    }
}

/// Immutable value object mirroring the relevant fields of a `limine_framebuffer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawLimineFramebuffer {
    address: u64,
    width: u64,
    height: u64,
    pitch: u64,
    bpp: u16,
    red_mask_shift: u8,
    green_mask_shift: u8,
    blue_mask_shift: u8,
}

impl RawLimineFramebuffer {
    /// Primary code-free constructor.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        address: u64,
        width: u64,
        height: u64,
        pitch: u64,
        bpp: u16,
        red_mask_shift: u8,
        green_mask_shift: u8,
        blue_mask_shift: u8,
    ) -> Self {
        Self {
            address,
            width,
            height,
            pitch,
            bpp,
            red_mask_shift,
            green_mask_shift,
            blue_mask_shift,
        }
    }

    /// Decodes the 32-bit RGB/BGR channel shift layout into [`GopPixelFormat`].
    #[must_use]
    pub const fn pixel_format(self) -> Option<GopPixelFormat> {
        if self.bpp != 32 {
            return None;
        }
        match (
            self.red_mask_shift,
            self.green_mask_shift,
            self.blue_mask_shift,
        ) {
            (16, 8, 0) => Some(GopPixelFormat::Bgrx8888),
            (0, 8, 16) => Some(GopPixelFormat::Rgbx8888),
            _ => None,
        }
    }

    /// Validates geometry/format and converts the Limine framebuffer into a [`UefiFramebuffer`]
    /// storing the physical base address (with `hhdm_offset` stripped when HHDM-mapped).
    pub const fn to_uefi_framebuffer(
        self,
        hhdm_offset: u64,
    ) -> Result<UefiFramebuffer, LimineBootFault> {
        if self.address == 0 || self.width == 0 || self.height == 0 {
            return Err(LimineBootFault::InvalidFramebuffer);
        }
        let Some(format) = self.pixel_format() else {
            return Err(LimineBootFault::InvalidFramebuffer);
        };
        if !self.pitch.is_multiple_of(4) {
            return Err(LimineBootFault::InvalidFramebuffer);
        }
        let stride_u64 = self.pitch / 4;
        if stride_u64 < self.width
            || self.width > u32::MAX as u64
            || self.height > u32::MAX as u64
            || stride_u64 > u32::MAX as u64
        {
            return Err(LimineBootFault::InvalidFramebuffer);
        }
        let phys_base = strip_hhdm_offset(self.address, hhdm_offset);
        if phys_base == 0 {
            return Err(LimineBootFault::InvalidAddress);
        }
        Ok(UefiFramebuffer::with_format(
            phys_base,
            self.width as u32,
            self.height as u32,
            stride_u64 as u32,
            format,
        ))
    }
}

/// Strips `hhdm_offset` when `addr` lies in the Higher-Half Direct Map, leaving already-physical
/// addresses untouched (seamlessly supporting both Limine base revision <= 2 and >= 3).
#[must_use]
pub const fn strip_hhdm_offset(addr: u64, hhdm_offset: u64) -> u64 {
    if hhdm_offset != 0 && addr >= hhdm_offset {
        addr - hhdm_offset
    } else {
        addr
    }
}

/// Immutable value object describing an optional Limine boot module (e.g. USB update package
/// loaded into memory by Limine via `LIMINE_MODULE_REQUEST`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawLimineModule {
    address: u64,
    size: u64,
}

impl RawLimineModule {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(address: u64, size: u64) -> Self {
        Self { address, size }
    }

    /// Virtual address of the module bytes mapped by Limine.
    #[must_use]
    pub const fn address(self) -> u64 {
        self.address
    }

    /// Byte length of the loaded module.
    #[must_use]
    pub const fn size(self) -> u64 {
        self.size
    }

    /// Returns `true` when both `address` and `size` are non-zero.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.address != 0 && self.size > 0
    }
}

/// Immutable, validated snapshot of Limine bootloader responses ready to produce an
/// ADR-005 profile-isolated [`UefiBoot`] handoff and HHDM `phys_offset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimineBootSnapshot<const MAX_REGIONS: usize = 16> {
    hhdm_offset: u64,
    rsdp_addr: Option<u64>,
    framebuffer: Option<RawLimineFramebuffer>,
    update_module: Option<RawLimineModule>,
    boot_mode: BootSessionMode,
    memory: UefiMemoryTable<MAX_REGIONS>,
}

impl<const MAX_REGIONS: usize> LimineBootSnapshot<MAX_REGIONS> {
    /// Primary code-free constructor binding the active HHDM `hhdm_offset`.
    #[must_use]
    pub const fn new(hhdm_offset: u64) -> Self {
        Self {
            hhdm_offset,
            rsdp_addr: None,
            framebuffer: None,
            update_module: None,
            boot_mode: BootSessionMode::Persistent,
            memory: UefiMemoryTable::new(),
        }
    }

    /// Returns a new snapshot recording the bootloader-provided ACPI RSDP address.
    #[must_use]
    pub const fn with_rsdp(mut self, addr: u64) -> Self {
        self.rsdp_addr = if addr == 0 { None } else { Some(addr) };
        self
    }

    /// Returns a new snapshot recording the primary linear framebuffer descriptor.
    #[must_use]
    pub const fn with_framebuffer(mut self, fb: RawLimineFramebuffer) -> Self {
        self.framebuffer = Some(fb);
        self
    }

    /// Returns a new snapshot recording an optional Limine boot module (e.g. USB update package).
    #[must_use]
    pub const fn with_update_module(mut self, module: RawLimineModule) -> Self {
        self.update_module = if module.is_valid() {
            Some(module)
        } else {
            None
        };
        self
    }

    /// Returns a new snapshot recording an explicit [`BootSessionMode`].
    #[must_use]
    pub const fn with_boot_mode(mut self, mode: BootSessionMode) -> Self {
        self.boot_mode = mode;
        self
    }

    /// Returns a new snapshot decoding [`BootSessionMode`] from the kernel command line.
    #[must_use]
    pub fn with_cmdline(self, cmdline: &str) -> Self {
        self.with_boot_mode(BootSessionMode::from_cmdline(cmdline))
    }

    /// Returns the optional validated Limine boot module if supplied by the bootloader.
    #[must_use]
    pub const fn update_module(&self) -> Option<RawLimineModule> {
        self.update_module
    }

    /// Returns the resolved [`BootSessionMode`] (`Persistent` by default, or `LiveDemo`).
    #[must_use]
    pub const fn boot_mode(&self) -> BootSessionMode {
        self.boot_mode
    }

    /// Returns a new snapshot recording a normalized page-aligned `entry` in its
    /// [`UefiMemoryTable`] (unaligned or `< 4 KiB` entries are ignored before insertion so they
    /// can never displace valid RAM regions).
    #[must_use]
    pub const fn with_memory_entry(mut self, entry: RawLimineMemoryEntry) -> Self {
        if let Some(region) = entry.to_uefi_region() {
            self.memory = self.memory.with_region(region);
        }
        self
    }

    /// Active Higher-Half Direct Map offset.
    #[must_use]
    pub const fn hhdm_offset(&self) -> u64 {
        self.hhdm_offset
    }

    /// Normalized physical ACPI RSDP address (`0` when absent).
    #[must_use]
    pub const fn rsdp_phys(&self) -> u64 {
        match self.rsdp_addr {
            Some(addr) => strip_hhdm_offset(addr, self.hhdm_offset),
            None => 0,
        }
    }

    /// Translates this snapshot into a desktop-profile `(UefiBoot, phys_offset)` handoff
    /// (preserving a validated linear framebuffer when present).
    pub const fn into_desktop_handoff(
        &self,
    ) -> Result<(UefiBoot<MAX_REGIONS>, u64), LimineBootFault> {
        let framebuffer = match self.framebuffer {
            Some(raw_fb) => match raw_fb.to_uefi_framebuffer(self.hhdm_offset) {
                Ok(fb) => Some(fb),
                Err(fault) => return Err(fault),
            },
            None => None,
        };
        Ok((self.build_boot(framebuffer), self.hhdm_offset))
    }

    /// Translates this snapshot into an ADR-005 headless-profile `(UefiBoot, phys_offset)` handoff
    /// (strictly dropping any framebuffer descriptor).
    pub const fn into_headless_handoff(
        &self,
    ) -> Result<(UefiBoot<MAX_REGIONS>, u64), LimineBootFault> {
        Ok((self.build_boot(None), self.hhdm_offset))
    }

    const fn build_boot(&self, framebuffer: Option<UefiFramebuffer>) -> UefiBoot<MAX_REGIONS> {
        UefiBoot::from_table(self.rsdp_phys(), framebuffer, self.memory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HHDM: u64 = 0xFFFF_8000_0000_0000;

    #[test]
    fn limine_desktop_handoff_normalizes_hhdm_rsdp_1024x600_framebuffer_and_memmap() {
        let fb = RawLimineFramebuffer::new(HHDM + 0xD000_0000, 1024, 600, 1024 * 4, 32, 16, 8, 0);
        let snap = LimineBootSnapshot::<16>::new(HHDM)
            .with_rsdp(HHDM + 0x000F_BE90)
            .with_framebuffer(fb)
            .with_memory_entry(RawLimineMemoryEntry::new(
                0x0010_0000,
                512 * 1024 * 1024,
                LimineMemoryKind::Usable,
            ))
            .with_memory_entry(RawLimineMemoryEntry::new(
                0x7F68_0000,
                64 * 1024,
                LimineMemoryKind::AcpiReclaimable,
            ))
            .with_memory_entry(RawLimineMemoryEntry::new(
                0xD000_0000,
                4 * 1024 * 1024,
                LimineMemoryKind::Framebuffer,
            ));

        let (boot, phys_offset) = snap.into_desktop_handoff().unwrap();
        assert_eq!(phys_offset, HHDM);
        assert_eq!(boot.rsdp_phys(), 0x000F_BE90);
        assert_eq!(boot.conventional_pages(), 512 * 256);
        assert_eq!(boot.pages_of_kind(UefiMemoryKind::AcpiTable), 16);
        assert_eq!(boot.pages_of_kind(UefiMemoryKind::Reserved), 1024);

        let handoff_fb = boot.framebuffer().unwrap();
        assert_eq!(handoff_fb.phys_base(), 0xD000_0000);
        assert_eq!(handoff_fb.width(), 1024);
        assert_eq!(handoff_fb.height(), 600);
        assert_eq!(handoff_fb.stride_pixels(), 1024);
        assert_eq!(handoff_fb.format(), GopPixelFormat::Bgrx8888);
    }

    #[test]
    fn limine_supports_physical_rsdp_from_base_revision_3_and_rgbx_pixel_format() {
        let fb = RawLimineFramebuffer::new(HHDM + 0xE000_0000, 800, 600, 832 * 4, 32, 0, 8, 16);
        let snap = LimineBootSnapshot::<8>::new(HHDM)
            .with_rsdp(0x000F_BE90)
            .with_framebuffer(fb);

        let (boot, _) = snap.into_desktop_handoff().unwrap();
        assert_eq!(boot.rsdp_phys(), 0x000F_BE90);
        let handoff_fb = boot.framebuffer().unwrap();
        assert_eq!(handoff_fb.stride_pixels(), 832);
        assert_eq!(handoff_fb.format(), GopPixelFormat::Rgbx8888);
    }

    #[test]
    fn limine_headless_handoff_strips_framebuffer_per_adr005() {
        let fb = RawLimineFramebuffer::new(HHDM + 0xE000_0000, 1024, 600, 4096, 32, 16, 8, 0);
        let snap = LimineBootSnapshot::<8>::new(HHDM)
            .with_rsdp(0x000F_BE90)
            .with_framebuffer(fb);
        let (boot, phys_offset) = snap.into_headless_handoff().unwrap();
        assert_eq!(phys_offset, HHDM);
        assert_eq!(boot.rsdp_phys(), 0x000F_BE90);
        assert_eq!(boot.framebuffer(), None);
    }

    #[test]
    fn limine_rejects_non_32bpp_or_misaligned_pitch_framebuffers() {
        let bpp24 = RawLimineFramebuffer::new(HHDM + 0xE000_0000, 1024, 600, 3072, 24, 16, 8, 0);
        assert_eq!(
            bpp24.to_uefi_framebuffer(HHDM),
            Err(LimineBootFault::InvalidFramebuffer)
        );

        let bad_pitch =
            RawLimineFramebuffer::new(HHDM + 0xE000_0000, 1024, 600, 4098, 32, 16, 8, 0);
        assert_eq!(
            bad_pitch.to_uefi_framebuffer(HHDM),
            Err(LimineBootFault::InvalidFramebuffer)
        );
    }

    #[test]
    fn limine_snapshot_preserves_valid_update_module_and_ignores_empty_module() {
        let valid = RawLimineModule::new(HHDM + 0x0400_0000, 4 * 1024 * 1024);
        let snap = LimineBootSnapshot::<8>::new(HHDM).with_update_module(valid);
        assert_eq!(snap.update_module(), Some(valid));

        let empty = RawLimineModule::new(HHDM + 0x0400_0000, 0);
        let snap_empty = LimineBootSnapshot::<8>::new(HHDM).with_update_module(empty);
        assert_eq!(snap_empty.update_module(), None);
    }

    #[test]
    fn limine_cmdline_decodes_live_demo_mode_strictly_by_token() {
        assert_eq!(
            BootSessionMode::from_cmdline(""),
            BootSessionMode::Persistent
        );
        assert_eq!(
            BootSessionMode::from_cmdline("quiet console=ttyS0"),
            BootSessionMode::Persistent
        );
        assert_eq!(
            BootSessionMode::from_cmdline("badger.mode=live-demo2"),
            BootSessionMode::Persistent
        );
        assert_eq!(
            BootSessionMode::from_cmdline(LIVE_DEMO_CMDLINE_ARG),
            BootSessionMode::LiveDemo
        );
        assert_eq!(
            BootSessionMode::from_cmdline("quiet badger.mode=live-demo lang=de"),
            BootSessionMode::LiveDemo
        );
        assert_eq!(
            BootSessionMode::from_cmdline("live-demo"),
            BootSessionMode::LiveDemo
        );

        let default_snap = LimineBootSnapshot::<8>::new(HHDM);
        assert_eq!(default_snap.boot_mode(), BootSessionMode::Persistent);
        let live_snap = default_snap.with_cmdline("badger.mode=live-demo");
        assert!(live_snap.boot_mode().is_live_demo());
    }

    #[test]
    fn limine_snapshot_retains_large_usable_ram_entries_beyond_capacity() {
        let mut snap = LimineBootSnapshot::<4>::new(HHDM)
            .with_memory_entry(RawLimineMemoryEntry::new(
                0x0000_1000,
                4096,
                LimineMemoryKind::Reserved,
            ))
            .with_memory_entry(RawLimineMemoryEntry::new(
                0x0001_0000,
                16 * 4096,
                LimineMemoryKind::AcpiReclaimable,
            ))
            .with_memory_entry(RawLimineMemoryEntry::new(
                0x0010_0000,
                64 * 4096,
                LimineMemoryKind::Usable,
            ))
            .with_memory_entry(RawLimineMemoryEntry::new(
                0x0020_0000,
                8 * 4096,
                LimineMemoryKind::BootloaderReclaimable,
            ));

        snap = snap
            .with_memory_entry(RawLimineMemoryEntry::new(
                0x0100_0000,
                512 * 1024 * 1024,
                LimineMemoryKind::Usable,
            ))
            // Unaligned usable entry must be ignored before eviction so it never displaces valid RAM.
            .with_memory_entry(RawLimineMemoryEntry::new(
                0x0500_0123,
                1024 * 1024 * 1024,
                LimineMemoryKind::Usable,
            ))
            .with_memory_entry(RawLimineMemoryEntry::new(
                0x1_0000_0000,
                2 * 1024 * 1024 * 1024,
                LimineMemoryKind::Usable,
            ));

        let (boot, _) = snap.into_desktop_handoff().unwrap();
        assert_eq!(boot.region_count(), 4);
        assert_eq!(boot.pages_of_kind(UefiMemoryKind::AcpiTable), 16);
        assert_eq!(
            boot.conventional_pages(),
            64 + (512 * 1024 * 1024 / 4096) + (2 * 1024 * 1024 * 1024 / 4096)
        );
    }
}
