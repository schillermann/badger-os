//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap GPT A/B disk installer and updater
//! for Badger OS on `x86_64` (Legacy BIOS via Limine Stage 2 in a GPT BIOS Boot Partition, and
//! UEFI via the active EFI System Partition boot slot).
//!
//! Architectural invariants (`G2`, `G5`, `R10`, `R12`, `R14`, `R16`):
//! - **Zero FAT32 parsing inside the OS:** The update package carries an opaque, SHA-256-verified
//!   read-only boot slot image built by `xtask`. At runtime the updater writes raw 512-byte sectors
//!   exclusively into the inactive boot slot (`SlotA` or `SlotB`) via a partition-confined
//!   [`BlockDevice`] view.
//! - **Atomic A/B slot switch & data preservation:** Partition 4 (`badger-store`) is never touched
//!   during slot updates. The active GPT slot flips only after the inactive slot is flushed to
//!   disk and verified bit-for-bit via SHA-256 readback.
//! - **Tiny stack footprint (`R15`):** GPT partition arrays (128 entries = 32 sectors) are
//!   streamed one 512-byte sector at a time for both CRC32 checksumming and disk I/O.

#![forbid(unsafe_code)]

use core::fmt;

use badger_store::{BlockDevice, BlockId, ContentHash, DeviceFault, Sha256, BLOCK_SIZE};

/// Standard GPT logical sector size in bytes.
pub const GPT_SECTOR_BYTES: usize = BLOCK_SIZE;
/// Number of 512-byte sectors transferred per 4 KiB page DMA command (`8`).
pub const UPDATE_PAGE_SECTORS: u64 = 8;
/// 4 KiB page batch transfer size in bytes (`8 * 512 = 4096`).
pub const UPDATE_PAGE_BYTES: usize = (UPDATE_PAGE_SECTORS as usize) * GPT_SECTOR_BYTES;
/// Fixed 8-byte GPT header signature (`"EFI PART"`).
pub const GPT_SIGNATURE: [u8; 8] = *b"EFI PART";
/// UEFI GPT specification revision 1.0 (`0x0001_0000`).
pub const GPT_REVISION_1_0: u32 = 0x0001_0000;
/// Architectural GPT header byte size (`92` bytes).
pub const GPT_HEADER_SIZE: u32 = 92;
/// Architectural GPT partition entry size (`128` bytes).
pub const GPT_ENTRY_SIZE: u32 = 128;
/// Standard GPT partition entry count (`128` entries = 32 sectors).
pub const GPT_ENTRY_COUNT: u32 = 128;
/// Number of 512-byte sectors occupied by the GPT partition entry array (`32`).
pub const GPT_ENTRY_ARRAY_SECTORS: u64 = 32;
/// Number of 128-byte GPT entries per 512-byte sector (`4`).
const GPT_ENTRIES_PER_SECTOR: usize = GPT_SECTOR_BYTES / (GPT_ENTRY_SIZE as usize);

/// Standard 1 MiB alignment in 512-byte sectors (`2048` sectors).
pub const STANDARD_BIOS_BOOT_START_LBA: u64 = 2048;
/// Standard BIOS Boot Partition size (`1 MiB` = `2048` sectors) for Limine Stage 2.
pub const STANDARD_BIOS_BOOT_SECTORS: u64 = 2048;
/// Standard A/B boot slot size (`64 MiB` = `131_072` sectors) accommodating ELF64 + Limine/UEFI.
pub const STANDARD_BOOT_SLOT_SECTORS: u64 = 131_072;
/// Minimum `badger-store` partition size required for standard layout (`1 MiB` = `2048` sectors).
pub const MIN_STANDARD_STORE_SECTORS: u64 = 2048;

/// Update package header magic (`"BDGRUPD1"`).
pub const UPDATE_PACKAGE_MAGIC: [u8; 8] = *b"BDGRUPD1";
/// Supported update package wire format version.
pub const UPDATE_PACKAGE_FORMAT_VERSION: u32 = 1;
/// Update package fixed header length (2 sectors = `1024` bytes: sector 0 metadata + sector 1 MBR).
pub const UPDATE_PACKAGE_HEADER_BYTES: usize = 2 * GPT_SECTOR_BYTES;
/// Limine BIOS Stage 1 MBR bootcode length (`440` bytes, preserving disk sig & partition table).
pub const MBR_BOOTCODE_BYTES: usize = 440;
/// Protective MBR partition type byte (`0xEE`).
const MBR_PART_TYPE_GPT_PROTECTIVE: u8 = 0xEE;
/// Standard boot sector signature (`0x55`, `0xAA`).
const MBR_BOOT_SIGNATURE: [u8; 2] = [0x55, 0xAA];

/// Standard BIOS Boot Partition Type GUID (`21686148-6449-6E6F-744E-656564454649`).
pub const GUID_BIOS_BOOT: GptGuid = GptGuid::from_fields(
    0x2168_6148,
    0x6449,
    0x6E6F,
    [0x74, 0x4E, 0x65, 0x65, 0x64, 0x45, 0x46, 0x49],
);
/// Standard EFI System Partition Type GUID (`C12A7328-F81F-11D2-BA4B-00A0C93EC93B`).
pub const GUID_EFI_SYSTEM: GptGuid = GptGuid::from_fields(
    0xC12A_7328,
    0xF81F,
    0x11D2,
    [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B],
);
/// Badger OS inactive/standby Boot Slot Type GUID (`BA06E201-5107-4B00-8A0B-BAD6E2050001`).
pub const GUID_BADGER_STANDBY_BOOT: GptGuid = GptGuid::from_fields(
    0xBA06_E201,
    0x5107,
    0x4B00,
    [0x8A, 0x0B, 0xBA, 0xD6, 0xE2, 0x05, 0x00, 0x01],
);
/// Badger OS persistent `badger-store` Data Partition Type GUID (`BA06E202-5702-4E00-9A0B-BAD6E2050002`).
pub const GUID_BADGER_STORE: GptGuid = GptGuid::from_fields(
    0xBA06_E202,
    0x5702,
    0x4E00,
    [0x9A, 0x0B, 0xBA, 0xD6, 0xE2, 0x05, 0x00, 0x02],
);

/// Deterministic GPT Disk GUID identifying a Badger OS A/B-managed disk.
pub const BADGER_DISK_GUID: GptGuid = GptGuid::from_fields(
    0xBA06_E200,
    0xD15C,
    0x4A0B,
    [0x80, 0x00, 0xBA, 0xD6, 0xE2, 0x05, 0x10, 0x15],
);
/// Deterministic Unique Partition GUID for Partition 1 (BIOS Boot / Limine Stage 2).
pub const BIOS_BOOT_PART_GUID: GptGuid = GptGuid::from_fields(
    0xBA06_E201,
    0xB105,
    0x4B00,
    [0x80, 0x00, 0xBA, 0xD6, 0xE2, 0x05, 0x00, 0x01],
);
/// Deterministic Unique Partition GUID for physical Boot Slot A.
pub const SLOT_A_PART_GUID: GptGuid = GptGuid::from_fields(
    0xBA06_E20A,
    0x5107,
    0x4A00,
    [0x80, 0x00, 0xBA, 0xD6, 0xE2, 0x05, 0x00, 0x0A],
);
/// Deterministic Unique Partition GUID for physical Boot Slot B.
pub const SLOT_B_PART_GUID: GptGuid = GptGuid::from_fields(
    0xBA06_E20B,
    0x5107,
    0x4B00,
    [0x80, 0x00, 0xBA, 0xD6, 0xE2, 0x05, 0x00, 0x0B],
);
/// Deterministic Unique Partition GUID for Partition 4 (`badger-store`).
pub const STORE_PART_GUID: GptGuid = GptGuid::from_fields(
    0xBA06_E20D,
    0xDA7A,
    0x4570,
    [0x80, 0x00, 0xBA, 0xD6, 0xE2, 0x05, 0x00, 0x0D],
);

/// Canonical lowercase UUID string for physical Boot Slot A (for `limine.conf` `uuid(...)`).
pub const SLOT_A_UUID_STR: &str = "ba06e20a-5107-4a00-8000-bad6e205000a";
/// Canonical lowercase UUID string for physical Boot Slot B (for `limine.conf` `uuid(...)`).
pub const SLOT_B_UUID_STR: &str = "ba06e20b-5107-4b00-8000-bad6e205000b";

/// Immutable IEEE 802.3 CRC32 streaming accumulator used for GPT headers and partition tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crc32 {
    state: u32,
}

impl Crc32 {
    /// Primary code-free constructor starting a fresh CRC32 computation.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: 0xFFFF_FFFF }
    }

    /// Feeds `bytes` into the streaming CRC32 accumulator.
    pub fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.state ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (self.state & 1).wrapping_neg();
                self.state = (self.state >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
    }

    /// Finalizes and returns the standard IEEE 802.3 CRC32 digest.
    #[must_use]
    pub const fn finalize(self) -> u32 {
        !self.state
    }

    /// Convenience one-shot helper computing CRC32 over `bytes`.
    #[must_use]
    pub fn of(bytes: &[u8]) -> u32 {
        let mut crc = Self::new();
        crc.update(bytes);
        crc.finalize()
    }
}

impl Default for Crc32 {
    fn default() -> Self {
        Self::new()
    }
}

/// Immutable 16-byte UEFI/GPT GUID stored in standard mixed-endian wire layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GptGuid([u8; 16]);

impl GptGuid {
    /// Primary code-free constructor from canonical GPT wire bytes.
    #[must_use]
    pub const fn from_wire_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Secondary constructor encoding standard RFC 4122 fields into GPT mixed-endian wire bytes.
    #[must_use]
    pub const fn from_fields(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> Self {
        let b1 = d1.to_le_bytes();
        let b2 = d2.to_le_bytes();
        let b3 = d3.to_le_bytes();
        Self([
            b1[0], b1[1], b1[2], b1[3], b2[0], b2[1], b3[0], b3[1], d4[0], d4[1], d4[2], d4[3],
            d4[4], d4[5], d4[6], d4[7],
        ])
    }

    /// Returns the 16-byte GPT mixed-endian wire representation.
    #[must_use]
    pub const fn to_wire_bytes(self) -> [u8; 16] {
        self.0
    }
}

/// Identifies one of the two physical A/B boot partitions on a Badger OS GPT disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootSlot {
    /// Physical Boot Slot A (first FAT32 boot partition).
    SlotA,
    /// Physical Boot Slot B (second FAT32 boot partition).
    SlotB,
}

impl BootSlot {
    /// Returns the opposite standby boot slot.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::SlotA => Self::SlotB,
            Self::SlotB => Self::SlotA,
        }
    }

    /// Short human-readable slot label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SlotA => "Slot A",
            Self::SlotB => "Slot B",
        }
    }

    /// Deterministic unique GPT partition GUID bound to this physical slot.
    #[must_use]
    pub const fn part_guid(self) -> GptGuid {
        match self {
            Self::SlotA => SLOT_A_PART_GUID,
            Self::SlotB => SLOT_B_PART_GUID,
        }
    }
}

/// Immutable semantic version triple embedded in an [`UpdatePackageHeader`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OsVersion {
    major: u16,
    minor: u16,
    patch: u16,
}

impl OsVersion {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Major version number.
    #[must_use]
    pub const fn major(self) -> u16 {
        self.major
    }

    /// Minor version number.
    #[must_use]
    pub const fn minor(self) -> u16 {
        self.minor
    }

    /// Patch version number.
    #[must_use]
    pub const fn patch(self) -> u16 {
        self.patch
    }
}

impl fmt::Display for OsVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Immutable GPT A/B disk geometry describing the fixed non-overlapping LBA ranges for
/// BIOS Boot (Limine Stage 2), Boot Slot A, Boot Slot B, and `badger-store`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GptDiskLayout {
    total_sectors: u64,
    bios_boot_start: u64,
    bios_boot_sectors: u64,
    slot_a_start: u64,
    slot_sectors: u64,
    slot_b_start: u64,
    store_start: u64,
    store_sectors: u64,
}

impl GptDiskLayout {
    /// Validated primary constructor ensuring strict non-overlapping LBA ordering and space for
    /// both primary (`LBA 0..33`) and backup (`total_sectors-33..total_sectors-1`) GPT metadata.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub const fn new(
        total_sectors: u64,
        bios_boot_start: u64,
        bios_boot_sectors: u64,
        slot_a_start: u64,
        slot_sectors: u64,
        slot_b_start: u64,
        store_start: u64,
        store_sectors: u64,
    ) -> Option<Self> {
        if total_sectors < 128 || bios_boot_sectors == 0 || slot_sectors == 0 || store_sectors == 0
        {
            return None;
        }
        let first_usable = 2 + GPT_ENTRY_ARRAY_SECTORS;
        let last_usable = total_sectors - 1 - GPT_ENTRY_ARRAY_SECTORS - 1;
        let Some(bios_end) = bios_boot_start.checked_add(bios_boot_sectors) else {
            return None;
        };
        let Some(slot_a_end) = slot_a_start.checked_add(slot_sectors) else {
            return None;
        };
        let Some(slot_b_end) = slot_b_start.checked_add(slot_sectors) else {
            return None;
        };
        let Some(store_end) = store_start.checked_add(store_sectors) else {
            return None;
        };
        if bios_boot_start < first_usable
            || slot_a_start < bios_end
            || slot_b_start < slot_a_end
            || store_start < slot_b_end
            || store_end - 1 > last_usable
        {
            return None;
        }
        Some(Self {
            total_sectors,
            bios_boot_start,
            bios_boot_sectors,
            slot_a_start,
            slot_sectors,
            slot_b_start,
            store_start,
            store_sectors,
        })
    }

    /// Production 1-MiB-aligned GPT A/B layout (`1 MiB` BIOS Boot + `64 MiB` Slot A + `64 MiB`
    /// Slot B + remaining disk capacity for `badger-store`).
    #[must_use]
    pub const fn standard(total_sectors: u64) -> Option<Self> {
        let bios_boot_start = STANDARD_BIOS_BOOT_START_LBA;
        let bios_boot_sectors = STANDARD_BIOS_BOOT_SECTORS;
        let slot_a_start = bios_boot_start + bios_boot_sectors; // 4096 (2 MiB)
        let slot_sectors = STANDARD_BOOT_SLOT_SECTORS; // 131_072 (64 MiB)
        let slot_b_start = slot_a_start + slot_sectors; // 135_168 (66 MiB)
        let store_start = slot_b_start + slot_sectors; // 266_240 (130 MiB)
        let min_total = store_start + MIN_STANDARD_STORE_SECTORS + GPT_ENTRY_ARRAY_SECTORS + 1;
        if total_sectors < min_total {
            return None;
        }
        let last_usable = total_sectors - 1 - GPT_ENTRY_ARRAY_SECTORS - 1;
        let store_sectors = last_usable - store_start + 1;
        Self::new(
            total_sectors,
            bios_boot_start,
            bios_boot_sectors,
            slot_a_start,
            slot_sectors,
            slot_b_start,
            store_start,
            store_sectors,
        )
    }

    /// Compact layout for fast `#![no_std]` unit and simulation tests on small RAM disks.
    #[must_use]
    pub const fn compact(
        total_sectors: u64,
        bios_boot_sectors: u64,
        slot_sectors: u64,
    ) -> Option<Self> {
        let bios_boot_start = 2 + GPT_ENTRY_ARRAY_SECTORS; // LBA 34
        let Some(slot_a_start) = bios_boot_start.checked_add(bios_boot_sectors) else {
            return None;
        };
        let Some(slot_b_start) = slot_a_start.checked_add(slot_sectors) else {
            return None;
        };
        let Some(store_start) = slot_b_start.checked_add(slot_sectors) else {
            return None;
        };
        let overhead = GPT_ENTRY_ARRAY_SECTORS + 1;
        if total_sectors <= store_start + overhead {
            return None;
        }
        let last_usable = total_sectors - 1 - overhead;
        let store_sectors = last_usable - store_start + 1;
        Self::new(
            total_sectors,
            bios_boot_start,
            bios_boot_sectors,
            slot_a_start,
            slot_sectors,
            slot_b_start,
            store_start,
            store_sectors,
        )
    }

    /// Minimal template layout (`4 MiB` = `8192` sectors) matching `STANDARD_BIOS_BOOT_START_LBA`
    /// (`2048`) so `xtask` can invoke `limine bios-install <template> 1` and extract disk-size-
    /// independent Stage 1 MBR bootcode + Stage 2 sectors.
    #[must_use]
    pub const fn bios_install_template() -> Self {
        match Self::new(
            8192,
            STANDARD_BIOS_BOOT_START_LBA,
            STANDARD_BIOS_BOOT_SECTORS,
            4096,
            512,
            4608,
            5120,
            2048,
        ) {
            Some(layout) => layout,
            None => unreachable!(),
        }
    }

    /// Total disk capacity in 512-byte sectors.
    #[must_use]
    pub const fn total_sectors(self) -> u64 {
        self.total_sectors
    }

    /// First usable LBA after primary GPT entries (`34`).
    #[must_use]
    pub const fn first_usable_lba(self) -> u64 {
        2 + GPT_ENTRY_ARRAY_SECTORS
    }

    /// Last usable LBA before backup GPT entries.
    #[must_use]
    pub const fn last_usable_lba(self) -> u64 {
        self.total_sectors - 1 - GPT_ENTRY_ARRAY_SECTORS - 1
    }

    /// Backup GPT header LBA (`total_sectors - 1`).
    #[must_use]
    pub const fn backup_header_lba(self) -> u64 {
        self.total_sectors - 1
    }

    /// Backup GPT entry array start LBA (`total_sectors - 33`).
    #[must_use]
    pub const fn backup_entries_lba(self) -> u64 {
        self.total_sectors - 1 - GPT_ENTRY_ARRAY_SECTORS
    }

    /// Partition 1 (BIOS Boot / Limine Stage 2) start LBA.
    #[must_use]
    pub const fn bios_boot_start(self) -> u64 {
        self.bios_boot_start
    }

    /// Partition 1 (BIOS Boot / Limine Stage 2) length in sectors.
    #[must_use]
    pub const fn bios_boot_sectors(self) -> u64 {
        self.bios_boot_sectors
    }

    /// Start LBA of physical boot slot `slot`.
    #[must_use]
    pub const fn slot_start(self, slot: BootSlot) -> u64 {
        match slot {
            BootSlot::SlotA => self.slot_a_start,
            BootSlot::SlotB => self.slot_b_start,
        }
    }

    /// Capacity in sectors of each A/B boot slot.
    #[must_use]
    pub const fn slot_sectors(self) -> u64 {
        self.slot_sectors
    }

    /// Start LBA of Partition 4 (`badger-store`).
    #[must_use]
    pub const fn store_start(self) -> u64 {
        self.store_start
    }

    /// Length in sectors of Partition 4 (`badger-store`).
    #[must_use]
    pub const fn store_sectors(self) -> u64 {
        self.store_sectors
    }
}

/// Typed failure returned during package verification, GPT inspection, or disk update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateFault {
    /// Update package buffer is truncated, unaligned, or has invalid magic/version.
    InvalidPackage,
    /// Update package internal SHA-256 digest verification failed.
    PackageIntegrityMismatch,
    /// Target SATA disk is too small for the requested GPT A/B layout or slot image.
    DiskTooSmall {
        disk_sectors: u64,
        required_sectors: u64,
    },
    /// Output buffer supplied to [`UpdatePackageEncoder`] is too small.
    BufferTooSmall,
    /// Underlying [`BlockDevice`] reported a read, write, or flush error.
    Device(DeviceFault),
    /// Post-write readback SHA-256 verification of the newly written boot slot failed.
    ReadbackVerificationFailed,
}

impl fmt::Display for UpdateFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPackage => f.write_str("invalid or malformed Badger OS update package"),
            Self::PackageIntegrityMismatch => {
                f.write_str("Badger OS update package SHA-256 verification failed")
            }
            Self::DiskTooSmall {
                disk_sectors,
                required_sectors,
            } => write!(
                f,
                "target disk too small ({disk_sectors} sectors < {required_sectors} required)"
            ),
            Self::BufferTooSmall => f.write_str("update package output buffer too small"),
            Self::Device(dev) => write!(f, "SATA block device error: {dev}"),
            Self::ReadbackVerificationFailed => f.write_str(
                "post-write SHA-256 readback verification failed (active slot untouched)",
            ),
        }
    }
}

impl From<DeviceFault> for UpdateFault {
    fn from(fault: DeviceFault) -> Self {
        Self::Device(fault)
    }
}

/// Decoded, SHA-256-verified immutable header of a Badger OS USB update package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdatePackageHeader {
    version: OsVersion,
    stage2_len: u32,
    stage2_padded_len: u32,
    slot_image_len: u32,
    slot_hash: ContentHash,
    stage2_hash: ContentHash,
    mbr_hash: ContentHash,
}

impl UpdatePackageHeader {
    /// Semantic version of the Badger OS build inside this package.
    #[must_use]
    pub const fn version(self) -> OsVersion {
        self.version
    }

    /// Exact byte length of Limine BIOS Stage 2.
    #[must_use]
    pub const fn stage2_len(self) -> u32 {
        self.stage2_len
    }

    /// Sector-aligned byte span reserved for Limine BIOS Stage 2 inside the package.
    #[must_use]
    pub const fn stage2_padded_len(self) -> u32 {
        self.stage2_padded_len
    }

    /// Exact byte length of the FAT32 boot slot image (always a non-zero multiple of 512).
    #[must_use]
    pub const fn slot_image_len(self) -> u32 {
        self.slot_image_len
    }

    /// SHA-256 digest of the immutable FAT32 boot slot image.
    #[must_use]
    pub const fn slot_hash(self) -> ContentHash {
        self.slot_hash
    }

    /// SHA-256 digest of the Limine BIOS Stage 2 payload.
    #[must_use]
    pub const fn stage2_hash(self) -> ContentHash {
        self.stage2_hash
    }

    /// SHA-256 digest of the 440-byte Limine Stage 1 MBR bootcode.
    #[must_use]
    pub const fn mbr_hash(self) -> ContentHash {
        self.mbr_hash
    }
}

/// Verified zero-copy view of a Badger OS USB update package (`badger-update.bin`) loaded in RAM.
#[derive(Clone, Copy, Debug)]
pub struct UpdatePackage<'a> {
    header: UpdatePackageHeader,
    mbr_bootcode: &'a [u8; MBR_BOOTCODE_BYTES],
    stage2: &'a [u8],
    slot_image: &'a [u8],
}

impl<'a> UpdatePackage<'a> {
    /// Parses and cryptographically verifies every section (header, MBR bootcode, Limine Stage 2,
    /// and FAT32 boot slot image) using SHA-256 before returning an immutable [`UpdatePackage`].
    pub fn parse_and_verify(raw: &'a [u8]) -> Result<Self, UpdateFault> {
        if raw.len() < UPDATE_PACKAGE_HEADER_BYTES {
            return Err(UpdateFault::InvalidPackage);
        }
        let sec0 = &raw[..GPT_SECTOR_BYTES];
        if sec0[0..8] != UPDATE_PACKAGE_MAGIC {
            return Err(UpdateFault::InvalidPackage);
        }
        let fmt_ver = u32::from_le_bytes([sec0[8], sec0[9], sec0[10], sec0[11]]);
        if fmt_ver != UPDATE_PACKAGE_FORMAT_VERSION {
            return Err(UpdateFault::InvalidPackage);
        }

        // Verify sector 0 metadata hash (`0..480` -> stored in `480..512`).
        let stored_hdr_hash =
            ContentHash::from_slice(&sec0[480..512]).ok_or(UpdateFault::InvalidPackage)?;
        if ContentHash::of(&sec0[0..480]) != stored_hdr_hash {
            return Err(UpdateFault::PackageIntegrityMismatch);
        }

        let major = u16::from_le_bytes([sec0[12], sec0[13]]);
        let minor = u16::from_le_bytes([sec0[14], sec0[15]]);
        let patch = u16::from_le_bytes([sec0[16], sec0[17]]);
        let stage2_len = u32::from_le_bytes([sec0[20], sec0[21], sec0[22], sec0[23]]);
        let stage2_padded_len = u32::from_le_bytes([sec0[24], sec0[25], sec0[26], sec0[27]]);
        let slot_image_len = u32::from_le_bytes([sec0[28], sec0[29], sec0[30], sec0[31]]);

        let slot_hash =
            ContentHash::from_slice(&sec0[32..64]).ok_or(UpdateFault::InvalidPackage)?;
        let stage2_hash =
            ContentHash::from_slice(&sec0[64..96]).ok_or(UpdateFault::InvalidPackage)?;
        let mbr_hash =
            ContentHash::from_slice(&sec0[96..128]).ok_or(UpdateFault::InvalidPackage)?;

        if stage2_len == 0
            || stage2_padded_len < stage2_len
            || !(stage2_padded_len as usize).is_multiple_of(GPT_SECTOR_BYTES)
            || slot_image_len == 0
            || !(slot_image_len as usize).is_multiple_of(GPT_SECTOR_BYTES)
        {
            return Err(UpdateFault::InvalidPackage);
        }

        let stage2_off = UPDATE_PACKAGE_HEADER_BYTES;
        let slot_off = stage2_off
            .checked_add(stage2_padded_len as usize)
            .ok_or(UpdateFault::InvalidPackage)?;
        let total_len = slot_off
            .checked_add(slot_image_len as usize)
            .ok_or(UpdateFault::InvalidPackage)?;
        if raw.len() < total_len {
            return Err(UpdateFault::InvalidPackage);
        }

        let mbr_bootcode: &'a [u8; MBR_BOOTCODE_BYTES] = raw
            [GPT_SECTOR_BYTES..GPT_SECTOR_BYTES + MBR_BOOTCODE_BYTES]
            .try_into()
            .map_err(|_| UpdateFault::InvalidPackage)?;
        let stage2 = &raw[stage2_off..stage2_off + (stage2_len as usize)];
        let slot_image = &raw[slot_off..slot_off + (slot_image_len as usize)];

        if ContentHash::of(mbr_bootcode) != mbr_hash
            || ContentHash::of(stage2) != stage2_hash
            || ContentHash::of(slot_image) != slot_hash
        {
            return Err(UpdateFault::PackageIntegrityMismatch);
        }

        Ok(Self {
            header: UpdatePackageHeader {
                version: OsVersion::new(major, minor, patch),
                stage2_len,
                stage2_padded_len,
                slot_image_len,
                slot_hash,
                stage2_hash,
                mbr_hash,
            },
            mbr_bootcode,
            stage2,
            slot_image,
        })
    }

    /// Verified metadata header.
    #[must_use]
    pub const fn header(&self) -> UpdatePackageHeader {
        self.header
    }

    /// Verified 440-byte Limine Stage 1 MBR bootcode.
    #[must_use]
    pub const fn mbr_bootcode(&self) -> &'a [u8; MBR_BOOTCODE_BYTES] {
        self.mbr_bootcode
    }

    /// Verified Limine BIOS Stage 2 payload bytes.
    #[must_use]
    pub const fn stage2(&self) -> &'a [u8] {
        self.stage2
    }

    /// Verified opaque FAT32 boot slot image bytes (sector-aligned).
    #[must_use]
    pub const fn slot_image(&self) -> &'a [u8] {
        self.slot_image
    }

    /// Number of 512-byte sectors in `slot_image`.
    #[must_use]
    pub const fn slot_sectors(&self) -> u64 {
        (self.slot_image.len() / GPT_SECTOR_BYTES) as u64
    }

    /// Number of 512-byte sectors needed to store `stage2`.
    #[must_use]
    pub const fn stage2_sectors(&self) -> u64 {
        self.stage2.len().div_ceil(GPT_SECTOR_BYTES) as u64
    }
}

/// Pure `#![no_std]` immutable encoder producing a SHA-256-verified Badger OS update package
/// (`badger-update.bin`) used by `xtask` and host integration tests.
pub struct UpdatePackageEncoder<'a> {
    version: OsVersion,
    mbr_bootcode: &'a [u8; MBR_BOOTCODE_BYTES],
    stage2: &'a [u8],
    slot_image: &'a [u8],
}

impl<'a> UpdatePackageEncoder<'a> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(
        version: OsVersion,
        mbr_bootcode: &'a [u8; MBR_BOOTCODE_BYTES],
        stage2: &'a [u8],
        slot_image: &'a [u8],
    ) -> Self {
        Self {
            version,
            mbr_bootcode,
            stage2,
            slot_image,
        }
    }

    /// Total encoded byte length required for `encode_into`.
    #[must_use]
    pub const fn encoded_bytes(&self) -> usize {
        let stage2_padded = self.stage2.len().div_ceil(GPT_SECTOR_BYTES) * GPT_SECTOR_BYTES;
        UPDATE_PACKAGE_HEADER_BYTES + stage2_padded + self.slot_image.len()
    }

    /// Serializes and checksums the update package into `dst`, returning exact bytes written.
    pub fn encode_into(&self, dst: &mut [u8]) -> Result<usize, UpdateFault> {
        if self.stage2.is_empty()
            || self.slot_image.is_empty()
            || !self.slot_image.len().is_multiple_of(GPT_SECTOR_BYTES)
        {
            return Err(UpdateFault::InvalidPackage);
        }
        let stage2_len =
            u32::try_from(self.stage2.len()).map_err(|_| UpdateFault::InvalidPackage)?;
        let stage2_padded = self
            .stage2
            .len()
            .div_ceil(GPT_SECTOR_BYTES)
            .checked_mul(GPT_SECTOR_BYTES)
            .ok_or(UpdateFault::InvalidPackage)?;
        let stage2_padded_u32 =
            u32::try_from(stage2_padded).map_err(|_| UpdateFault::InvalidPackage)?;
        let slot_len =
            u32::try_from(self.slot_image.len()).map_err(|_| UpdateFault::InvalidPackage)?;
        let total = UPDATE_PACKAGE_HEADER_BYTES + stage2_padded + self.slot_image.len();
        if dst.len() < total {
            return Err(UpdateFault::BufferTooSmall);
        }

        let out = &mut dst[..total];
        out[..UPDATE_PACKAGE_HEADER_BYTES + stage2_padded].fill(0);

        let slot_hash = ContentHash::of(self.slot_image);
        let stage2_hash = ContentHash::of(self.stage2);
        let mbr_hash = ContentHash::of(self.mbr_bootcode);

        // Sector 0: header metadata + payload hashes + header digest.
        let sec0 = &mut out[..GPT_SECTOR_BYTES];
        sec0[0..8].copy_from_slice(&UPDATE_PACKAGE_MAGIC);
        sec0[8..12].copy_from_slice(&UPDATE_PACKAGE_FORMAT_VERSION.to_le_bytes());
        sec0[12..14].copy_from_slice(&self.version.major().to_le_bytes());
        sec0[14..16].copy_from_slice(&self.version.minor().to_le_bytes());
        sec0[16..18].copy_from_slice(&self.version.patch().to_le_bytes());
        sec0[20..24].copy_from_slice(&stage2_len.to_le_bytes());
        sec0[24..28].copy_from_slice(&stage2_padded_u32.to_le_bytes());
        sec0[28..32].copy_from_slice(&slot_len.to_le_bytes());
        sec0[32..64].copy_from_slice(slot_hash.as_bytes());
        sec0[64..96].copy_from_slice(stage2_hash.as_bytes());
        sec0[96..128].copy_from_slice(mbr_hash.as_bytes());
        let hdr_hash = ContentHash::of(&sec0[0..480]);
        sec0[480..512].copy_from_slice(hdr_hash.as_bytes());

        // Sector 1: Limine Stage 1 MBR bootcode (`0..440`).
        out[GPT_SECTOR_BYTES..GPT_SECTOR_BYTES + MBR_BOOTCODE_BYTES]
            .copy_from_slice(self.mbr_bootcode);

        // Sectors 2..: Stage 2 + Boot Slot image.
        let stage2_off = UPDATE_PACKAGE_HEADER_BYTES;
        out[stage2_off..stage2_off + self.stage2.len()].copy_from_slice(self.stage2);
        let slot_off = stage2_off + stage2_padded;
        out[slot_off..slot_off + self.slot_image.len()].copy_from_slice(self.slot_image);

        Ok(total)
    }
}

/// High-level update mode determined by inspecting the target SATA disk's GPT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateMode {
    /// Disk has no valid Badger OS GPT A/B signature yet; fresh GPT install into Slot A.
    FreshInstall,
    /// Disk already has Badger OS GPT A/B; update writes into standby slot `to`, keeping `from`
    /// and Partition 4 (`badger-store`) completely intact.
    SlotUpdate { from: BootSlot, to: BootSlot },
}

/// Immutable inspection result presented to the user before writing any sector to SATA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdatePlan {
    mode: UpdateMode,
    layout: GptDiskLayout,
    target_slot: BootSlot,
}

impl UpdatePlan {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(mode: UpdateMode, layout: GptDiskLayout, target_slot: BootSlot) -> Self {
        Self {
            mode,
            layout,
            target_slot,
        }
    }

    /// Whether this operation performs a fresh GPT install or a non-destructive A/B slot update.
    #[must_use]
    pub const fn mode(self) -> UpdateMode {
        self.mode
    }

    /// Validated GPT A/B disk layout for the target SATA disk.
    #[must_use]
    pub const fn layout(self) -> GptDiskLayout {
        self.layout
    }

    /// Physical boot slot that will receive the new image (`SlotA` or `SlotB`).
    #[must_use]
    pub const fn target_slot(self) -> BootSlot {
        self.target_slot
    }
}

/// Immutable summary returned after a verified install or A/B slot update succeeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateOutcome {
    mode: UpdateMode,
    active_slot: BootSlot,
    layout: GptDiskLayout,
    verified_slot_hash: ContentHash,
}

impl UpdateOutcome {
    /// Operation performed (`FreshInstall` or `SlotUpdate`).
    #[must_use]
    pub const fn mode(self) -> UpdateMode {
        self.mode
    }

    /// Newly activated boot slot now referenced by GPT Entry #2 (ESP).
    #[must_use]
    pub const fn active_slot(self) -> BootSlot {
        self.active_slot
    }

    /// Active GPT disk layout (including `store_start()` / `store_sectors()` for `badger-store`).
    #[must_use]
    pub const fn layout(self) -> GptDiskLayout {
        self.layout
    }

    /// SHA-256 digest verified by reading back the newly written boot slot from disk.
    #[must_use]
    pub const fn verified_slot_hash(self) -> ContentHash {
        self.verified_slot_hash
    }
}

/// Fine-grained progress events reported by [`DiskUpdater::apply`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateStage {
    /// Writing Limine Stage 2 into Partition 1 (BIOS Boot Partition).
    WritingBootloader,
    /// Writing boot slot sectors into the inactive A/B partition.
    WritingSlot {
        slot: BootSlot,
        written_sectors: u64,
        total_sectors: u64,
    },
    /// Reading back the newly written boot slot and verifying its SHA-256 digest.
    VerifyingSlot {
        slot: BootSlot,
        verified_sectors: u64,
        total_sectors: u64,
    },
    /// Atomically committing Backup + Primary GPT tables (and Protective MBR on fresh install).
    SwitchingActiveSlot { target: BootSlot },
    /// Update completed and flushed to stable storage.
    Completed { active_slot: BootSlot },
}

impl UpdateStage {
    /// Monotonic overall completion percentage (`0..=100`) weighted across boot loader, slot
    /// write (`10%..=70%`), SHA-256 readback (`70%..=95%`), and atomic GPT activation (`97%..=100%`).
    #[must_use]
    pub const fn weighted_percent(self) -> u8 {
        match self {
            Self::WritingBootloader => 5,
            Self::WritingSlot {
                written_sectors,
                total_sectors,
                ..
            } => {
                let scaled = match written_sectors
                    .saturating_mul(60)
                    .checked_div(total_sectors)
                {
                    Some(raw) if raw <= 60 => raw,
                    _ => 60,
                };
                10 + (scaled as u8)
            }
            Self::VerifyingSlot {
                verified_sectors,
                total_sectors,
                ..
            } => {
                let scaled = match verified_sectors
                    .saturating_mul(25)
                    .checked_div(total_sectors)
                {
                    Some(raw) if raw <= 25 => raw,
                    _ => 25,
                };
                70 + (scaled as u8)
            }
            Self::SwitchingActiveSlot { .. } => 97,
            Self::Completed { .. } => 100,
        }
    }
}

/// Narrow polymorphic progress observer contract (1 method, dyn-compatible).
pub trait UpdateProgress {
    /// Called as [`DiskUpdater`] transitions between install/update stages.
    fn on_stage(&mut self, stage: UpdateStage);
}

/// No-op [`UpdateProgress`] implementation for headless/silent callers and unit tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct NullUpdateProgress;

impl NullUpdateProgress {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl UpdateProgress for NullUpdateProgress {
    fn on_stage(&mut self, _stage: UpdateStage) {}
}

/// Optional 4 KiB page-batch I/O extension over [`BlockDevice`] (2 methods, dyn-compatible, `R15`),
/// allowing drivers such as `badger-ahci` to issue 8-sector PRDT transfers while falling back
/// transparently to 512-byte [`BlockDevice`] calls on devices without native page batching.
pub trait PageBlockDevice: BlockDevice {
    /// Reads 8 contiguous 512-byte blocks (`4096` bytes) starting at `start`.
    fn read_page(
        &mut self,
        start: BlockId,
        buf: &mut [u8; UPDATE_PAGE_BYTES],
    ) -> Result<(), DeviceFault> {
        let (sectors, _) = buf.as_chunks_mut::<GPT_SECTOR_BYTES>();
        for (i, sec) in sectors.iter_mut().enumerate() {
            self.read_block(BlockId::new(start.raw() + i as u64), sec)?;
        }
        Ok(())
    }

    /// Writes 8 contiguous 512-byte blocks (`4096` bytes) starting at `start`.
    fn write_page(
        &mut self,
        start: BlockId,
        buf: &[u8; UPDATE_PAGE_BYTES],
    ) -> Result<(), DeviceFault> {
        let (sectors, _) = buf.as_chunks::<GPT_SECTOR_BYTES>();
        for (i, sec) in sectors.iter().enumerate() {
            self.write_block(BlockId::new(start.raw() + i as u64), sec)?;
        }
        Ok(())
    }
}

impl<D: PageBlockDevice + ?Sized> PageBlockDevice for &mut D {
    fn read_page(
        &mut self,
        start: BlockId,
        buf: &mut [u8; UPDATE_PAGE_BYTES],
    ) -> Result<(), DeviceFault> {
        (**self).read_page(start, buf)
    }

    fn write_page(
        &mut self,
        start: BlockId,
        buf: &[u8; UPDATE_PAGE_BYTES],
    ) -> Result<(), DeviceFault> {
        (**self).write_page(start, buf)
    }
}

/// Thin 512-byte fallback bridge adapting any [`BlockDevice`] to [`PageBlockDevice`].
struct SectorFallbackDevice<'a>(&'a mut dyn BlockDevice);

impl BlockDevice for SectorFallbackDevice<'_> {
    fn block_count(&self) -> u64 {
        self.0.block_count()
    }

    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.0.read_block(id, buf)
    }

    fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.0.write_block(id, buf)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        self.0.flush()
    }
}

impl PageBlockDevice for SectorFallbackDevice<'_> {}

/// Partition-confined [`PageBlockDevice`] wrapper preventing [`DiskUpdater`] from ever writing
/// outside the explicitly targeted LBA slice `[start_lba .. start_lba + len_sectors)`.
struct ConfinedBlockSlice<'a> {
    disk: &'a mut dyn PageBlockDevice,
    start_lba: u64,
    len_sectors: u64,
}

impl<'a> ConfinedBlockSlice<'a> {
    const fn new(disk: &'a mut dyn PageBlockDevice, start_lba: u64, len_sectors: u64) -> Self {
        Self {
            disk,
            start_lba,
            len_sectors,
        }
    }

    fn read_rel(&mut self, rel_lba: u64, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        if rel_lba >= self.len_sectors {
            return Err(DeviceFault::OutOfBounds {
                block: BlockId::new(rel_lba),
                limit: self.len_sectors,
            });
        }
        self.disk
            .read_block(BlockId::new(self.start_lba + rel_lba), buf)
    }

    fn read_page_rel(
        &mut self,
        rel_lba: u64,
        buf: &mut [u8; UPDATE_PAGE_BYTES],
    ) -> Result<(), DeviceFault> {
        if rel_lba
            .checked_add(UPDATE_PAGE_SECTORS)
            .is_none_or(|end| end > self.len_sectors)
        {
            return Err(DeviceFault::OutOfBounds {
                block: BlockId::new(rel_lba),
                limit: self.len_sectors,
            });
        }
        self.disk
            .read_page(BlockId::new(self.start_lba + rel_lba), buf)
    }

    fn write_rel(&mut self, rel_lba: u64, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        if rel_lba >= self.len_sectors {
            return Err(DeviceFault::OutOfBounds {
                block: BlockId::new(rel_lba),
                limit: self.len_sectors,
            });
        }
        self.disk
            .write_block(BlockId::new(self.start_lba + rel_lba), buf)
    }

    fn write_page_rel(
        &mut self,
        rel_lba: u64,
        buf: &[u8; UPDATE_PAGE_BYTES],
    ) -> Result<(), DeviceFault> {
        if rel_lba
            .checked_add(UPDATE_PAGE_SECTORS)
            .is_none_or(|end| end > self.len_sectors)
        {
            return Err(DeviceFault::OutOfBounds {
                block: BlockId::new(rel_lba),
                limit: self.len_sectors,
            });
        }
        self.disk
            .write_page(BlockId::new(self.start_lba + rel_lba), buf)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        self.disk.flush()
    }
}

/// Parsed 128-byte GPT partition entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GptEntrySpec {
    type_guid: GptGuid,
    unique_guid: GptGuid,
    start_lba: u64,
    end_lba: u64,
    name_ascii: &'static str,
}

impl GptEntrySpec {
    fn encode_into(&self, dst: &mut [u8; 128]) {
        dst.fill(0);
        dst[0..16].copy_from_slice(&self.type_guid.to_wire_bytes());
        dst[16..32].copy_from_slice(&self.unique_guid.to_wire_bytes());
        dst[32..40].copy_from_slice(&self.start_lba.to_le_bytes());
        dst[40..48].copy_from_slice(&self.end_lba.to_le_bytes());
        // UTF-16LE partition name (`56..128`, up to 36 code units).
        for (i, &ch) in self.name_ascii.as_bytes().iter().take(35).enumerate() {
            let off = 56 + i * 2;
            dst[off] = ch;
            dst[off + 1] = 0;
        }
    }
}

/// Stateless, zero-heap GPT codec reading, verifying, and writing Badger OS's 4-partition A/B
/// GPT layout (Protective MBR + Primary GPT + Backup GPT) one 512-byte sector at a time.
pub struct GptTableCodec;

impl GptTableCodec {
    /// Builds the 4 canonical GPT partition entries for `layout` with `active_slot` placed in
    /// Entry #2 (`GUID_EFI_SYSTEM`) and `active_slot.other()` in Entry #3
    /// (`GUID_BADGER_STANDBY_BOOT`).
    fn entries_for(layout: GptDiskLayout, active_slot: BootSlot) -> [GptEntrySpec; 4] {
        let standby = active_slot.other();
        let active_name = match active_slot {
            BootSlot::SlotA => "Badger Boot Active (A)",
            BootSlot::SlotB => "Badger Boot Active (B)",
        };
        let standby_name = match standby {
            BootSlot::SlotA => "Badger Boot Fallback (A)",
            BootSlot::SlotB => "Badger Boot Fallback (B)",
        };
        [
            GptEntrySpec {
                type_guid: GUID_BIOS_BOOT,
                unique_guid: BIOS_BOOT_PART_GUID,
                start_lba: layout.bios_boot_start(),
                end_lba: layout.bios_boot_start() + layout.bios_boot_sectors() - 1,
                name_ascii: "Badger BIOS Boot",
            },
            GptEntrySpec {
                type_guid: GUID_EFI_SYSTEM,
                unique_guid: active_slot.part_guid(),
                start_lba: layout.slot_start(active_slot),
                end_lba: layout.slot_start(active_slot) + layout.slot_sectors() - 1,
                name_ascii: active_name,
            },
            GptEntrySpec {
                type_guid: GUID_BADGER_STANDBY_BOOT,
                unique_guid: standby.part_guid(),
                start_lba: layout.slot_start(standby),
                end_lba: layout.slot_start(standby) + layout.slot_sectors() - 1,
                name_ascii: standby_name,
            },
            GptEntrySpec {
                type_guid: GUID_BADGER_STORE,
                unique_guid: STORE_PART_GUID,
                start_lba: layout.store_start(),
                end_lba: layout.store_start() + layout.store_sectors() - 1,
                name_ascii: "Badger Store",
            },
        ]
    }

    fn encode_entry_sector(entries: &[GptEntrySpec; 4], sector_idx: u64) -> [u8; GPT_SECTOR_BYTES] {
        let mut sec = [0u8; GPT_SECTOR_BYTES];
        if sector_idx == 0 {
            for (i, entry) in entries.iter().enumerate().take(GPT_ENTRIES_PER_SECTOR) {
                let mut raw = [0u8; 128];
                entry.encode_into(&mut raw);
                sec[i * 128..(i + 1) * 128].copy_from_slice(&raw);
            }
        }
        sec
    }

    fn compute_entries_crc32(entries: &[GptEntrySpec; 4]) -> u32 {
        let mut crc = Crc32::new();
        let sec0 = Self::encode_entry_sector(entries, 0);
        crc.update(&sec0);
        let zero = [0u8; GPT_SECTOR_BYTES];
        for _ in 1..GPT_ENTRY_ARRAY_SECTORS {
            crc.update(&zero);
        }
        crc.finalize()
    }

    fn encode_header(
        layout: GptDiskLayout,
        my_lba: u64,
        alternate_lba: u64,
        entries_lba: u64,
        entries_crc32: u32,
    ) -> [u8; GPT_SECTOR_BYTES] {
        let mut hdr = [0u8; GPT_SECTOR_BYTES];
        hdr[0..8].copy_from_slice(&GPT_SIGNATURE);
        hdr[8..12].copy_from_slice(&GPT_REVISION_1_0.to_le_bytes());
        hdr[12..16].copy_from_slice(&GPT_HEADER_SIZE.to_le_bytes());
        // bytes 16..20 = header CRC32 (filled last)
        hdr[24..32].copy_from_slice(&my_lba.to_le_bytes());
        hdr[32..40].copy_from_slice(&alternate_lba.to_le_bytes());
        hdr[40..48].copy_from_slice(&layout.first_usable_lba().to_le_bytes());
        hdr[48..56].copy_from_slice(&layout.last_usable_lba().to_le_bytes());
        hdr[56..72].copy_from_slice(&BADGER_DISK_GUID.to_wire_bytes());
        hdr[72..80].copy_from_slice(&entries_lba.to_le_bytes());
        hdr[80..84].copy_from_slice(&GPT_ENTRY_COUNT.to_le_bytes());
        hdr[84..88].copy_from_slice(&GPT_ENTRY_SIZE.to_le_bytes());
        hdr[88..92].copy_from_slice(&entries_crc32.to_le_bytes());
        let hdr_crc = Crc32::of(&hdr[0..GPT_HEADER_SIZE as usize]);
        hdr[16..20].copy_from_slice(&hdr_crc.to_le_bytes());
        hdr
    }

    /// Encodes a GPT Protective MBR (`LBA 0`) merging `mbr_bootcode` (`0..440`) with the standard
    /// `0xEE` protective partition entry and `0x55AA` boot signature.
    #[must_use]
    pub fn encode_protective_mbr(
        mbr_bootcode: &[u8; MBR_BOOTCODE_BYTES],
        total_sectors: u64,
    ) -> [u8; GPT_SECTOR_BYTES] {
        let mut mbr = [0u8; GPT_SECTOR_BYTES];
        mbr[0..MBR_BOOTCODE_BYTES].copy_from_slice(mbr_bootcode);
        let size_lba32 = total_sectors.saturating_sub(1).min(u64::from(u32::MAX)) as u32;
        let entry = &mut mbr[446..462];
        entry[0] = 0x00;
        entry[1..4].copy_from_slice(&[0x00, 0x02, 0x00]); // Start CHS (LBA 1)
        entry[4] = MBR_PART_TYPE_GPT_PROTECTIVE;
        entry[5..8].copy_from_slice(&[0xFF, 0xFF, 0xFF]); // End CHS sentinel
        entry[8..12].copy_from_slice(&1u32.to_le_bytes()); // Start LBA = 1
        entry[12..16].copy_from_slice(&size_lba32.to_le_bytes());
        mbr[510..512].copy_from_slice(&MBR_BOOT_SIGNATURE);
        mbr
    }

    /// Writes Backup GPT first (entries + header + flush), then Primary GPT (entries + header +
    /// flush) so a power failure at any point always leaves at least one CRC32-valid GPT copy.
    pub fn write_primary_and_backup_gpt(
        disk: &mut dyn BlockDevice,
        layout: GptDiskLayout,
        active_slot: BootSlot,
    ) -> Result<(), UpdateFault> {
        let entries = Self::entries_for(layout, active_slot);
        let entries_crc = Self::compute_entries_crc32(&entries);

        // 1. Write Backup GPT entry array + Backup GPT header.
        let backup_entries_lba = layout.backup_entries_lba();
        for sec_idx in 0..GPT_ENTRY_ARRAY_SECTORS {
            let sec = Self::encode_entry_sector(&entries, sec_idx);
            disk.write_block(BlockId::new(backup_entries_lba + sec_idx), &sec)?;
        }
        let backup_hdr = Self::encode_header(
            layout,
            layout.backup_header_lba(),
            1,
            backup_entries_lba,
            entries_crc,
        );
        disk.write_block(BlockId::new(layout.backup_header_lba()), &backup_hdr)?;
        disk.flush()?;

        // 2. Write Primary GPT entry array + Primary GPT header (`LBA 1`).
        for sec_idx in 0..GPT_ENTRY_ARRAY_SECTORS {
            let sec = Self::encode_entry_sector(&entries, sec_idx);
            disk.write_block(BlockId::new(2 + sec_idx), &sec)?;
        }
        let primary_hdr =
            Self::encode_header(layout, 1, layout.backup_header_lba(), 2, entries_crc);
        disk.write_block(BlockId::new(1), &primary_hdr)?;
        disk.flush()?;
        Ok(())
    }

    /// Initializes a blank GPT template image in `disk` (Protective MBR + Primary/Backup GPT
    /// with Partition 1 = BIOS Boot at LBA `2048`) ready for host `limine bios-install <img/dev> 1`.
    pub fn write_bios_install_template(
        disk: &mut dyn BlockDevice,
        layout: GptDiskLayout,
    ) -> Result<(), UpdateFault> {
        let empty_bootcode = [0u8; MBR_BOOTCODE_BYTES];
        let mbr = Self::encode_protective_mbr(&empty_bootcode, layout.total_sectors());
        disk.write_block(BlockId::new(0), &mbr)?;
        Self::write_primary_and_backup_gpt(disk, layout, BootSlot::SlotA)
    }

    /// Inspects Primary GPT (`LBA 1`), falling back to Backup GPT (`total_sectors - 1`), and
    /// returns `Some((active_slot, layout))` if this disk already holds a valid Badger OS A/B GPT.
    pub fn detect_installed(
        disk: &mut dyn BlockDevice,
    ) -> Result<Option<(BootSlot, GptDiskLayout)>, UpdateFault> {
        let total_sectors = disk.block_count();
        if total_sectors < 128 {
            return Ok(None);
        }
        if let Some(found) = Self::try_parse_gpt_at(disk, 1, total_sectors)? {
            return Ok(Some(found));
        }
        Self::try_parse_gpt_at(disk, total_sectors - 1, total_sectors)
    }

    fn try_parse_gpt_at(
        disk: &mut dyn BlockDevice,
        header_lba: u64,
        total_sectors: u64,
    ) -> Result<Option<(BootSlot, GptDiskLayout)>, UpdateFault> {
        let mut hdr = [0u8; GPT_SECTOR_BYTES];
        disk.read_block(BlockId::new(header_lba), &mut hdr)?;
        if hdr[0..8] != GPT_SIGNATURE {
            return Ok(None);
        }
        let header_size = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
        if header_size != GPT_HEADER_SIZE {
            return Ok(None);
        }
        let stored_crc = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]);
        let mut hdr_for_crc = [0u8; GPT_HEADER_SIZE as usize];
        hdr_for_crc.copy_from_slice(&hdr[0..GPT_HEADER_SIZE as usize]);
        hdr_for_crc[16..20].fill(0);
        if Crc32::of(&hdr_for_crc) != stored_crc {
            return Ok(None);
        }

        let my_lba = u64::from_le_bytes([
            hdr[24], hdr[25], hdr[26], hdr[27], hdr[28], hdr[29], hdr[30], hdr[31],
        ]);
        if my_lba != header_lba {
            return Ok(None);
        }
        let disk_guid = GptGuid::from_wire_bytes(hdr[56..72].try_into().unwrap_or([0u8; 16]));
        if disk_guid != BADGER_DISK_GUID {
            return Ok(None);
        }

        let entries_lba = u64::from_le_bytes([
            hdr[72], hdr[73], hdr[74], hdr[75], hdr[76], hdr[77], hdr[78], hdr[79],
        ]);
        let entry_count = u32::from_le_bytes([hdr[80], hdr[81], hdr[82], hdr[83]]);
        let entry_size = u32::from_le_bytes([hdr[84], hdr[85], hdr[86], hdr[87]]);
        let stored_entries_crc = u32::from_le_bytes([hdr[88], hdr[89], hdr[90], hdr[91]]);
        if entry_size != GPT_ENTRY_SIZE || !(4..=GPT_ENTRY_COUNT).contains(&entry_count) {
            return Ok(None);
        }
        let entry_sectors = u64::from(entry_count)
            .checked_mul(u64::from(entry_size))
            .map_or(0, |b| b.div_ceil(GPT_SECTOR_BYTES as u64));
        if entry_sectors == 0 || entries_lba.saturating_add(entry_sectors) > total_sectors {
            return Ok(None);
        }

        // Stream all partition entry sectors to validate CRC32 while capturing sector 0 (entries 0..4).
        let mut crc = Crc32::new();
        let mut first_sector = [0u8; GPT_SECTOR_BYTES];
        let mut buf = [0u8; GPT_SECTOR_BYTES];
        for i in 0..entry_sectors {
            disk.read_block(BlockId::new(entries_lba + i), &mut buf)?;
            if i == 0 {
                first_sector = buf;
            }
            let remaining = (entry_count as usize * entry_size as usize)
                .saturating_sub((i as usize) * GPT_SECTOR_BYTES);
            let slice_len = remaining.min(GPT_SECTOR_BYTES);
            crc.update(&buf[..slice_len]);
        }
        if crc.finalize() != stored_entries_crc {
            return Ok(None);
        }

        let Some((p0_type, p0_uid, p0_start, p0_end)) = parse_entry(&first_sector[0..128]) else {
            return Ok(None);
        };
        let Some((p1_type, p1_uid, p1_start, p1_end)) = parse_entry(&first_sector[128..256]) else {
            return Ok(None);
        };
        let Some((p2_type, p2_uid, p2_start, p2_end)) = parse_entry(&first_sector[256..384]) else {
            return Ok(None);
        };
        let Some((p3_type, p3_uid, p3_start, p3_end)) = parse_entry(&first_sector[384..512]) else {
            return Ok(None);
        };

        if p0_type != GUID_BIOS_BOOT
            || p0_uid != BIOS_BOOT_PART_GUID
            || p1_type != GUID_EFI_SYSTEM
            || p2_type != GUID_BADGER_STANDBY_BOOT
            || p3_type != GUID_BADGER_STORE
            || p3_uid != STORE_PART_GUID
        {
            return Ok(None);
        }

        let (active_slot, slot_a_start, slot_a_len, slot_b_start, slot_b_len) =
            if p1_uid == SLOT_A_PART_GUID && p2_uid == SLOT_B_PART_GUID {
                (
                    BootSlot::SlotA,
                    p1_start,
                    p1_end.saturating_sub(p1_start) + 1,
                    p2_start,
                    p2_end.saturating_sub(p2_start) + 1,
                )
            } else if p1_uid == SLOT_B_PART_GUID && p2_uid == SLOT_A_PART_GUID {
                (
                    BootSlot::SlotB,
                    p2_start,
                    p2_end.saturating_sub(p2_start) + 1,
                    p1_start,
                    p1_end.saturating_sub(p1_start) + 1,
                )
            } else {
                return Ok(None);
            };

        if slot_a_len != slot_b_len {
            return Ok(None);
        }

        let bios_len = p0_end.saturating_sub(p0_start) + 1;
        let store_len = p3_end.saturating_sub(p3_start) + 1;
        let Some(layout) = GptDiskLayout::new(
            total_sectors,
            p0_start,
            bios_len,
            slot_a_start,
            slot_a_len,
            slot_b_start,
            p3_start,
            store_len,
        ) else {
            return Ok(None);
        };

        Ok(Some((active_slot, layout)))
    }
}

fn parse_entry(raw: &[u8]) -> Option<(GptGuid, GptGuid, u64, u64)> {
    if raw.len() < 48 {
        return None;
    }
    let type_guid = GptGuid::from_wire_bytes(raw[0..16].try_into().ok()?);
    let unique_guid = GptGuid::from_wire_bytes(raw[16..32].try_into().ok()?);
    let start = u64::from_le_bytes(raw[32..40].try_into().ok()?);
    let end = u64::from_le_bytes(raw[40..48].try_into().ok()?);
    if end < start {
        return None;
    }
    Some((type_guid, unique_guid, start, end))
}

/// Hardware-blind, `#![forbid(unsafe_code)]`, zero-heap GPT A/B disk installer and updater.
///
/// Operates exclusively through `&mut dyn BlockDevice`, confining every boot-slot write strictly
/// to the inactive slot's LBA bounds and verifying every written sector via SHA-256 readback
/// before atomically switching the active GPT entry.
#[derive(Clone, Copy, Debug)]
pub struct DiskUpdater {
    fresh_layout_override: Option<GptDiskLayout>,
}

impl DiskUpdater {
    /// Primary code-free constructor using [`GptDiskLayout::standard`] for fresh installations.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            fresh_layout_override: None,
        }
    }

    /// Secondary constructor injecting a custom fresh-install [`GptDiskLayout`] (used by compact
    /// deterministic host unit tests).
    #[must_use]
    pub const fn with_fresh_layout(layout: GptDiskLayout) -> Self {
        Self {
            fresh_layout_override: Some(layout),
        }
    }

    /// Inspects `disk` read-only and computes the exact [`UpdatePlan`] (`FreshInstall` vs.
    /// `SlotUpdate { from, to }`) without modifying any sector.
    pub fn inspect(
        &self,
        disk: &mut dyn BlockDevice,
        package: &UpdatePackage<'_>,
    ) -> Result<UpdatePlan, UpdateFault> {
        let disk_sectors = disk.block_count();
        if let Some((active_slot, layout)) = GptTableCodec::detect_installed(disk)? {
            if package.slot_sectors() > layout.slot_sectors()
                || package.stage2_sectors() > layout.bios_boot_sectors()
            {
                return Err(UpdateFault::DiskTooSmall {
                    disk_sectors,
                    required_sectors: package.slot_sectors(),
                });
            }
            let target = active_slot.other();
            return Ok(UpdatePlan::new(
                UpdateMode::SlotUpdate {
                    from: active_slot,
                    to: target,
                },
                layout,
                target,
            ));
        }

        let layout = match self.fresh_layout_override {
            Some(custom) => custom,
            None => GptDiskLayout::standard(disk_sectors).ok_or(UpdateFault::DiskTooSmall {
                disk_sectors,
                required_sectors: STANDARD_BIOS_BOOT_START_LBA
                    + STANDARD_BIOS_BOOT_SECTORS
                    + (2 * STANDARD_BOOT_SLOT_SECTORS)
                    + MIN_STANDARD_STORE_SECTORS
                    + GPT_ENTRY_ARRAY_SECTORS
                    + 1,
            })?,
        };
        if disk_sectors < layout.total_sectors()
            || package.slot_sectors() > layout.slot_sectors()
            || package.stage2_sectors() > layout.bios_boot_sectors()
        {
            return Err(UpdateFault::DiskTooSmall {
                disk_sectors,
                required_sectors: layout.total_sectors(),
            });
        }
        Ok(UpdatePlan::new(
            UpdateMode::FreshInstall,
            layout,
            BootSlot::SlotA,
        ))
    }

    /// Executes the verified install or A/B slot update against `disk`, reporting stage progress
    /// via `progress`.
    ///
    /// Guarantees:
    /// - During `SlotUpdate`, neither the currently active boot slot nor Partition 4
    ///   (`badger-store`) is ever written.
    /// - Active GPT slot switches only **after** `flush()` + full SHA-256 readback verification.
    pub fn apply(
        &self,
        disk: &mut dyn BlockDevice,
        package: &UpdatePackage<'_>,
        progress: &mut dyn UpdateProgress,
    ) -> Result<UpdateOutcome, UpdateFault> {
        let mut fallback = SectorFallbackDevice(disk);
        self.apply_paged(&mut fallback, package, progress)
    }

    /// Executes the verified install or A/B slot update against a [`PageBlockDevice`], using 4 KiB
    /// (8-sector) page DMA commands for boot-slot writes and SHA-256 readback verification with
    /// automatic 512-byte sector fallback for any trailing non-page-aligned sectors.
    pub fn apply_paged(
        &self,
        disk: &mut dyn PageBlockDevice,
        package: &UpdatePackage<'_>,
        progress: &mut dyn UpdateProgress,
    ) -> Result<UpdateOutcome, UpdateFault> {
        let plan = self.inspect(disk, package)?;
        let layout = plan.layout();
        let target_slot = plan.target_slot();

        // 1. Write Limine BIOS Stage 2 into Partition 1 (always on FreshInstall; on SlotUpdate
        //    only if the on-disk Stage 2 bytes differ so routine updates skip unnecessary writes).
        let needs_stage2 = match plan.mode() {
            UpdateMode::FreshInstall => true,
            UpdateMode::SlotUpdate { .. } => !Self::stage2_matches_disk(
                disk,
                layout,
                package.stage2(),
                package.header().stage2_hash(),
            )?,
        };
        if needs_stage2 {
            progress.on_stage(UpdateStage::WritingBootloader);
            Self::write_stage2(disk, layout, package.stage2())?;
        }

        // 2. Write the new boot slot image strictly within the target slot's LBA bounds.
        Self::write_boot_slot(disk, layout, target_slot, package.slot_image(), progress)?;

        // 3. Flush and verify the newly written boot slot bit-for-bit via SHA-256 readback.
        let verified_hash = Self::verify_boot_slot(
            disk,
            layout,
            target_slot,
            package.slot_sectors(),
            package.header().slot_hash(),
            progress,
        )?;

        // 4. Atomically commit Backup GPT -> Primary GPT (and Protective MBR on fresh install).
        progress.on_stage(UpdateStage::SwitchingActiveSlot {
            target: target_slot,
        });
        GptTableCodec::write_primary_and_backup_gpt(disk, layout, target_slot)?;
        if matches!(plan.mode(), UpdateMode::FreshInstall) {
            let mbr = GptTableCodec::encode_protective_mbr(
                package.mbr_bootcode(),
                layout.total_sectors(),
            );
            disk.write_block(BlockId::new(0), &mbr)?;
            disk.flush()?;
        }

        progress.on_stage(UpdateStage::Completed {
            active_slot: target_slot,
        });
        Ok(UpdateOutcome {
            mode: plan.mode(),
            active_slot: target_slot,
            layout,
            verified_slot_hash: verified_hash,
        })
    }

    fn stage2_matches_disk(
        disk: &mut dyn PageBlockDevice,
        layout: GptDiskLayout,
        stage2: &[u8],
        expected_hash: ContentHash,
    ) -> Result<bool, UpdateFault> {
        let mut slice =
            ConfinedBlockSlice::new(disk, layout.bios_boot_start(), layout.bios_boot_sectors());
        let mut hasher = Sha256::new();
        let mut buf = [0u8; GPT_SECTOR_BYTES];
        let mut remaining = stage2.len();
        let mut rel_lba = 0u64;
        while remaining > 0 {
            slice.read_rel(rel_lba, &mut buf)?;
            let take = remaining.min(GPT_SECTOR_BYTES);
            hasher.update(&buf[..take]);
            remaining -= take;
            rel_lba += 1;
        }
        Ok(hasher.finalize() == expected_hash)
    }

    fn write_stage2(
        disk: &mut dyn PageBlockDevice,
        layout: GptDiskLayout,
        stage2: &[u8],
    ) -> Result<(), UpdateFault> {
        let mut slice =
            ConfinedBlockSlice::new(disk, layout.bios_boot_start(), layout.bios_boot_sectors());
        let mut buf = [0u8; GPT_SECTOR_BYTES];
        for (idx, chunk) in stage2.chunks(GPT_SECTOR_BYTES).enumerate() {
            buf.fill(0);
            buf[..chunk.len()].copy_from_slice(chunk);
            slice.write_rel(idx as u64, &buf)?;
        }
        slice.flush()?;
        Ok(())
    }

    fn write_boot_slot(
        disk: &mut dyn PageBlockDevice,
        layout: GptDiskLayout,
        slot: BootSlot,
        slot_image: &[u8],
        progress: &mut dyn UpdateProgress,
    ) -> Result<(), UpdateFault> {
        let total_sectors = (slot_image.len() / GPT_SECTOR_BYTES) as u64;
        let mut slice =
            ConfinedBlockSlice::new(disk, layout.slot_start(slot), layout.slot_sectors());
        let report_step = (total_sectors / 20).max(1);
        let mut next_report = 1u64;
        let mut rel_lba = 0u64;

        let (pages, tail_bytes) = slot_image.as_chunks::<UPDATE_PAGE_BYTES>();
        for page in pages {
            slice.write_page_rel(rel_lba, page)?;
            rel_lba += UPDATE_PAGE_SECTORS;
            if rel_lba >= next_report || rel_lba == total_sectors {
                progress.on_stage(UpdateStage::WritingSlot {
                    slot,
                    written_sectors: rel_lba,
                    total_sectors,
                });
                next_report = rel_lba.saturating_add(report_step);
            }
        }

        let (tail_sectors, _) = tail_bytes.as_chunks::<GPT_SECTOR_BYTES>();
        for sector in tail_sectors {
            slice.write_rel(rel_lba, sector)?;
            rel_lba += 1;
            if rel_lba >= next_report || rel_lba == total_sectors {
                progress.on_stage(UpdateStage::WritingSlot {
                    slot,
                    written_sectors: rel_lba,
                    total_sectors,
                });
                next_report = rel_lba.saturating_add(report_step);
            }
        }
        slice.flush()?;
        Ok(())
    }

    fn verify_boot_slot(
        disk: &mut dyn PageBlockDevice,
        layout: GptDiskLayout,
        slot: BootSlot,
        slot_sectors: u64,
        expected_hash: ContentHash,
        progress: &mut dyn UpdateProgress,
    ) -> Result<ContentHash, UpdateFault> {
        let mut slice =
            ConfinedBlockSlice::new(disk, layout.slot_start(slot), layout.slot_sectors());
        let mut hasher = Sha256::new();
        let report_step = (slot_sectors / 20).max(1);
        let mut next_report = 1u64;
        let mut rel = 0u64;

        let mut page_buf = [0u8; UPDATE_PAGE_BYTES];
        while rel + UPDATE_PAGE_SECTORS <= slot_sectors {
            slice.read_page_rel(rel, &mut page_buf)?;
            hasher.update(&page_buf);
            rel += UPDATE_PAGE_SECTORS;
            if rel >= next_report || rel == slot_sectors {
                progress.on_stage(UpdateStage::VerifyingSlot {
                    slot,
                    verified_sectors: rel,
                    total_sectors: slot_sectors,
                });
                next_report = rel.saturating_add(report_step);
            }
        }

        let mut sec_buf = [0u8; GPT_SECTOR_BYTES];
        while rel < slot_sectors {
            slice.read_rel(rel, &mut sec_buf)?;
            hasher.update(&sec_buf);
            rel += 1;
            if rel >= next_report || rel == slot_sectors {
                progress.on_stage(UpdateStage::VerifyingSlot {
                    slot,
                    verified_sectors: rel,
                    total_sectors: slot_sectors,
                });
                next_report = rel.saturating_add(report_step);
            }
        }
        let actual = hasher.finalize();
        if actual != expected_hash {
            return Err(UpdateFault::ReadbackVerificationFailed);
        }
        Ok(actual)
    }
}

impl Default for DiskUpdater {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use badger_store::FakeRamDisk;

    fn build_test_package(version: OsVersion, fill_byte: u8, stage2_byte: u8) -> [u8; 8 * 512] {
        let mbr = [0x90u8; MBR_BOOTCODE_BYTES];
        let stage2 = [stage2_byte; 1024]; // 2 sectors
        let slot_img = [fill_byte; 4 * 512]; // 4 sectors
        let encoder = UpdatePackageEncoder::new(version, &mbr, &stage2, &slot_img);
        assert_eq!(encoder.encoded_bytes(), 8 * 512);
        let mut out = [0u8; 8 * 512];
        let written = encoder.encode_into(&mut out).unwrap();
        assert_eq!(written, out.len());
        out
    }

    struct CorruptingReadDevice<const N: usize> {
        inner: FakeRamDisk<N>,
        corrupt_read_lba: Option<u64>,
        fail_write_after: Option<usize>,
        writes: usize,
    }

    impl<const N: usize> CorruptingReadDevice<N> {
        fn new(inner: FakeRamDisk<N>) -> Self {
            Self {
                inner,
                corrupt_read_lba: None,
                fail_write_after: None,
                writes: 0,
            }
        }
    }

    impl<const N: usize> BlockDevice for CorruptingReadDevice<N> {
        fn block_count(&self) -> u64 {
            self.inner.block_count()
        }

        fn read_block(
            &mut self,
            id: BlockId,
            buf: &mut [u8; BLOCK_SIZE],
        ) -> Result<(), DeviceFault> {
            self.inner.read_block(id, buf)?;
            if self.corrupt_read_lba == Some(id.raw()) {
                buf[0] ^= 0xFF;
            }
            Ok(())
        }

        fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
            if let Some(limit) = self.fail_write_after {
                if self.writes >= limit {
                    return Err(DeviceFault::IoError);
                }
            }
            self.writes += 1;
            self.inner.write_block(id, buf)
        }

        fn flush(&mut self) -> Result<(), DeviceFault> {
            self.inner.flush()
        }
    }

    #[test]
    fn crc32_matches_ieee_802_3_check_vector() {
        assert_eq!(Crc32::of(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn update_package_roundtrip_verifies_integrity_and_rejects_tampering() {
        let mut raw = build_test_package(OsVersion::new(0, 2, 1), 0xA1, 0x55);
        let pkg = UpdatePackage::parse_and_verify(&raw).unwrap();
        assert_eq!(pkg.header().version(), OsVersion::new(0, 2, 1));
        assert_eq!(pkg.slot_sectors(), 4);
        assert_eq!(pkg.stage2_sectors(), 2);

        // Flip one byte in slot payload -> SHA-256 mismatch.
        raw[raw.len() - 1] ^= 0x01;
        assert_eq!(
            UpdatePackage::parse_and_verify(&raw).unwrap_err(),
            UpdateFault::PackageIntegrityMismatch
        );
    }

    #[test]
    fn fresh_install_then_ab_slot_updates_preserve_previous_slot_and_badger_store_bytes() {
        // 128-sector disk: LBA 0..33 primary GPT, 34..37 BIOS boot (4), 38..45 Slot A (8),
        // 46..53 Slot B (8), 54..94 badger-store (41), 95..127 backup GPT.
        let layout = GptDiskLayout::compact(128, 4, 8).unwrap();
        let updater = DiskUpdater::with_fresh_layout(layout);
        let mut disk = FakeRamDisk::<128>::new();
        let mut progress = NullUpdateProgress::new();

        // 1. Fresh install v1 -> Slot A active.
        let raw_v1 = build_test_package(OsVersion::new(0, 1, 0), 0x11, 0x55);
        let pkg_v1 = UpdatePackage::parse_and_verify(&raw_v1).unwrap();
        let plan1 = updater.inspect(&mut disk, &pkg_v1).unwrap();
        assert_eq!(plan1.mode(), UpdateMode::FreshInstall);
        assert_eq!(plan1.target_slot(), BootSlot::SlotA);

        let out1 = updater.apply(&mut disk, &pkg_v1, &mut progress).unwrap();
        assert_eq!(out1.mode(), UpdateMode::FreshInstall);
        assert_eq!(out1.active_slot(), BootSlot::SlotA);
        assert_eq!(
            GptTableCodec::detect_installed(&mut disk).unwrap(),
            Some((BootSlot::SlotA, layout))
        );

        // Write sentinel user data into Partition 4 (`badger-store`).
        let store_lba = layout.store_start();
        let sentinel = [0xDEu8; BLOCK_SIZE];
        disk.write_block(BlockId::new(store_lba), &sentinel)
            .unwrap();
        disk.write_block(BlockId::new(store_lba + 1), &[0xADu8; BLOCK_SIZE])
            .unwrap();

        // 2. Update v2 -> detects Slot A active, writes Slot B, flips active -> Slot B.
        let raw_v2 = build_test_package(OsVersion::new(0, 2, 0), 0x22, 0x55);
        let pkg_v2 = UpdatePackage::parse_and_verify(&raw_v2).unwrap();
        let plan2 = updater.inspect(&mut disk, &pkg_v2).unwrap();
        assert_eq!(
            plan2.mode(),
            UpdateMode::SlotUpdate {
                from: BootSlot::SlotA,
                to: BootSlot::SlotB
            }
        );

        let out2 = updater.apply(&mut disk, &pkg_v2, &mut progress).unwrap();
        assert_eq!(out2.active_slot(), BootSlot::SlotB);
        assert_eq!(
            GptTableCodec::detect_installed(&mut disk).unwrap(),
            Some((BootSlot::SlotB, layout))
        );

        // Verify Slot A still holds v1 intact, Slot B holds v2, and badger-store is bit-identical!
        let mut blk = [0u8; BLOCK_SIZE];
        disk.read_block(BlockId::new(layout.slot_start(BootSlot::SlotA)), &mut blk)
            .unwrap();
        assert_eq!(blk, [0x11u8; BLOCK_SIZE]);
        disk.read_block(BlockId::new(layout.slot_start(BootSlot::SlotB)), &mut blk)
            .unwrap();
        assert_eq!(blk, [0x22u8; BLOCK_SIZE]);
        disk.read_block(BlockId::new(store_lba), &mut blk).unwrap();
        assert_eq!(blk, sentinel);
        disk.read_block(BlockId::new(store_lba + 1), &mut blk)
            .unwrap();
        assert_eq!(blk, [0xADu8; BLOCK_SIZE]);

        // 3. Update v3 -> detects Slot B active, writes Slot A, flips active -> Slot A.
        let raw_v3 = build_test_package(OsVersion::new(0, 3, 0), 0x33, 0x55);
        let pkg_v3 = UpdatePackage::parse_and_verify(&raw_v3).unwrap();
        let out3 = updater.apply(&mut disk, &pkg_v3, &mut progress).unwrap();
        assert_eq!(out3.active_slot(), BootSlot::SlotA);
        disk.read_block(BlockId::new(layout.slot_start(BootSlot::SlotA)), &mut blk)
            .unwrap();
        assert_eq!(blk, [0x33u8; BLOCK_SIZE]);
        disk.read_block(BlockId::new(layout.slot_start(BootSlot::SlotB)), &mut blk)
            .unwrap();
        assert_eq!(blk, [0x22u8; BLOCK_SIZE]);
        disk.read_block(BlockId::new(store_lba), &mut blk).unwrap();
        assert_eq!(blk, sentinel);
    }

    #[test]
    fn readback_corruption_or_mid_write_power_loss_keeps_active_slot_intact_and_backup_gpt_recovers(
    ) {
        let layout = GptDiskLayout::compact(128, 4, 8).unwrap();
        let updater = DiskUpdater::with_fresh_layout(layout);
        let mut base = FakeRamDisk::<128>::new();
        let mut progress = NullUpdateProgress::new();

        let raw_v1 = build_test_package(OsVersion::new(0, 1, 0), 0x11, 0x55);
        let pkg_v1 = UpdatePackage::parse_and_verify(&raw_v1).unwrap();
        updater.apply(&mut base, &pkg_v1, &mut progress).unwrap();

        // Case 1: Readback corruption in Slot B aborts before flipping GPT -> Slot A stays active.
        let raw_v2 = build_test_package(OsVersion::new(0, 2, 0), 0x22, 0x55);
        let pkg_v2 = UpdatePackage::parse_and_verify(&raw_v2).unwrap();
        let mut corrupt_disk = CorruptingReadDevice::new(base);
        corrupt_disk.corrupt_read_lba = Some(layout.slot_start(BootSlot::SlotB) + 1);
        assert_eq!(
            updater.apply(&mut corrupt_disk, &pkg_v2, &mut progress),
            Err(UpdateFault::ReadbackVerificationFailed)
        );
        corrupt_disk.corrupt_read_lba = None;
        assert_eq!(
            GptTableCodec::detect_installed(&mut corrupt_disk).unwrap(),
            Some((BootSlot::SlotA, layout))
        );

        // Case 2: Mid-write I/O fault (simulated power loss after 2 sectors) keeps Slot A active.
        corrupt_disk.fail_write_after = Some(2);
        corrupt_disk.writes = 0;
        assert_eq!(
            updater.apply(&mut corrupt_disk, &pkg_v2, &mut progress),
            Err(UpdateFault::Device(DeviceFault::IoError))
        );
        corrupt_disk.fail_write_after = None;
        assert_eq!(
            GptTableCodec::detect_installed(&mut corrupt_disk).unwrap(),
            Some((BootSlot::SlotA, layout))
        );

        // Case 3: Corrupted Primary GPT header falls back cleanly to Backup GPT header.
        corrupt_disk
            .write_block(BlockId::new(1), &[0u8; BLOCK_SIZE])
            .unwrap();
        assert_eq!(
            GptTableCodec::detect_installed(&mut corrupt_disk).unwrap(),
            Some((BootSlot::SlotA, layout))
        );
    }

    #[test]
    fn apply_paged_uses_4kib_page_dma_batches_with_512b_tail_fallback() {
        struct PageCountingDisk<const N: usize> {
            inner: FakeRamDisk<N>,
            page_reads: usize,
            page_writes: usize,
            slot_sector_reads: usize,
            slot_sector_writes: usize,
            slot_lba_range: (u64, u64),
        }

        impl<const N: usize> PageCountingDisk<N> {
            fn new(slot_start: u64, slot_len: u64) -> Self {
                Self {
                    inner: FakeRamDisk::new(),
                    page_reads: 0,
                    page_writes: 0,
                    slot_sector_reads: 0,
                    slot_sector_writes: 0,
                    slot_lba_range: (slot_start, slot_start + slot_len),
                }
            }
        }

        impl<const N: usize> BlockDevice for PageCountingDisk<N> {
            fn block_count(&self) -> u64 {
                self.inner.block_count()
            }

            fn read_block(
                &mut self,
                id: BlockId,
                buf: &mut [u8; BLOCK_SIZE],
            ) -> Result<(), DeviceFault> {
                if id.raw() >= self.slot_lba_range.0 && id.raw() < self.slot_lba_range.1 {
                    self.slot_sector_reads += 1;
                }
                self.inner.read_block(id, buf)
            }

            fn write_block(
                &mut self,
                id: BlockId,
                buf: &[u8; BLOCK_SIZE],
            ) -> Result<(), DeviceFault> {
                if id.raw() >= self.slot_lba_range.0 && id.raw() < self.slot_lba_range.1 {
                    self.slot_sector_writes += 1;
                }
                self.inner.write_block(id, buf)
            }

            fn flush(&mut self) -> Result<(), DeviceFault> {
                self.inner.flush()
            }
        }

        impl<const N: usize> PageBlockDevice for PageCountingDisk<N> {
            fn read_page(
                &mut self,
                start: BlockId,
                buf: &mut [u8; UPDATE_PAGE_BYTES],
            ) -> Result<(), DeviceFault> {
                self.page_reads += 1;
                let (sectors, _) = buf.as_chunks_mut::<GPT_SECTOR_BYTES>();
                for (i, sec) in sectors.iter_mut().enumerate() {
                    self.inner
                        .read_block(BlockId::new(start.raw() + i as u64), sec)?;
                }
                Ok(())
            }

            fn write_page(
                &mut self,
                start: BlockId,
                buf: &[u8; UPDATE_PAGE_BYTES],
            ) -> Result<(), DeviceFault> {
                self.page_writes += 1;
                let (sectors, _) = buf.as_chunks::<GPT_SECTOR_BYTES>();
                for (i, sec) in sectors.iter().enumerate() {
                    self.inner
                        .write_block(BlockId::new(start.raw() + i as u64), sec)?;
                }
                Ok(())
            }
        }

        // 19 sectors = 2 full 4 KiB pages (16 sectors) + 3 trailing 512-byte fallback sectors.
        let layout = GptDiskLayout::compact(256, 4, 24).unwrap();
        let updater = DiskUpdater::with_fresh_layout(layout);
        let mbr = [0x90u8; MBR_BOOTCODE_BYTES];
        let stage2 = [0x5Au8; 1024];
        let mut slot_img = [0u8; 19 * GPT_SECTOR_BYTES];
        for (i, byte) in slot_img.iter_mut().enumerate() {
            *byte = (i.wrapping_mul(31) ^ 0xA5) as u8;
        }
        let enc = UpdatePackageEncoder::new(OsVersion::new(0, 3, 0), &mbr, &stage2, &slot_img);
        let mut raw_pkg = [0u8; 23 * GPT_SECTOR_BYTES];
        let encoded_len = enc.encode_into(&mut raw_pkg).unwrap();
        let pkg = UpdatePackage::parse_and_verify(&raw_pkg[..encoded_len]).unwrap();

        let mut disk =
            PageCountingDisk::<256>::new(layout.slot_start(BootSlot::SlotA), layout.slot_sectors());
        let mut progress = NullUpdateProgress::new();
        let out = updater.apply_paged(&mut disk, &pkg, &mut progress).unwrap();
        assert_eq!(out.active_slot(), BootSlot::SlotA);
        assert_eq!(out.verified_slot_hash(), pkg.header().slot_hash());
        // 19 sectors = 2 page DMA ops + 3 tail 512-byte ops (for both write and verify).
        assert_eq!(disk.page_writes, 2);
        assert_eq!(disk.slot_sector_writes, 3);
        assert_eq!(disk.page_reads, 2);
        assert_eq!(disk.slot_sector_reads, 3);
    }
}
