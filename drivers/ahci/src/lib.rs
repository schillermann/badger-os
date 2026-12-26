//! # `badger-ahci`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap 64-bit AHCI 1.1+ SATA block driver
//! for Badger OS (targeting the Asus Eee PC 1015PX Intel ICH7-M `8086:27c1` and modern x86_64 PCs):
//! - Architectural HBA & port register constants ([`regs`])
//! - Little-endian SATA Register H2D FIS, Command Header, PRDT & Command Table builders ([`fis`])
//! - Linear `badger-dma` typestate driver ([`AhciPort`]) implementing [`badger_store::BlockDevice`]
//!   with compile-time CPU/DMA exclusion and crash-safe DMA quarantine (`R3`)
//! - Partition-offset confinement decorator ([`PartitionedBlockDevice`]) protecting host disks

#![no_std]
#![forbid(unsafe_code)]

pub mod driver;
pub mod fis;
pub mod regs;

pub use badger_x86_64::{FakeNanoClock, NanoClock};
pub use driver::{
    parse_identify_sectors, AhciDescriptorSink, AhciFault, AhciPort, AhciPortDmaLayout,
    FakeAhciDescriptors, FakeAhciMmio, PartitionedBlockDevice, AHCI_COMRESET_ASSERT_NS,
    AHCI_COMRESET_LINK_TIMEOUT_NS, AHCI_FLUSH_TIMEOUT_NS, AHCI_IO_TIMEOUT_NS,
    AHCI_QUIESCE_TIMEOUT_NS, PAGE_BLOCK_BYTES, SECTORS_PER_PAGE,
};
pub use fis::{
    AhciCommandHeader, AhciCommandTable, AhciPrdtEntry, FisRegH2D, ATA_CMD_FLUSH_CACHE_EXT,
    ATA_CMD_IDENTIFY, ATA_CMD_READ_DMA_EX, ATA_CMD_WRITE_DMA_EX, ATA_DEV_LBA, COMMAND_HEADER_BYTES,
    COMMAND_TABLE_BYTES, FIS_REG_H2D_BYTES, FIS_TYPE_REG_H2D, PRDT_ENTRY_BYTES,
};
pub use regs::{
    port_reg_offset, SataPortStatus, AHCI_MAX_PORTS, AHCI_MMIO_SPAN, HBA_CAP_S64A, HBA_GHC_AE,
    HBA_GHC_HR, HBA_GHC_IE, HBA_REG_CAP, HBA_REG_GHC, HBA_REG_IS, HBA_REG_PI, HBA_REG_VS,
    PX_CMD_CR, PX_CMD_FR, PX_CMD_FRE, PX_CMD_ST, PX_IS_FATAL_MASK, PX_IS_HBDS, PX_IS_HBFS,
    PX_IS_IFS, PX_IS_TFES, PX_REG_CI, PX_REG_CLB, PX_REG_CLBU, PX_REG_CMD, PX_REG_FB, PX_REG_FBU,
    PX_REG_IE, PX_REG_IS, PX_REG_SACT, PX_REG_SCTL, PX_REG_SERR, PX_REG_SIG, PX_REG_SSTS,
    PX_REG_TFD, PX_TFD_BSY, PX_TFD_DRQ, PX_TFD_ERR, SATA_SIG_ATA, SCTL_DET_COMRESET, SCTL_DET_MASK,
    SCTL_DET_NONE, SSTS_DET_PRESENT, SSTS_IPM_ACTIVE,
};
