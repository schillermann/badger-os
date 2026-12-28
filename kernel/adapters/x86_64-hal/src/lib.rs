//! # `badger-x86_64`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap x86_64 (`Long Mode` / 4-level paging
//! with `W^X` + 12-bit `PCID` / `IDT` / `Local APIC` + `I/O APIC` / `Intel VT-d` & `AMD-Vi`
//! IOMMU / `COM1` UART / `UEFI` + `FAT32 ESP`) architectural HAL, composable *Elegant Objects*
//! decorators, and deterministic test fakes (`Fk*`) backing `adapter-x86_64`.

#![no_std]
#![forbid(unsafe_code)]

pub mod acpi;
pub mod apic;
pub mod context;
pub mod frame_ledger;
#[cfg(feature = "gop")]
pub mod gop;
pub mod gpt_updater;
pub mod idt;
pub mod io;
pub mod iommu;
pub mod limine;
pub mod mmu;
pub mod pci;
pub mod platform;
pub mod power;
pub mod pte;
pub mod ring3;
#[cfg(feature = "gop")]
pub mod screen_console;
pub mod serial;
pub mod uefi;
pub mod uefi_loader;

pub use acpi::{
    extract_aml_i2c_entries, extract_s5_sleep_types, AcpiAuditEvent, AcpiBoardTopology,
    AcpiChecksum, AcpiDiscovery, AcpiFault, AcpiI2cHidTarget, AcpiI2cHost, AcpiMemory,
    AcpiSdtHeader, AcpiTables, AuditedAcpi, BoundedAcpiMemory, ChecksumVerifiedAcpi,
    FadtPowerDescriptor, FakeAcpiMemory, HpetDescriptor, I2cBusAffinity, IoApicDescriptor,
    IommuUnit, IrqPolarity, IrqSourceOverride, IrqTriggerMode, McfgSegment, DMAR_SIGNATURE,
    FACP_SIGNATURE, HPET_SIGNATURE, IVRS_SIGNATURE, MADT_SIGNATURE, MAX_ACPI_I2C_HID_TARGETS,
    MAX_ACPI_I2C_HOSTS, MCFG_SIGNATURE, RSDP_SIGNATURE, RSDP_V1_LEN, RSDP_V2_LEN, SDT_HEADER_LEN,
    SSDT_SIGNATURE, XSDT_SIGNATURE,
};
pub use apic::{
    ApicIrqChip, ApicTimer, ApicTimerCalibrator, CalibratedApicClock, CountedIrqChip,
    FakeNanoClock, FakeTsc, HpetClock, HpetNanoClock, LegacyPicSilencer, MonotonicTsc, NanoClock,
    SafeApicIrqChip, TscSource, APIC_MAX_LINES, APIC_MMIO_SPAN, APIC_TIMER_IRQ_LINE,
    HPET_DEFAULT_PHYS, HPET_MMIO_SPAN, IOAPIC_DEFAULT_PHYS, IRQ_VECTOR_BASE, LAPIC_DEFAULT_PHYS,
    LAPIC_REG_EOI, PIC1_DATA_PORT, PIC2_DATA_PORT, PIC_MASK_ALL,
};
pub use context::{CanonicalContextBank, CountedContextBank, X86ContextBank};
pub use frame_ledger::{AddressPreference, PhysicalFrameLedger, PhysicalSpan};
#[cfg(feature = "gop")]
pub use gop::{
    BgrSwizzledFramebuffer, ClippedGopFramebuffer, CountedGopFramebuffer,
    DoubleBufferedFramebuffer, FakeGopFramebuffer, GopFault, GopFramebuffer, GopSnapshotHash,
    PresentReport, SwizzledColor,
};
pub use gpt_updater::{
    BootSlot, Crc32, DiskUpdater, GptDiskLayout, GptGuid, GptTableCodec, NullUpdateProgress,
    OsVersion, PageBlockDevice, UpdateFault, UpdateMode, UpdateOutcome, UpdatePackage,
    UpdatePackageEncoder, UpdatePackageHeader, UpdatePlan, UpdateProgress, UpdateStage,
    BADGER_DISK_GUID, BIOS_BOOT_PART_GUID, GPT_ENTRY_ARRAY_SECTORS, GPT_ENTRY_COUNT,
    GPT_ENTRY_SIZE, GPT_HEADER_SIZE, GPT_REVISION_1_0, GPT_SECTOR_BYTES, GPT_SIGNATURE,
    GUID_BADGER_STANDBY_BOOT, GUID_BADGER_STORE, GUID_BIOS_BOOT, GUID_EFI_SYSTEM,
    MBR_BOOTCODE_BYTES, MIN_STANDARD_STORE_SECTORS, SLOT_A_PART_GUID, SLOT_A_UUID_STR,
    SLOT_B_PART_GUID, SLOT_B_UUID_STR, STANDARD_BIOS_BOOT_SECTORS, STANDARD_BIOS_BOOT_START_LBA,
    STANDARD_BOOT_SLOT_SECTORS, STORE_PART_GUID, UPDATE_PACKAGE_FORMAT_VERSION,
    UPDATE_PACKAGE_HEADER_BYTES, UPDATE_PACKAGE_MAGIC, UPDATE_PAGE_BYTES, UPDATE_PAGE_SECTORS,
};
pub use idt::{
    IdtEntry, IdtTable, IdtrDescriptor, PageFaultCode, RingTrapQueue, X86SyscallAbi, X86TrapFrame,
    X86TrapVector, IDT_ENTRIES, IDT_INTERRUPT_GATE, IDT_TRAP_GATE, KERNEL_CS_SELECTOR,
    USER_CS_SELECTOR, USER_RFLAGS_DEFAULT, USER_SS_SELECTOR,
};
pub use io::{
    BoundedMmio, BoundedPortBus, BusFault, CountedMmio, CountedPortBus, FakeMmioBus, FakePortBus,
    MmioBus, PortBus, ReadOnlyMmio,
};
pub use iommu::{
    AuditedX86Iommu, DmaRemapEntry, IommuAuditEvent, IommuVendor, RingIommuLog, VendorTaggedIommu,
    X86Iommu, DMA_PTE_READ, DMA_PTE_WRITE,
};
pub use limine::{
    strip_hhdm_offset, BootSessionMode, LimineBootFault, LimineBootSnapshot, LimineMemoryKind,
    RawLimineFramebuffer, RawLimineMemoryEntry, RawLimineModule, LIVE_DEMO_CMDLINE_ARG,
};
pub use mmu::{
    CountedMmu, FakeTlbFence, PcidMode, PcidScopedMmu, SafeX86Mmu, WxGuardedMmu, X86Mmu,
    X86PageTable, X86TlbFence,
};
pub use pci::{
    EcamConfigSpace, FakePciConfigSpace, PciBars, PciBdf, PciClass, PciConfigSpace,
    PciDeviceDescriptor, PciEcamScanner, PciIdentity, PCI_CAP_ID_PM, PCI_CLASS_MASS_STORAGE,
    PCI_CLASS_MULTIMEDIA, PCI_CLASS_SERIAL_BUS, PCI_CMD_BUS_MASTER, PCI_CMD_INTX_DISABLE,
    PCI_CMD_MEMORY_SPACE, PCI_DEVICE_ICH7M_AHCI, PCI_DEVICE_LPT_LP_I2C0, PCI_DEVICE_LPT_LP_I2C1,
    PCI_PROGIF_AHCI, PCI_PROGIF_XHCI, PCI_REG_BAR0, PCI_REG_BAR1, PCI_REG_BAR5, PCI_REG_CAP_PTR,
    PCI_REG_CLASS_REVISION, PCI_REG_COMMAND_STATUS, PCI_REG_HEADER_TYPE, PCI_REG_INTEL_HDA_CGCTL,
    PCI_REG_INTEL_HDA_TCSEL, PCI_REG_PMCSR, PCI_REG_VENDOR_DEVICE, PCI_STATUS_CAP_LIST,
    PCI_SUBCLASS_HDA, PCI_SUBCLASS_SATA, PCI_SUBCLASS_USB, PCI_VENDOR_INTEL,
};
pub use platform::{
    AuditedX86Platform, CpuidLeaf, CpuidSource, FakeCpuid, FakeX86CpuControl,
    IommuEnforcedPlatform, X86CpuControl, X86_64Cpu, X86_64Platform, CPUID_ECX_PCID_BIT,
    CPUID_LEAF_FEATURES,
};
pub use power::{
    encode_s5_pm1_cnt, AcpiPowerController, CmosRtc, PowerFault, RtcTime, ACPI_PM1_CNT_SLP_EN,
    ACPI_PM1_CNT_SLP_TYP_SHIFT, PCI_RESET_CTRL_PORT, PCI_RESET_FULL, PCI_RESET_PREPARE,
    RTC_DATA_PORT, RTC_INDEX_PORT, RTC_PORT_SPAN, RTC_REG_HOURS, RTC_REG_MINUTES, RTC_REG_SECONDS,
    RTC_REG_STATUS_A, RTC_REG_STATUS_B,
};
pub use pte::{
    Cr3TlbAction, Cr3Value, PrivilegeRing, X86Pte, X86Va, CR3_NO_FLUSH, ENTRIES_PER_TABLE,
    KERNEL_HIGHER_HALF_OFFSET, MAX_PCID, PAGE_BYTES, PTE_ACCESSED, PTE_DIRTY, PTE_GLOBAL,
    PTE_NO_EXECUTE, PTE_PCD, PTE_PRESENT, PTE_PWT, PTE_USER, PTE_WRITABLE, X86_USER_VA_LIMIT,
};
pub use ring3::{
    is_safe_sysret_rip, ring3_selectors_match_star, GdtTable, GdtrDescriptor, SyscallCpuState,
    SyscallMsrConfig, TaskStateSegment, EFER_NXE, EFER_SCE, GDT_SLOTS, KERNEL_DS_SELECTOR,
    MSR_IA32_EFER, MSR_IA32_FMASK, MSR_IA32_GS_BASE, MSR_IA32_KERNEL_GS_BASE, MSR_IA32_LSTAR,
    MSR_IA32_STAR, RFLAGS_AC, RFLAGS_DF, RFLAGS_IF, RFLAGS_IOPL_MASK, RFLAGS_RESERVED_ONE,
    RFLAGS_TF, SYSCALL_FMASK_DEFAULT, TSS_SELECTOR, TSS_SIZE_BYTES,
};
#[cfg(feature = "gop")]
pub use screen_console::{FramebufferConsole, ScreenPalette};
pub use serial::{
    Com1Serial, CountedConsole, CrlfConsole, PrefixedConsole, COM1_BASE_PORT, COM1_PORT_SPAN,
    LSR_THRE, UART_LSR_OFFSET,
};
pub use uefi::{
    BootableUefiDisk, EspImageFault, EspImageSource, Fat32EspImage, Fat32Geometry, GopPixelFormat,
    MbrPartitionOffset, MbrPartitionedEsp, UefiBoot, UefiFramebuffer, UefiMemoryKind,
    UefiMemoryRegion, UefiMemoryTable, VerifiedEspImage, VerifiedMbrDisk, DATA_START_SECTOR,
    DEFAULT_MBR_PART_START_LBA, FAT32_BOOT_SIG, FAT32_MIN_CLUSTERS, MBR_PART_TYPE_ESP,
    MIN_ESP_SECTORS, SECTOR_BYTES,
};
pub use uefi_loader::{
    AuditedUefiBoot, BootServicesState, ExitBootServicesStatus, FakeUefiFirmware,
    GopModeDescriptor, GopModeList, NativeResolutionGop, PreferredResolutionGop,
    RawUefiMemoryDescriptor, UefiBootAuditEvent, UefiBootProfile, UefiBootSequence, UefiBootStage,
    UefiFirmware, UefiLoaderFault, UefiMapKey, UefiMemoryMap, UefiMemoryType, ValidatedAcpiHandoff,
    DEFAULT_EXIT_RETRIES, MAX_GOP_MODES, MAX_UEFI_MEMORY_DESCRIPTORS,
};
