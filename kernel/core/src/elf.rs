//! Strict `W^X` ELF64 user-space image parser for `badger-core`.
//!
//! Validates ELF64 little-endian static executables (`ET_EXEC`) without heap allocation or `unsafe`
//! code, enforcing:
//! - Hardware architecture match ([`ElfMachine`])
//! - Strict `W^X` segment permissions (rejecting `PF_W | PF_X`)
//! - User-space virtual address bounds (`[4 KiB .. 256 TiB)`)
//! - Non-overlapping 4 KiB virtual pages across `PT_LOAD` segments
//! - Entry point (`e_entry`) residing inside a `ReadExecute` segment

use core::fmt;

use crate::domain::{PageAccess, VirtualPage};

const ELF_MAGIC: [u8; 4] = *b"\x7fELF";
const ELF_CLASS_64: u8 = 2;
const ELF_DATA_LSB: u8 = 1;
const ELF_VERSION_CURRENT: u8 = 1;
const ELF_TYPE_EXEC: u16 = 2;
const ELF_HEADER_BYTES: usize = 64;
const ELF_PHDR_BYTES: usize = 56;
const PT_LOAD: u32 = 1;
const PF_X: u32 = 1 << 0;
const PF_W: u32 = 1 << 1;
const PF_R: u32 = 1 << 2;
const PAGE_BYTES: u64 = 4096;
const USER_VA_LIMIT: u64 = 0x0001_0000_0000_0000;

/// Typed failure produced when validating a user-space ELF64 image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfFault {
    /// Input byte slice is shorter than the ELF64 header or program header table.
    Truncated,
    /// Leading 4 bytes do not match `\x7fELF`.
    InvalidMagic,
    /// ELF class is not 64-bit (`ELFCLASS64`).
    UnsupportedClass,
    /// ELF byte order is not little-endian (`ELFDATA2LSB`).
    UnsupportedEndian,
    /// ELF object type is not a static executable (`ET_EXEC`).
    UnsupportedType,
    /// ELF machine (`e_machine`) does not match the requested [`ElfMachine`].
    UnsupportedMachine,
    /// Program header entry size (`e_phentsize`) or count (`e_phnum`) is invalid.
    InvalidProgramHeader,
    /// `PT_LOAD` segment requests both write and execute (`PF_W | PF_X`), violating `W^X`.
    WriteExecuteViolation,
    /// `PT_LOAD` segment has no readable/valid permission combination or zero `p_memsz`.
    InvalidSegmentPermissions,
    /// `PT_LOAD` segment `p_filesz > p_memsz` or file bytes exceed the image slice.
    SegmentOutOfBounds,
    /// `PT_LOAD` segment virtual address is null, overflows, or enters kernel VA space.
    AddressOutOfBounds,
    /// Two `PT_LOAD` segments overlap on at least one 4 KiB virtual page.
    OverlappingPages,
    /// ELF entry point (`e_entry`) does not lie inside any `ReadExecute` `PT_LOAD` segment.
    EntryNotExecutable,
}

impl fmt::Display for ElfFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("elf64 image truncated"),
            Self::InvalidMagic => f.write_str("invalid elf magic"),
            Self::UnsupportedClass => f.write_str("unsupported elf class (expected 64-bit)"),
            Self::UnsupportedEndian => {
                f.write_str("unsupported elf endianness (expected little-endian)")
            }
            Self::UnsupportedType => f.write_str("unsupported elf type (expected ET_EXEC)"),
            Self::UnsupportedMachine => f.write_str("elf machine architecture mismatch"),
            Self::InvalidProgramHeader => f.write_str("invalid elf program header table"),
            Self::WriteExecuteViolation => {
                f.write_str("elf PT_LOAD segment violates W^X (PF_W | PF_X)")
            }
            Self::InvalidSegmentPermissions => f.write_str("invalid elf PT_LOAD segment flags"),
            Self::SegmentOutOfBounds => f.write_str("elf PT_LOAD segment exceeds image bounds"),
            Self::AddressOutOfBounds => {
                f.write_str("elf PT_LOAD virtual address out of user range")
            }
            Self::OverlappingPages => f.write_str("elf PT_LOAD segments overlap on a 4 KiB page"),
            Self::EntryNotExecutable => {
                f.write_str("elf entry point does not lie in a ReadExecute segment")
            }
        }
    }
}

/// Target ELF64 instruction-set architecture (`e_machine`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfMachine {
    /// ARM 64-bit (`EM_AARCH64 = 183`).
    Aarch64,
    /// RISC-V (`EM_RISCV = 243`).
    Riscv64,
    /// AMD64 / x86-64 (`EM_X86_64 = 62`).
    X86_64,
}

impl ElfMachine {
    /// Returns the ELF64 `e_machine` constant for this architecture.
    #[must_use]
    pub const fn raw(self) -> u16 {
        match self {
            Self::Aarch64 => 183,
            Self::Riscv64 => 243,
            Self::X86_64 => 62,
        }
    }
}

/// Bounds-checked little-endian binary reader over an immutable ELF byte slice.
#[derive(Clone, Copy)]
struct BinarySlice<'a> {
    bytes: &'a [u8],
}

impl<'a> BinarySlice<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    fn slice(self, offset: usize, len: usize) -> Result<&'a [u8], ElfFault> {
        let end = offset.checked_add(len).ok_or(ElfFault::Truncated)?;
        self.bytes.get(offset..end).ok_or(ElfFault::Truncated)
    }

    fn u8_at(self, offset: usize) -> Result<u8, ElfFault> {
        self.bytes.get(offset).copied().ok_or(ElfFault::Truncated)
    }

    fn u16_at(self, offset: usize) -> Result<u16, ElfFault> {
        let raw = self.slice(offset, 2)?;
        Ok(u16::from_le_bytes([raw[0], raw[1]]))
    }

    fn u32_at(self, offset: usize) -> Result<u32, ElfFault> {
        let raw = self.slice(offset, 4)?;
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    fn u64_at(self, offset: usize) -> Result<u64, ElfFault> {
        let raw = self.slice(offset, 8)?;
        Ok(u64::from_le_bytes([
            raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
        ]))
    }
}

/// Cohesive 4 KiB page-aligned virtual page range (`[start_page .. end_page)`) of a `PT_LOAD` segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PageRange {
    start_va: u64,
    end_va: u64,
}

impl PageRange {
    fn from_span(vaddr: u64, mem_size: u64) -> Result<Self, ElfFault> {
        if mem_size == 0 {
            return Err(ElfFault::InvalidSegmentPermissions);
        }
        let end_raw = vaddr
            .checked_add(mem_size)
            .ok_or(ElfFault::AddressOutOfBounds)?;
        let start_va = vaddr & !(PAGE_BYTES - 1);
        let end_va = end_raw
            .checked_add(PAGE_BYTES - 1)
            .ok_or(ElfFault::AddressOutOfBounds)?
            & !(PAGE_BYTES - 1);
        if start_va < PAGE_BYTES || end_va > USER_VA_LIMIT || end_va <= start_va {
            return Err(ElfFault::AddressOutOfBounds);
        }
        Ok(Self { start_va, end_va })
    }

    const fn overlaps(self, other: Self) -> bool {
        self.start_va < other.end_va && other.start_va < self.end_va
    }

    const fn page_count(self) -> usize {
        ((self.end_va - self.start_va) / PAGE_BYTES) as usize
    }
}

/// Single 4 KiB page slice yielded by [`SegmentPages`] for zero-filled page installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElfPageSlice<'a> {
    vpage: VirtualPage,
    page_offset: usize,
    bytes: &'a [u8],
    access: PageAccess,
}

impl<'a> ElfPageSlice<'a> {
    /// Primary code-free constructor binding `vpage`, `page_offset`, `bytes`, and `access`.
    #[must_use]
    pub const fn new(
        vpage: VirtualPage,
        page_offset: usize,
        bytes: &'a [u8],
        access: PageAccess,
    ) -> Self {
        Self {
            vpage,
            page_offset,
            bytes,
            access,
        }
    }

    /// Target 4 KiB-aligned user-space [`VirtualPage`].
    #[must_use]
    pub const fn vpage(&self) -> VirtualPage {
        self.vpage
    }

    /// Byte offset (`0..4096`) within `vpage` where `bytes()` should be copied.
    #[must_use]
    pub const fn page_offset(&self) -> usize {
        self.page_offset
    }

    /// Initialized file bytes belonging to this page (remaining bytes in the page must be zeroed).
    #[must_use]
    pub const fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// Final `W^X`-compliant [`PageAccess`] permission for this page.
    #[must_use]
    pub const fn access(&self) -> PageAccess {
        self.access
    }
}

/// Validated `PT_LOAD` ELF64 segment carrying virtual layout, file slice, and `W^X` [`PageAccess`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElfSegment<'a> {
    vaddr: u64,
    mem_size: u64,
    file_bytes: &'a [u8],
    access: PageAccess,
    pages: PageRange,
}

impl<'a> ElfSegment<'a> {
    fn parse(image: BinarySlice<'a>, phdr_offset: usize) -> Result<Option<Self>, ElfFault> {
        let p_type = image.u32_at(phdr_offset)?;
        if p_type != PT_LOAD {
            return Ok(None);
        }

        let p_flags = image.u32_at(phdr_offset + 4)?;
        let p_offset = image.u64_at(phdr_offset + 8)?;
        let p_vaddr = image.u64_at(phdr_offset + 16)?;
        let p_filesz = image.u64_at(phdr_offset + 32)?;
        let p_memsz = image.u64_at(phdr_offset + 40)?;

        if p_memsz == 0 && p_filesz == 0 {
            return Ok(None);
        }

        let access = Self::decode_access(p_flags)?;
        if p_filesz > p_memsz {
            return Err(ElfFault::SegmentOutOfBounds);
        }
        let pages = PageRange::from_span(p_vaddr, p_memsz)?;

        let file_offset = usize::try_from(p_offset).map_err(|_| ElfFault::SegmentOutOfBounds)?;
        let file_len = usize::try_from(p_filesz).map_err(|_| ElfFault::SegmentOutOfBounds)?;
        let file_bytes = image
            .slice(file_offset, file_len)
            .map_err(|_| ElfFault::SegmentOutOfBounds)?;

        Ok(Some(Self {
            vaddr: p_vaddr,
            mem_size: p_memsz,
            file_bytes,
            access,
            pages,
        }))
    }

    const fn decode_access(flags: u32) -> Result<PageAccess, ElfFault> {
        let readable = (flags & PF_R) != 0;
        let writable = (flags & PF_W) != 0;
        let executable = (flags & PF_X) != 0;

        if writable && executable {
            return Err(ElfFault::WriteExecuteViolation);
        }
        if !readable {
            return Err(ElfFault::InvalidSegmentPermissions);
        }

        match (writable, executable) {
            (false, true) => Ok(PageAccess::ReadExecute),
            (true, false) => Ok(PageAccess::ReadWrite),
            (false, false) => Ok(PageAccess::ReadOnly),
            (true, true) => unreachable!(),
        }
    }

    const fn contains_executable_entry(&self, entry: u64) -> bool {
        if !matches!(self.access, PageAccess::ReadExecute) {
            return false;
        }
        let Some(end) = self.vaddr.checked_add(self.mem_size) else {
            return false;
        };
        entry >= self.vaddr && entry < end
    }

    /// Returns the starting virtual address (`p_vaddr`) of this segment.
    #[must_use]
    pub const fn vaddr(&self) -> u64 {
        self.vaddr
    }

    /// Returns the in-memory byte size (`p_memsz`) of this segment.
    #[must_use]
    pub const fn mem_size(&self) -> u64 {
        self.mem_size
    }

    /// Returns the final `W^X` [`PageAccess`] permission of this segment.
    #[must_use]
    pub const fn access(&self) -> PageAccess {
        self.access
    }

    /// Returns the number of 4 KiB pages spanned by this segment.
    #[must_use]
    pub const fn page_count(&self) -> usize {
        self.pages.page_count()
    }

    /// Returns an iterator yielding one [`ElfPageSlice`] per 4 KiB page in this segment.
    #[must_use]
    pub const fn pages(&self) -> SegmentPages<'a> {
        SegmentPages {
            segment: *self,
            cursor_va: self.pages.start_va,
        }
    }
}

/// Iterator over every 4 KiB page spanned by an [`ElfSegment`].
#[derive(Clone, Copy)]
pub struct SegmentPages<'a> {
    segment: ElfSegment<'a>,
    cursor_va: u64,
}

impl<'a> Iterator for SegmentPages<'a> {
    type Item = ElfPageSlice<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.cursor_va >= self.segment.pages.end_va {
            return None;
        }
        let page_va = self.cursor_va;
        self.cursor_va += PAGE_BYTES;

        let vpage =
            VirtualPage::from_aligned(page_va).expect("PageRange guarantees 4 KiB alignment");
        let page_end = page_va + PAGE_BYTES;
        let file_start_va = self.segment.vaddr;
        let file_end_va = file_start_va + self.segment.file_bytes.len() as u64;

        let copy_start_va = if page_va > file_start_va {
            page_va
        } else {
            file_start_va
        };
        let copy_end_va = if page_end < file_end_va {
            page_end
        } else {
            file_end_va
        };

        let (page_offset, bytes) = if copy_start_va < copy_end_va {
            let dst_off = (copy_start_va - page_va) as usize;
            let src_start = (copy_start_va - file_start_va) as usize;
            let src_end = (copy_end_va - file_start_va) as usize;
            (dst_off, &self.segment.file_bytes[src_start..src_end])
        } else {
            (0, &[][..])
        };

        Some(ElfPageSlice::new(
            vpage,
            page_offset,
            bytes,
            self.segment.access,
        ))
    }
}

/// Immutable, pre-validated ELF64 static executable image (`ET_EXEC`) enforcing strict `W^X`.
#[derive(Clone, Copy)]
pub struct ElfImage<'a> {
    image: BinarySlice<'a>,
    entry_point: u64,
    phoff: usize,
    phnum: usize,
}

impl<'a> ElfImage<'a> {
    /// Parses and validates an ELF64 static executable targeting `expected_machine`.
    pub fn parse(bytes: &'a [u8], expected_machine: ElfMachine) -> Result<Self, ElfFault> {
        if bytes.len() < ELF_HEADER_BYTES {
            return Err(ElfFault::Truncated);
        }
        let image = BinarySlice::new(bytes);

        if image.slice(0, 4)? != ELF_MAGIC {
            return Err(ElfFault::InvalidMagic);
        }
        if image.u8_at(4)? != ELF_CLASS_64 {
            return Err(ElfFault::UnsupportedClass);
        }
        if image.u8_at(5)? != ELF_DATA_LSB {
            return Err(ElfFault::UnsupportedEndian);
        }
        if image.u8_at(6)? != ELF_VERSION_CURRENT {
            return Err(ElfFault::InvalidMagic);
        }
        if image.u16_at(16)? != ELF_TYPE_EXEC {
            return Err(ElfFault::UnsupportedType);
        }
        if image.u16_at(18)? != expected_machine.raw() {
            return Err(ElfFault::UnsupportedMachine);
        }

        let entry_point = image.u64_at(24)?;
        let phoff =
            usize::try_from(image.u64_at(32)?).map_err(|_| ElfFault::InvalidProgramHeader)?;
        let phentsize = usize::from(image.u16_at(54)?);
        let phnum = usize::from(image.u16_at(56)?);

        if phentsize != ELF_PHDR_BYTES || phnum == 0 {
            return Err(ElfFault::InvalidProgramHeader);
        }
        let table_bytes = phnum
            .checked_mul(ELF_PHDR_BYTES)
            .ok_or(ElfFault::InvalidProgramHeader)?;
        image
            .slice(phoff, table_bytes)
            .map_err(|_| ElfFault::Truncated)?;

        let parsed = Self {
            image,
            entry_point,
            phoff,
            phnum,
        };
        parsed.verify_segments()?;
        Ok(parsed)
    }

    fn verify_segments(&self) -> Result<(), ElfFault> {
        let mut entry_executable = false;

        for idx in 0..self.phnum {
            let offset = self.phoff + idx * ELF_PHDR_BYTES;
            let Some(seg) = ElfSegment::parse(self.image, offset)? else {
                continue;
            };
            if seg.contains_executable_entry(self.entry_point) {
                entry_executable = true;
            }
            for peer_idx in (idx + 1)..self.phnum {
                let peer_offset = self.phoff + peer_idx * ELF_PHDR_BYTES;
                let Some(peer) = ElfSegment::parse(self.image, peer_offset)? else {
                    continue;
                };
                if seg.pages.overlaps(peer.pages) {
                    return Err(ElfFault::OverlappingPages);
                }
            }
        }

        if !entry_executable {
            return Err(ElfFault::EntryNotExecutable);
        }
        Ok(())
    }

    /// Returns the validated user-space entry virtual address (`e_entry`).
    #[must_use]
    pub const fn entry_point(&self) -> u64 {
        self.entry_point
    }

    /// Returns an iterator over every validated `PT_LOAD` [`ElfSegment`] in this image.
    #[must_use]
    pub const fn segments(&self) -> ElfSegments<'a> {
        ElfSegments {
            image: self.image,
            phoff: self.phoff,
            phnum: self.phnum,
            index: 0,
        }
    }

    /// Returns the total number of 4 KiB pages required across all `PT_LOAD` segments.
    #[must_use]
    pub fn total_pages(&self) -> usize {
        self.segments().map(|seg| seg.page_count()).sum()
    }
}

/// Iterator over validated `PT_LOAD` [`ElfSegment`] entries in an [`ElfImage`].
#[derive(Clone, Copy)]
pub struct ElfSegments<'a> {
    image: BinarySlice<'a>,
    phoff: usize,
    phnum: usize,
    index: usize,
}

impl<'a> Iterator for ElfSegments<'a> {
    type Item = ElfSegment<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.index < self.phnum {
            let offset = self.phoff + self.index * ELF_PHDR_BYTES;
            self.index += 1;
            if let Ok(Some(seg)) = ElfSegment::parse(self.image, offset) {
                return Some(seg);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct PhdrSpec {
        p_type: u32,
        p_flags: u32,
        p_offset: u64,
        p_vaddr: u64,
        p_filesz: u64,
        p_memsz: u64,
    }

    struct SyntheticElf<const N: usize> {
        buf: [u8; N],
    }

    impl<const N: usize> SyntheticElf<N> {
        fn new(machine: u16, entry: u64, phnum: u16) -> Self {
            let mut buf = [0_u8; N];
            buf[0..4].copy_from_slice(&ELF_MAGIC);
            buf[4] = ELF_CLASS_64;
            buf[5] = ELF_DATA_LSB;
            buf[6] = ELF_VERSION_CURRENT;
            buf[16..18].copy_from_slice(&ELF_TYPE_EXEC.to_le_bytes());
            buf[18..20].copy_from_slice(&machine.to_le_bytes());
            buf[24..32].copy_from_slice(&entry.to_le_bytes());
            buf[32..40].copy_from_slice(&(ELF_HEADER_BYTES as u64).to_le_bytes());
            buf[54..56].copy_from_slice(&(ELF_PHDR_BYTES as u16).to_le_bytes());
            buf[56..58].copy_from_slice(&phnum.to_le_bytes());
            Self { buf }
        }

        fn write_phdr(&mut self, index: usize, spec: PhdrSpec) {
            let off = ELF_HEADER_BYTES + index * ELF_PHDR_BYTES;
            self.buf[off..off + 4].copy_from_slice(&spec.p_type.to_le_bytes());
            self.buf[off + 4..off + 8].copy_from_slice(&spec.p_flags.to_le_bytes());
            self.buf[off + 8..off + 16].copy_from_slice(&spec.p_offset.to_le_bytes());
            self.buf[off + 16..off + 24].copy_from_slice(&spec.p_vaddr.to_le_bytes());
            self.buf[off + 32..off + 40].copy_from_slice(&spec.p_filesz.to_le_bytes());
            self.buf[off + 40..off + 48].copy_from_slice(&spec.p_memsz.to_le_bytes());
        }

        fn write_bytes(&mut self, offset: usize, data: &[u8]) {
            self.buf[offset..offset + data.len()].copy_from_slice(data);
        }
    }

    #[test]
    fn elf_image_parses_wx_segments_and_splits_multi_page_bss_tails() {
        let mut elf = SyntheticElf::<512>::new(ElfMachine::Aarch64.raw(), 0x40_0000, 3);
        elf.write_phdr(
            0,
            PhdrSpec {
                p_type: PT_LOAD,
                p_flags: PF_R | PF_X,
                p_offset: 256,
                p_vaddr: 0x40_0000,
                p_filesz: 16,
                p_memsz: 16,
            },
        );
        elf.write_bytes(256, &[0xaa; 16]);
        elf.write_phdr(
            1,
            PhdrSpec {
                p_type: PT_LOAD,
                p_flags: PF_R,
                p_offset: 288,
                p_vaddr: 0x40_1000,
                p_filesz: 8,
                p_memsz: 8,
            },
        );
        elf.write_bytes(288, b"BADGEROS");
        elf.write_phdr(
            2,
            PhdrSpec {
                p_type: PT_LOAD,
                p_flags: PF_R | PF_W,
                p_offset: 304,
                p_vaddr: 0x40_2010,
                p_filesz: 4,
                p_memsz: 5000,
            },
        );
        elf.write_bytes(304, &[1, 2, 3, 4]);

        let parsed = ElfImage::parse(&elf.buf, ElfMachine::Aarch64).unwrap();
        assert_eq!(parsed.entry_point(), 0x40_0000);
        assert_eq!(parsed.total_pages(), 4);

        let mut segs = parsed.segments();
        let text = segs.next().unwrap();
        assert_eq!(text.access(), PageAccess::ReadExecute);
        assert_eq!(text.page_count(), 1);
        let text_page = text.pages().next().unwrap();
        assert_eq!(
            text_page.vpage(),
            VirtualPage::from_aligned(0x40_0000).unwrap()
        );
        assert_eq!(text_page.page_offset(), 0);
        assert_eq!(text_page.bytes(), &[0xaa; 16]);

        let rodata = segs.next().unwrap();
        assert_eq!(rodata.access(), PageAccess::ReadOnly);
        let ro_page = rodata.pages().next().unwrap();
        assert_eq!(ro_page.bytes(), b"BADGEROS");

        let data = segs.next().unwrap();
        assert_eq!(data.access(), PageAccess::ReadWrite);
        assert_eq!(data.page_count(), 2);
        let mut data_pages = data.pages();
        let p0 = data_pages.next().unwrap();
        assert_eq!(p0.vpage(), VirtualPage::from_aligned(0x40_2000).unwrap());
        assert_eq!(p0.page_offset(), 0x10);
        assert_eq!(p0.bytes(), &[1, 2, 3, 4]);

        let p1 = data_pages.next().unwrap();
        assert_eq!(p1.vpage(), VirtualPage::from_aligned(0x40_3000).unwrap());
        assert_eq!(p1.page_offset(), 0);
        assert!(p1.bytes().is_empty());
        assert!(data_pages.next().is_none());
    }

    #[test]
    fn elf_image_rejects_wx_violations_overlaps_and_bad_headers() {
        let mut wx = SyntheticElf::<256>::new(ElfMachine::Aarch64.raw(), 0x40_0000, 1);
        wx.write_phdr(
            0,
            PhdrSpec {
                p_type: PT_LOAD,
                p_flags: PF_R | PF_W | PF_X,
                p_offset: 128,
                p_vaddr: 0x40_0000,
                p_filesz: 8,
                p_memsz: 8,
            },
        );
        assert_eq!(
            ElfImage::parse(&wx.buf, ElfMachine::Aarch64).err(),
            Some(ElfFault::WriteExecuteViolation)
        );

        let mut overlap = SyntheticElf::<256>::new(ElfMachine::Aarch64.raw(), 0x40_0000, 2);
        overlap.write_phdr(
            0,
            PhdrSpec {
                p_type: PT_LOAD,
                p_flags: PF_R | PF_X,
                p_offset: 192,
                p_vaddr: 0x40_0000,
                p_filesz: 16,
                p_memsz: 16,
            },
        );
        overlap.write_phdr(
            1,
            PhdrSpec {
                p_type: PT_LOAD,
                p_flags: PF_R,
                p_offset: 208,
                p_vaddr: 0x40_0800,
                p_filesz: 16,
                p_memsz: 16,
            },
        );
        assert_eq!(
            ElfImage::parse(&overlap.buf, ElfMachine::Aarch64).err(),
            Some(ElfFault::OverlappingPages)
        );

        let mut bad_entry = SyntheticElf::<256>::new(ElfMachine::Aarch64.raw(), 0x40_1000, 2);
        bad_entry.write_phdr(
            0,
            PhdrSpec {
                p_type: PT_LOAD,
                p_flags: PF_R | PF_X,
                p_offset: 192,
                p_vaddr: 0x40_0000,
                p_filesz: 16,
                p_memsz: 16,
            },
        );
        bad_entry.write_phdr(
            1,
            PhdrSpec {
                p_type: PT_LOAD,
                p_flags: PF_R,
                p_offset: 208,
                p_vaddr: 0x40_1000,
                p_filesz: 16,
                p_memsz: 16,
            },
        );
        assert_eq!(
            ElfImage::parse(&bad_entry.buf, ElfMachine::Aarch64).err(),
            Some(ElfFault::EntryNotExecutable)
        );

        let mut kernel_va =
            SyntheticElf::<256>::new(ElfMachine::Aarch64.raw(), 0xffff_0000_4008_0000, 1);
        kernel_va.write_phdr(
            0,
            PhdrSpec {
                p_type: PT_LOAD,
                p_flags: PF_R | PF_X,
                p_offset: 128,
                p_vaddr: 0xffff_0000_4008_0000,
                p_filesz: 16,
                p_memsz: 16,
            },
        );
        assert_eq!(
            ElfImage::parse(&kernel_va.buf, ElfMachine::Aarch64).err(),
            Some(ElfFault::AddressOutOfBounds)
        );

        let mut wrong_arch = SyntheticElf::<256>::new(ElfMachine::Riscv64.raw(), 0x40_0000, 1);
        wrong_arch.write_phdr(
            0,
            PhdrSpec {
                p_type: PT_LOAD,
                p_flags: PF_R | PF_X,
                p_offset: 128,
                p_vaddr: 0x40_0000,
                p_filesz: 16,
                p_memsz: 16,
            },
        );
        assert_eq!(
            ElfImage::parse(&wrong_arch.buf, ElfMachine::Aarch64).err(),
            Some(ElfFault::UnsupportedMachine)
        );
    }
}
