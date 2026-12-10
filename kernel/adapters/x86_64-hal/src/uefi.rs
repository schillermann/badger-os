//! UEFI x86_64 boot handoff descriptors ([`UefiBootInfo`], [`UefiFramebufferInfo`],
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
/// Minimal valid FAT32 EFI System Partition sector count (64 sectors = 32 KiB for compact tests,
/// or scaled by caller for full disk images).
pub const MIN_ESP_SECTORS: usize = 64;
/// FAT32 boot sector signature (`0xAA55` little-endian at bytes 510..512).
pub const FAT32_BOOT_SIG: [u8; 2] = [0x55, 0xAA];
/// FAT32 directory attribute: subdirectory.
const ATTR_DIRECTORY: u8 = 0x10;
/// FAT32 directory attribute: regular archive file.
const ATTR_ARCHIVE: u8 = 0x20;
/// Reserved sectors before FAT#1 (Boot sector + FSInfo + backup).
const RESERVED_SECTORS: usize = 32;
/// Sectors per FAT table in compact ESP image.
const SECTORS_PER_FAT: usize = 4;
/// Number of FAT copies.
const NUM_FATS: usize = 2;
/// First data sector (cluster 2 = root directory).
pub const DATA_START_SECTOR: usize = RESERVED_SECTORS + (NUM_FATS * SECTORS_PER_FAT);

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
pub struct UefiFramebufferInfo {
    phys_base: u64,
    width: u32,
    height: u32,
    stride_pixels: u32,
    format: GopPixelFormat,
}

impl UefiFramebufferInfo {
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

/// Immutable UEFI firmware handoff bundle passed from `EFI/BOOT/BOOTX64.EFI` into `adapter-x86_64`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UefiBootInfo<const MAX_REGIONS: usize = 16> {
    rsdp_phys: u64,
    framebuffer: Option<UefiFramebufferInfo>,
    regions: [Option<UefiMemoryRegion>; MAX_REGIONS],
    region_count: usize,
}

impl<const MAX_REGIONS: usize> UefiBootInfo<MAX_REGIONS> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(rsdp_phys: u64, framebuffer: Option<UefiFramebufferInfo>) -> Self {
        Self {
            rsdp_phys,
            framebuffer,
            regions: [None; MAX_REGIONS],
            region_count: 0,
        }
    }

    /// Returns a new [`UefiBootInfo`] with `region` appended if capacity remains.
    #[must_use]
    pub const fn with_region(mut self, region: UefiMemoryRegion) -> Self {
        if self.region_count < MAX_REGIONS {
            self.regions[self.region_count] = Some(region);
            self.region_count += 1;
        }
        self
    }

    /// ACPI RSDP physical address (used to locate MADT APIC/IOAPIC and DMAR/IVRS IOMMU tables).
    #[must_use]
    pub const fn rsdp_phys(&self) -> u64 {
        self.rsdp_phys
    }

    /// Optional GOP linear framebuffer (`Some` on Classic PC desktop profile, `None` on headless).
    #[must_use]
    pub const fn framebuffer(&self) -> Option<UefiFramebufferInfo> {
        self.framebuffer
    }

    /// Total number of recorded memory regions.
    #[must_use]
    pub const fn region_count(&self) -> usize {
        self.region_count
    }

    /// Returns the normalized memory region at `index`, if present.
    #[must_use]
    pub const fn region(&self, index: usize) -> Option<UefiMemoryRegion> {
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

/// Pure `#![no_std]` FAT32 EFI System Partition image builder placing `payload` at
/// `/EFI/BOOT/BOOTX64.EFI` (1 sector per cluster, 512-byte sectors) so UEFI firmware
/// on Classic PCs, VirtualBox, and QEMU `x86_64` discovers and boots Badger OS directly.
pub struct Fat32EspImage<'a> {
    bootx64_payload: &'a [u8],
    volume_label: [u8; 11],
}

impl<'a> Fat32EspImage<'a> {
    /// Primary code-free constructor binding `bootx64_payload` and an 11-byte FAT32 `volume_label`.
    #[must_use]
    pub const fn with_label(bootx64_payload: &'a [u8], volume_label: [u8; 11]) -> Self {
        Self {
            bootx64_payload,
            volume_label,
        }
    }

    /// Secondary constructor using the default `"BADGER_ESP "` volume label.
    #[must_use]
    pub const fn new(bootx64_payload: &'a [u8]) -> Self {
        Self::with_label(bootx64_payload, *b"BADGER_ESP ")
    }

    const fn payload_sectors(&self) -> usize {
        if self.bootx64_payload.is_empty() {
            0
        } else {
            self.bootx64_payload.len().div_ceil(SECTOR_BYTES)
        }
    }

    const fn total_sectors(&self) -> usize {
        // Clusters: 2 = root dir, 3 = EFI dir, 4 = BOOT dir, 5.. = BOOTX64.EFI payload.
        let needed = DATA_START_SECTOR + 3 + self.payload_sectors();
        if needed < MIN_ESP_SECTORS {
            MIN_ESP_SECTORS
        } else {
            needed
        }
    }
}

impl EspImageSource for Fat32EspImage<'_> {
    fn image_bytes(&self) -> usize {
        self.total_sectors() * SECTOR_BYTES
    }

    fn write_into(&self, dst: &mut [u8]) -> Result<usize, EspImageFault> {
        if self.bootx64_payload.is_empty() {
            return Err(EspImageFault::EmptyPayload);
        }
        let total_sectors = self.total_sectors();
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
        out[32..36].copy_from_slice(&(total_sectors as u32).to_le_bytes()); // Total sectors
        out[36..40].copy_from_slice(&(SECTORS_PER_FAT as u32).to_le_bytes()); // FAT32 sectors/FAT
        out[44..48].copy_from_slice(&2u32.to_le_bytes()); // Root cluster = 2
        out[48..50].copy_from_slice(&1u16.to_le_bytes()); // FSInfo sector = 1
        out[50..52].copy_from_slice(&6u16.to_le_bytes()); // Backup boot sector = 6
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
        let backup = 6 * SECTOR_BYTES;
        let (first, rest) = out.split_at_mut(backup);
        rest[..SECTOR_BYTES].copy_from_slice(&first[..SECTOR_BYTES]);

        // Populate FAT#1 and FAT#2 + directory hierarchy through an encapsulated Fat32Volume.
        let mut volume = Fat32Volume::new(out);
        let payload_clusters = self.payload_sectors();
        for fat_idx in 0..NUM_FATS {
            let fat_base = (RESERVED_SECTORS + fat_idx * SECTORS_PER_FAT) * SECTOR_BYTES;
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
        let root_off = DATA_START_SECTOR * SECTOR_BYTES;
        volume.inscribe_dir_entry(root_off, *b"EFI        ", ATTR_DIRECTORY, 3, 0);

        // Cluster 3 (/EFI): ".", "..", "BOOT       " -> cluster 4.
        let efi_off = (DATA_START_SECTOR + 1) * SECTOR_BYTES;
        volume.inscribe_dir_entry(efi_off, *b".          ", ATTR_DIRECTORY, 3, 0);
        volume.inscribe_dir_entry(efi_off + 32, *b"..         ", ATTR_DIRECTORY, 0, 0);
        volume.inscribe_dir_entry(efi_off + 64, *b"BOOT       ", ATTR_DIRECTORY, 4, 0);

        // Cluster 4 (/EFI/BOOT): ".", "..", "BOOTX64 EFI" -> cluster 5.
        let boot_off = (DATA_START_SECTOR + 2) * SECTOR_BYTES;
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
        let payload_off = (DATA_START_SECTOR + 3) * SECTOR_BYTES;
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

/// [`EspImageSource`] decorator verifying the FAT32 boot signature (`0xAA55`), `"FAT32   "`
/// filesystem tag, and `/EFI/BOOT/BOOTX64.EFI` directory entry after emission.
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
        let boot_ok = written >= (DATA_START_SECTOR + 4) * SECTOR_BYTES
            && dst[510..512] == FAT32_BOOT_SIG
            && &dst[82..90] == b"FAT32   ";
        let boot_dir_off = (DATA_START_SECTOR + 2) * SECTOR_BYTES + 64;
        let efi_entry_ok = &dst[boot_dir_off..boot_dir_off + 11] == b"BOOTX64 EFI";
        if !boot_ok || !efi_entry_ok {
            return Err(EspImageFault::VerificationFailed);
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_fat32_esp_image_embeds_bootx64_efi_and_passes_signature_checks() {
        let pe_stub = b"MZ\x90\x00BADGER-X86_64-UEFI-STUB";
        let image = VerifiedEspImage::new(Fat32EspImage::new(pe_stub));
        let mut buf = [0u8; MIN_ESP_SECTORS * SECTOR_BYTES];
        let written = image.write_into(&mut buf).unwrap();

        assert_eq!(written, MIN_ESP_SECTORS * SECTOR_BYTES);
        assert_eq!(&buf[510..512], &FAT32_BOOT_SIG);
        let payload_off = (DATA_START_SECTOR + 3) * SECTOR_BYTES;
        assert_eq!(&buf[payload_off..payload_off + pe_stub.len()], pe_stub);
    }

    #[test]
    fn uefi_boot_info_aggregates_conventional_ram_and_gop_framebuffer() {
        let fb = UefiFramebufferInfo::new(0xE000_0000, 1280, 720, 1280);
        let info = UefiBootInfo::<4>::new(0x000E_0000, Some(fb))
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
}
