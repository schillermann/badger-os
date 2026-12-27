//! UEFI x86_64 boot handoff descriptors ([`UefiBoot`], [`UefiFramebuffer`],
//! [`UefiMemoryRegion`]) and pure `#![no_std]` FAT32 EFI System Partition (ESP) image
//! synthesis ([`EspImageSource`], [`Fat32EspImage`], and [`VerifiedEspImage`] decorator)
//! for Classic PC, VirtualBox, and QEMU `x86_64` UEFI boot.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use core::fmt;

use badger_core::FrameAddress;

/// Standard 512-byte disk sector size.
pub const SECTOR_BYTES: usize = 512;
/// Microsoft FAT32 specification minimum data cluster count (`65_525` clusters ≈ 32 MiB at
/// 512 bytes/cluster) required by EDK2/OVMF `FatDxe` and real UEFI firmware.
pub const FAT32_MIN_CLUSTERS: usize = 65_525;
/// Compact data cluster floor reserved exclusively for small `#![no_std]` stack unit tests.
const COMPACT_MIN_CLUSTERS: usize = 24;
/// Number of 32-bit FAT entries stored in a single 512-byte sector.
const FAT32_ENTRIES_PER_SECTOR: usize = SECTOR_BYTES / 4;
/// Minimal sector count for compact stack-allocated unit-test ESP images.
pub const MIN_ESP_SECTORS: usize = Fat32Geometry::compact().total_sectors(1);
/// FAT32 / MBR boot sector signature (`0xAA55` little-endian at bytes 510..512).
pub const FAT32_BOOT_SIG: [u8; 2] = [0x55, 0xAA];
/// Standard MBR partition type byte identifying a UEFI EFI System Partition (ESP).
pub const MBR_PART_TYPE_ESP: u8 = 0xEF;
/// Standard 1 MiB-aligned starting LBA (`2048`) for MBR-partitioned UEFI ESP disks.
pub const DEFAULT_MBR_PART_START_LBA: usize = 2048;
/// FAT32 directory attribute: subdirectory.
const ATTR_DIRECTORY: u8 = 0x10;
/// FAT32 directory attribute: regular archive file.
const ATTR_ARCHIVE: u8 = 0x20;
/// Reserved sectors before FAT#1 (Boot sector + FSInfo + backup).
const RESERVED_SECTORS: usize = 32;
/// Number of FAT copies.
const NUM_FATS: usize = 2;
/// Backup boot sector index inside the FAT32 reserved region.
const BACKUP_BOOT_SECTOR: usize = 6;
/// First data sector for compact stack-allocated test volumes.
pub const DATA_START_SECTOR: usize = Fat32Geometry::compact().data_start_sector(1);

/// UEFI memory map descriptor kind normalized for `badger-core` frame admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UefiMemoryKind {
    /// Usable conventional RAM available for `badger-core` physical frames.
    ConventionalRam,
    /// ACPI reclaimable or NVS tables.
    AcpiTable,
    /// Firmware/MMIO reserved region (never handed to frame allocator).
    Reserved,
}

/// Immutable UEFI physical memory region descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UefiMemoryRegion {
    base: FrameAddress,
    page_count: u64,
    kind: UefiMemoryKind,
}

impl UefiMemoryRegion {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(base: FrameAddress, page_count: u64, kind: UefiMemoryKind) -> Self {
        Self {
            base,
            page_count,
            kind,
        }
    }

    /// Base physical frame address.
    #[must_use]
    pub const fn base(self) -> FrameAddress {
        self.base
    }

    /// Number of 4 KiB pages in this region.
    #[must_use]
    pub const fn page_count(self) -> u64 {
        self.page_count
    }

    /// Memory classification.
    #[must_use]
    pub const fn kind(self) -> UefiMemoryKind {
        self.kind
    }
}

/// UEFI Graphics Output Protocol (GOP) 32-bit pixel channel ordering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GopPixelFormat {
    /// UEFI `PixelBlueGreenRedReserved8BitPerColor` (little-endian `0xAA_RR_GG_BB`, matching `badger-compositor`).
    Bgrx8888,
    /// UEFI `PixelRedGreenBlueReserved8BitPerColor` (little-endian `0xAA_BB_GG_RR`, requiring R↔B swizzle).
    Rgbx8888,
}

/// UEFI Graphics Output Protocol (GOP) linear framebuffer handoff descriptor
/// feeding `badger-compositor` unchanged on Classic PCs and VirtualBox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UefiFramebuffer {
    phys_base: u64,
    width: u32,
    height: u32,
    stride_pixels: u32,
    format: GopPixelFormat,
}

impl UefiFramebuffer {
    /// Primary code-free constructor specifying explicit [`GopPixelFormat`].
    #[must_use]
    pub const fn with_format(
        phys_base: u64,
        width: u32,
        height: u32,
        stride_pixels: u32,
        format: GopPixelFormat,
    ) -> Self {
        Self {
            phys_base,
            width,
            height,
            stride_pixels,
            format,
        }
    }

    /// Secondary constructor defaulting to standard UEFI `Bgrx8888` (`0xAARRGGBB`) scanout format.
    #[must_use]
    pub const fn new(phys_base: u64, width: u32, height: u32, stride_pixels: u32) -> Self {
        Self::with_format(
            phys_base,
            width,
            height,
            stride_pixels,
            GopPixelFormat::Bgrx8888,
        )
    }

    /// Physical address of the GOP ARGB8888/BGRA8888 linear framebuffer.
    #[must_use]
    pub const fn phys_base(self) -> u64 {
        self.phys_base
    }

    /// Visible width in pixels.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// Visible height in pixels.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }

    /// Row stride in pixels (`>= width`).
    #[must_use]
    pub const fn stride_pixels(self) -> u32 {
        self.stride_pixels
    }

    /// GOP pixel channel ordering.
    #[must_use]
    pub const fn format(self) -> GopPixelFormat {
        self.format
    }

    /// Total framebuffer byte size (`stride_pixels * height * 4`).
    #[must_use]
    pub const fn byte_len(self) -> Option<u64> {
        let pixels = (self.stride_pixels as u64).checked_mul(self.height as u64);
        match pixels {
            Some(p) => p.checked_mul(4),
            None => None,
        }
    }
}

/// Exclusive 32-bit physical address ceiling (`4 GiB`) protected during memory-table eviction
/// so at least one `< 4 GiB` `ConventionalRam` span always survives for 32-bit-preferring DMA.
const LOW_32BIT_RAM_CEILING: u64 = 1u64 << 32;

/// Immutable, bounded table of normalized [`UefiMemoryRegion`] entries shared by [`UefiBoot`] and
/// [`crate::limine::LimineBootSnapshot`] (`R8`, `R14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UefiMemoryTable<const MAX_REGIONS: usize = 16> {
    regions: [Option<UefiMemoryRegion>; MAX_REGIONS],
    region_count: usize,
}

impl<const MAX_REGIONS: usize> Default for UefiMemoryTable<MAX_REGIONS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_REGIONS: usize> UefiMemoryTable<MAX_REGIONS> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            regions: [None; MAX_REGIONS],
            region_count: 0,
        }
    }

    /// Returns a new table recording `region`.
    ///
    /// When `MAX_REGIONS` is full and `region` is [`UefiMemoryKind::ConventionalRam`], displaces
    /// the smallest [`UefiMemoryKind::Reserved`] entry (or, if none remain, the smallest smaller
    /// `ConventionalRam` entry) while never evicting the sole remaining `< 4 GiB` usable RAM span
    /// in favor of a `>= 4 GiB` entry.
    #[must_use]
    pub const fn with_region(mut self, region: UefiMemoryRegion) -> Self {
        if self.region_count < MAX_REGIONS {
            self.regions[self.region_count] = Some(region);
            self.region_count += 1;
            return self;
        }
        if matches!(region.kind(), UefiMemoryKind::ConventionalRam) {
            if let Some(slot) = self.evictable_slot_for_ram(region) {
                self.regions[slot] = Some(region);
            }
        }
        self
    }

    /// Total number of recorded memory regions.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.region_count
    }

    /// Returns the normalized memory region at `index`, if present.
    #[must_use]
    pub const fn get(&self, index: usize) -> Option<UefiMemoryRegion> {
        if index < self.region_count {
            self.regions[index]
        } else {
            None
        }
    }

    /// Sums total 4 KiB pages across all recorded regions matching `kind`.
    #[must_use]
    pub const fn pages_of_kind(&self, kind: UefiMemoryKind) -> u64 {
        let mut total = 0u64;
        let mut i = 0;
        while i < self.region_count {
            if let Some(reg) = self.regions[i] {
                let matched = matches!(
                    (reg.kind(), kind),
                    (
                        UefiMemoryKind::ConventionalRam,
                        UefiMemoryKind::ConventionalRam
                    ) | (UefiMemoryKind::AcpiTable, UefiMemoryKind::AcpiTable)
                        | (UefiMemoryKind::Reserved, UefiMemoryKind::Reserved)
                );
                if matched {
                    total = total.saturating_add(reg.page_count());
                }
            }
            i += 1;
        }
        total
    }

    /// Sums total usable conventional RAM pages across all recorded regions.
    #[must_use]
    pub const fn conventional_pages(&self) -> u64 {
        self.pages_of_kind(UefiMemoryKind::ConventionalRam)
    }

    const fn low_ram_count(&self) -> usize {
        let mut count = 0usize;
        let mut i = 0;
        while i < self.region_count {
            if let Some(existing) = self.regions[i] {
                if matches!(existing.kind(), UefiMemoryKind::ConventionalRam)
                    && existing.base().raw() < LOW_32BIT_RAM_CEILING
                {
                    count += 1;
                }
            }
            i += 1;
        }
        count
    }

    const fn evictable_slot_for_ram(&self, incoming: UefiMemoryRegion) -> Option<usize> {
        let incoming_pages = incoming.page_count();
        let incoming_is_high = incoming.base().raw() >= LOW_32BIT_RAM_CEILING;
        let protect_sole_low = incoming_is_high && self.low_ram_count() <= 1;

        let mut reserved_slot: Option<(usize, u64)> = None;
        let mut ram_slot: Option<(usize, u64)> = None;
        let mut i = 0;
        while i < self.region_count {
            if let Some(existing) = self.regions[i] {
                let pages = existing.page_count();
                match existing.kind() {
                    UefiMemoryKind::Reserved => {
                        let better = match reserved_slot {
                            None => true,
                            Some((_, best_pages)) => pages < best_pages,
                        };
                        if better {
                            reserved_slot = Some((i, pages));
                        }
                    }
                    UefiMemoryKind::ConventionalRam if pages < incoming_pages => {
                        let existing_is_low = existing.base().raw() < LOW_32BIT_RAM_CEILING;
                        if !(protect_sole_low && existing_is_low) {
                            let better = match ram_slot {
                                None => true,
                                Some((_, best_pages)) => pages < best_pages,
                            };
                            if better {
                                ram_slot = Some((i, pages));
                            }
                        }
                    }
                    _ => {}
                }
            }
            i += 1;
        }
        if let Some((idx, _)) = reserved_slot {
            Some(idx)
        } else if let Some((idx, _)) = ram_slot {
            Some(idx)
        } else {
            None
        }
    }
}

/// Immutable UEFI firmware handoff bundle passed from `EFI/BOOT/BOOTX64.EFI` into `adapter-x86_64`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UefiBoot<const MAX_REGIONS: usize = 16> {
    rsdp_phys: u64,
    framebuffer: Option<UefiFramebuffer>,
    memory: UefiMemoryTable<MAX_REGIONS>,
}

impl<const MAX_REGIONS: usize> UefiBoot<MAX_REGIONS> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn from_table(
        rsdp_phys: u64,
        framebuffer: Option<UefiFramebuffer>,
        memory: UefiMemoryTable<MAX_REGIONS>,
    ) -> Self {
        Self {
            rsdp_phys,
            framebuffer,
            memory,
        }
    }

    /// Secondary constructor starting with an empty [`UefiMemoryTable`].
    #[must_use]
    pub const fn new(rsdp_phys: u64, framebuffer: Option<UefiFramebuffer>) -> Self {
        Self::from_table(rsdp_phys, framebuffer, UefiMemoryTable::new())
    }

    /// Returns a new [`UefiBoot`] recording `region` in its [`UefiMemoryTable`].
    #[must_use]
    pub const fn with_region(mut self, region: UefiMemoryRegion) -> Self {
        self.memory = self.memory.with_region(region);
        self
    }

    /// ACPI RSDP physical address (used to locate MADT APIC/IOAPIC and DMAR/IVRS IOMMU tables).
    #[must_use]
    pub const fn rsdp_phys(&self) -> u64 {
        self.rsdp_phys
    }

    /// Optional GOP linear framebuffer (`Some` on Classic PC desktop profile, `None` on headless).
    #[must_use]
    pub const fn framebuffer(&self) -> Option<UefiFramebuffer> {
        self.framebuffer
    }

    /// Total number of recorded memory regions.
    #[must_use]
    pub const fn region_count(&self) -> usize {
        self.memory.count()
    }

    /// Returns the normalized memory region at `index`, if present.
    #[must_use]
    pub const fn region(&self, index: usize) -> Option<UefiMemoryRegion> {
        self.memory.get(index)
    }

    /// Sums total 4 KiB pages across all recorded regions matching `kind`.
    #[must_use]
    pub const fn pages_of_kind(&self, kind: UefiMemoryKind) -> u64 {
        self.memory.pages_of_kind(kind)
    }

    /// Sums total usable conventional RAM pages across all recorded regions.
    #[must_use]
    pub const fn conventional_pages(&self) -> u64 {
        self.memory.conventional_pages()
    }
}

/// Typed fault emitted during UEFI FAT32 ESP image generation or verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EspImageFault {
    /// Output buffer is smaller than the minimum FAT32 ESP layout or payload size.
    BufferTooSmall,
    /// `BOOTX64.EFI` payload is empty.
    EmptyPayload,
    /// Emitted image failed boot-sector signature or directory verification.
    VerificationFailed,
}

impl fmt::Display for EspImageFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BufferTooSmall => f.write_str("ESP output buffer too small"),
            Self::EmptyPayload => f.write_str("BOOTX64.EFI payload cannot be empty"),
            Self::VerificationFailed => f.write_str("FAT32 ESP verification failed"),
        }
    }
}

/// Polymorphic contract emitting a bootable UEFI EFI System Partition image into `dst`.
pub trait EspImageSource {
    /// Required byte length of the generated ESP image.
    fn image_bytes(&self) -> usize;

    /// Writes the complete ESP image into `dst`, returning the number of bytes written.
    fn write_into(&self, dst: &mut [u8]) -> Result<usize, EspImageFault>;
}

/// Immutable FAT32 volume geometry value object computing spec-compliant cluster counts
/// and dynamic `BPB_FATSz32` sizing so FAT tables never overflow for any `BOOTX64.EFI` size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fat32Geometry {
    min_data_clusters: usize,
}

impl Fat32Geometry {
    /// Primary code-free constructor binding the minimum data cluster count.
    #[must_use]
    pub const fn new(min_data_clusters: usize) -> Self {
        Self { min_data_clusters }
    }

    /// Standard UEFI / Microsoft FAT32 specification geometry (`>= 65_525` clusters).
    #[must_use]
    pub const fn standard() -> Self {
        Self::new(FAT32_MIN_CLUSTERS)
    }

    /// Compact geometry reserved exclusively for small `#![no_std]` stack unit tests.
    #[must_use]
    pub const fn compact() -> Self {
        Self::new(COMPACT_MIN_CLUSTERS)
    }

    /// Data cluster count accommodating root, `/EFI`, `/EFI/BOOT`, and `payload_sectors`.
    #[must_use]
    pub const fn data_clusters(self, payload_sectors: usize) -> usize {
        let required = 3 + payload_sectors;
        if required > self.min_data_clusters {
            required
        } else {
            self.min_data_clusters
        }
    }

    /// Dynamic sectors per FAT (`BPB_FATSz32`) holding all `2 + data_clusters` 32-bit entries.
    #[must_use]
    pub const fn sectors_per_fat(self, payload_sectors: usize) -> usize {
        let entries = 2 + self.data_clusters(payload_sectors);
        entries.div_ceil(FAT32_ENTRIES_PER_SECTOR)
    }

    /// First data sector (cluster 2 = root directory) for this geometry and payload size.
    #[must_use]
    pub const fn data_start_sector(self, payload_sectors: usize) -> usize {
        RESERVED_SECTORS + (NUM_FATS * self.sectors_per_fat(payload_sectors))
    }

    /// Total sectors in the FAT32 partition (`BPB_TotSec32`).
    #[must_use]
    pub const fn total_sectors(self, payload_sectors: usize) -> usize {
        self.data_start_sector(payload_sectors) + self.data_clusters(payload_sectors)
    }
}

/// Pure `#![no_std]` FAT32 EFI System Partition image builder placing `payload` at
/// `/EFI/BOOT/BOOTX64.EFI` (1 sector per cluster, 512-byte sectors) so UEFI firmware
/// on Classic PCs, VirtualBox, and QEMU `x86_64` discovers and boots Badger OS directly.
pub struct Fat32EspImage<'a> {
    bootx64_payload: &'a [u8],
    volume_label: [u8; 11],
    geometry: Fat32Geometry,
}

impl<'a> Fat32EspImage<'a> {
    /// Primary code-free constructor binding `bootx64_payload`, `volume_label`, and `geometry`.
    #[must_use]
    pub const fn with_geometry(
        bootx64_payload: &'a [u8],
        volume_label: [u8; 11],
        geometry: Fat32Geometry,
    ) -> Self {
        Self {
            bootx64_payload,
            volume_label,
            geometry,
        }
    }

    /// Secondary constructor with custom `volume_label` and standard UEFI FAT32 geometry.
    #[must_use]
    pub const fn with_label(bootx64_payload: &'a [u8], volume_label: [u8; 11]) -> Self {
        Self::with_geometry(bootx64_payload, volume_label, Fat32Geometry::standard())
    }

    /// Secondary constructor using `"BADGER_ESP "` label and standard UEFI FAT32 geometry.
    #[must_use]
    pub const fn new(bootx64_payload: &'a [u8]) -> Self {
        Self::with_geometry(bootx64_payload, *b"BADGER_ESP ", Fat32Geometry::standard())
    }

    /// Secondary constructor using compact geometry for small `#![no_std]` stack unit tests.
    #[must_use]
    pub const fn compact(bootx64_payload: &'a [u8]) -> Self {
        Self::with_geometry(bootx64_payload, *b"BADGER_ESP ", Fat32Geometry::compact())
    }

    const fn payload_sectors(&self) -> usize {
        if self.bootx64_payload.is_empty() {
            0
        } else {
            self.bootx64_payload.len().div_ceil(SECTOR_BYTES)
        }
    }
}

impl EspImageSource for Fat32EspImage<'_> {
    fn image_bytes(&self) -> usize {
        self.geometry.total_sectors(self.payload_sectors()) * SECTOR_BYTES
    }

    fn write_into(&self, dst: &mut [u8]) -> Result<usize, EspImageFault> {
        if self.bootx64_payload.is_empty() {
            return Err(EspImageFault::EmptyPayload);
        }
        let payload_clusters = self.payload_sectors();
        let sectors_per_fat = self.geometry.sectors_per_fat(payload_clusters);
        let data_start_sector = self.geometry.data_start_sector(payload_clusters);
        let total_sectors = self.geometry.total_sectors(payload_clusters);
        let total_bytes = total_sectors * SECTOR_BYTES;
        if dst.len() < total_bytes {
            return Err(EspImageFault::BufferTooSmall);
        }

        // Zero-initialize target region.
        let out = &mut dst[..total_bytes];
        out.fill(0);

        // Sector 0: FAT32 BIOS Parameter Block (BPB).
        out[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]); // Jump + NOP
        out[3..11].copy_from_slice(b"BADGEROS"); // OEM name
        out[11..13].copy_from_slice(&(SECTOR_BYTES as u16).to_le_bytes()); // Bytes/sector
        out[13] = 1; // Sectors per cluster
        out[14..16].copy_from_slice(&(RESERVED_SECTORS as u16).to_le_bytes());
        out[16] = NUM_FATS as u8;
        out[21] = 0xF8; // Fixed disk media descriptor
        out[24..26].copy_from_slice(&63u16.to_le_bytes()); // Sectors per track
        out[26..28].copy_from_slice(&255u16.to_le_bytes()); // Number of heads
        out[32..36].copy_from_slice(&(total_sectors as u32).to_le_bytes()); // Total sectors
        out[36..40].copy_from_slice(&(sectors_per_fat as u32).to_le_bytes()); // Dynamic FAT32 sectors/FAT
        out[44..48].copy_from_slice(&2u32.to_le_bytes()); // Root cluster = 2
        out[48..50].copy_from_slice(&1u16.to_le_bytes()); // FSInfo sector = 1
        out[50..52].copy_from_slice(&(BACKUP_BOOT_SECTOR as u16).to_le_bytes()); // Backup boot sector = 6
        out[64] = 0x80; // BIOS drive number (fixed disk)
        out[66] = 0x29; // Extended boot signature
        out[67..71].copy_from_slice(&0xBADC_0501u32.to_le_bytes()); // Volume serial
        out[71..82].copy_from_slice(&self.volume_label);
        out[82..90].copy_from_slice(b"FAT32   ");
        out[510..512].copy_from_slice(&FAT32_BOOT_SIG);

        // Sector 1: FSInfo structure.
        let fsinfo = SECTOR_BYTES;
        out[fsinfo..fsinfo + 4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
        out[fsinfo + 484..fsinfo + 488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
        out[fsinfo + 488..fsinfo + 492].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        out[fsinfo + 492..fsinfo + 496].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        out[fsinfo + 510..fsinfo + 512].copy_from_slice(&FAT32_BOOT_SIG);

        // Backup boot sector at sector 6.
        let backup = BACKUP_BOOT_SECTOR * SECTOR_BYTES;
        let (first, rest) = out.split_at_mut(backup);
        rest[..SECTOR_BYTES].copy_from_slice(&first[..SECTOR_BYTES]);

        // Populate FAT#1 and FAT#2 + directory hierarchy through an encapsulated Fat32Volume.
        let mut volume = Fat32Volume::new(out);
        for fat_idx in 0..NUM_FATS {
            let fat_base = (RESERVED_SECTORS + fat_idx * sectors_per_fat) * SECTOR_BYTES;
            volume.set_fat_entry(fat_base, 0, 0x0FFF_FFF8);
            volume.set_fat_entry(fat_base, 1, 0x0FFF_FFFF);
            volume.set_fat_entry(fat_base, 2, 0x0FFF_FFFF); // Root dir
            volume.set_fat_entry(fat_base, 3, 0x0FFF_FFFF); // /EFI
            volume.set_fat_entry(fat_base, 4, 0x0FFF_FFFF); // /EFI/BOOT
            for c in 0..payload_clusters {
                let cluster = 5 + c;
                let next = if c + 1 < payload_clusters {
                    (cluster + 1) as u32
                } else {
                    0x0FFF_FFFF
                };
                volume.set_fat_entry(fat_base, cluster, next);
            }
        }

        // Cluster 2 (Root directory): entry "EFI        " -> cluster 3.
        let root_off = data_start_sector * SECTOR_BYTES;
        volume.inscribe_dir_entry(root_off, *b"EFI        ", ATTR_DIRECTORY, 3, 0);

        // Cluster 3 (/EFI): ".", "..", "BOOT       " -> cluster 4.
        let efi_off = (data_start_sector + 1) * SECTOR_BYTES;
        volume.inscribe_dir_entry(efi_off, *b".          ", ATTR_DIRECTORY, 3, 0);
        volume.inscribe_dir_entry(efi_off + 32, *b"..         ", ATTR_DIRECTORY, 0, 0);
        volume.inscribe_dir_entry(efi_off + 64, *b"BOOT       ", ATTR_DIRECTORY, 4, 0);

        // Cluster 4 (/EFI/BOOT): ".", "..", "BOOTX64 EFI" -> cluster 5.
        let boot_off = (data_start_sector + 2) * SECTOR_BYTES;
        volume.inscribe_dir_entry(boot_off, *b".          ", ATTR_DIRECTORY, 4, 0);
        volume.inscribe_dir_entry(boot_off + 32, *b"..         ", ATTR_DIRECTORY, 3, 0);
        volume.inscribe_dir_entry(
            boot_off + 64,
            *b"BOOTX64 EFI",
            ATTR_ARCHIVE,
            5,
            self.bootx64_payload.len() as u32,
        );

        // Cluster 5..: BOOTX64.EFI payload bytes.
        let payload_off = (data_start_sector + 3) * SECTOR_BYTES;
        volume.inscribe_bytes(payload_off, self.bootx64_payload);

        Ok(total_bytes)
    }
}

/// Encapsulated mutable FAT32 byte-volume cursor replacing raw procedural slice helpers.
struct Fat32Volume<'a> {
    bytes: &'a mut [u8],
}

impl<'a> Fat32Volume<'a> {
    const fn new(bytes: &'a mut [u8]) -> Self {
        Self { bytes }
    }

    fn set_fat_entry(&mut self, fat_base: usize, cluster: usize, value: u32) {
        let off = fat_base + cluster * 4;
        if off + 4 <= self.bytes.len() {
            self.bytes[off..off + 4].copy_from_slice(&value.to_le_bytes());
        }
    }

    fn inscribe_dir_entry(
        &mut self,
        offset: usize,
        name_8_3: [u8; 11],
        attr: u8,
        first_cluster: u32,
        file_size: u32,
    ) {
        self.bytes[offset..offset + 11].copy_from_slice(&name_8_3);
        self.bytes[offset + 11] = attr;
        self.bytes[offset + 20..offset + 22]
            .copy_from_slice(&((first_cluster >> 16) as u16).to_le_bytes());
        self.bytes[offset + 26..offset + 28].copy_from_slice(&(first_cluster as u16).to_le_bytes());
        self.bytes[offset + 28..offset + 32].copy_from_slice(&file_size.to_le_bytes());
    }

    fn inscribe_bytes(&mut self, offset: usize, data: &[u8]) {
        self.bytes[offset..offset + data.len()].copy_from_slice(data);
    }
}

/// Immutable read-only FAT32 BPB inspector used by verification decorators.
struct Fat32BpbView<'a> {
    volume: &'a [u8],
}

impl<'a> Fat32BpbView<'a> {
    const fn new(volume: &'a [u8]) -> Self {
        Self { volume }
    }

    fn is_valid_boot_sector(&self) -> bool {
        self.volume.len() >= (BACKUP_BOOT_SECTOR + 1) * SECTOR_BYTES
            && self.volume[510..512] == FAT32_BOOT_SIG
            && &self.volume[82..90] == b"FAT32   "
            && self.volume[..SECTOR_BYTES]
                == self.volume
                    [BACKUP_BOOT_SECTOR * SECTOR_BYTES..(BACKUP_BOOT_SECTOR + 1) * SECTOR_BYTES]
    }

    fn reserved_sectors(&self) -> usize {
        u16::from_le_bytes([self.volume[14], self.volume[15]]) as usize
    }

    fn num_fats(&self) -> usize {
        self.volume[16] as usize
    }

    fn total_sectors(&self) -> usize {
        u32::from_le_bytes([
            self.volume[32],
            self.volume[33],
            self.volume[34],
            self.volume[35],
        ]) as usize
    }

    fn hidden_sectors(&self) -> usize {
        u32::from_le_bytes([
            self.volume[28],
            self.volume[29],
            self.volume[30],
            self.volume[31],
        ]) as usize
    }

    fn sectors_per_fat(&self) -> usize {
        u32::from_le_bytes([
            self.volume[36],
            self.volume[37],
            self.volume[38],
            self.volume[39],
        ]) as usize
    }

    fn data_start_sector(&self) -> Option<usize> {
        let fat_span = self.num_fats().checked_mul(self.sectors_per_fat())?;
        self.reserved_sectors().checked_add(fat_span)
    }

    fn verifies_layout_and_bootx64(&self) -> bool {
        if !self.is_valid_boot_sector() {
            return false;
        }
        let Some(data_start) = self.data_start_sector() else {
            return false;
        };
        let total_sectors = self.total_sectors();
        if total_sectors <= data_start + 3 || self.volume.len() < total_sectors * SECTOR_BYTES {
            return false;
        }
        let data_clusters = total_sectors - data_start;
        let fat_capacity = self
            .sectors_per_fat()
            .saturating_mul(FAT32_ENTRIES_PER_SECTOR);
        if fat_capacity < 2 + data_clusters {
            return false;
        }
        let boot_entry = (data_start + 2) * SECTOR_BYTES + 64;
        if boot_entry + 32 > self.volume.len() {
            return false;
        }
        let file_size = u32::from_le_bytes([
            self.volume[boot_entry + 28],
            self.volume[boot_entry + 29],
            self.volume[boot_entry + 30],
            self.volume[boot_entry + 31],
        ]) as usize;
        &self.volume[boot_entry..boot_entry + 11] == b"BOOTX64 EFI"
            && file_size > 0
            && file_size.div_ceil(SECTOR_BYTES) + 3 <= data_clusters
    }
}

/// [`EspImageSource`] decorator verifying the FAT32 boot signature (`0xAA55`), `"FAT32   "`
/// filesystem tag, backup boot sector match, non-overflowing FAT capacity, and
/// `/EFI/BOOT/BOOTX64.EFI` directory entry after emission.
pub struct VerifiedEspImage<S> {
    origin: S,
}

impl<S> VerifiedEspImage<S> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self { origin }
    }
}

impl<S: EspImageSource> EspImageSource for VerifiedEspImage<S> {
    fn image_bytes(&self) -> usize {
        self.origin.image_bytes()
    }

    fn write_into(&self, dst: &mut [u8]) -> Result<usize, EspImageFault> {
        let written = self.origin.write_into(dst)?;
        if !Fat32BpbView::new(&dst[..written]).verifies_layout_and_bootx64() {
            return Err(EspImageFault::VerificationFailed);
        }
        Ok(written)
    }
}

/// Valid-by-construction non-zero starting LBA for an MBR-partitioned UEFI ESP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MbrPartitionOffset {
    start_lba: usize,
}

impl MbrPartitionOffset {
    /// Standard 1 MiB-aligned UEFI ESP partition start (`LBA 2048`).
    #[must_use]
    pub const fn standard() -> Self {
        Self {
            start_lba: DEFAULT_MBR_PART_START_LBA,
        }
    }

    /// Compact starting LBA (`LBA 1`) reserved for small `#![no_std]` stack unit tests.
    #[must_use]
    pub const fn tight() -> Self {
        Self { start_lba: 1 }
    }

    /// Checked constructor rejecting LBA `0` (reserved for the MBR itself).
    #[must_use]
    pub const fn checked(start_lba: usize) -> Option<Self> {
        if start_lba == 0 {
            None
        } else {
            Some(Self { start_lba })
        }
    }

    const fn lba(self) -> usize {
        self.start_lba
    }

    const fn byte_offset(self) -> usize {
        self.start_lba * SECTOR_BYTES
    }
}

/// [`EspImageSource`] decorator wrapping any FAT32 UEFI ESP partition image inside a
/// UEFI-bootable MBR disk with Partition #1 marked `0xEF` (EFI System Partition) and
/// `BPB_HiddSec` synchronized in both primary and backup boot sectors.
pub struct MbrPartitionedEsp<S> {
    origin: S,
    offset: MbrPartitionOffset,
}

impl<S> MbrPartitionedEsp<S> {
    /// Primary code-free constructor binding `origin` and a valid non-zero [`MbrPartitionOffset`].
    #[must_use]
    pub const fn with_offset(origin: S, offset: MbrPartitionOffset) -> Self {
        Self { origin, offset }
    }

    /// Secondary constructor placing the ESP at the standard 1 MiB-aligned LBA (`2048`).
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self::with_offset(origin, MbrPartitionOffset::standard())
    }

    /// Secondary constructor placing the ESP immediately after the MBR at LBA `1`
    /// (for compact `#![no_std]` stack unit tests).
    #[must_use]
    pub const fn tight(origin: S) -> Self {
        Self::with_offset(origin, MbrPartitionOffset::tight())
    }
}

impl<S: EspImageSource> EspImageSource for MbrPartitionedEsp<S> {
    fn image_bytes(&self) -> usize {
        self.offset.byte_offset() + self.origin.image_bytes()
    }

    fn write_into(&self, dst: &mut [u8]) -> Result<usize, EspImageFault> {
        let part_offset = self.offset.byte_offset();
        let total = self.image_bytes();
        if dst.len() < total {
            return Err(EspImageFault::BufferTooSmall);
        }

        dst[..part_offset].fill(0);
        let written_part = self.origin.write_into(&mut dst[part_offset..total])?;
        let part_sectors = written_part / SECTOR_BYTES;

        // Synchronize FAT32 BPB_HiddSec (offset 28..32) in primary and backup boot sectors.
        let hidden = (self.offset.lba() as u32).to_le_bytes();
        if written_part >= (BACKUP_BOOT_SECTOR + 1) * SECTOR_BYTES {
            dst[part_offset + 28..part_offset + 32].copy_from_slice(&hidden);
            let backup_off = part_offset + BACKUP_BOOT_SECTOR * SECTOR_BYTES;
            dst[backup_off + 28..backup_off + 32].copy_from_slice(&hidden);
        }

        // Sector 0: MBR with Partition #1 = UEFI EFI System Partition (type 0xEF).
        dst[440..444].copy_from_slice(&0xBADC_0501u32.to_le_bytes()); // Disk signature
        let entry = &mut dst[446..462];
        entry[0] = 0x00; // Non-legacy-BIOS active flag (standard for UEFI ESP)
        entry[1..4].copy_from_slice(&[0xFE, 0xFF, 0xFF]); // LBA start CHS sentinel
        entry[4] = MBR_PART_TYPE_ESP;
        entry[5..8].copy_from_slice(&[0xFE, 0xFF, 0xFF]); // LBA end CHS sentinel
        entry[8..12].copy_from_slice(&(self.offset.lba() as u32).to_le_bytes());
        entry[12..16].copy_from_slice(&(part_sectors as u32).to_le_bytes());
        dst[510..512].copy_from_slice(&FAT32_BOOT_SIG);

        Ok(part_offset + written_part)
    }
}

/// Immutable read-only MBR partition-table inspector used by [`VerifiedMbrDisk`].
struct MbrBootSectorView<'a> {
    disk: &'a [u8],
}

impl<'a> MbrBootSectorView<'a> {
    const fn new(disk: &'a [u8]) -> Self {
        Self { disk }
    }

    fn verifies_esp_partition(&self) -> bool {
        if self.disk.len() < 2 * SECTOR_BYTES
            || self.disk[510..512] != FAT32_BOOT_SIG
            || self.disk[446 + 4] != MBR_PART_TYPE_ESP
        {
            return false;
        }
        let start_lba = u32::from_le_bytes([
            self.disk[454],
            self.disk[455],
            self.disk[456],
            self.disk[457],
        ]) as usize;
        let part_sectors = u32::from_le_bytes([
            self.disk[458],
            self.disk[459],
            self.disk[460],
            self.disk[461],
        ]) as usize;
        let Some(end_lba) = start_lba.checked_add(part_sectors) else {
            return false;
        };
        if start_lba == 0 || part_sectors == 0 || end_lba * SECTOR_BYTES > self.disk.len() {
            return false;
        }
        let part = &self.disk[start_lba * SECTOR_BYTES..end_lba * SECTOR_BYTES];
        let bpb = Fat32BpbView::new(part);
        bpb.verifies_layout_and_bootx64() && bpb.hidden_sectors() == start_lba
    }
}

/// [`EspImageSource`] decorator verifying an MBR-partitioned UEFI ESP disk (`0x55AA` MBR
/// signature, Partition #1 type `0xEF`, in-bounds LBA range, synchronized `BPB_HiddSec`,
/// and embedded valid FAT32 ESP layout).
pub struct VerifiedMbrDisk<S> {
    origin: S,
}

impl<S> VerifiedMbrDisk<S> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self { origin }
    }
}

impl<S: EspImageSource> EspImageSource for VerifiedMbrDisk<S> {
    fn image_bytes(&self) -> usize {
        self.origin.image_bytes()
    }

    fn write_into(&self, dst: &mut [u8]) -> Result<usize, EspImageFault> {
        let written = self.origin.write_into(dst)?;
        if !MbrBootSectorView::new(&dst[..written]).verifies_esp_partition() {
            return Err(EspImageFault::VerificationFailed);
        }
        Ok(written)
    }
}

/// Named envelope encapsulating a self-verified FAT32 UEFI ESP (`VerifiedEspImage<Fat32EspImage>`)
/// so outer disk envelopes stay within the `R15` generic nesting budget.
struct VerifiedFat32Esp<'a> {
    inner: VerifiedEspImage<Fat32EspImage<'a>>,
}

impl<'a> VerifiedFat32Esp<'a> {
    const fn new(bootx64_payload: &'a [u8]) -> Self {
        Self {
            inner: VerifiedEspImage::new(Fat32EspImage::new(bootx64_payload)),
        }
    }

    const fn compact(bootx64_payload: &'a [u8]) -> Self {
        Self {
            inner: VerifiedEspImage::new(Fat32EspImage::compact(bootx64_payload)),
        }
    }
}

impl EspImageSource for VerifiedFat32Esp<'_> {
    fn image_bytes(&self) -> usize {
        self.inner.image_bytes()
    }

    fn write_into(&self, dst: &mut [u8]) -> Result<usize, EspImageFault> {
        self.inner.write_into(dst)
    }
}

/// Canonical bootable `x86_64` UEFI disk envelope composing:
/// `VerifiedMbrDisk(MbrPartitionedEsp(VerifiedFat32Esp))` (depth 2, `R15`).
pub struct BootableUefiDisk<'a> {
    inner: VerifiedMbrDisk<MbrPartitionedEsp<VerifiedFat32Esp<'a>>>,
}

impl<'a> BootableUefiDisk<'a> {
    const fn from_inner(inner: VerifiedMbrDisk<MbrPartitionedEsp<VerifiedFat32Esp<'a>>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor for production Classic PC / QEMU `q35` / VirtualBox UEFI disks
    /// (1 MiB-aligned MBR `0xEF` partition + spec-compliant `>= 65_525`-cluster FAT32 ESP).
    #[must_use]
    pub const fn new(bootx64_payload: &'a [u8]) -> Self {
        Self::from_inner(VerifiedMbrDisk::new(MbrPartitionedEsp::new(
            VerifiedFat32Esp::new(bootx64_payload),
        )))
    }

    /// Secondary constructor for compact `#![no_std]` stack unit tests.
    #[must_use]
    pub const fn compact(bootx64_payload: &'a [u8]) -> Self {
        Self::from_inner(VerifiedMbrDisk::new(MbrPartitionedEsp::tight(
            VerifiedFat32Esp::compact(bootx64_payload),
        )))
    }
}

impl EspImageSource for BootableUefiDisk<'_> {
    fn image_bytes(&self) -> usize {
        self.inner.image_bytes()
    }

    fn write_into(&self, dst: &mut [u8]) -> Result<usize, EspImageFault> {
        self.inner.write_into(dst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_fat32_esp_image_embeds_bootx64_efi_and_passes_signature_checks() {
        let pe_stub = b"MZ\x90\x00BADGER-X86_64-UEFI-STUB";
        let image = VerifiedEspImage::new(Fat32EspImage::compact(pe_stub));
        let mut buf = [0u8; MIN_ESP_SECTORS * SECTOR_BYTES];
        let written = image.write_into(&mut buf).unwrap();

        assert_eq!(written, MIN_ESP_SECTORS * SECTOR_BYTES);
        assert_eq!(&buf[510..512], &FAT32_BOOT_SIG);
        let payload_off = (DATA_START_SECTOR + 3) * SECTOR_BYTES;
        assert_eq!(&buf[payload_off..payload_off + pe_stub.len()], pe_stub);
    }

    #[test]
    fn standard_fat32_geometry_satisfies_uefi_minimum_cluster_count_and_dynamic_fat_sizing() {
        let geom = Fat32Geometry::standard();
        // Typical 257 KiB PE32+ BOOTX64.EFI (514 sectors) must never overflow FAT32.
        let payload_sectors = 514;
        let clusters = geom.data_clusters(payload_sectors);
        let fat_sectors = geom.sectors_per_fat(payload_sectors);
        assert!(clusters >= FAT32_MIN_CLUSTERS);
        assert!(fat_sectors * FAT32_ENTRIES_PER_SECTOR >= 2 + clusters);
    }

    #[test]
    fn verified_mbr_disk_decorator_wraps_esp_with_0xef_partition_and_synced_hidden_sectors() {
        let pe_stub = b"MZ\x90\x00BADGER-MBR-ESP";
        let disk = BootableUefiDisk::compact(pe_stub);
        let mut buf = [0u8; (1 + MIN_ESP_SECTORS) * SECTOR_BYTES];
        let written = disk.write_into(&mut buf).unwrap();

        assert_eq!(written, (1 + MIN_ESP_SECTORS) * SECTOR_BYTES);
        assert_eq!(buf[450], MBR_PART_TYPE_ESP);
        assert_eq!(&buf[510..512], &FAT32_BOOT_SIG);
        let part_base = SECTOR_BYTES;
        assert_eq!(&buf[part_base + 28..part_base + 32], &1u32.to_le_bytes());
        assert_eq!(&buf[part_base + 82..part_base + 90], b"FAT32   ");
        assert!(MbrPartitionOffset::checked(0).is_none());
    }

    struct FakeCorruptEsp {
        bytes: usize,
    }

    impl EspImageSource for FakeCorruptEsp {
        fn image_bytes(&self) -> usize {
            self.bytes
        }

        fn write_into(&self, dst: &mut [u8]) -> Result<usize, EspImageFault> {
            dst[..self.bytes].fill(0xAA);
            Ok(self.bytes)
        }
    }

    #[test]
    fn verification_decorators_reject_corrupt_fat32_and_mbr_images() {
        let mut buf = [0u8; (1 + MIN_ESP_SECTORS) * SECTOR_BYTES];
        let corrupt_fat = VerifiedEspImage::new(FakeCorruptEsp {
            bytes: MIN_ESP_SECTORS * SECTOR_BYTES,
        });
        assert_eq!(
            corrupt_fat.write_into(&mut buf),
            Err(EspImageFault::VerificationFailed)
        );

        let corrupt_mbr = VerifiedMbrDisk::new(FakeCorruptEsp {
            bytes: (1 + MIN_ESP_SECTORS) * SECTOR_BYTES,
        });
        assert_eq!(
            corrupt_mbr.write_into(&mut buf),
            Err(EspImageFault::VerificationFailed)
        );
    }

    #[test]
    fn uefi_boot_info_aggregates_conventional_ram_and_gop_framebuffer() {
        let fb = UefiFramebuffer::new(0xE000_0000, 1280, 720, 1280);
        let info = UefiBoot::<4>::new(0x000E_0000, Some(fb))
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x0010_0000).unwrap(),
                256,
                UefiMemoryKind::ConventionalRam,
            ))
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0xFEE0_0000).unwrap(),
                1,
                UefiMemoryKind::Reserved,
            ));
        assert_eq!(info.conventional_pages(), 256);
        assert_eq!(info.framebuffer().unwrap().byte_len(), Some(1280 * 720 * 4));
    }

    #[test]
    fn uefi_boot_retains_large_conventional_ram_regions_beyond_max_capacity() {
        let mut info = UefiBoot::<4>::new(0x000E_0000, None)
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x0000_1000).unwrap(),
                4,
                UefiMemoryKind::Reserved,
            ))
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x0001_0000).unwrap(),
                8,
                UefiMemoryKind::AcpiTable,
            ))
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x0010_0000).unwrap(),
                64,
                UefiMemoryKind::ConventionalRam,
            ))
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x0020_0000).unwrap(),
                16,
                UefiMemoryKind::Reserved,
            ));

        // Large 1 GiB ConventionalRam arrives after capacity is full -> displaces Reserved first.
        info = info.with_region(UefiMemoryRegion::new(
            FrameAddress::from_aligned(0x0100_0000).unwrap(),
            262_144,
            UefiMemoryKind::ConventionalRam,
        ));
        // Second large 2 GiB ConventionalRam -> displaces remaining Reserved while preserving AcpiTable.
        info = info.with_region(UefiMemoryRegion::new(
            FrameAddress::from_aligned(0x1_0000_0000).unwrap(),
            524_288,
            UefiMemoryKind::ConventionalRam,
        ));
        // Third large 4 GiB ConventionalRam -> displaces smallest ConventionalRam (64 pages).
        info = info.with_region(UefiMemoryRegion::new(
            FrameAddress::from_aligned(0x2_0000_0000).unwrap(),
            1_048_576,
            UefiMemoryKind::ConventionalRam,
        ));

        assert_eq!(info.region_count(), 4);
        assert_eq!(info.pages_of_kind(UefiMemoryKind::AcpiTable), 8);
        assert_eq!(info.pages_of_kind(UefiMemoryKind::Reserved), 0);
        assert_eq!(info.conventional_pages(), 262_144 + 524_288 + 1_048_576);
    }

    #[test]
    fn uefi_memory_table_never_evicts_sole_low_32bit_ram_for_high_64bit_ram() {
        let table = UefiMemoryTable::<2>::new()
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x0100_0000).unwrap(),
                1024, // Sole < 4 GiB usable span
                UefiMemoryKind::ConventionalRam,
            ))
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x1_0000_0000).unwrap(),
                2048,
                UefiMemoryKind::ConventionalRam,
            ))
            // Huge >= 4 GiB span arrives: must displace the smaller >= 4 GiB span, NOT the sole < 4 GiB span.
            .with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x2_0000_0000).unwrap(),
                1_048_576,
                UefiMemoryKind::ConventionalRam,
            ));

        assert_eq!(table.count(), 2);
        assert_eq!(table.get(0).unwrap().base().raw(), 0x0100_0000);
        assert_eq!(table.get(1).unwrap().base().raw(), 0x2_0000_0000);
    }
}
