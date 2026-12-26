//! Architectural AHCI 1.1+ Host Bus Adapter (HBA) and per-port MMIO register offsets & bitfields.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

/// Required MMIO aperture span covering Generic Host Control (`0x000..0x100`) and up to 32 ports
/// (`0x100 + 32 * 0x80 = 0x1100`), rounded to 8 KiB.
pub const AHCI_MMIO_SPAN: usize = 0x2000;

/// Maximum number of SATA ports addressable by a single AHCI 1.1+ HBA.
pub const AHCI_MAX_PORTS: usize = 32;

// ---------------------------------------------------------------------------
// Generic Host Control registers (relative to BAR5 / ABAR)
// ---------------------------------------------------------------------------

/// HBA Capabilities (`CAP`).
pub const HBA_REG_CAP: usize = 0x00;
/// Global HBA Control (`GHC`).
pub const HBA_REG_GHC: usize = 0x04;
/// Interrupt Status (`IS`).
pub const HBA_REG_IS: usize = 0x08;
/// Ports Implemented bitmask (`PI`).
pub const HBA_REG_PI: usize = 0x0C;
/// AHCI Version (`VS`, e.g. `0x0001_0100` for AHCI 1.1).
pub const HBA_REG_VS: usize = 0x10;

/// `CAP` bit 31: Supports 64-bit Addressing (`S64A`).
pub const HBA_CAP_S64A: u32 = 1 << 31;
/// `GHC` bit 0: HBA Reset (`HR`).
pub const HBA_GHC_HR: u32 = 1 << 0;
/// `GHC` bit 1: Interrupt Enable (`IE`).
pub const HBA_GHC_IE: u32 = 1 << 1;
/// `GHC` bit 31: AHCI Enable (`AE`).
pub const HBA_GHC_AE: u32 = 1 << 31;

// ---------------------------------------------------------------------------
// Port-specific registers (`0x100 + port * 0x80`)
// ---------------------------------------------------------------------------

/// Command List Base Address (lower 32 bits, 1 KiB aligned).
pub const PX_REG_CLB: usize = 0x00;
/// Command List Base Address Upper 32 bits.
pub const PX_REG_CLBU: usize = 0x04;
/// FIS Base Address (lower 32 bits, 256-byte aligned).
pub const PX_REG_FB: usize = 0x08;
/// FIS Base Address Upper 32 bits.
pub const PX_REG_FBU: usize = 0x0C;
/// Port Interrupt Status (`PxIS`).
pub const PX_REG_IS: usize = 0x10;
/// Port Interrupt Enable (`PxIE`).
pub const PX_REG_IE: usize = 0x14;
/// Port Command and Status (`PxCMD`).
pub const PX_REG_CMD: usize = 0x18;
/// Port Task File Data (`PxTFD`).
pub const PX_REG_TFD: usize = 0x20;
/// Port Signature (`PxSIG`).
pub const PX_REG_SIG: usize = 0x24;
/// Port Serial ATA Status (`PxSSTS` / `SCR0: SStatus`).
pub const PX_REG_SSTS: usize = 0x28;
/// Port Serial ATA Control (`PxSCTL` / `SCR2: SControl`).
pub const PX_REG_SCTL: usize = 0x2C;
/// Port Serial ATA Error (`PxSERR` / `SCR1: SError`).
pub const PX_REG_SERR: usize = 0x30;
/// Port Serial ATA Active (`PxSACT` / `SCR3: SActive`).
pub const PX_REG_SACT: usize = 0x34;
/// Port Command Issue (`PxCI`).
pub const PX_REG_CI: usize = 0x38;

/// `PxCMD` bit 0: Start (`ST`) — enables command list processing.
pub const PX_CMD_ST: u32 = 1 << 0;
/// `PxCMD` bit 4: FIS Receive Enable (`FRE`).
pub const PX_CMD_FRE: u32 = 1 << 4;
/// `PxCMD` bit 14: FIS Receive Running (`FR`).
pub const PX_CMD_FR: u32 = 1 << 14;
/// `PxCMD` bit 15: Command List Running (`CR`).
pub const PX_CMD_CR: u32 = 1 << 15;

/// `PxTFD` bit 0: Task File Error (`ERR`).
pub const PX_TFD_ERR: u32 = 1 << 0;
/// `PxTFD` bit 3: Data Transfer Requested (`DRQ`).
pub const PX_TFD_DRQ: u32 = 1 << 3;
/// `PxTFD` bit 7: Interface Busy (`BSY`).
pub const PX_TFD_BSY: u32 = 1 << 7;

/// `PxIS` bit 27: Interface Fatal Error Status (`IFS`).
pub const PX_IS_IFS: u32 = 1 << 27;
/// `PxIS` bit 28: Host Bus Data Error Status (`HBDS`).
pub const PX_IS_HBDS: u32 = 1 << 28;
/// `PxIS` bit 29: Host Bus Fatal Error Status (`HBFS`).
pub const PX_IS_HBFS: u32 = 1 << 29;
/// `PxIS` bit 30: Task File Error Status (`TFES`).
pub const PX_IS_TFES: u32 = 1 << 30;
/// Union of fatal `PxIS` error bits indicating the HBA aborted or failed the command.
pub const PX_IS_FATAL_MASK: u32 = PX_IS_TFES | PX_IS_HBFS | PX_IS_HBDS | PX_IS_IFS;

/// Standard SATA ATA disk signature (`PxSIG = 0x0000_0101`).
pub const SATA_SIG_ATA: u32 = 0x0000_0101;
/// `PxSSTS` Device Detection (`DET`, bits 3:0) = `3` (device present and Phy communication established).
pub const SSTS_DET_PRESENT: u32 = 0x03;
/// `PxSSTS` Interface Power Management (`IPM`, bits 11:8) = `1` (active state).
pub const SSTS_IPM_ACTIVE: u32 = 0x01;

/// `PxSCTL` Device Detection Initialization (`DET`, bits 3:0) bitmask.
pub const SCTL_DET_MASK: u32 = 0x0F;
/// `PxSCTL.DET = 0`: normal operation (no device detection/reset requested).
pub const SCTL_DET_NONE: u32 = 0x00;
/// `PxSCTL.DET = 1`: perform SATA interface communication initialization (`COMRESET`).
pub const SCTL_DET_COMRESET: u32 = 0x01;

/// Computes the MMIO offset of register `reg` for AHCI port `port` (`0..32`).
#[must_use]
pub const fn port_reg_offset(port: usize, reg: usize) -> Option<usize> {
    if port >= AHCI_MAX_PORTS || reg >= 0x80 {
        return None;
    }
    Some(0x100 + port * 0x80 + reg)
}

/// Decoded AHCI `PxSSTS` status value object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SataPortStatus(u32);

impl SataPortStatus {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Device Detection field (`bits 3:0`).
    #[must_use]
    pub const fn det(self) -> u32 {
        self.0 & 0x0F
    }

    /// Interface Power Management field (`bits 11:8`).
    #[must_use]
    pub const fn ipm(self) -> u32 {
        (self.0 >> 8) & 0x0F
    }

    /// Returns `true` when an active SATA device has completed link training (`DET=3, IPM=1`).
    #[must_use]
    pub const fn is_active_device(self) -> bool {
        self.det() == SSTS_DET_PRESENT && self.ipm() == SSTS_IPM_ACTIVE
    }
}
