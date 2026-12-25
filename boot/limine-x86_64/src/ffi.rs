//! Isolated minimal Limine Boot Protocol x86_64 FFI adapter ([`LimineBootReader`]).
//!
//! All `unsafe` Limine protocol request statics and bootloader-populated response pointer
//! dereferences are strictly confined to this module; validation, HHDM address normalization,
//! pixel-format decoding, memory-map translation, and ADR-005 profile isolation live in
//! `#![forbid(unsafe_code)]` `badger_x86_64::limine`.

use core::cell::UnsafeCell;
use core::ptr;

#[cfg(feature = "profile-desktop")]
use badger_x86_64::RawLimineFramebuffer;
use badger_x86_64::{
    BootSessionMode, LimineBootFault, LimineBootSnapshot, LimineMemoryKind, RawLimineMemoryEntry,
    RawLimineModule,
};

/// Shared 128-bit Limine Boot Protocol request prefix (`LIMINE_COMMON_MAGIC`).
const LIMINE_COMMON_MAGIC_0: u64 = 0xc7b1_dd30_df4c_8b88;
const LIMINE_COMMON_MAGIC_1: u64 = 0x0a82_e883_a194_f07b;

/// Limine Base Revision 2 (broadly supported across Limine v7.x, v8.x, v9.x, and v10.x).
const LIMINE_TARGET_BASE_REVISION: u64 = 2;

/// Interior-mutable `#[repr(transparent)]` wrapper for Limine request statics patched in place
/// by the bootloader prior to `_start` without using `static mut`.
#[repr(transparent)]
struct LimineCell<T>(UnsafeCell<T>);

// SAFETY: Limine patches these statics strictly before transferring single-core control to `_start`;
// after `_start` begins, they are only read via volatile loads.
unsafe impl<T> Sync for LimineCell<T> {}

impl<T> LimineCell<T> {
    const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    const fn as_ptr(&self) -> *const T {
        self.0.get()
    }
}

/// Requested kernel boot stack size (256 KiB, comfortably covering page-table pool + compositor).
const LIMINE_STACK_SIZE_BYTES: u64 = 256 * 1024;

#[repr(C)]
struct LimineStackSizeResponse {
    revision: u64,
}

#[repr(C)]
struct LimineStackSizeRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineStackSizeResponse,
    stack_size: u64,
}

#[repr(C)]
struct LimineHhdmResponse {
    revision: u64,
    offset: u64,
}

#[repr(C)]
struct LimineHhdmRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineHhdmResponse,
}

#[repr(C)]
struct LimineRsdpResponse {
    revision: u64,
    address: *const u8,
}

#[repr(C)]
struct LimineRsdpRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineRsdpResponse,
}

#[repr(C)]
struct LimineMemmapEntry {
    base: u64,
    length: u64,
    entry_type: u64,
}

#[repr(C)]
struct LimineMemmapResponse {
    revision: u64,
    entry_count: u64,
    entries: *const *const LimineMemmapEntry,
}

#[repr(C)]
struct LimineMemmapRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineMemmapResponse,
}

#[repr(C)]
struct LimineFile {
    revision: u64,
    address: *const u8,
    size: u64,
    path: *const u8,
    cmdline: *const u8,
}

#[repr(C)]
struct LimineModuleResponse {
    revision: u64,
    module_count: u64,
    modules: *const *const LimineFile,
}

#[repr(C)]
struct LimineModuleRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineModuleResponse,
}

#[repr(C)]
struct LimineKernelFileResponse {
    revision: u64,
    kernel_file: *const LimineFile,
}

#[repr(C)]
struct LimineKernelFileRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineKernelFileResponse,
}

#[cfg(feature = "profile-desktop")]
#[repr(C)]
struct LimineFramebuffer {
    address: *mut u8,
    width: u64,
    height: u64,
    pitch: u64,
    bpp: u16,
    memory_model: u8,
    red_mask_size: u8,
    red_mask_shift: u8,
    green_mask_size: u8,
    green_mask_shift: u8,
    blue_mask_size: u8,
    blue_mask_shift: u8,
}

#[cfg(feature = "profile-desktop")]
#[repr(C)]
struct LimineFramebufferResponse {
    revision: u64,
    framebuffer_count: u64,
    framebuffers: *const *const LimineFramebuffer,
}

#[cfg(feature = "profile-desktop")]
#[repr(C)]
struct LimineFramebufferRequest {
    id: [u64; 4],
    revision: u64,
    response: *const LimineFramebufferResponse,
}

/// Start delimiter scanned by Limine (`LIMINE_REQUESTS_START_MARKER`).
#[used]
#[link_section = ".limine_requests_start"]
static REQUESTS_START_MARKER: [u64; 4] = [
    0xf6b8_f4b3_9de7_d1ae,
    0xfab9_1a69_40fc_b9cf,
    0x785c_6ed0_15d3_e316,
    0x181e_920a_7852_b9d9,
];

/// Limine Base Revision tag (`LIMINE_BASE_REVISION(2)`).
#[used]
#[link_section = ".limine_requests"]
static BASE_REVISION: LimineCell<[u64; 3]> = LimineCell::new([
    0xf956_2b2d_5c95_a6c8,
    0x6a7b_3849_4453_6bdc,
    LIMINE_TARGET_BASE_REVISION,
]);

/// Limine stack size request (`LIMINE_STACK_SIZE_REQUEST`, 256 KiB).
#[used]
#[link_section = ".limine_requests"]
static STACK_SIZE_REQUEST: LimineCell<LimineStackSizeRequest> =
    LimineCell::new(LimineStackSizeRequest {
        id: [
            LIMINE_COMMON_MAGIC_0,
            LIMINE_COMMON_MAGIC_1,
            0x224e_f046_0a8e_8926,
            0xe1cb_0fc2_5f46_ea3d,
        ],
        revision: 0,
        response: ptr::null(),
        stack_size: LIMINE_STACK_SIZE_BYTES,
    });

/// Limine Higher-Half Direct Map request (`LIMINE_HHDM_REQUEST`).
#[used]
#[link_section = ".limine_requests"]
static HHDM_REQUEST: LimineCell<LimineHhdmRequest> = LimineCell::new(LimineHhdmRequest {
    id: [
        LIMINE_COMMON_MAGIC_0,
        LIMINE_COMMON_MAGIC_1,
        0x48dc_f1cb_8ad2_b852,
        0x6398_4e95_9a98_244b,
    ],
    revision: 0,
    response: ptr::null(),
});

/// Limine ACPI RSDP request (`LIMINE_RSDP_REQUEST`).
#[used]
#[link_section = ".limine_requests"]
static RSDP_REQUEST: LimineCell<LimineRsdpRequest> = LimineCell::new(LimineRsdpRequest {
    id: [
        LIMINE_COMMON_MAGIC_0,
        LIMINE_COMMON_MAGIC_1,
        0xc5e7_7b6b_397e_7b43,
        0x2763_7845_accd_cf3c,
    ],
    revision: 0,
    response: ptr::null(),
});

/// Limine physical memory map request (`LIMINE_MEMMAP_REQUEST`).
#[used]
#[link_section = ".limine_requests"]
static MEMMAP_REQUEST: LimineCell<LimineMemmapRequest> = LimineCell::new(LimineMemmapRequest {
    id: [
        LIMINE_COMMON_MAGIC_0,
        LIMINE_COMMON_MAGIC_1,
        0x67cf_3d9d_378a_806f,
        0xe304_acdf_c50c_3c62,
    ],
    revision: 0,
    response: ptr::null(),
});

/// Limine linear framebuffer request (`LIMINE_FRAMEBUFFER_REQUEST`, desktop profile only per ADR-005).
#[cfg(feature = "profile-desktop")]
#[used]
#[link_section = ".limine_requests"]
static FRAMEBUFFER_REQUEST: LimineCell<LimineFramebufferRequest> =
    LimineCell::new(LimineFramebufferRequest {
        id: [
            LIMINE_COMMON_MAGIC_0,
            LIMINE_COMMON_MAGIC_1,
            0x9d58_27dc_d881_dd75,
            0xa314_8604_f6fa_b11b,
        ],
        revision: 0,
        response: ptr::null(),
    });

/// Limine boot module request (`LIMINE_MODULE_REQUEST`) used by the USB installer/updater
/// entry to hand `badger-update.bin` directly in RAM without requiring a USB mass-storage driver.
#[used]
#[link_section = ".limine_requests"]
static MODULE_REQUEST: LimineCell<LimineModuleRequest> = LimineCell::new(LimineModuleRequest {
    id: [
        LIMINE_COMMON_MAGIC_0,
        LIMINE_COMMON_MAGIC_1,
        0x3e7e_2797_02be_32af,
        0xca1c_4f3b_d128_0cee,
    ],
    revision: 0,
    response: ptr::null(),
});

/// Limine kernel/executable file request (`LIMINE_KERNEL_FILE_REQUEST`) used to read the entry's
/// `cmdline:` string (e.g. `badger.mode=live-demo` for volatile USB Live-Demo boots).
#[used]
#[link_section = ".limine_requests"]
static KERNEL_FILE_REQUEST: LimineCell<LimineKernelFileRequest> =
    LimineCell::new(LimineKernelFileRequest {
        id: [
            LIMINE_COMMON_MAGIC_0,
            LIMINE_COMMON_MAGIC_1,
            0xad97_e90e_83f1_ed67,
            0x31eb_5d1c_5ff2_3b69,
        ],
        revision: 0,
        response: ptr::null(),
    });

/// End delimiter scanned by Limine (`LIMINE_REQUESTS_END_MARKER`).
#[used]
#[link_section = ".limine_requests_end"]
static REQUESTS_END_MARKER: [u64; 2] = [0xadc0_e053_1bb1_0d03, 0x9572_709f_3176_4c62];

/// Minimal FFI reader harvesting Limine bootloader responses into an immutable
/// [`LimineBootSnapshot`].
pub struct LimineBootReader;

impl LimineBootReader {
    /// Primary code-free constructor.
    pub const fn new() -> Self {
        Self
    }

    /// Validates the Limine base revision and snapshots HHDM, RSDP, memory map, and
    /// (in `profile-desktop`) the primary linear framebuffer.
    pub fn read_snapshot(&self) -> Result<LimineBootSnapshot<16>, LimineBootFault> {
        // SAFETY: Limine patches `BASE_REVISION[2]` to `0` before `_start` if the requested
        // base revision is supported.
        let rev_slot = unsafe { ptr::read_volatile(BASE_REVISION.as_ptr().cast::<[u64; 3]>())[2] };
        if rev_slot != 0 {
            return Err(LimineBootFault::UnsupportedBaseRevision);
        }

        let hhdm_offset = self.read_hhdm_offset()?;
        let mut snapshot = LimineBootSnapshot::<16>::new(hhdm_offset);

        if let Some(rsdp_addr) = self.read_rsdp_addr() {
            snapshot = snapshot.with_rsdp(rsdp_addr);
        }

        #[cfg(feature = "profile-desktop")]
        if let Some(fb) = self.read_primary_framebuffer() {
            snapshot = snapshot.with_framebuffer(fb);
        }

        if let Some(module) = self.read_update_module() {
            snapshot = snapshot.with_update_module(module);
        }

        snapshot = snapshot.with_boot_mode(self.read_boot_mode());
        snapshot = self.populate_memmap(snapshot);
        Ok(snapshot)
    }

    fn read_boot_mode(&self) -> BootSessionMode {
        /// Strict upper bound on bootloader command-line bytes scanned before NUL termination.
        const MAX_CMDLINE_BYTES: usize = 256;

        // SAFETY: Volatile read of bootloader-patched kernel file response pointer.
        let resp_ptr = unsafe { ptr::read_volatile(&(*KERNEL_FILE_REQUEST.as_ptr()).response) };
        if resp_ptr.is_null() {
            return BootSessionMode::Persistent;
        }
        // SAFETY: Non-null Limine kernel file response; verify non-null file and cmdline pointers
        // before scanning a bounded NUL-terminated ASCII/UTF-8 C string.
        unsafe {
            let file_ptr = (*resp_ptr).kernel_file;
            if file_ptr.is_null() {
                return BootSessionMode::Persistent;
            }
            let cmdline_ptr = (*file_ptr).cmdline;
            if cmdline_ptr.is_null() {
                return BootSessionMode::Persistent;
            }
            let mut len = 0usize;
            while len < MAX_CMDLINE_BYTES && *cmdline_ptr.add(len) != 0 {
                len += 1;
            }
            let bytes = core::slice::from_raw_parts(cmdline_ptr, len);
            core::str::from_utf8(bytes)
                .map(BootSessionMode::from_cmdline)
                .unwrap_or(BootSessionMode::Persistent)
        }
    }

    fn read_update_module(&self) -> Option<RawLimineModule> {
        // SAFETY: Volatile read of bootloader-patched module response pointer.
        let resp_ptr = unsafe { ptr::read_volatile(&(*MODULE_REQUEST.as_ptr()).response) };
        if resp_ptr.is_null() {
            return None;
        }
        // SAFETY: Non-null Limine module response; verify count > 0 and non-null array/entry.
        unsafe {
            let resp = &*resp_ptr;
            if resp.module_count == 0 || resp.modules.is_null() {
                return None;
            }
            let file_ptr = *resp.modules;
            if file_ptr.is_null() {
                return None;
            }
            let file = &*file_ptr;
            let addr = file.address as usize as u64;
            let module = RawLimineModule::new(addr, file.size);
            if module.is_valid() {
                Some(module)
            } else {
                None
            }
        }
    }

    fn read_hhdm_offset(&self) -> Result<u64, LimineBootFault> {
        // SAFETY: Volatile read prevents LLVM from folding the initial null pointer.
        let resp_ptr = unsafe { ptr::read_volatile(&(*HHDM_REQUEST.as_ptr()).response) };
        if resp_ptr.is_null() {
            return Err(LimineBootFault::MissingHhdm);
        }
        // SAFETY: Non-null response pointer was populated by Limine in valid direct-mapped memory.
        Ok(unsafe { (*resp_ptr).offset })
    }

    fn read_rsdp_addr(&self) -> Option<u64> {
        // SAFETY: Volatile read of bootloader-patched response pointer.
        let resp_ptr = unsafe { ptr::read_volatile(&(*RSDP_REQUEST.as_ptr()).response) };
        if resp_ptr.is_null() {
            return None;
        }
        // SAFETY: Non-null Limine RSDP response pointer.
        let addr = unsafe { (*resp_ptr).address as usize as u64 };
        if addr == 0 {
            None
        } else {
            Some(addr)
        }
    }

    #[cfg(feature = "profile-desktop")]
    fn read_primary_framebuffer(&self) -> Option<RawLimineFramebuffer> {
        // SAFETY: Volatile read of bootloader-patched framebuffer response pointer.
        let resp_ptr = unsafe { ptr::read_volatile(&(*FRAMEBUFFER_REQUEST.as_ptr()).response) };
        if resp_ptr.is_null() {
            return None;
        }
        // SAFETY: Non-null Limine framebuffer response; verify count > 0 and non-null array/entry.
        unsafe {
            let resp = &*resp_ptr;
            if resp.framebuffer_count == 0 || resp.framebuffers.is_null() {
                return None;
            }
            let fb_ptr = *resp.framebuffers;
            if fb_ptr.is_null() {
                return None;
            }
            let fb = &*fb_ptr;
            Some(RawLimineFramebuffer::new(
                fb.address as usize as u64,
                fb.width,
                fb.height,
                fb.pitch,
                fb.bpp,
                fb.red_mask_shift,
                fb.green_mask_shift,
                fb.blue_mask_shift,
            ))
        }
    }

    fn populate_memmap(&self, mut snapshot: LimineBootSnapshot<16>) -> LimineBootSnapshot<16> {
        // SAFETY: Volatile read of bootloader-patched memory-map response pointer.
        let resp_ptr = unsafe { ptr::read_volatile(&(*MEMMAP_REQUEST.as_ptr()).response) };
        if resp_ptr.is_null() {
            return snapshot;
        }
        // SAFETY: Non-null Limine memmap response; bounded by `entry_count` and snapshot capacity.
        unsafe {
            let resp = &*resp_ptr;
            if resp.entries.is_null() {
                return snapshot;
            }
            let count = usize::try_from(resp.entry_count).unwrap_or(0);
            let mut i = 0usize;
            while i < count {
                let entry_ptr = *resp.entries.add(i);
                if !entry_ptr.is_null() {
                    let entry = &*entry_ptr;
                    snapshot = snapshot.with_memory_entry(RawLimineMemoryEntry::new(
                        entry.base,
                        entry.length,
                        LimineMemoryKind::from_raw(entry.entry_type),
                    ));
                }
                i += 1;
            }
        }
        snapshot
    }
}
