//! x86_64 Ring-3 (`CPL=3`) hardware descriptor value objects:
//! - Architectural 64-bit [`TaskStateSegment`] (104 bytes, `RSP0` + `IST1..7` + empty I/O map)
//! - Flat 64-bit [`GdtTable`] & [`GdtrDescriptor`] (`0x08` Kernel CS, `0x10` Kernel DS,
//!   `0x1B` User SS, `0x23` User CS, `0x28` 16-byte 64-bit TSS) matching `sysretq` bit-for-bit
//! - [`SyscallMsrConfig`] (`IA32_EFER`, `IA32_STAR`, `IA32_LSTAR`, `IA32_FMASK`) and per-CPU
//!   [`SyscallCpuState`] (`IA32_KERNEL_GS_BASE` / `swapgs`)
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use crate::idt::{KERNEL_CS_SELECTOR, USER_CS_SELECTOR, USER_SS_SELECTOR};
use crate::pte::X86Va;

/// Standard 64-bit Kernel Data/Stack Segment selector (`GDT` entry 2, `RPL=0`).
pub const KERNEL_DS_SELECTOR: u16 = 0x0010;
/// 64-bit Task State Segment selector (`GDT` entries 5..6, `RPL=0`).
pub const TSS_SELECTOR: u16 = 0x0028;

/// Architectural `IA32_EFER` MSR address.
pub const MSR_IA32_EFER: u32 = 0xC000_0080;
/// Architectural `IA32_STAR` MSR address (segment selectors for `syscall`/`sysret`).
pub const MSR_IA32_STAR: u32 = 0xC000_0081;
/// Architectural `IA32_LSTAR` MSR address (64-bit `syscall` target `RIP`).
pub const MSR_IA32_LSTAR: u32 = 0xC000_0082;
/// Architectural `IA32_FMASK` (`SFMASK`) MSR address (`RFLAGS` bits cleared on `syscall`).
pub const MSR_IA32_FMASK: u32 = 0xC000_0084;
/// Architectural `IA32_GS_BASE` MSR address (Ring-3 active `GS` base).
pub const MSR_IA32_GS_BASE: u32 = 0xC000_0101;
/// Architectural `IA32_KERNEL_GS_BASE` MSR address (swapped in by `swapgs` on Ring-0 entry).
pub const MSR_IA32_KERNEL_GS_BASE: u32 = 0xC000_0102;

/// `IA32_EFER` bit 0: System Call Extensions (`SCE`) enabling `syscall`/`sysret`.
pub const EFER_SCE: u64 = 1 << 0;
/// `IA32_EFER` bit 11: No-Execute Enable (`NXE`) enforcing `W^X` PTE bit 63.
pub const EFER_NXE: u64 = 1 << 11;

/// `RFLAGS` trap/single-step flag (`TF`, bit 8).
pub const RFLAGS_TF: u64 = 1 << 8;
/// `RFLAGS` maskable interrupt enable flag (`IF`, bit 9).
pub const RFLAGS_IF: u64 = 1 << 9;
/// `RFLAGS` string direction flag (`DF`, bit 10).
pub const RFLAGS_DF: u64 = 1 << 10;
/// `RFLAGS` I/O privilege level mask (`IOPL`, bits 12..13).
pub const RFLAGS_IOPL_MASK: u64 = 3 << 12;
/// `RFLAGS` alignment check / SMAP override flag (`AC`, bit 18).
pub const RFLAGS_AC: u64 = 1 << 18;
/// `RFLAGS` architecturally reserved-1 bit (bit 1).
pub const RFLAGS_RESERVED_ONE: u64 = 1 << 1;

/// Default `IA32_FMASK` clearing `TF | IF | DF | IOPL | AC` upon `syscall` entry into Ring 0.
pub const SYSCALL_FMASK_DEFAULT: u64 =
    RFLAGS_TF | RFLAGS_IF | RFLAGS_DF | RFLAGS_IOPL_MASK | RFLAGS_AC;

/// Arithmetic/status `RFLAGS` bits that Ring 3 may freely preserve across `sysretq`
/// (`CF | PF | AF | ZF | SF | DF | OF`).
const USER_MODIFIABLE_RFLAGS: u64 = 0x0000_0000_0000_0CD5;

/// GDT segment descriptor: 64-bit Kernel Code (`DPL=0, L=1, P=1, E=1, RW=1`).
const GDT_KERNEL_CODE: u64 = 0x00AF_9A00_0000_FFFF;
/// GDT segment descriptor: 64-bit Kernel Data (`DPL=0, DB=1, P=1, RW=1`).
const GDT_KERNEL_DATA: u64 = 0x00CF_9200_0000_FFFF;
/// GDT segment descriptor: 64-bit User Data (`DPL=3, DB=1, P=1, RW=1`).
const GDT_USER_DATA: u64 = 0x00CF_F200_0000_FFFF;
/// GDT segment descriptor: 64-bit User Code (`DPL=3, L=1, P=1, E=1, RW=1`).
const GDT_USER_CODE: u64 = 0x00AF_FA00_0000_FFFF;
/// 64-bit Available TSS system-segment access byte (`P=1, DPL=0, S=0, Type=0x9`).
const GDT_TSS_ACCESS: u64 = 0x89;

/// Exact architectural size of a 64-bit x86_64 Task State Segment in bytes.
pub const TSS_SIZE_BYTES: usize = 104;

/// Number of 8-byte slots in [`GdtTable`] (Null, KCode, KData, UData, UCode, TSS-Lo, TSS-Hi).
pub const GDT_SLOTS: usize = 7;

#[inline]
const fn split_u64(value: u64) -> [u32; 2] {
    [value as u32, (value >> 32) as u32]
}

#[inline]
const fn join_u64(parts: [u32; 2]) -> u64 {
    (parts[0] as u64) | ((parts[1] as u64) << 32)
}

/// Architectural 104-byte 64-bit x86_64 Task State Segment (`TSS`).
///
/// Uses naturally aligned `[u32; 2]` pairs for 64-bit fields at 4-byte architectural offsets
/// (`RSP0` at `+0x04`, `IST1..7` at `+0x24..+0x5B`) to remain 100% safe without packed references.
/// Sets `iomap_base = 104` so the I/O permission bitmap is empty and Ring-3 `in`/`out` traps `#GP`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskStateSegment {
    reserved0: u32,
    rsp0: [u32; 2],
    rsp1: [u32; 2],
    rsp2: [u32; 2],
    reserved1: [u32; 2],
    ist: [[u32; 2]; 7],
    reserved2: [u32; 2],
    reserved3: u16,
    iomap_base: u16,
}

impl TaskStateSegment {
    /// Primary code-free constructor initializing `RSP0` and an empty Ring-3 I/O bitmap.
    #[must_use]
    pub const fn new(rsp0: u64) -> Self {
        Self {
            reserved0: 0,
            rsp0: split_u64(rsp0),
            rsp1: [0, 0],
            rsp2: [0, 0],
            reserved1: [0, 0],
            ist: [[0, 0]; 7],
            reserved2: [0, 0],
            reserved3: 0,
            iomap_base: TSS_SIZE_BYTES as u16,
        }
    }

    /// Returns a copy with an updated Ring-0 privilege-transition stack pointer (`RSP0`).
    #[must_use]
    pub const fn with_rsp0(mut self, rsp0: u64) -> Self {
        self.rsp0 = split_u64(rsp0);
        self
    }

    /// Updates `RSP0` in place for live context switches without rebuilding the entire TSS.
    pub fn set_rsp0(&mut self, rsp0: u64) {
        self.rsp0 = split_u64(rsp0);
    }

    /// Installs an Interrupt Stack Table entry (`ist_index` in `1..=7`), returning `None` if out of range.
    #[must_use]
    pub const fn with_ist(mut self, ist_index: usize, stack_top: u64) -> Option<Self> {
        if ist_index == 0 || ist_index > 7 {
            return None;
        }
        self.ist[ist_index - 1] = split_u64(stack_top);
        Some(self)
    }

    /// Reads the configured Ring-0 stack pointer (`RSP0`).
    #[must_use]
    pub const fn rsp0(&self) -> u64 {
        join_u64(self.rsp0)
    }

    /// Reads the configured Interrupt Stack Table pointer (`ist_index` in `1..=7`).
    #[must_use]
    pub const fn ist(&self, ist_index: usize) -> Option<u64> {
        if ist_index == 0 || ist_index > 7 {
            return None;
        }
        Some(join_u64(self.ist[ist_index - 1]))
    }

    /// Returns the I/O permission bitmap offset (`104` = no Ring-3 port I/O permitted).
    #[must_use]
    pub const fn iomap_base(&self) -> u16 {
        self.iomap_base
    }
}

impl Default for TaskStateSegment {
    fn default() -> Self {
        Self::new(0)
    }
}

/// Architectural `GDTR` pointer descriptor loaded via `lgdt`.
#[repr(C, packed)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GdtrDescriptor {
    limit: u16,
    base: u64,
}

impl GdtrDescriptor {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(limit: u16, base: u64) -> Self {
        Self { limit, base }
    }

    /// Table byte limit (`size - 1`).
    #[must_use]
    pub const fn limit(self) -> u16 {
        self.limit
    }

    /// Linear base address of the GDT.
    #[must_use]
    pub const fn base(self) -> u64 {
        self.base
    }
}

/// Architectural 64-bit Global Descriptor Table supporting Ring-0 + Ring-3 `syscall`/`sysret`
/// and a 16-byte 64-bit TSS descriptor:
/// - `0x00`: Null
/// - `0x08`: Kernel Code (`KERNEL_CS_SELECTOR`)
/// - `0x10`: Kernel Data (`KERNEL_DS_SELECTOR`)
/// - `0x18`: User Data (`USER_SS_SELECTOR = 0x1B`)
/// - `0x20`: User Code (`USER_CS_SELECTOR = 0x23`)
/// - `0x28`: 64-bit TSS (`TSS_SELECTOR`, 16 bytes occupying slots 5 and 6)
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GdtTable {
    entries: [u64; GDT_SLOTS],
}

impl GdtTable {
    /// Primary code-free constructor binding a 64-bit [`TaskStateSegment`] at `(tss_base, tss_limit)`.
    #[must_use]
    pub const fn with_tss(tss_base: u64, tss_limit: u16) -> Self {
        let limit = tss_limit as u64;
        let tss_low = (limit & 0xFFFF)
            | ((tss_base & 0x00FF_FFFF) << 16)
            | (GDT_TSS_ACCESS << 40)
            | (((limit >> 16) & 0xF) << 48)
            | (((tss_base >> 24) & 0xFF) << 56);
        let tss_high = tss_base >> 32;
        Self {
            entries: [
                0,
                GDT_KERNEL_CODE,
                GDT_KERNEL_DATA,
                GDT_USER_DATA,
                GDT_USER_CODE,
                tss_low,
                tss_high,
            ],
        }
    }

    /// Secondary constructor using the standard architectural TSS limit (`TSS_SIZE_BYTES - 1`).
    #[must_use]
    pub const fn for_tss_address(tss_base: u64) -> Self {
        Self::with_tss(tss_base, (TSS_SIZE_BYTES - 1) as u16)
    }

    /// Builds a [`GdtrDescriptor`] for this table located at `base_addr`.
    #[must_use]
    pub const fn descriptor(&self, base_addr: u64) -> GdtrDescriptor {
        let limit = (GDT_SLOTS * core::mem::size_of::<u64>() - 1) as u16;
        GdtrDescriptor::new(limit, base_addr)
    }

    /// Reads the raw 64-bit descriptor at `slot` (`0..GDT_SLOTS`).
    #[must_use]
    pub const fn entry(&self, slot: usize) -> Option<u64> {
        if slot < GDT_SLOTS {
            Some(self.entries[slot])
        } else {
            None
        }
    }

    /// Reconstructs the 64-bit linear TSS base address encoded across slots 5 and 6.
    #[must_use]
    pub const fn tss_base(&self) -> u64 {
        let low = self.entries[5];
        let high = self.entries[6];
        let b0_23 = (low >> 16) & 0x00FF_FFFF;
        let b24_31 = (low >> 56) & 0xFF;
        let b32_63 = high & 0xFFFF_FFFF;
        b0_23 | (b24_31 << 24) | (b32_63 << 32)
    }

    /// Reconstructs the 20-bit TSS byte limit encoded in slot 5.
    #[must_use]
    pub const fn tss_limit(&self) -> u32 {
        let low = self.entries[5];
        ((low & 0xFFFF) | (((low >> 48) & 0xF) << 16)) as u32
    }
}

/// Validated `syscall`/`sysret` MSR register configuration (`EFER`, `STAR`, `LSTAR`, `FMASK`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyscallMsrConfig {
    lstar: u64,
    star: u64,
    fmask: u64,
    efer_bits: u64,
}

impl SyscallMsrConfig {
    /// `STAR[47:32]` (`0x0008`): `syscall` loads `CS = 0x08`, `SS = 0x10`.
    const STAR_KERNEL_BASE: u64 = KERNEL_CS_SELECTOR as u64;
    /// `STAR[63:48]` (`0x0010`): `sysretq` loads `SS = (0x10 + 8) | 3 = 0x1B`,
    /// `CS = (0x10 + 16) | 3 = 0x23`.
    const STAR_SYSRET_BASE: u64 = KERNEL_DS_SELECTOR as u64;

    /// Primary validating constructor for a canonical 64-bit Ring-0 `syscall` entry `RIP`.
    #[must_use]
    pub const fn new(entry_rip: u64) -> Option<Self> {
        if entry_rip == 0 || X86Va::canonical(entry_rip).is_none() {
            return None;
        }
        let star = (Self::STAR_SYSRET_BASE << 48) | (Self::STAR_KERNEL_BASE << 32);
        Some(Self {
            lstar: entry_rip,
            star,
            fmask: SYSCALL_FMASK_DEFAULT,
            efer_bits: EFER_SCE | EFER_NXE,
        })
    }

    /// Value to write into `IA32_LSTAR` (`0xC000_0082`).
    #[must_use]
    pub const fn lstar(self) -> u64 {
        self.lstar
    }

    /// Value to write into `IA32_STAR` (`0xC000_0081`).
    #[must_use]
    pub const fn star(self) -> u64 {
        self.star
    }

    /// Value to write into `IA32_FMASK` (`0xC000_0084`).
    #[must_use]
    pub const fn fmask(self) -> u64 {
        self.fmask
    }

    /// Required `IA32_EFER` bits (`EFER.SCE | EFER.NXE`).
    #[must_use]
    pub const fn efer_bits(self) -> u64 {
        self.efer_bits
    }

    /// Merges required `SCE | NXE` bits into an existing `IA32_EFER` value.
    #[must_use]
    pub const fn apply_efer(self, current_efer: u64) -> u64 {
        current_efer | self.efer_bits
    }

    /// Architectural `CS` selector loaded by `syscall`.
    #[must_use]
    pub const fn syscall_cs_selector(self) -> u16 {
        ((self.star >> 32) as u16) & !3
    }

    /// Architectural `SS` selector loaded by `syscall`.
    #[must_use]
    pub const fn syscall_ss_selector(self) -> u16 {
        (((self.star >> 32) as u16).wrapping_add(8)) & !3
    }

    /// Architectural `CS` selector loaded by `sysretq` (`64-bit` Ring-3 return).
    #[must_use]
    pub const fn sysret_cs_selector(self) -> u16 {
        (((self.star >> 48) as u16).wrapping_add(16)) | 3
    }

    /// Architectural `SS` selector loaded by `sysretq` (`64-bit` Ring-3 return).
    #[must_use]
    pub const fn sysret_ss_selector(self) -> u16 {
        (((self.star >> 48) as u16).wrapping_add(8)) | 3
    }

    /// Sanitizes Ring-3 `RFLAGS` before `sysretq` / `iretq` (enforces `IF=1`, reserved bit 1, `IOPL=0`).
    #[must_use]
    pub const fn sanitize_user_rflags(raw_rflags: u64) -> u64 {
        (raw_rflags & USER_MODIFIABLE_RFLAGS) | RFLAGS_RESERVED_ONE | RFLAGS_IF
    }
}

/// Per-CPU `swapgs` kernel scratch area addressed by `IA32_KERNEL_GS_BASE` (`0xC000_0102`).
///
/// Fixed architectural field offsets consumed by the `syscall` assembly trampoline:
/// - `gs:[0x00]`: `kernel_rsp0` (active Ring-0 syscall stack top)
/// - `gs:[0x08]`: `user_rsp` (temporary slot preserving Ring-3 `RSP` without clobbering any GPR)
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyscallCpuState {
    pub kernel_rsp0: u64,
    pub user_rsp: u64,
}

impl SyscallCpuState {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(kernel_rsp0: u64) -> Self {
        Self {
            kernel_rsp0,
            user_rsp: 0,
        }
    }
}

/// Validates that `user_rip` is a canonical lower-half Ring-3 address safe for `sysretq`
/// (avoiding the Intel non-canonical `sysret` `#GP` hazard in Ring 0).
#[must_use]
pub const fn is_safe_sysret_rip(user_rip: u64) -> bool {
    match X86Va::canonical(user_rip) {
        Some(va) => va.is_user(),
        None => false,
    }
}

/// Returns the expected Ring-3 selectors for architectural cross-checks.
#[must_use]
pub const fn ring3_selectors_match_star(cfg: SyscallMsrConfig) -> bool {
    cfg.syscall_cs_selector() == KERNEL_CS_SELECTOR
        && cfg.syscall_ss_selector() == KERNEL_DS_SELECTOR
        && cfg.sysret_ss_selector() == USER_SS_SELECTOR
        && cfg.sysret_cs_selector() == USER_CS_SELECTOR
}

#[cfg(test)]
mod tests {
    use core::mem::{offset_of, size_of};

    use super::*;

    #[test]
    fn tss_layout_matches_intel_sdm_104_byte_architecture() {
        assert_eq!(size_of::<TaskStateSegment>(), TSS_SIZE_BYTES);
        assert_eq!(offset_of!(TaskStateSegment, rsp0), 0x04);
        assert_eq!(offset_of!(TaskStateSegment, ist), 0x24);
        assert_eq!(offset_of!(TaskStateSegment, iomap_base), 0x66);

        let mut tss = TaskStateSegment::new(0xFFFF_FFFF_8020_0000)
            .with_ist(1, 0xFFFF_FFFF_8021_0000)
            .unwrap();
        assert_eq!(tss.rsp0(), 0xFFFF_FFFF_8020_0000);
        assert_eq!(tss.ist(1), Some(0xFFFF_FFFF_8021_0000));
        assert_eq!(tss.ist(0), None);
        assert_eq!(tss.ist(8), None);
        assert_eq!(tss.iomap_base(), 104);

        tss.set_rsp0(0xFFFF_FFFF_8030_0000);
        assert_eq!(tss.rsp0(), 0xFFFF_FFFF_8030_0000);
    }

    #[test]
    fn gdt_table_encodes_ring0_ring3_segments_and_64bit_tss_descriptor() {
        let tss_addr = 0xFFFF_FFFF_8012_3450u64;
        let gdt = GdtTable::for_tss_address(tss_addr);
        assert_eq!(gdt.entry(0), Some(0));
        assert_eq!(gdt.tss_base(), tss_addr);
        assert_eq!(gdt.tss_limit(), 103);

        let gdtr = gdt.descriptor(0xFFFF_FFFF_8010_0000);
        assert_eq!(gdtr.limit(), (GDT_SLOTS * 8 - 1) as u16);
        assert_eq!(gdtr.base(), 0xFFFF_FFFF_8010_0000);
    }

    #[test]
    fn syscall_msr_config_matches_idt_selectors_and_rejects_non_canonical_entry() {
        assert!(SyscallMsrConfig::new(0).is_none());
        assert!(SyscallMsrConfig::new(0x0001_0000_0000_0000).is_none());

        let entry = 0xFFFF_FFFF_8000_4000u64;
        let cfg = SyscallMsrConfig::new(entry).unwrap();
        assert_eq!(cfg.lstar(), entry);
        assert!(ring3_selectors_match_star(cfg));
        assert_eq!(cfg.syscall_cs_selector(), 0x0008);
        assert_eq!(cfg.syscall_ss_selector(), 0x0010);
        assert_eq!(cfg.sysret_ss_selector(), 0x001B);
        assert_eq!(cfg.sysret_cs_selector(), 0x0023);
        assert_eq!(cfg.apply_efer(0x500), 0x500 | EFER_SCE | EFER_NXE);
        assert_eq!(
            cfg.fmask() & (RFLAGS_IF | RFLAGS_DF | RFLAGS_TF | RFLAGS_IOPL_MASK | RFLAGS_AC),
            RFLAGS_IF | RFLAGS_DF | RFLAGS_TF | RFLAGS_IOPL_MASK | RFLAGS_AC
        );
    }

    #[test]
    fn sanitize_rflags_and_sysret_rip_guard_against_privilege_escalation() {
        // Attempt to sneak IOPL=3, TF=1, IF=0 back to Ring 3 -> stripped cleanly.
        let hostile = RFLAGS_IOPL_MASK | RFLAGS_TF | RFLAGS_AC | (1 << 6); // ZF=1
        let safe = SyscallMsrConfig::sanitize_user_rflags(hostile);
        assert_eq!(safe & RFLAGS_IOPL_MASK, 0);
        assert_eq!(safe & RFLAGS_TF, 0);
        assert_eq!(safe & RFLAGS_AC, 0);
        assert_ne!(safe & RFLAGS_IF, 0);
        assert_ne!(safe & RFLAGS_RESERVED_ONE, 0);
        assert_ne!(safe & (1 << 6), 0); // ZF preserved

        assert!(is_safe_sysret_rip(0x0000_0000_0040_0000));
        assert!(!is_safe_sysret_rip(0x0001_0000_0000_0000)); // non-canonical
        assert!(!is_safe_sysret_rip(0xFFFF_FFFF_8000_0000)); // kernel higher-half
    }

    #[test]
    fn syscall_cpu_state_has_fixed_swapgs_offsets() {
        assert_eq!(offset_of!(SyscallCpuState, kernel_rsp0), 0x00);
        assert_eq!(offset_of!(SyscallCpuState, user_rsp), 0x08);
    }
}
