//! Dynamic ELF64 (`ET_DYN` PIE and `ET_EXEC`) parser, validator, relative relocator,
//! and `PT_GNU_RELRO` freezer for `badger-loader`.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap. Enforces:
//! - Little-endian 64-bit ELF (`ELFCLASS64`, `ELFDATA2LSB`)
//! - Strict `W^X` across all `PT_LOAD` segments (`PF_W | PF_X` rejected)
//! - Non-overlapping 4 KiB virtual pages inside user VA bounds (`[4 KiB .. 256 TiB)`)
//! - Entry point (`e_entry`) residing inside a `ReadExecute` segment
//! - `PT_DYNAMIC` parsing (`DT_RELA`, `DT_RELASZ`, `DT_RELAENT`, `DT_FLAGS_1`)
//! - Relative relocations (`R_AARCH64_RELATIVE`, `R_RISCV_RELATIVE`, `R_X86_64_RELATIVE`)
//!   strictly targeting writable `PT_LOAD` segments (never `RX` code pages)
//! - `PT_GNU_RELRO` read-only freeze after relocation

use core::fmt;

/// Page size in bytes (4 KiB).
pub const PAGE_BYTES: u64 = 4096;

/// Upper bound of user-space canonical virtual address range (`256 TiB`).
pub const USER_VA_LIMIT: u64 = 0x0001_0000_0000_0000;

/// Maximum `PT_LOAD` segments tracked in a single [`DynamicElf`].
pub const MAX_LOAD_SEGMENTS: usize = 8;

/// Default page capacity of [`FkPageCanvas`].
pub const DEFAULT_CANVAS_PAGES: usize = 64;

const ELF_MAGIC: [u8; 4] = *b"\x7fELF";
const ELF_CLASS_64: u8 = 2;
const ELF_DATA_LSB: u8 = 1;
const ELF_VERSION_CURRENT: u8 = 1;
const ELF_TYPE_EXEC: u16 = 2;
const ELF_TYPE_DYN: u16 = 3;
const ELF_HEADER_BYTES: usize = 64;
const ELF_PHDR_BYTES: usize = 56;
const ELF_DYN_ENTRY_BYTES: usize = 16;
const ELF_RELA_ENTRY_BYTES: usize = 24;

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_GNU_RELRO: u32 = 0x6474_e552;

const PF_X: u32 = 1 << 0;
const PF_W: u32 = 1 << 1;
const PF_R: u32 = 1 << 2;

const DT_NULL: u64 = 0;
const DT_RELA: u64 = 7;
const DT_RELASZ: u64 = 8;
const DT_RELAENT: u64 = 9;
const DT_FLAGS_1: u64 = 0x6fff_fffb;
const DF_1_PIE: u64 = 0x0800_0000;

const R_AARCH64_RELATIVE: u32 = 1027;
const R_RISCV_RELATIVE: u32 = 3;
const R_X86_64_RELATIVE: u32 = 8;

/// Typed failure emitted while parsing, validating, or relocating a dynamic ELF64 image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfFault {
    /// Image slice is shorter than required header, program header, or table bounds.
    Truncated,
    /// Leading 4 bytes are not `\x7fELF`.
    InvalidMagic,
    /// ELF class is not 64-bit (`ELFCLASS64`).
    UnsupportedClass,
    /// ELF byte order is not little-endian (`ELFDATA2LSB`).
    UnsupportedEndian,
    /// ELF type is neither `ET_DYN` nor `ET_EXEC`.
    UnsupportedType,
    /// ELF `e_machine` is not supported or does not match the requested [`ElfArch`].
    UnsupportedArch,
    /// Program header table geometry is invalid or exceeds [`MAX_LOAD_SEGMENTS`].
    InvalidProgramHeader,
    /// A `PT_LOAD` segment requests both write and execute (`PF_W | PF_X`), violating `W^X`.
    WriteExecuteViolation,
    /// A `PT_LOAD` segment has zero size or invalid permission flags.
    InvalidSegmentPermissions,
    /// A segment's file span exceeds image bounds or `p_filesz > p_memsz`.
    SegmentOutOfBounds,
    /// Relocated virtual address overflows, is null, or enters kernel VA space.
    AddressOutOfBounds,
    /// Two `PT_LOAD` segments overlap on at least one 4 KiB virtual page.
    OverlappingPages,
    /// Entry point (`e_entry`) does not lie inside a `ReadExecute` segment.
    EntryNotExecutable,
    /// `PT_DYNAMIC` table is malformed, misaligned, or references invalid `DT_RELA` bounds.
    InvalidDynamicTable,
    /// A `DT_RELA` entry has an unsupported relocation type (non-relative) or targets non-writable memory.
    InvalidRelocation,
    /// `PT_GNU_RELRO` range does not fall inside a writable `PT_LOAD` segment.
    InvalidRelroWindow,
    /// `LoadBias` is not 4 KiB-aligned or non-zero for an `ET_EXEC` image.
    InvalidLoadBias,
    /// Target [`PageCanvas`] ran out of page capacity or failed to map/write/protect a page.
    CanvasExhausted,
}

impl fmt::Display for ElfFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("elf64 image truncated"),
            Self::InvalidMagic => f.write_str("invalid elf64 magic"),
            Self::UnsupportedClass => f.write_str("unsupported elf class (expected 64-bit)"),
            Self::UnsupportedEndian => f.write_str("unsupported elf endianness (expected LE)"),
            Self::UnsupportedType => f.write_str("unsupported elf type (expected ET_DYN/ET_EXEC)"),
            Self::UnsupportedArch => f.write_str("unsupported elf machine architecture"),
            Self::InvalidProgramHeader => f.write_str("invalid elf program header table"),
            Self::WriteExecuteViolation => f.write_str("elf segment violates W^X (PF_W | PF_X)"),
            Self::InvalidSegmentPermissions => f.write_str("invalid elf segment permissions"),
            Self::SegmentOutOfBounds => f.write_str("elf segment exceeds image bounds"),
            Self::AddressOutOfBounds => f.write_str("elf virtual address out of user range"),
            Self::OverlappingPages => f.write_str("elf PT_LOAD segments overlap on a 4 KiB page"),
            Self::EntryNotExecutable => f.write_str("elf entry point is not in an RX segment"),
            Self::InvalidDynamicTable => f.write_str("invalid PT_DYNAMIC / DT_RELA table"),
            Self::InvalidRelocation => f.write_str("unsupported or out-of-bounds ELF relocation"),
            Self::InvalidRelroWindow => {
                f.write_str("PT_GNU_RELRO does not target a writable segment")
            }
            Self::InvalidLoadBias => f.write_str("invalid load bias for ELF object type"),
            Self::CanvasExhausted => f.write_str("target page canvas exhausted or mapping fault"),
        }
    }
}

/// Supported ELF64 target instruction set architectures (`e_machine`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfArch {
    /// ARM 64-bit (`EM_AARCH64 = 183`).
    Aarch64,
    /// RISC-V 64-bit (`EM_RISCV = 243`).
    Riscv64,
    /// AMD64 / x86-64 (`EM_X86_64 = 62`).
    X86_64,
}

impl ElfArch {
    /// Decodes a raw ELF `e_machine` value into [`ElfArch`].
    pub const fn from_raw(raw: u16) -> Result<Self, ElfFault> {
        match raw {
            183 => Ok(Self::Aarch64),
            243 => Ok(Self::Riscv64),
            62 => Ok(Self::X86_64),
            _ => Err(ElfFault::UnsupportedArch),
        }
    }

    /// Raw ELF `e_machine` constant.
    #[must_use]
    pub const fn raw(self) -> u16 {
        match self {
            Self::Aarch64 => 183,
            Self::Riscv64 => 243,
            Self::X86_64 => 62,
        }
    }

    /// Expected `R_*_RELATIVE` relocation type code for this architecture.
    #[must_use]
    pub const fn relative_reloc_type(self) -> u32 {
        match self {
            Self::Aarch64 => R_AARCH64_RELATIVE,
            Self::Riscv64 => R_RISCV_RELATIVE,
            Self::X86_64 => R_X86_64_RELATIVE,
        }
    }
}

/// ELF object kind accepted by the dynamic application loader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfKind {
    /// Position-independent dynamic executable (`ET_DYN`), relocatable to any 4 KiB `LoadBias`.
    Pie,
    /// Fixed-address static executable (`ET_EXEC`), requiring `LoadBias::zero()`.
    StaticExec,
}

/// Strict `W^X`-compliant page permission state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PagePerm {
    /// Frozen read-only data (including post-relocation `PT_GNU_RELRO` pages).
    ReadOnly,
    /// Exclusive read-write data (never executable).
    ReadWrite,
    /// Frozen read-execute code (never writable).
    ReadExecute,
}

impl PagePerm {
    const fn from_elf_flags(flags: u32) -> Result<Self, ElfFault> {
        let writable = (flags & PF_W) != 0;
        let executable = (flags & PF_X) != 0;
        let readable = (flags & PF_R) != 0;
        if writable && executable {
            return Err(ElfFault::WriteExecuteViolation);
        }
        if !readable {
            return Err(ElfFault::InvalidSegmentPermissions);
        }
        if executable {
            Ok(Self::ReadExecute)
        } else if writable {
            Ok(Self::ReadWrite)
        } else {
            Ok(Self::ReadOnly)
        }
    }
}

/// 4 KiB-aligned virtual address slide applied to an `ET_DYN` PIE binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadBias(u64);

impl LoadBias {
    /// Zero bias (`0`) required for fixed-address `ET_EXEC` binaries.
    #[must_use]
    pub const fn zero() -> Self {
        Self(0)
    }

    /// Validated constructor ensuring 4 KiB page alignment inside user VA space.
    pub const fn new(raw: u64) -> Result<Self, ElfFault> {
        if (raw & (PAGE_BYTES - 1)) != 0 || raw >= USER_VA_LIMIT {
            return Err(ElfFault::InvalidLoadBias);
        }
        Ok(Self(raw))
    }

    /// Raw byte offset.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Source of 4 KiB-aligned [`LoadBias`] values for `ET_DYN` PIE placement.
pub trait LoadBiasSource {
    /// Selects a [`LoadBias`] for the next `ET_DYN` PIE application load.
    fn next_bias(&mut self) -> Result<LoadBias, ElfFault>;
}

/// Deterministic fixed [`LoadBiasSource`] always returning the same configured bias.
#[derive(Clone, Copy, Debug)]
pub struct FixedBias {
    bias: LoadBias,
}

impl FixedBias {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(bias: LoadBias) -> Self {
        Self { bias }
    }
}

impl LoadBiasSource for FixedBias {
    fn next_bias(&mut self) -> Result<LoadBias, ElfFault> {
        Ok(self.bias)
    }
}

/// Deterministic sliding ASLR [`LoadBiasSource`] placing each PIE image at a distinct,
/// pseudorandomly strided 4 KiB-aligned base inside `[base .. base + window)`.
#[derive(Clone, Copy, Debug)]
pub struct SlidingAslrBias {
    base: u64,
    slot_stride_pages: u64,
    slot_count: u64,
    state: u64,
}

impl SlidingAslrBias {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(base: u64, slot_stride_pages: u64, slot_count: u64, seed: u64) -> Self {
        Self {
            base,
            slot_stride_pages,
            slot_count,
            state: seed,
        }
    }

    /// Default ASLR window (`0x0000_0001_0000_0000` with 64 KiB strides across 4096 slots).
    #[must_use]
    pub const fn default_user_window(seed: u64) -> Self {
        Self::new(0x0000_0001_0000_0000, 16, 4096, seed)
    }
}

impl LoadBiasSource for SlidingAslrBias {
    fn next_bias(&mut self) -> Result<LoadBias, ElfFault> {
        if self.slot_count == 0 || self.slot_stride_pages == 0 {
            return Err(ElfFault::InvalidLoadBias);
        }
        // SplitMix64 single-step mixing for deterministic, heap-free slot selection.
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        let slot = z % self.slot_count;
        let offset = slot
            .checked_mul(self.slot_stride_pages)
            .and_then(|pages| pages.checked_mul(PAGE_BYTES))
            .ok_or(ElfFault::InvalidLoadBias)?;
        let raw = self
            .base
            .checked_add(offset)
            .ok_or(ElfFault::InvalidLoadBias)?;
        LoadBias::new(raw)
    }
}

/// Bounds-checked little-endian cursor over an immutable byte slice.
#[derive(Clone, Copy)]
struct LeBytes<'a> {
    raw: &'a [u8],
}

impl<'a> LeBytes<'a> {
    const fn new(raw: &'a [u8]) -> Self {
        Self { raw }
    }

    fn slice(self, offset: usize, len: usize) -> Result<&'a [u8], ElfFault> {
        let end = offset.checked_add(len).ok_or(ElfFault::Truncated)?;
        self.raw.get(offset..end).ok_or(ElfFault::Truncated)
    }

    fn u8_at(self, offset: usize) -> Result<u8, ElfFault> {
        self.raw.get(offset).copied().ok_or(ElfFault::Truncated)
    }

    fn u16_at(self, offset: usize) -> Result<u16, ElfFault> {
        let s = self.slice(offset, 2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn u32_at(self, offset: usize) -> Result<u32, ElfFault> {
        let s = self.slice(offset, 4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn u64_at(self, offset: usize) -> Result<u64, ElfFault> {
        let s = self.slice(offset, 8)?;
        Ok(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn i64_at(self, offset: usize) -> Result<i64, ElfFault> {
        Ok(self.u64_at(offset)? as i64)
    }
}

/// Validated `PT_LOAD` segment descriptor with immutable file bytes and `W^X` permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadSegment<'a> {
    vaddr: u64,
    mem_size: u64,
    file_offset: u64,
    file_bytes: &'a [u8],
    perm: PagePerm,
}

impl<'a> LoadSegment<'a> {
    /// Unrelocated virtual address (`p_vaddr`).
    #[must_use]
    pub const fn vaddr(&self) -> u64 {
        self.vaddr
    }

    /// Segment memory size in bytes (`p_memsz`).
    #[must_use]
    pub const fn mem_size(&self) -> u64 {
        self.mem_size
    }

    /// File offset (`p_offset`) of this segment inside the ELF image.
    #[must_use]
    pub const fn file_offset(&self) -> u64 {
        self.file_offset
    }

    /// Initialized file bytes (`p_filesz`).
    #[must_use]
    pub const fn file_bytes(&self) -> &'a [u8] {
        self.file_bytes
    }

    /// `W^X`-compliant permission for this segment.
    #[must_use]
    pub const fn perm(&self) -> PagePerm {
        self.perm
    }

    /// Computes relocated 4 KiB page-aligned `(start_va, end_va)` bounds for `bias`.
    pub fn relocated_page_bounds(&self, bias: LoadBias) -> Result<(u64, u64), ElfFault> {
        let base_va = self
            .vaddr
            .checked_add(bias.raw())
            .ok_or(ElfFault::AddressOutOfBounds)?;
        let end_raw = base_va
            .checked_add(self.mem_size)
            .ok_or(ElfFault::AddressOutOfBounds)?;
        let start_page = base_va & !(PAGE_BYTES - 1);
        let end_page = end_raw
            .checked_add(PAGE_BYTES - 1)
            .ok_or(ElfFault::AddressOutOfBounds)?
            & !(PAGE_BYTES - 1);
        if start_page < PAGE_BYTES || end_page > USER_VA_LIMIT || end_page <= start_page {
            return Err(ElfFault::AddressOutOfBounds);
        }
        Ok((start_page, end_page))
    }

    /// Checks whether an unrelocated virtual span `[va .. va + len)` lies inside this segment.
    pub fn contains_vaddr_span(&self, va: u64, len: u64) -> bool {
        let Some(end) = va.checked_add(len) else {
            return false;
        };
        let Some(seg_end) = self.vaddr.checked_add(self.mem_size) else {
            return false;
        };
        va >= self.vaddr && end <= seg_end
    }

    /// Translates an unrelocated virtual span inside this segment's file-backed bytes to a file offset.
    pub fn file_offset_for(&self, va: u64, len: u64) -> Option<usize> {
        let end = va.checked_add(len)?;
        let file_end = self.vaddr.checked_add(self.file_bytes.len() as u64)?;
        if va < self.vaddr || end > file_end {
            return None;
        }
        let delta = va - self.vaddr;
        let off = self.file_offset.checked_add(delta)?;
        usize::try_from(off).ok()
    }
}

/// Parsed `PT_GNU_RELRO` window frozen to `ReadOnly` after dynamic relocations complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelroWindow {
    vaddr: u64,
    mem_size: u64,
}

impl RelroWindow {
    /// Unrelocated virtual start address.
    #[must_use]
    pub const fn vaddr(&self) -> u64 {
        self.vaddr
    }

    /// Window length in bytes.
    #[must_use]
    pub const fn mem_size(&self) -> u64 {
        self.mem_size
    }

    /// Relocated 4 KiB page-aligned `(start_page, end_page)` covering this RELRO region.
    pub fn relocated_page_bounds(&self, bias: LoadBias) -> Result<(u64, u64), ElfFault> {
        let start = self
            .vaddr
            .checked_add(bias.raw())
            .ok_or(ElfFault::AddressOutOfBounds)?;
        let end = start
            .checked_add(self.mem_size)
            .ok_or(ElfFault::AddressOutOfBounds)?;
        let start_page = start & !(PAGE_BYTES - 1);
        let end_page = end
            .checked_add(PAGE_BYTES - 1)
            .ok_or(ElfFault::AddressOutOfBounds)?
            & !(PAGE_BYTES - 1);
        if start_page < PAGE_BYTES || end_page > USER_VA_LIMIT || end_page <= start_page {
            return Err(ElfFault::AddressOutOfBounds);
        }
        Ok((start_page, end_page))
    }
}

/// Single parsed `Elf64_Rela` relocation entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelaEntry {
    offset: u64,
    reloc_type: u32,
    addend: i64,
}

impl RelaEntry {
    /// Unrelocated virtual offset (`r_offset`) to patch.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        self.offset
    }

    /// Relocation type (`ELF64_R_TYPE(r_info)`).
    #[must_use]
    pub const fn reloc_type(&self) -> u32 {
        self.reloc_type
    }

    /// Signed addend (`r_addend`).
    #[must_use]
    pub const fn addend(&self) -> i64 {
        self.addend
    }
}

/// Parsed `PT_DYNAMIC` metadata extracted from an `ET_DYN` image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynamicInfo {
    rela_vaddr: Option<u64>,
    rela_size: u64,
    rela_ent: u64,
    flags_1: u64,
}

impl DynamicInfo {
    /// Whether `DF_1_PIE` is advertised in `DT_FLAGS_1`.
    #[must_use]
    pub const fn is_marked_pie(&self) -> bool {
        (self.flags_1 & DF_1_PIE) != 0
    }

    /// Number of `Elf64_Rela` entries advertised by `DT_RELA` / `DT_RELASZ`.
    #[must_use]
    pub const fn rela_count(&self) -> usize {
        if self.rela_vaddr.is_none() || self.rela_size == 0 || self.rela_ent == 0 {
            0
        } else {
            (self.rela_size / self.rela_ent) as usize
        }
    }
}

/// Immutable, validated ELF64 dynamic/static executable view (`ET_DYN` or `ET_EXEC`).
#[derive(Clone, Copy, Debug)]
pub struct DynamicElf<'a> {
    bytes: &'a [u8],
    arch: ElfArch,
    kind: ElfKind,
    entry_vaddr: u64,
    segments: [Option<LoadSegment<'a>>; MAX_LOAD_SEGMENTS],
    segment_count: usize,
    dynamic: Option<DynamicInfo>,
    relro: Option<RelroWindow>,
}

impl<'a> DynamicElf<'a> {
    /// Parses and validates an ELF64 little-endian executable (`ET_DYN` or `ET_EXEC`).
    pub fn parse(bytes: &'a [u8]) -> Result<Self, ElfFault> {
        let cur = LeBytes::new(bytes);
        if cur.slice(0, 4)? != ELF_MAGIC {
            return Err(ElfFault::InvalidMagic);
        }
        if cur.u8_at(4)? != ELF_CLASS_64 {
            return Err(ElfFault::UnsupportedClass);
        }
        if cur.u8_at(5)? != ELF_DATA_LSB {
            return Err(ElfFault::UnsupportedEndian);
        }
        if cur.u8_at(6)? != ELF_VERSION_CURRENT {
            return Err(ElfFault::UnsupportedClass);
        }

        let kind = match cur.u16_at(16)? {
            ELF_TYPE_DYN => ElfKind::Pie,
            ELF_TYPE_EXEC => ElfKind::StaticExec,
            _ => return Err(ElfFault::UnsupportedType),
        };
        let arch = ElfArch::from_raw(cur.u16_at(18)?)?;
        let entry_vaddr = cur.u64_at(24)?;
        let phoff = usize::try_from(cur.u64_at(32)?).map_err(|_| ElfFault::InvalidProgramHeader)?;
        let phentsize = usize::from(cur.u16_at(54)?);
        let phnum = usize::from(cur.u16_at(56)?);

        if bytes.len() < ELF_HEADER_BYTES || phentsize != ELF_PHDR_BYTES || phnum == 0 {
            return Err(ElfFault::InvalidProgramHeader);
        }
        let ph_table_bytes = phnum
            .checked_mul(phentsize)
            .ok_or(ElfFault::InvalidProgramHeader)?;
        let _ = cur.slice(phoff, ph_table_bytes)?;

        let mut segments = [None; MAX_LOAD_SEGMENTS];
        let mut segment_count = 0usize;
        let mut dynamic_span: Option<(usize, usize)> = None;
        let mut relro: Option<RelroWindow> = None;

        for idx in 0..phnum {
            let off = phoff + idx * phentsize;
            let p_type = cur.u32_at(off)?;
            let p_flags = cur.u32_at(off + 4)?;
            let p_offset = cur.u64_at(off + 8)?;
            let p_vaddr = cur.u64_at(off + 16)?;
            let p_filesz = cur.u64_at(off + 32)?;
            let p_memsz = cur.u64_at(off + 40)?;

            match p_type {
                PT_LOAD => {
                    if p_memsz == 0 {
                        return Err(ElfFault::InvalidSegmentPermissions);
                    }
                    if p_filesz > p_memsz {
                        return Err(ElfFault::SegmentOutOfBounds);
                    }
                    let perm = PagePerm::from_elf_flags(p_flags)?;
                    let file_off =
                        usize::try_from(p_offset).map_err(|_| ElfFault::SegmentOutOfBounds)?;
                    let file_len =
                        usize::try_from(p_filesz).map_err(|_| ElfFault::SegmentOutOfBounds)?;
                    let file_bytes = cur
                        .slice(file_off, file_len)
                        .map_err(|_| ElfFault::SegmentOutOfBounds)?;
                    if segment_count >= MAX_LOAD_SEGMENTS {
                        return Err(ElfFault::InvalidProgramHeader);
                    }
                    segments[segment_count] = Some(LoadSegment {
                        vaddr: p_vaddr,
                        mem_size: p_memsz,
                        file_offset: p_offset,
                        file_bytes,
                        perm,
                    });
                    segment_count += 1;
                }
                PT_DYNAMIC => {
                    let dyn_off =
                        usize::try_from(p_offset).map_err(|_| ElfFault::InvalidDynamicTable)?;
                    let dyn_len =
                        usize::try_from(p_filesz).map_err(|_| ElfFault::InvalidDynamicTable)?;
                    if dyn_len == 0 || !dyn_len.is_multiple_of(ELF_DYN_ENTRY_BYTES) {
                        return Err(ElfFault::InvalidDynamicTable);
                    }
                    let _ = cur
                        .slice(dyn_off, dyn_len)
                        .map_err(|_| ElfFault::InvalidDynamicTable)?;
                    dynamic_span = Some((dyn_off, dyn_len));
                }
                PT_GNU_RELRO => {
                    if p_memsz == 0 {
                        return Err(ElfFault::InvalidRelroWindow);
                    }
                    relro = Some(RelroWindow {
                        vaddr: p_vaddr,
                        mem_size: p_memsz,
                    });
                }
                _ => {}
            }
        }

        if segment_count == 0 {
            return Err(ElfFault::InvalidProgramHeader);
        }

        // Validate entry point lies inside a ReadExecute PT_LOAD segment.
        let entry_ok = segments[..segment_count].iter().flatten().any(|seg| {
            seg.perm == PagePerm::ReadExecute && seg.contains_vaddr_span(entry_vaddr, 1)
        });
        if !entry_ok {
            return Err(ElfFault::EntryNotExecutable);
        }

        // Validate PT_GNU_RELRO lies inside a writable PT_LOAD segment.
        if let Some(win) = relro {
            let relro_ok = segments[..segment_count].iter().flatten().any(|seg| {
                seg.perm == PagePerm::ReadWrite && seg.contains_vaddr_span(win.vaddr, win.mem_size)
            });
            if !relro_ok {
                return Err(ElfFault::InvalidRelroWindow);
            }
        }

        let dynamic = match dynamic_span {
            Some((off, len)) => Some(Self::parse_dynamic(cur, off, len)?),
            None => None,
        };

        let elf = Self {
            bytes,
            arch,
            kind,
            entry_vaddr,
            segments,
            segment_count,
            dynamic,
            relro,
        };

        // Pre-validate DT_RELA entries against writable PT_LOAD segments.
        elf.validate_relocations()?;

        Ok(elf)
    }

    fn parse_dynamic(cur: LeBytes<'_>, off: usize, len: usize) -> Result<DynamicInfo, ElfFault> {
        let mut rela_vaddr = None;
        let mut rela_size = 0u64;
        let mut rela_ent = 0u64;
        let mut flags_1 = 0u64;

        let count = len / ELF_DYN_ENTRY_BYTES;
        for i in 0..count {
            let entry_off = off + i * ELF_DYN_ENTRY_BYTES;
            let tag = cur
                .u64_at(entry_off)
                .map_err(|_| ElfFault::InvalidDynamicTable)?;
            let val = cur
                .u64_at(entry_off + 8)
                .map_err(|_| ElfFault::InvalidDynamicTable)?;
            match tag {
                DT_NULL => break,
                DT_RELA => rela_vaddr = Some(val),
                DT_RELASZ => rela_size = val,
                DT_RELAENT => rela_ent = val,
                DT_FLAGS_1 => flags_1 = val,
                _ => {}
            }
        }

        if rela_vaddr.is_some()
            && rela_size > 0
            && (rela_ent != ELF_RELA_ENTRY_BYTES as u64 || !rela_size.is_multiple_of(rela_ent))
        {
            return Err(ElfFault::InvalidDynamicTable);
        }

        Ok(DynamicInfo {
            rela_vaddr,
            rela_size,
            rela_ent,
            flags_1,
        })
    }

    fn validate_relocations(&self) -> Result<(), ElfFault> {
        let Some(dyn_info) = self.dynamic else {
            return Ok(());
        };
        let Some(rela_va) = dyn_info.rela_vaddr else {
            return Ok(());
        };
        if dyn_info.rela_size == 0 {
            return Ok(());
        }
        let rela_file_off = self
            .file_offset_for(rela_va, dyn_info.rela_size)
            .ok_or(ElfFault::InvalidDynamicTable)?;
        let cur = LeBytes::new(self.bytes);
        let expected_type = self.arch.relative_reloc_type();
        let count = dyn_info.rela_count();
        for i in 0..count {
            let off = rela_file_off + i * ELF_RELA_ENTRY_BYTES;
            let r_offset = cur.u64_at(off).map_err(|_| ElfFault::InvalidDynamicTable)?;
            let r_info = cur
                .u64_at(off + 8)
                .map_err(|_| ElfFault::InvalidDynamicTable)?;
            let r_type = (r_info & 0xffff_ffff) as u32;
            if r_type != expected_type {
                return Err(ElfFault::InvalidRelocation);
            }
            // Relocation target MUST lie inside a writable PT_LOAD segment (never RX code!).
            let writable_target = self.segments[..self.segment_count]
                .iter()
                .flatten()
                .any(|seg| seg.perm == PagePerm::ReadWrite && seg.contains_vaddr_span(r_offset, 8));
            if !writable_target {
                return Err(ElfFault::InvalidRelocation);
            }
        }
        Ok(())
    }

    fn file_offset_for(&self, va: u64, len: u64) -> Option<usize> {
        self.segments[..self.segment_count]
            .iter()
            .flatten()
            .find_map(|seg| seg.file_offset_for(va, len))
    }

    /// Target architecture of this ELF image.
    #[must_use]
    pub const fn arch(&self) -> ElfArch {
        self.arch
    }

    /// ELF object kind (`Pie` or `StaticExec`).
    #[must_use]
    pub const fn kind(&self) -> ElfKind {
        self.kind
    }

    /// Unrelocated entry point (`e_entry`).
    #[must_use]
    pub const fn entry_vaddr(&self) -> u64 {
        self.entry_vaddr
    }

    /// Number of `PT_LOAD` segments.
    #[must_use]
    pub const fn segment_count(&self) -> usize {
        self.segment_count
    }

    /// Returns the `index`-th `PT_LOAD` segment, if present.
    #[must_use]
    pub fn segment(&self, index: usize) -> Option<LoadSegment<'a>> {
        if index < self.segment_count {
            self.segments[index]
        } else {
            None
        }
    }

    /// Parsed `PT_DYNAMIC` metadata, if present.
    #[must_use]
    pub const fn dynamic(&self) -> Option<DynamicInfo> {
        self.dynamic
    }

    /// Parsed `PT_GNU_RELRO` window, if present.
    #[must_use]
    pub const fn relro(&self) -> Option<RelroWindow> {
        self.relro
    }

    /// Returns the `index`-th validated `DT_RELA` entry, if present.
    pub fn rela_entry(&self, index: usize) -> Option<RelaEntry> {
        let dyn_info = self.dynamic?;
        let rela_va = dyn_info.rela_vaddr?;
        if index >= dyn_info.rela_count() {
            return None;
        }
        let base_off = self.file_offset_for(rela_va, dyn_info.rela_size)?;
        let cur = LeBytes::new(self.bytes);
        let off = base_off + index * ELF_RELA_ENTRY_BYTES;
        let offset = cur.u64_at(off).ok()?;
        let info = cur.u64_at(off + 8).ok()?;
        let addend = cur.i64_at(off + 16).ok()?;
        Some(RelaEntry {
            offset,
            reloc_type: (info & 0xffff_ffff) as u32,
            addend,
        })
    }

    /// Validates that `bias` is legal for this ELF kind and that no relocated `PT_LOAD`
    /// segments overlap on any 4 KiB page. Returns total 4 KiB page count.
    pub fn validate_placement(&self, bias: LoadBias) -> Result<usize, ElfFault> {
        match self.kind {
            ElfKind::StaticExec if bias.raw() != 0 => return Err(ElfFault::InvalidLoadBias),
            ElfKind::Pie if bias.raw() == 0 => return Err(ElfFault::InvalidLoadBias),
            _ => {}
        }

        let mut ranges = [(0u64, 0u64); MAX_LOAD_SEGMENTS];
        let mut total_pages = 0usize;
        for (idx, seg) in self.segments[..self.segment_count]
            .iter()
            .flatten()
            .enumerate()
        {
            let (start, end) = seg.relocated_page_bounds(bias)?;
            for &(prev_start, prev_end) in &ranges[..idx] {
                if start < prev_end && prev_start < end {
                    return Err(ElfFault::OverlappingPages);
                }
            }
            ranges[idx] = (start, end);
            total_pages = total_pages
                .checked_add(((end - start) / PAGE_BYTES) as usize)
                .ok_or(ElfFault::AddressOutOfBounds)?;
        }
        Ok(total_pages)
    }

    /// Installs all `PT_LOAD` segments into `canvas`, applies `DT_RELA` relative relocations,
    /// freezes `PT_GNU_RELRO` pages to `ReadOnly`, and returns the relocated entry VA and stats.
    pub fn materialize<C: PageCanvas>(
        &self,
        owner_id: u64,
        bias: LoadBias,
        canvas: &mut C,
    ) -> Result<MaterializedImage, ElfFault> {
        let total_pages = self.validate_placement(bias)?;
        let relocated_entry = self
            .entry_vaddr
            .checked_add(bias.raw())
            .ok_or(ElfFault::AddressOutOfBounds)?;

        // 1. Install all PT_LOAD pages (RX/RO installed directly; RW installed ReadWrite).
        for seg in self.segments[..self.segment_count].iter().flatten() {
            let (start_page, end_page) = seg.relocated_page_bounds(bias)?;
            let seg_va = seg
                .vaddr
                .checked_add(bias.raw())
                .ok_or(ElfFault::AddressOutOfBounds)?;
            let seg_file_end = seg_va
                .checked_add(seg.file_bytes.len() as u64)
                .ok_or(ElfFault::AddressOutOfBounds)?;

            let mut page_va = start_page;
            while page_va < end_page {
                let page_end = page_va + PAGE_BYTES;
                let copy_start = if seg_va > page_va { seg_va } else { page_va };
                let copy_end = if seg_file_end < page_end {
                    seg_file_end
                } else {
                    page_end
                };

                let (page_offset, src_slice) = if copy_start < copy_end {
                    let src_off = (copy_start - seg_va) as usize;
                    let src_len = (copy_end - copy_start) as usize;
                    (
                        (copy_start - page_va) as usize,
                        &seg.file_bytes[src_off..src_off + src_len],
                    )
                } else {
                    (0usize, &[][..])
                };

                canvas.map_page(owner_id, page_va, page_offset, src_slice, seg.perm)?;
                page_va = page_end;
            }
        }

        // 2. Apply DT_RELA relative relocations: *(bias + r_offset) = bias + r_addend.
        let mut relocations_applied = 0usize;
        if let Some(dyn_info) = self.dynamic {
            let count = dyn_info.rela_count();
            for i in 0..count {
                let entry = self.rela_entry(i).ok_or(ElfFault::InvalidRelocation)?;
                let target_va = entry
                    .offset
                    .checked_add(bias.raw())
                    .ok_or(ElfFault::AddressOutOfBounds)?;
                let resolved = (bias.raw() as i128)
                    .checked_add(i128::from(entry.addend))
                    .and_then(|v| u64::try_from(v).ok())
                    .ok_or(ElfFault::AddressOutOfBounds)?;
                canvas.write_u64(owner_id, target_va, resolved)?;
                relocations_applied += 1;
            }
        }

        // 3. Freeze PT_GNU_RELRO pages from ReadWrite -> ReadOnly.
        let mut relro_pages_frozen = 0usize;
        if let Some(win) = self.relro {
            let (start_page, end_page) = win.relocated_page_bounds(bias)?;
            let mut page_va = start_page;
            while page_va < end_page {
                canvas.protect_page(owner_id, page_va, PagePerm::ReadOnly)?;
                relro_pages_frozen += 1;
                page_va += PAGE_BYTES;
            }
        }

        Ok(MaterializedImage {
            arch: self.arch,
            kind: self.kind,
            bias,
            entry_va: relocated_entry,
            mapped_pages: total_pages,
            relocations_applied,
            relro_pages_frozen,
        })
    }
}

/// Immutable summary produced by [`DynamicElf::materialize`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterializedImage {
    arch: ElfArch,
    kind: ElfKind,
    bias: LoadBias,
    entry_va: u64,
    mapped_pages: usize,
    relocations_applied: usize,
    relro_pages_frozen: usize,
}

impl MaterializedImage {
    /// Target architecture.
    #[must_use]
    pub const fn arch(&self) -> ElfArch {
        self.arch
    }

    /// ELF object kind (`Pie` or `StaticExec`).
    #[must_use]
    pub const fn kind(&self) -> ElfKind {
        self.kind
    }

    /// Applied load bias.
    #[must_use]
    pub const fn bias(&self) -> LoadBias {
        self.bias
    }

    /// Relocated entry virtual address.
    #[must_use]
    pub const fn entry_va(&self) -> u64 {
        self.entry_va
    }

    /// Total 4 KiB pages mapped for this image.
    #[must_use]
    pub const fn mapped_pages(&self) -> usize {
        self.mapped_pages
    }

    /// Number of `DT_RELA` relative relocations applied.
    #[must_use]
    pub const fn relocations_applied(&self) -> usize {
        self.relocations_applied
    }

    /// Number of `PT_GNU_RELRO` pages frozen to `ReadOnly`.
    #[must_use]
    pub const fn relro_pages_frozen(&self) -> usize {
        self.relro_pages_frozen
    }
}

/// Abstract page-mapping canvas decoupling ELF materialization from raw hardware/kernel MMU tables.
pub trait PageCanvas {
    /// Allocates and maps one zero-initialized 4 KiB page for `owner_id` at `page_va`,
    /// copying `bytes` at `page_offset`, with initial `W^X` permission `perm`.
    fn map_page(
        &mut self,
        owner_id: u64,
        page_va: u64,
        page_offset: usize,
        bytes: &[u8],
        perm: PagePerm,
    ) -> Result<(), ElfFault>;

    /// Writes a little-endian `u64` at `vaddr` inside a `ReadWrite` page owned by `owner_id`.
    fn write_u64(&mut self, owner_id: u64, vaddr: u64, value: u64) -> Result<(), ElfFault>;

    /// Updates a mapped page's permission (e.g. `ReadWrite` -> `ReadOnly` for `PT_GNU_RELRO`).
    fn protect_page(&mut self, owner_id: u64, page_va: u64, perm: PagePerm)
        -> Result<(), ElfFault>;

    /// Releases all pages owned by `owner_id` upon application unload or failed load rollback.
    fn release_owner(&mut self, owner_id: u64);
}

#[derive(Clone, Copy)]
struct FakePageSlot {
    owner_id: u64,
    page_va: u64,
    perm: PagePerm,
    bytes: [u8; PAGE_BYTES as usize],
}

/// Deterministic zero-heap [`PageCanvas`] fake for host simulation and unit tests.
pub struct FkPageCanvas<const MAX_PAGES: usize = DEFAULT_CANVAS_PAGES> {
    slots: [Option<FakePageSlot>; MAX_PAGES],
}

impl<const MAX_PAGES: usize> FkPageCanvas<MAX_PAGES> {
    /// Code-free primary constructor creating an empty page canvas.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_PAGES],
        }
    }

    /// Reads a little-endian `u64` at `vaddr` for test verification.
    #[must_use]
    pub fn read_u64(&self, owner_id: u64, vaddr: u64) -> Option<u64> {
        let page_va = vaddr & !(PAGE_BYTES - 1);
        let offset = (vaddr & (PAGE_BYTES - 1)) as usize;
        if offset + 8 > PAGE_BYTES as usize {
            return None;
        }
        let slot = self
            .slots
            .iter()
            .flatten()
            .find(|s| s.owner_id == owner_id && s.page_va == page_va)?;
        Some(u64::from_le_bytes([
            slot.bytes[offset],
            slot.bytes[offset + 1],
            slot.bytes[offset + 2],
            slot.bytes[offset + 3],
            slot.bytes[offset + 4],
            slot.bytes[offset + 5],
            slot.bytes[offset + 6],
            slot.bytes[offset + 7],
        ]))
    }

    /// Returns the active [`PagePerm`] of `(owner_id, page_va)`.
    #[must_use]
    pub fn page_perm(&self, owner_id: u64, page_va: u64) -> Option<PagePerm> {
        self.slots
            .iter()
            .flatten()
            .find(|s| s.owner_id == owner_id && s.page_va == page_va)
            .map(|s| s.perm)
    }

    /// Total number of currently mapped pages across all owners.
    #[must_use]
    pub fn used_pages(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }
}

impl<const MAX_PAGES: usize> Default for FkPageCanvas<MAX_PAGES> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_PAGES: usize> PageCanvas for FkPageCanvas<MAX_PAGES> {
    fn map_page(
        &mut self,
        owner_id: u64,
        page_va: u64,
        page_offset: usize,
        bytes: &[u8],
        perm: PagePerm,
    ) -> Result<(), ElfFault> {
        if page_offset
            .checked_add(bytes.len())
            .is_none_or(|end| end > PAGE_BYTES as usize)
        {
            return Err(ElfFault::SegmentOutOfBounds);
        }
        if self
            .slots
            .iter()
            .flatten()
            .any(|s| s.owner_id == owner_id && s.page_va == page_va)
        {
            return Err(ElfFault::OverlappingPages);
        }
        let free = self
            .slots
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(ElfFault::CanvasExhausted)?;
        let mut page = [0u8; PAGE_BYTES as usize];
        page[page_offset..page_offset + bytes.len()].copy_from_slice(bytes);
        *free = Some(FakePageSlot {
            owner_id,
            page_va,
            perm,
            bytes: page,
        });
        Ok(())
    }

    fn write_u64(&mut self, owner_id: u64, vaddr: u64, value: u64) -> Result<(), ElfFault> {
        let page_va = vaddr & !(PAGE_BYTES - 1);
        let offset = (vaddr & (PAGE_BYTES - 1)) as usize;
        if offset + 8 > PAGE_BYTES as usize {
            return Err(ElfFault::InvalidRelocation);
        }
        let slot = self
            .slots
            .iter_mut()
            .flatten()
            .find(|s| s.owner_id == owner_id && s.page_va == page_va)
            .ok_or(ElfFault::InvalidRelocation)?;
        if slot.perm != PagePerm::ReadWrite {
            return Err(ElfFault::WriteExecuteViolation);
        }
        slot.bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn protect_page(
        &mut self,
        owner_id: u64,
        page_va: u64,
        perm: PagePerm,
    ) -> Result<(), ElfFault> {
        let slot = self
            .slots
            .iter_mut()
            .flatten()
            .find(|s| s.owner_id == owner_id && s.page_va == page_va)
            .ok_or(ElfFault::CanvasExhausted)?;
        slot.perm = perm;
        Ok(())
    }

    fn release_owner(&mut self, owner_id: u64) {
        for slot in &mut self.slots {
            if slot.is_some_and(|s| s.owner_id == owner_id) {
                *slot = None;
            }
        }
    }
}

/// Zero-heap builder emitting valid minimal ELF64 `ET_DYN` PIE (or `ET_EXEC`) images
/// with `PT_LOAD` (`RX` code + `RW` data), `PT_DYNAMIC` (`DT_RELA`), and `PT_GNU_RELRO`
/// for host simulation, shell demos, and tests.
#[derive(Clone, Copy, Debug)]
pub struct SyntheticElfBuilder {
    arch: ElfArch,
    kind: ElfKind,
    with_relro: bool,
    reloc_addend: i64,
}

impl SyntheticElfBuilder {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(arch: ElfArch, kind: ElfKind, with_relro: bool, reloc_addend: i64) -> Self {
        Self {
            arch,
            kind,
            with_relro,
            reloc_addend,
        }
    }

    /// Standard AArch64 PIE image with one `R_AARCH64_RELATIVE` relocation and `PT_GNU_RELRO`.
    #[must_use]
    pub const fn aarch64_pie(reloc_addend: i64) -> Self {
        Self::new(ElfArch::Aarch64, ElfKind::Pie, true, reloc_addend)
    }

    /// Writes a valid ELF64 image into `out`, returning the exact byte length.
    /// Layout:
    /// - `0x0000..0x0120`: ELF64 header + 4 program headers (`PT_LOAD RX`, `PT_LOAD RW`, `PT_DYNAMIC`, `PT_GNU_RELRO`)
    /// - `0x0200..0x0210`: `.text` entry stub (mapped at `vaddr = 0x1000` for `ET_EXEC` or `0x0000` for `ET_DYN`)
    /// - `0x0300..0x0350`: `.dynamic` (`DT_RELA`, `DT_RELASZ`, `DT_RELAENT`, `DT_FLAGS_1`, `DT_NULL`)
    /// - `0x0360..0x0378`: `.rela.dyn` (1 relative relocation patching data slot `+0x00` inside RW segment)
    /// - `0x0400..0x0420`: `.data.rel.ro` (mapped at `vaddr = 0x2000` RW, frozen to RO by `PT_GNU_RELRO`)
    pub fn write_into(&self, out: &mut [u8]) -> Result<usize, ElfFault> {
        const IMAGE_LEN: usize = 0x0500;
        if out.len() < IMAGE_LEN {
            return Err(ElfFault::Truncated);
        }
        out[..IMAGE_LEN].fill(0);

        let base_text_va: u64 = match self.kind {
            ElfKind::Pie => 0x1000,
            ElfKind::StaticExec => 0x40_1000,
        };
        let data_va = base_text_va + PAGE_BYTES;
        let entry_va = base_text_va + 0x200;
        let dyn_file_off: u64 = 0x300;
        let dyn_va = base_text_va + dyn_file_off;
        let rela_file_off: u64 = 0x360;
        let rela_va = base_text_va + rela_file_off;
        let data_file_off: u64 = 0x400;

        let phnum: u16 = if self.kind == ElfKind::Pie {
            if self.with_relro {
                4
            } else {
                3
            }
        } else {
            2
        };

        let mut writer = LeWriter::new(out);

        // ELF64 header
        writer.put_bytes(0, &ELF_MAGIC);
        writer.put_u8(4, ELF_CLASS_64);
        writer.put_u8(5, ELF_DATA_LSB);
        writer.put_u8(6, ELF_VERSION_CURRENT);
        let e_type = match self.kind {
            ElfKind::Pie => ELF_TYPE_DYN,
            ElfKind::StaticExec => ELF_TYPE_EXEC,
        };
        writer.put_u16(16, e_type);
        writer.put_u16(18, self.arch.raw());
        writer.put_u32(20, 1);
        writer.put_u64(24, entry_va);
        writer.put_u64(32, ELF_HEADER_BYTES as u64);
        writer.put_u16(52, ELF_HEADER_BYTES as u16);
        writer.put_u16(54, ELF_PHDR_BYTES as u16);
        writer.put_u16(56, phnum);

        // PHDR 0: PT_LOAD (RX) covering header + .text + .dynamic + .rela.dyn
        writer.put_phdr(
            ELF_HEADER_BYTES,
            PT_LOAD,
            PF_R | PF_X,
            0,
            base_text_va,
            0x0380,
            0x0380,
            PAGE_BYTES,
        );

        // PHDR 1: PT_LOAD (RW) covering .data.rel.ro
        writer.put_phdr(
            ELF_HEADER_BYTES + ELF_PHDR_BYTES,
            PT_LOAD,
            PF_R | PF_W,
            data_file_off,
            data_va,
            0x0020,
            0x0020,
            PAGE_BYTES,
        );

        if self.kind == ElfKind::Pie {
            // PHDR 2: PT_DYNAMIC
            writer.put_phdr(
                ELF_HEADER_BYTES + 2 * ELF_PHDR_BYTES,
                PT_DYNAMIC,
                PF_R,
                dyn_file_off,
                dyn_va,
                5 * ELF_DYN_ENTRY_BYTES as u64,
                5 * ELF_DYN_ENTRY_BYTES as u64,
                8,
            );

            if self.with_relro {
                // PHDR 3: PT_GNU_RELRO over the RW segment
                writer.put_phdr(
                    ELF_HEADER_BYTES + 3 * ELF_PHDR_BYTES,
                    PT_GNU_RELRO,
                    PF_R,
                    data_file_off,
                    data_va,
                    0x0020,
                    0x0020,
                    1,
                );
            }

            // .dynamic entries
            let d = dyn_file_off as usize;
            writer.put_u64(d, DT_RELA);
            writer.put_u64(d + 8, rela_va);
            writer.put_u64(d + 16, DT_RELASZ);
            writer.put_u64(d + 24, ELF_RELA_ENTRY_BYTES as u64);
            writer.put_u64(d + 32, DT_RELAENT);
            writer.put_u64(d + 40, ELF_RELA_ENTRY_BYTES as u64);
            writer.put_u64(d + 48, DT_FLAGS_1);
            writer.put_u64(d + 56, DF_1_PIE);
            writer.put_u64(d + 64, DT_NULL);
            writer.put_u64(d + 72, 0);

            // .rela.dyn entry: patch data_va + 0 with bias + reloc_addend
            let r = rela_file_off as usize;
            writer.put_u64(r, data_va);
            writer.put_u64(r + 8, u64::from(self.arch.relative_reloc_type()));
            writer.put_u64(r + 16, self.reloc_addend as u64);
        }

        // Minimal AArch64 `ret` (0xd65f03c0) stub at .text entry
        writer.put_u32(0x200, 0xd65f_03c0);
        // Sentinel bytes at data_va + 8
        writer.put_u64(data_file_off as usize + 8, 0xbad6_e205_cafe_babe);

        Ok(IMAGE_LEN)
    }
}

/// Little-endian mutable byte writer object mirroring [`LeBytes`] without free helper functions.
struct LeWriter<'a> {
    raw: &'a mut [u8],
}

impl<'a> LeWriter<'a> {
    fn new(raw: &'a mut [u8]) -> Self {
        Self { raw }
    }

    fn put_bytes(&mut self, off: usize, src: &[u8]) {
        self.raw[off..off + src.len()].copy_from_slice(src);
    }

    fn put_u8(&mut self, off: usize, v: u8) {
        self.raw[off] = v;
    }

    fn put_u16(&mut self, off: usize, v: u16) {
        self.raw[off..off + 2].copy_from_slice(&v.to_le_bytes());
    }

    fn put_u32(&mut self, off: usize, v: u32) {
        self.raw[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn put_u64(&mut self, off: usize, v: u64) {
        self.raw[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }

    #[allow(clippy::too_many_arguments)]
    fn put_phdr(
        &mut self,
        off: usize,
        p_type: u32,
        p_flags: u32,
        p_offset: u64,
        p_vaddr: u64,
        p_filesz: u64,
        p_memsz: u64,
        p_align: u64,
    ) {
        self.put_u32(off, p_type);
        self.put_u32(off + 4, p_flags);
        self.put_u64(off + 8, p_offset);
        self.put_u64(off + 16, p_vaddr);
        self.put_u64(off + 24, p_vaddr);
        self.put_u64(off + 32, p_filesz);
        self.put_u64(off + 40, p_memsz);
        self.put_u64(off + 48, p_align);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pie_elf_relocates_rela_entries_and_freezes_relro_to_readonly() {
        let mut buf = [0u8; 0x600];
        let len = SyntheticElfBuilder::aarch64_pie(0x1200)
            .write_into(&mut buf)
            .expect("synthetic PIE build");

        let elf = DynamicElf::parse(&buf[..len]).expect("parse PIE");
        assert_eq!(elf.arch(), ElfArch::Aarch64);
        assert_eq!(elf.kind(), ElfKind::Pie);
        assert!(elf.dynamic().expect("PT_DYNAMIC").is_marked_pie());
        assert_eq!(elf.dynamic().expect("PT_DYNAMIC").rela_count(), 1);
        assert!(elf.relro().is_some());

        let bias = LoadBias::new(0x0000_0001_0000_0000).expect("aligned bias");
        let mut canvas = FkPageCanvas::<16>::new();
        let img = elf
            .materialize(7, bias, &mut canvas)
            .expect("materialize PIE");

        assert_eq!(img.entry_va(), 0x0000_0001_0000_1200);
        assert_eq!(img.mapped_pages(), 2);
        assert_eq!(img.relocations_applied(), 1);
        assert_eq!(img.relro_pages_frozen(), 1);

        // Verify relative relocation patched *(bias + 0x2000) == bias + 0x1200
        let patched = canvas
            .read_u64(7, 0x0000_0001_0000_2000)
            .expect("read relocated slot");
        assert_eq!(patched, 0x0000_0001_0000_1200);

        // Verify W^X and RELRO freeze: text is ReadExecute, RELRO data is ReadOnly!
        assert_eq!(
            canvas.page_perm(7, 0x0000_0001_0000_1000),
            Some(PagePerm::ReadExecute)
        );
        assert_eq!(
            canvas.page_perm(7, 0x0000_0001_0000_2000),
            Some(PagePerm::ReadOnly)
        );
        // Writing to frozen RELRO page must fail with WriteExecuteViolation
        assert_eq!(
            canvas.write_u64(7, 0x0000_0001_0000_2000, 0),
            Err(ElfFault::WriteExecuteViolation)
        );
    }

    #[test]
    fn wx_violation_and_code_targeting_relocation_are_rejected() {
        let mut buf = [0u8; 0x600];
        let len = SyntheticElfBuilder::aarch64_pie(0x1200)
            .write_into(&mut buf)
            .expect("build");

        // Corrupt PHDR 0 flags to PF_R | PF_W | PF_X
        let mut wx_buf = buf;
        LeWriter::new(&mut wx_buf).put_u32(ELF_HEADER_BYTES + 4, PF_R | PF_W | PF_X);
        assert_eq!(
            DynamicElf::parse(&wx_buf[..len]).unwrap_err(),
            ElfFault::WriteExecuteViolation
        );

        // Corrupt DT_RELA r_offset to target the RX text segment (0x1000)
        let mut bad_reloc = buf;
        LeWriter::new(&mut bad_reloc).put_u64(0x360, 0x1000);
        assert_eq!(
            DynamicElf::parse(&bad_reloc[..len]).unwrap_err(),
            ElfFault::InvalidRelocation
        );
    }

    #[test]
    fn sliding_aslr_bias_produces_distinct_aligned_user_bases() {
        let mut aslr = SlidingAslrBias::default_user_window(0xdead_beef);
        let b1 = aslr.next_bias().expect("bias 1");
        let b2 = aslr.next_bias().expect("bias 2");
        assert_ne!(b1, b2);
        assert_eq!(b1.raw() & (PAGE_BYTES - 1), 0);
        assert_eq!(b2.raw() & (PAGE_BYTES - 1), 0);
    }
}
