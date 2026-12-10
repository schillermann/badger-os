//! Isolated minimal UEFI 2.x x86_64 FFI adapter (`RawUefiFirmware` & `IdentityAcpiMemory`).
//!
//! All `unsafe` UEFI firmware table dereferences are strictly confined to this module; the
//! complete boot sequence (RSDP v2 verification, GOP resolution selection, memory-map
//! normalization, `ExitBootServices` retry, and ring-buffer audit logging) is delegated to
//! `#![forbid(unsafe_code)]` `badger_x86_64::uefi_loader`.

use core::ffi::c_void;
use core::ptr;

use badger_x86_64::{
    AcpiFault, AcpiMemory, ExitBootServicesStatus, GopModeDescriptor, GopModeList, GopPixelFormat,
    RawUefiMemoryDescriptor, UefiFirmware, UefiFramebufferInfo, UefiLoaderFault, UefiMapKey,
    UefiMemoryMap, UefiMemoryType, MAX_GOP_MODES, MAX_UEFI_MEMORY_DESCRIPTORS,
};

/// UEFI `EFI_SUCCESS` status code.
pub const EFI_SUCCESS: usize = 0;
/// UEFI `EFI_LOAD_ERROR` status code (`EFI_ERROR_BIT | 1`).
pub const EFI_LOAD_ERROR: usize = (1usize << (usize::BITS - 1)) | 1;
/// UEFI `EFI_INVALID_PARAMETER` status code (`EFI_ERROR_BIT | 2`).
const EFI_INVALID_PARAMETER: usize = (1usize << (usize::BITS - 1)) | 2;

/// UEFI 128-bit GUID value object (`#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct EfiGuid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

impl EfiGuid {
    /// Primary code-free constructor.
    pub const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4,
        }
    }
}

/// Standard UEFI `EFI_ACPI_20_TABLE_GUID` (`8868e871-e4f1-11d3-bc22-0080c73c8881`).
const ACPI_20_TABLE_GUID: EfiGuid = EfiGuid::new(
    0x8868_E871,
    0xE4F1,
    0x11D3,
    [0xBC, 0x22, 0x00, 0x80, 0xC7, 0x3C, 0x88, 0x81],
);

/// Standard UEFI `EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID` (`9042a9de-23dc-4a38-96fb-7aded080516a`).
const EFI_GOP_GUID: EfiGuid = EfiGuid::new(
    0x9042_A9DE,
    0x23DC,
    0x4A38,
    [0x96, 0xFB, 0x7A, 0xDE, 0xD0, 0x80, 0x51, 0x6A],
);

#[repr(C)]
pub struct EfiTableHeader {
    pub signature: u64,
    pub revision: u32,
    pub header_size: u32,
    pub crc32: u32,
    pub reserved: u32,
}

#[repr(C)]
pub struct EfiConfigurationTable {
    pub vendor_guid: EfiGuid,
    pub vendor_table: *const c_void,
}

#[repr(C)]
pub struct EfiSystemTable {
    pub hdr: EfiTableHeader,
    pub firmware_vendor: *const u16,
    pub firmware_revision: u32,
    pub console_in_handle: usize,
    pub con_in: *mut c_void,
    pub console_out_handle: usize,
    pub con_out: *mut c_void,
    pub standard_error_handle: usize,
    pub std_err: *mut c_void,
    pub runtime_services: *mut c_void,
    pub boot_services: *mut EfiBootServices,
    pub number_of_table_entries: usize,
    pub configuration_table: *const EfiConfigurationTable,
}

#[repr(C)]
pub struct EfiMemoryDescriptor {
    pub memory_type: u32,
    pub pad: u32,
    pub physical_start: u64,
    pub virtual_start: u64,
    pub number_of_pages: u64,
    pub attribute: u64,
}

type GetMemoryMapFn = extern "efiapi" fn(
    memory_map_size: *mut usize,
    memory_map: *mut u8,
    map_key: *mut usize,
    descriptor_size: *mut usize,
    descriptor_version: *mut u32,
) -> usize;

type ExitBootServicesFn = extern "efiapi" fn(image_handle: usize, map_key: usize) -> usize;

type LocateProtocolFn = extern "efiapi" fn(
    protocol: *const EfiGuid,
    registration: *mut c_void,
    interface: *mut *mut c_void,
) -> usize;

#[repr(C)]
pub struct EfiBootServices {
    pub hdr: EfiTableHeader,
    pub raise_tpl: *const c_void,
    pub restore_tpl: *const c_void,
    pub allocate_pages: *const c_void,
    pub free_pages: *const c_void,
    pub get_memory_map: GetMemoryMapFn,
    pub allocate_pool: *const c_void,
    pub free_pool: *const c_void,
    pub create_event: *const c_void,
    pub set_timer: *const c_void,
    pub wait_for_event: *const c_void,
    pub signal_event: *const c_void,
    pub close_event: *const c_void,
    pub check_event: *const c_void,
    pub install_protocol_interface: *const c_void,
    pub reinstall_protocol_interface: *const c_void,
    pub uninstall_protocol_interface: *const c_void,
    pub handle_protocol: *const c_void,
    pub reserved: *const c_void,
    pub register_protocol_notify: *const c_void,
    pub locate_handle: *const c_void,
    pub locate_device_path: *const c_void,
    pub install_configuration_table: *const c_void,
    pub load_image: *const c_void,
    pub start_image: *const c_void,
    pub exit: *const c_void,
    pub unload_image: *const c_void,
    pub exit_boot_services: ExitBootServicesFn,
    pub get_next_monotonic_count: *const c_void,
    pub stall: *const c_void,
    pub set_watchdog_timer: *const c_void,
    pub connect_controller: *const c_void,
    pub disconnect_controller: *const c_void,
    pub open_protocol: *const c_void,
    pub close_protocol: *const c_void,
    pub open_protocol_information: *const c_void,
    pub protocols_per_handle: *const c_void,
    pub locate_handle_buffer: *const c_void,
    pub locate_protocol: LocateProtocolFn,
}

#[repr(C)]
struct EfiGraphicsOutputModeInformation {
    version: u32,
    horizontal_resolution: u32,
    vertical_resolution: u32,
    pixel_format: u32,
    pixel_information: [u32; 4],
    pixels_per_scan_line: u32,
}

#[repr(C)]
struct EfiGraphicsOutputProtocolMode {
    max_mode: u32,
    mode: u32,
    info: *const EfiGraphicsOutputModeInformation,
    size_of_info: usize,
    frame_buffer_base: u64,
    frame_buffer_size: usize,
}

type GopQueryModeFn = extern "efiapi" fn(
    this: *const EfiGraphicsOutputProtocol,
    mode_number: u32,
    size_of_info: *mut usize,
    info: *mut *const EfiGraphicsOutputModeInformation,
) -> usize;

type GopSetModeFn =
    extern "efiapi" fn(this: *mut EfiGraphicsOutputProtocol, mode_number: u32) -> usize;

#[repr(C)]
struct EfiGraphicsOutputProtocol {
    query_mode: GopQueryModeFn,
    set_mode: GopSetModeFn,
    blt: *const c_void,
    mode: *const EfiGraphicsOutputProtocolMode,
}

/// Fixed stack scratchpad for `EFI_BOOT_SERVICES.GetMemoryMap` (zero-heap).
const MEMORY_MAP_SCRATCH_BYTES: usize = 8192;

/// Identity-mapped physical memory reader for pre-`ExitBootServices` ACPI RSDP v2 validation,
/// always confined by `BoundedAcpiMemory`.
#[derive(Clone, Copy, Debug, Default)]
pub struct IdentityAcpiMemory;

impl IdentityAcpiMemory {
    /// Primary code-free constructor.
    pub const fn new() -> Self {
        Self
    }
}

impl AcpiMemory for IdentityAcpiMemory {
    fn read_bytes(&self, phys: u64, dst: &mut [u8]) -> Result<(), AcpiFault> {
        let base = usize::try_from(phys).map_err(|_| AcpiFault::OutOfBounds {
            phys,
            len: dst.len(),
        })?;
        // SAFETY: Caller confines `phys..phys+dst.len()` to identity-mapped UEFI RAM via
        // `BoundedAcpiMemory`.
        let src = unsafe { core::slice::from_raw_parts(base as *const u8, dst.len()) };
        dst.copy_from_slice(src);
        Ok(())
    }
}

/// Immutable UEFI `EFI_GRAPHICS_PIXEL_FORMAT` discriminant value object.
#[derive(Clone, Copy)]
struct EfiPixelFormat {
    raw: u32,
}

impl EfiPixelFormat {
    const fn new(raw: u32) -> Self {
        Self { raw }
    }

    const fn to_gop_format(self) -> Option<GopPixelFormat> {
        match self.raw {
            0 => Some(GopPixelFormat::Rgbx8888),
            1 => Some(GopPixelFormat::Bgrx8888),
            _ => None,
        }
    }
}

/// Minimal FFI adapter exposing a live UEFI `EFI_SYSTEM_TABLE` behind [`UefiFirmware`].
pub struct RawUefiFirmware {
    image_handle: usize,
    system_table: *mut EfiSystemTable,
    memory_map_buf: [u8; MEMORY_MAP_SCRATCH_BYTES],
}

impl RawUefiFirmware {
    /// Primary code-free constructor.
    pub const fn new(image_handle: usize, system_table: *mut EfiSystemTable) -> Self {
        Self {
            image_handle,
            system_table,
            memory_map_buf: [0u8; MEMORY_MAP_SCRATCH_BYTES],
        }
    }

    fn boot_services(&self) -> Result<&EfiBootServices, UefiLoaderFault> {
        if self.system_table.is_null() {
            return Err(UefiLoaderFault::MemoryMapUnavailable);
        }
        // SAFETY: UEFI firmware guarantees `system_table` is valid until `ExitBootServices`.
        let st = unsafe { &*self.system_table };
        if st.boot_services.is_null() {
            return Err(UefiLoaderFault::BootServicesAlreadyExited);
        }
        // SAFETY: `boot_services` is non-null and valid while Boot Services are active.
        Ok(unsafe { &*st.boot_services })
    }

    fn locate_gop(&self) -> Result<*mut EfiGraphicsOutputProtocol, UefiLoaderFault> {
        let bs = self.boot_services()?;
        let mut iface: *mut c_void = ptr::null_mut();
        let status = (bs.locate_protocol)(&EFI_GOP_GUID, ptr::null_mut(), &mut iface);
        if status != EFI_SUCCESS || iface.is_null() {
            return Err(UefiLoaderFault::GopUnavailable);
        }
        Ok(iface.cast::<EfiGraphicsOutputProtocol>())
    }
}

impl UefiFirmware for RawUefiFirmware {
    fn acpi_rsdp_phys(&mut self) -> Result<u64, UefiLoaderFault> {
        if self.system_table.is_null() {
            return Err(UefiLoaderFault::RsdpMissing);
        }
        // SAFETY: UEFI firmware provides `number_of_table_entries` valid entries at `configuration_table`.
        let entries = unsafe {
            let st = &*self.system_table;
            if st.configuration_table.is_null() {
                return Err(UefiLoaderFault::RsdpMissing);
            }
            core::slice::from_raw_parts(st.configuration_table, st.number_of_table_entries)
        };
        for entry in entries {
            if entry.vendor_guid == ACPI_20_TABLE_GUID && !entry.vendor_table.is_null() {
                return Ok(entry.vendor_table as usize as u64);
            }
        }
        Err(UefiLoaderFault::RsdpMissing)
    }

    fn query_gop_modes(&mut self) -> Result<GopModeList<MAX_GOP_MODES>, UefiLoaderFault> {
        let gop_ptr = self.locate_gop()?;
        // SAFETY: `gop_ptr` was returned by UEFI `LocateProtocol(EFI_GOP_GUID)`.
        let gop = unsafe { &*gop_ptr };
        if gop.mode.is_null() {
            return Err(UefiLoaderFault::GopUnavailable);
        }
        // SAFETY: `gop.mode` is non-null per UEFI GOP contract.
        let mode = unsafe { &*gop.mode };
        let max_mode = mode.max_mode;
        let fb_base = mode.frame_buffer_base;

        let mut list = GopModeList::empty();
        let mut mode_id = 0u32;
        while mode_id < max_mode && list.count() < MAX_GOP_MODES {
            let mut info_size = 0usize;
            let mut info_ptr: *const EfiGraphicsOutputModeInformation = ptr::null();
            let status = (gop.query_mode)(gop_ptr, mode_id, &mut info_size, &mut info_ptr);
            if status == EFI_SUCCESS && !info_ptr.is_null() {
                // SAFETY: `QueryMode` succeeded and populated `info_ptr`.
                let info = unsafe { &*info_ptr };
                if let Some(fmt) = EfiPixelFormat::new(info.pixel_format).to_gop_format() {
                    let fb = UefiFramebufferInfo::with_format(
                        fb_base,
                        info.horizontal_resolution,
                        info.vertical_resolution,
                        info.pixels_per_scan_line,
                        fmt,
                    );
                    list = list.with_mode(GopModeDescriptor::new(mode_id, fb));
                }
            }
            mode_id += 1;
        }
        if list.count() == 0 {
            return Err(UefiLoaderFault::NoCompatibleGopMode);
        }
        Ok(list)
    }

    fn select_gop_mode(&mut self, mode_id: u32) -> Result<UefiFramebufferInfo, UefiLoaderFault> {
        let gop_ptr = self.locate_gop()?;
        // SAFETY: `gop_ptr` was returned by UEFI `LocateProtocol(EFI_GOP_GUID)`.
        let gop = unsafe { &*gop_ptr };
        let status = (gop.set_mode)(gop_ptr, mode_id);
        if status != EFI_SUCCESS {
            return Err(UefiLoaderFault::UnknownGopMode { mode_id });
        }
        if gop.mode.is_null() {
            return Err(UefiLoaderFault::GopUnavailable);
        }
        // SAFETY: `SetMode` succeeded and updated `gop.mode` + `gop.mode.info`.
        let mode = unsafe { &*gop.mode };
        if mode.info.is_null() {
            return Err(UefiLoaderFault::GopUnavailable);
        }
        // SAFETY: `mode.info` is non-null after successful `SetMode`.
        let info = unsafe { &*mode.info };
        let fmt = EfiPixelFormat::new(info.pixel_format)
            .to_gop_format()
            .ok_or(UefiLoaderFault::NoCompatibleGopMode)?;
        Ok(UefiFramebufferInfo::with_format(
            mode.frame_buffer_base,
            info.horizontal_resolution,
            info.vertical_resolution,
            info.pixels_per_scan_line,
            fmt,
        ))
    }

    fn memory_map(
        &mut self,
    ) -> Result<UefiMemoryMap<MAX_UEFI_MEMORY_DESCRIPTORS>, UefiLoaderFault> {
        let bs = self.boot_services()?;
        let mut map_size = self.memory_map_buf.len();
        let mut map_key = 0usize;
        let mut desc_size = 0usize;
        let mut desc_version = 0u32;
        let status = (bs.get_memory_map)(
            &mut map_size,
            self.memory_map_buf.as_mut_ptr(),
            &mut map_key,
            &mut desc_size,
            &mut desc_version,
        );
        if status != EFI_SUCCESS || desc_size < core::mem::size_of::<EfiMemoryDescriptor>() {
            return Err(UefiLoaderFault::MemoryMapUnavailable);
        }

        let mut map = UefiMemoryMap::empty(UefiMapKey::new(map_key));
        let mut offset = 0usize;
        while offset + desc_size <= map_size && map.count() < MAX_UEFI_MEMORY_DESCRIPTORS {
            // SAFETY: `offset + desc_size <= map_size <= self.memory_map_buf.len()` and
            // `desc_size >= size_of::<EfiMemoryDescriptor>()`; `read_unaligned` handles arbitrary
            // firmware descriptor strides safely.
            let raw = unsafe {
                self.memory_map_buf
                    .as_ptr()
                    .add(offset)
                    .cast::<EfiMemoryDescriptor>()
                    .read_unaligned()
            };
            map = map.with_descriptor(RawUefiMemoryDescriptor::new(
                UefiMemoryType::from_raw(raw.memory_type),
                raw.physical_start,
                raw.number_of_pages,
                raw.attribute,
            ));
            offset += desc_size;
        }
        Ok(map)
    }

    fn exit_boot_services(
        &mut self,
        map_key: UefiMapKey,
    ) -> Result<ExitBootServicesStatus, UefiLoaderFault> {
        let bs = self.boot_services()?;
        let status = (bs.exit_boot_services)(self.image_handle, map_key.raw());
        match status {
            EFI_SUCCESS => Ok(ExitBootServicesStatus::Exited),
            EFI_INVALID_PARAMETER => Ok(ExitBootServicesStatus::StaleMapKey),
            _ => Err(UefiLoaderFault::ExitBootServicesRejected { attempts: 1 }),
        }
    }
}
