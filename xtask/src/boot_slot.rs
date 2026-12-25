//! Host-side FAT32 boot-slot image builder (with VFAT LFN support), Limine GPT BIOS Stage 1/2
//! extractor, and verified [`UpdatePackage`] assembly for the Badger OS USB-to-SATA A/B updater.
//!
//! Keeps all `FAT32` formatting strictly at the outer build boundary (`G5`, `R12`): the running
//! Badger OS kernel and updater never parse or mutate FAT32 structures—they write and verify the
//! resulting immutable slot image as a raw SHA-256-checked block stream.

use std::ffi::OsString;
use std::fs;
use std::path::Path;

use badger_store::{BlockDevice, BlockId, DeviceFault, BLOCK_SIZE};
use badger_x86_64::{
    GptDiskLayout, GptTableCodec, OsVersion, UpdatePackage, UpdatePackageEncoder, FAT32_BOOT_SIG,
    FAT32_MIN_CLUSTERS, MBR_BOOTCODE_BYTES, SECTOR_BYTES, SLOT_A_UUID_STR, SLOT_B_UUID_STR,
    STANDARD_BIOS_BOOT_START_LBA, STANDARD_BOOT_SLOT_SECTORS,
};

use crate::task::{DynamicProcess, Task};

const RESERVED_SECTORS: usize = 32;
const NUM_FATS: usize = 2;
const BACKUP_BOOT_SECTOR: usize = 6;
const FAT32_ENTRIES_PER_SECTOR: usize = SECTOR_BYTES / 4;
const ATTR_DIRECTORY: u8 = 0x10;
const ATTR_ARCHIVE: u8 = 0x20;
const ATTR_LFN: u8 = 0x0F;
const COMPACT_MIN_CLUSTERS: usize = 64;

/// Relative output path of the verified Badger OS USB update package (`badger-update.bin`).
pub const EEEPC_UPDATE_PKG_REL_PATH: &str = "target/badger-eeepc-update.bin";

/// Renders the installed GPT A/B `limine.conf` placed inside every boot slot image.
///
/// The default entry always boots the active GPT slot via `boot():/...`; the two fallback entries
/// allow manual selection of Slot A or Slot B via their deterministic GPT partition UUIDs.
#[must_use]
pub fn render_installed_limine_conf() -> String {
    format!(
        "timeout: 2\n\n\
         /Badger OS (Asus Eee PC 1015PX - x86_64)\n\
             protocol: limine\n\
             path: boot():/boot/badger-limine-x86_64.elf\n\
             resolution: 1024x600x32\n\n\
         /Badger OS (Fallback - Slot A)\n\
             protocol: limine\n\
             path: uuid({SLOT_A_UUID_STR}):/boot/badger-limine-x86_64.elf\n\
             resolution: 1024x600x32\n\n\
         /Badger OS (Fallback - Slot B)\n\
             protocol: limine\n\
             path: uuid({SLOT_B_UUID_STR}):/boot/badger-limine-x86_64.elf\n\
             resolution: 1024x600x32\n"
    )
}

/// Pure-Rust FAT32 boot-slot partition image builder placing Limine BIOS + UEFI assets and the
/// Badger OS higher-half ELF64 kernel into a spec-compliant FAT32 filesystem (1 sector/cluster,
/// VFAT Long File Names) with zero external host tools.
pub struct Fat32BootSlotBuilder<'a> {
    kernel_elf: &'a [u8],
    limine_bios_sys: &'a [u8],
    limine_conf: &'a [u8],
    uefi_bootx64: Option<&'a [u8]>,
    min_data_clusters: usize,
}

impl<'a> Fat32BootSlotBuilder<'a> {
    /// Primary code-free constructor using standard FAT32 minimum cluster geometry (`>= 65_525`).
    #[must_use]
    pub const fn new(
        kernel_elf: &'a [u8],
        limine_bios_sys: &'a [u8],
        limine_conf: &'a [u8],
        uefi_bootx64: Option<&'a [u8]>,
    ) -> Self {
        Self {
            kernel_elf,
            limine_bios_sys,
            limine_conf,
            uefi_bootx64,
            min_data_clusters: FAT32_MIN_CLUSTERS,
        }
    }

    /// Compact geometry constructor for fast unit tests (never used for real hardware images).
    #[must_use]
    pub const fn compact(
        kernel_elf: &'a [u8],
        limine_bios_sys: &'a [u8],
        limine_conf: &'a [u8],
        uefi_bootx64: Option<&'a [u8]>,
    ) -> Self {
        Self {
            kernel_elf,
            limine_bios_sys,
            limine_conf,
            uefi_bootx64,
            min_data_clusters: COMPACT_MIN_CLUSTERS,
        }
    }

    /// Builds and returns the complete 512-byte-aligned FAT32 boot-slot partition image.
    pub fn build(&self) -> Result<Vec<u8>, String> {
        if self.kernel_elf.is_empty()
            || self.limine_bios_sys.is_empty()
            || self.limine_conf.is_empty()
        {
            return Err("FAT32 boot slot inputs must be non-empty".to_owned());
        }

        let kernel_clusters = self.kernel_elf.len().div_ceil(SECTOR_BYTES);
        let sys_clusters = self.limine_bios_sys.len().div_ceil(SECTOR_BYTES);
        let conf_clusters = self.limine_conf.len().div_ceil(SECTOR_BYTES);
        let uefi_clusters = self
            .uefi_bootx64
            .map_or(0, |b| b.len().div_ceil(SECTOR_BYTES));

        // Directory clusters: 2=/, 3=/boot, 4=/boot/limine, 5=/EFI, 6=/EFI/BOOT (5 dirs).
        let dir_clusters = 5usize;
        let used_clusters =
            dir_clusters + kernel_clusters + sys_clusters + conf_clusters + uefi_clusters;
        let data_clusters = used_clusters.max(self.min_data_clusters);
        let sectors_per_fat = (2 + data_clusters).div_ceil(FAT32_ENTRIES_PER_SECTOR);
        let data_start_sector = RESERVED_SECTORS + (NUM_FATS * sectors_per_fat);
        let total_sectors = data_start_sector + data_clusters;

        if (total_sectors as u64) > STANDARD_BOOT_SLOT_SECTORS {
            return Err(format!(
                "FAT32 boot slot ({total_sectors} sectors) exceeds {STANDARD_BOOT_SLOT_SECTORS}-sector A/B slot capacity"
            ));
        }

        let mut out = vec![0u8; total_sectors * SECTOR_BYTES];

        // Sector 0: FAT32 BPB (`BPB_HiddSec = 0` for partition-relative GPT volume).
        out[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
        out[3..11].copy_from_slice(b"BADGEROS");
        out[11..13].copy_from_slice(&(SECTOR_BYTES as u16).to_le_bytes());
        out[13] = 1; // 1 sector per cluster (512 bytes)
        out[14..16].copy_from_slice(&(RESERVED_SECTORS as u16).to_le_bytes());
        out[16] = NUM_FATS as u8;
        out[21] = 0xF8;
        out[24..26].copy_from_slice(&63u16.to_le_bytes());
        out[26..28].copy_from_slice(&255u16.to_le_bytes());
        out[32..36].copy_from_slice(&(total_sectors as u32).to_le_bytes());
        out[36..40].copy_from_slice(&(sectors_per_fat as u32).to_le_bytes());
        out[44..48].copy_from_slice(&2u32.to_le_bytes()); // Root cluster = 2
        out[48..50].copy_from_slice(&1u16.to_le_bytes()); // FSInfo sector = 1
        out[50..52].copy_from_slice(&(BACKUP_BOOT_SECTOR as u16).to_le_bytes());
        out[64] = 0x80;
        out[66] = 0x29;
        out[67..71].copy_from_slice(&0xBADC_05ABu32.to_le_bytes());
        out[71..82].copy_from_slice(b"BADGER_BOOT");
        out[82..90].copy_from_slice(b"FAT32   ");
        out[510..512].copy_from_slice(&FAT32_BOOT_SIG);

        // Sector 1: FSInfo.
        let fsinfo = SECTOR_BYTES;
        out[fsinfo..fsinfo + 4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
        out[fsinfo + 484..fsinfo + 488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
        out[fsinfo + 488..fsinfo + 492].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        out[fsinfo + 492..fsinfo + 496].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        out[fsinfo + 510..fsinfo + 512].copy_from_slice(&FAT32_BOOT_SIG);

        // Backup boot sector at sector 6.
        let backup = BACKUP_BOOT_SECTOR * SECTOR_BYTES;
        let (head, tail) = out.split_at_mut(backup);
        tail[..SECTOR_BYTES].copy_from_slice(&head[..SECTOR_BYTES]);

        // Cluster layout:
        //   2 = `/`
        //   3 = `/boot`
        //   4 = `/boot/limine`
        //   5 = `/EFI`
        //   6 = `/EFI/BOOT`
        //   7.. = file payloads
        let kernel_start = 7u32;
        let sys_start = kernel_start + kernel_clusters as u32;
        let conf_start = sys_start + sys_clusters as u32;
        let uefi_start = conf_start + conf_clusters as u32;

        // Populate FAT #1 and FAT #2.
        for fat_idx in 0..NUM_FATS {
            let fat_base = (RESERVED_SECTORS + fat_idx * sectors_per_fat) * SECTOR_BYTES;
            set_fat(&mut out, fat_base, 0, 0x0FFF_FFF8);
            set_fat(&mut out, fat_base, 1, 0x0FFF_FFFF);
            for dir_cluster in 2..=6 {
                set_fat(&mut out, fat_base, dir_cluster, 0x0FFF_FFFF);
            }
            write_fat_chain(&mut out, fat_base, kernel_start as usize, kernel_clusters);
            write_fat_chain(&mut out, fat_base, sys_start as usize, sys_clusters);
            write_fat_chain(&mut out, fat_base, conf_start as usize, conf_clusters);
            if uefi_clusters > 0 {
                write_fat_chain(&mut out, fat_base, uefi_start as usize, uefi_clusters);
            }
        }

        // Directory cluster 2 (`/`): `boot`, `EFI`.
        let mut root_dir = DirSectorWriter::new(&mut out, cluster_offset(data_start_sector, 2));
        root_dir.add_sfn(*b"BOOT       ", ATTR_DIRECTORY, 3, 0)?;
        root_dir.add_sfn(*b"EFI        ", ATTR_DIRECTORY, 5, 0)?;

        // Directory cluster 3 (`/boot`): `.`, `..`, `limine`, `badger-limine-x86_64.elf`.
        let mut boot_dir = DirSectorWriter::new(&mut out, cluster_offset(data_start_sector, 3));
        boot_dir.add_sfn(*b".          ", ATTR_DIRECTORY, 3, 0)?;
        boot_dir.add_sfn(*b"..         ", ATTR_DIRECTORY, 0, 0)?;
        boot_dir.add_sfn(*b"LIMINE     ", ATTR_DIRECTORY, 4, 0)?;
        boot_dir.add_lfn_file(
            "badger-limine-x86_64.elf",
            *b"BADGER~1ELF",
            kernel_start,
            self.kernel_elf.len() as u32,
        )?;

        // Directory cluster 4 (`/boot/limine`): `.`, `..`, `limine-bios.sys`, `limine.conf`.
        let mut limine_dir = DirSectorWriter::new(&mut out, cluster_offset(data_start_sector, 4));
        limine_dir.add_sfn(*b".          ", ATTR_DIRECTORY, 4, 0)?;
        limine_dir.add_sfn(*b"..         ", ATTR_DIRECTORY, 3, 0)?;
        limine_dir.add_lfn_file(
            "limine-bios.sys",
            *b"LIMINE~1SYS",
            sys_start,
            self.limine_bios_sys.len() as u32,
        )?;
        limine_dir.add_lfn_file(
            "limine.conf",
            *b"LIMINE~1CON",
            conf_start,
            self.limine_conf.len() as u32,
        )?;

        // Directory cluster 5 (`/EFI`): `.`, `..`, `BOOT`.
        let mut efi_dir = DirSectorWriter::new(&mut out, cluster_offset(data_start_sector, 5));
        efi_dir.add_sfn(*b".          ", ATTR_DIRECTORY, 5, 0)?;
        efi_dir.add_sfn(*b"..         ", ATTR_DIRECTORY, 0, 0)?;
        efi_dir.add_sfn(*b"BOOT       ", ATTR_DIRECTORY, 6, 0)?;

        // Directory cluster 6 (`/EFI/BOOT`): `.`, `..`, optional `BOOTX64.EFI`.
        let mut efi_boot_dir = DirSectorWriter::new(&mut out, cluster_offset(data_start_sector, 6));
        efi_boot_dir.add_sfn(*b".          ", ATTR_DIRECTORY, 6, 0)?;
        efi_boot_dir.add_sfn(*b"..         ", ATTR_DIRECTORY, 5, 0)?;
        if let Some(uefi_bytes) = self.uefi_bootx64 {
            if !uefi_bytes.is_empty() {
                efi_boot_dir.add_sfn(
                    *b"BOOTX64 EFI",
                    ATTR_ARCHIVE,
                    uefi_start,
                    uefi_bytes.len() as u32,
                )?;
            }
        }

        // Write file payloads at their cluster chains.
        let k_off = cluster_offset(data_start_sector, kernel_start as usize);
        out[k_off..k_off + self.kernel_elf.len()].copy_from_slice(self.kernel_elf);
        let s_off = cluster_offset(data_start_sector, sys_start as usize);
        out[s_off..s_off + self.limine_bios_sys.len()].copy_from_slice(self.limine_bios_sys);
        let c_off = cluster_offset(data_start_sector, conf_start as usize);
        out[c_off..c_off + self.limine_conf.len()].copy_from_slice(self.limine_conf);
        if let Some(uefi_bytes) = self.uefi_bootx64 {
            if !uefi_bytes.is_empty() {
                let u_off = cluster_offset(data_start_sector, uefi_start as usize);
                out[u_off..u_off + uefi_bytes.len()].copy_from_slice(uefi_bytes);
            }
        }

        Ok(out)
    }
}

/// Extracted disk-size-independent Limine BIOS Stage 1 MBR bootcode + Stage 2 sectors for a GPT
/// disk whose Partition 1 (BIOS Boot Partition) starts at `STANDARD_BIOS_BOOT_START_LBA` (`2048`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedLimineStages {
    mbr_bootcode: [u8; MBR_BOOTCODE_BYTES],
    stage2: Vec<u8>,
}

impl ExtractedLimineStages {
    /// 440-byte Limine Stage 1 MBR bootcode with Stage 2 offsets patched to LBA `2048`.
    #[must_use]
    pub const fn mbr_bootcode(&self) -> &[u8; MBR_BOOTCODE_BYTES] {
        &self.mbr_bootcode
    }

    /// Exact Limine BIOS Stage 2 bytes to write at Partition 1 (`LBA 2048`).
    #[must_use]
    pub fn stage2(&self) -> &[u8] {
        &self.stage2
    }
}

/// Runs `limine bios-install <gpt-template> 1` on a temporary 4 MiB GPT template image and
/// extracts the exact Stage 1 MBR bootcode and Stage 2 partition payload.
pub struct LimineBiosStageExtractor<'a> {
    workspace: &'a Path,
    limine_cli: &'a Path,
}

impl<'a> LimineBiosStageExtractor<'a> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(workspace: &'a Path, limine_cli: &'a Path) -> Self {
        Self {
            workspace,
            limine_cli,
        }
    }

    /// Executes `limine bios-install <template> 1` and verifies the extracted Stage 2 geometry.
    pub fn extract(&self) -> Result<ExtractedLimineStages, String> {
        let layout = GptDiskLayout::bios_install_template();
        let mut mem_disk = VecBlockDevice::new(layout.total_sectors());
        GptTableCodec::write_bios_install_template(&mut mem_disk, layout)
            .map_err(|err| format!("failed to build GPT bios-install template: {err}"))?;

        let template_path = self.workspace.join("target").join("eeepc-gpt-template.img");
        if let Some(parent) = template_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create template parent dir: {err}"))?;
        }
        fs::write(&template_path, mem_disk.bytes())
            .map_err(|err| format!("failed to write GPT template image: {err}"))?;

        let cli_program = self.limine_cli.to_string_lossy().into_owned();
        let args = vec![
            OsString::from("bios-install"),
            template_path.as_os_str().to_os_string(),
            OsString::from("1"),
        ];
        DynamicProcess::new(self.workspace, &cli_program, args).perform()?;

        let patched = fs::read(&template_path)
            .map_err(|err| format!("failed to read patched GPT template: {err}"))?;
        let _ = fs::remove_file(&template_path);

        parse_patched_limine_gpt(&patched)
    }
}

/// Parses and validates Limine's patched Stage 1 (`0x1a4..0x1b8`) and Stage 2 bytes inside
/// Partition 1 (`STANDARD_BIOS_BOOT_START_LBA`).
pub fn parse_patched_limine_gpt(patched: &[u8]) -> Result<ExtractedLimineStages, String> {
    if patched.len() < (STANDARD_BIOS_BOOT_START_LBA as usize + 128) * SECTOR_BYTES {
        return Err("patched GPT template is unexpectedly small".to_owned());
    }
    let stage2_size_a = u16::from_le_bytes([patched[0x1a4], patched[0x1a5]]) as u64;
    let stage2_size_b = u16::from_le_bytes([patched[0x1a6], patched[0x1a7]]) as u64;
    let stage2_loc_a = u64::from_le_bytes(patched[0x1a8..0x1b0].try_into().unwrap());
    let stage2_loc_b = u64::from_le_bytes(patched[0x1b0..0x1b8].try_into().unwrap());

    let expected_loc_a = STANDARD_BIOS_BOOT_START_LBA * (SECTOR_BYTES as u64);
    if stage2_loc_a != expected_loc_a || stage2_size_a == 0 {
        return Err(format!(
            "unexpected Limine Stage 2 location {stage2_loc_a:#x} (expected {expected_loc_a:#x})"
        ));
    }
    if stage2_loc_b < stage2_loc_a + stage2_size_a {
        return Err("Limine Stage 2 halves overlap".to_owned());
    }
    let stage2_end = stage2_loc_b + stage2_size_b;
    let total_stage2_bytes = (stage2_end - stage2_loc_a) as usize;
    if total_stage2_bytes > 1024 * 1024 || (stage2_end as usize) > patched.len() {
        return Err("Limine Stage 2 exceeds 1 MiB BIOS Boot Partition".to_owned());
    }

    let mut mbr_bootcode = [0u8; MBR_BOOTCODE_BYTES];
    mbr_bootcode.copy_from_slice(&patched[0..MBR_BOOTCODE_BYTES]);
    let stage2 = patched[stage2_loc_a as usize..stage2_end as usize].to_vec();

    Ok(ExtractedLimineStages {
        mbr_bootcode,
        stage2,
    })
}

/// Assembles and self-verifies a complete Badger OS USB update package (`badger-update.bin`).
pub fn build_verified_update_package(
    version: OsVersion,
    stages: &ExtractedLimineStages,
    slot_image: &[u8],
) -> Result<Vec<u8>, String> {
    let encoder =
        UpdatePackageEncoder::new(version, stages.mbr_bootcode(), stages.stage2(), slot_image);
    let mut bytes = vec![0u8; encoder.encoded_bytes()];
    encoder
        .encode_into(&mut bytes)
        .map_err(|err| format!("failed to encode update package: {err}"))?;
    // Self-verify round-trip before writing onto USB media.
    UpdatePackage::parse_and_verify(&bytes)
        .map_err(|err| format!("self-verification of update package failed: {err}"))?;
    Ok(bytes)
}

/// In-memory `Vec<u8>` [`BlockDevice`] used on the host by `xtask` to build GPT templates.
pub struct VecBlockDevice {
    data: Vec<u8>,
    blocks: u64,
}

impl VecBlockDevice {
    /// Primary constructor allocating a zeroed `blocks * 512`-byte disk image.
    #[must_use]
    pub fn new(blocks: u64) -> Self {
        Self {
            data: vec![0u8; (blocks as usize) * BLOCK_SIZE],
            blocks,
        }
    }

    /// Borrows the raw disk image bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }
}

impl BlockDevice for VecBlockDevice {
    fn block_count(&self) -> u64 {
        self.blocks
    }

    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        if id.raw() >= self.blocks {
            return Err(DeviceFault::OutOfBounds {
                block: id,
                limit: self.blocks,
            });
        }
        let off = (id.raw() as usize) * BLOCK_SIZE;
        buf.copy_from_slice(&self.data[off..off + BLOCK_SIZE]);
        Ok(())
    }

    fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        if id.raw() >= self.blocks {
            return Err(DeviceFault::OutOfBounds {
                block: id,
                limit: self.blocks,
            });
        }
        let off = (id.raw() as usize) * BLOCK_SIZE;
        self.data[off..off + BLOCK_SIZE].copy_from_slice(buf);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        Ok(())
    }
}

fn cluster_offset(data_start_sector: usize, cluster: usize) -> usize {
    (data_start_sector + (cluster - 2)) * SECTOR_BYTES
}

fn set_fat(out: &mut [u8], fat_base: usize, cluster: usize, value: u32) {
    let off = fat_base + cluster * 4;
    out[off..off + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_fat_chain(out: &mut [u8], fat_base: usize, start_cluster: usize, count: usize) {
    for i in 0..count {
        let cur = start_cluster + i;
        let next = if i + 1 < count {
            (cur + 1) as u32
        } else {
            0x0FFF_FFFF
        };
        set_fat(out, fat_base, cur, next);
    }
}

fn lfn_checksum(short_name: &[u8; 11]) -> u8 {
    let mut sum = 0u8;
    for &b in short_name {
        sum = sum.rotate_right(1).wrapping_add(b);
    }
    sum
}

/// Cursor emitting 32-byte FAT32 directory entries (8.3 + VFAT LFN) into a single 512-byte cluster.
struct DirSectorWriter<'a> {
    out: &'a mut [u8],
    base: usize,
    slot: usize,
}

impl<'a> DirSectorWriter<'a> {
    fn new(out: &'a mut [u8], base: usize) -> Self {
        Self { out, base, slot: 0 }
    }

    fn add_sfn(
        &mut self,
        name_8_3: [u8; 11],
        attr: u8,
        first_cluster: u32,
        file_size: u32,
    ) -> Result<(), String> {
        if self.slot >= 16 {
            return Err("FAT32 single-sector directory overflow".to_owned());
        }
        let off = self.base + self.slot * 32;
        self.out[off..off + 11].copy_from_slice(&name_8_3);
        self.out[off + 11] = attr;
        self.out[off + 20..off + 22].copy_from_slice(&((first_cluster >> 16) as u16).to_le_bytes());
        self.out[off + 26..off + 28].copy_from_slice(&(first_cluster as u16).to_le_bytes());
        self.out[off + 28..off + 32].copy_from_slice(&file_size.to_le_bytes());
        self.slot += 1;
        Ok(())
    }

    fn add_lfn_file(
        &mut self,
        long_name: &str,
        short_name: [u8; 11],
        first_cluster: u32,
        file_size: u32,
    ) -> Result<(), String> {
        let utf16: Vec<u16> = long_name.encode_utf16().collect();
        let entry_count = utf16.len().div_ceil(13).max(1);
        let checksum = lfn_checksum(&short_name);

        // VFAT LFN entries are stored in reverse order (`entry_count | 0x40` down to `1`).
        for idx in (0..entry_count).rev() {
            if self.slot >= 16 {
                return Err("FAT32 single-sector directory overflow during LFN".to_owned());
            }
            let off = self.base + self.slot * 32;
            let seq = (idx as u8) + 1;
            self.out[off] = if idx + 1 == entry_count {
                seq | 0x40
            } else {
                seq
            };
            self.out[off + 11] = ATTR_LFN;
            self.out[off + 12] = 0;
            self.out[off + 13] = checksum;
            self.out[off + 26] = 0;
            self.out[off + 27] = 0;

            let mut chars = [0xFFFFu16; 13];
            let start = idx * 13;
            for (j, slot_ch) in chars.iter_mut().enumerate() {
                let pos = start + j;
                if pos < utf16.len() {
                    *slot_ch = utf16[pos];
                } else if pos == utf16.len() {
                    *slot_ch = 0x0000;
                }
            }
            for (j, ch) in chars[0..5].iter().enumerate() {
                self.out[off + 1 + j * 2..off + 3 + j * 2].copy_from_slice(&ch.to_le_bytes());
            }
            for (j, ch) in chars[5..11].iter().enumerate() {
                self.out[off + 14 + j * 2..off + 16 + j * 2].copy_from_slice(&ch.to_le_bytes());
            }
            for (j, ch) in chars[11..13].iter().enumerate() {
                self.out[off + 28 + j * 2..off + 30 + j * 2].copy_from_slice(&ch.to_le_bytes());
            }
            self.slot += 1;
        }

        self.add_sfn(short_name, ATTR_ARCHIVE, first_cluster, file_size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use badger_x86_64::{BootSlot, DiskUpdater, NullUpdateProgress, UpdateMode};

    #[test]
    fn fat32_boot_slot_builder_encodes_vfat_lfn_limine_and_uefi_assets() {
        let kernel = vec![0x7Fu8; 2048];
        let bios_sys = vec![0xB1u8; 1024];
        let conf = render_installed_limine_conf();
        let uefi = vec![0x4Du8; 512];

        let img = Fat32BootSlotBuilder::compact(&kernel, &bios_sys, conf.as_bytes(), Some(&uefi))
            .build()
            .unwrap();
        assert_eq!(img.len() % SECTOR_BYTES, 0);
        assert_eq!(&img[82..90], b"FAT32   ");
        assert_eq!(&img[510..512], &FAT32_BOOT_SIG);
        // Verify backup boot sector matches primary boot sector.
        let backup = BACKUP_BOOT_SECTOR * SECTOR_BYTES;
        assert_eq!(&img[..SECTOR_BYTES], &img[backup..backup + SECTOR_BYTES]);
        // Verify VFAT LFN short names are inscribed cleanly.
        assert!(img.windows(11).any(|w| w == b"BADGER~1ELF"));
        assert!(img.windows(11).any(|w| w == b"LIMINE~1SYS"));
        assert!(img.windows(11).any(|w| w == b"LIMINE~1CON"));
        assert!(img.windows(11).any(|w| w == b"BOOTX64 EFI"));
    }

    #[test]
    fn installed_limine_conf_contains_active_boot_and_slot_a_b_uuid_fallbacks() {
        let conf = render_installed_limine_conf();
        assert!(conf.contains("path: boot():/boot/badger-limine-x86_64.elf"));
        assert!(conf.contains(&format!(
            "uuid({SLOT_A_UUID_STR}):/boot/badger-limine-x86_64.elf"
        )));
        assert!(conf.contains(&format!(
            "uuid({SLOT_B_UUID_STR}):/boot/badger-limine-x86_64.elf"
        )));
        assert!(
            !conf.contains("live-demo"),
            "installed GPT boot slots must boot in persistent mode, never live-demo"
        );
    }

    #[test]
    fn real_limine_cli_patches_gpt_bios_boot_template_when_cached() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let limine_cli = workspace.join("target").join("limine").join("limine");
        if !limine_cli.exists() {
            return;
        }
        let stages = LimineBiosStageExtractor::new(workspace, &limine_cli)
            .extract()
            .unwrap();
        assert!(!stages.stage2().is_empty());
        assert!(stages.stage2().len() < 512 * 1024);

        let kernel = vec![0x7Fu8; 2048];
        let bios_sys = vec![0xB1u8; 1024];
        let conf = render_installed_limine_conf();
        let slot = Fat32BootSlotBuilder::compact(&kernel, &bios_sys, conf.as_bytes(), None)
            .build()
            .unwrap();
        let pkg_bytes =
            build_verified_update_package(OsVersion::new(0, 1, 0), &stages, &slot).unwrap();
        let pkg = UpdatePackage::parse_and_verify(&pkg_bytes).unwrap();

        // Install onto an in-memory disk and verify A -> B update works cleanly!
        let layout = GptDiskLayout::compact(2048, 256, 256).unwrap();
        let updater = DiskUpdater::with_fresh_layout(layout);
        let mut disk = VecBlockDevice::new(2048);
        let mut progress = NullUpdateProgress::new();
        let out1 = updater.apply(&mut disk, &pkg, &mut progress).unwrap();
        assert_eq!(out1.mode(), UpdateMode::FreshInstall);
        assert_eq!(out1.active_slot(), BootSlot::SlotA);

        let out2 = updater.apply(&mut disk, &pkg, &mut progress).unwrap();
        assert_eq!(
            out2.mode(),
            UpdateMode::SlotUpdate {
                from: BootSlot::SlotA,
                to: BootSlot::SlotB
            }
        );
        assert_eq!(out2.active_slot(), BootSlot::SlotB);
    }
}
