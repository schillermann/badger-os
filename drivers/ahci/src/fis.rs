//! Pure `#![no_std]`, `#![forbid(unsafe_code)]` AHCI 1.1+ FIS, Command Header, PRDT, and
//! Command Table value objects with deterministic little-endian wire serialization.

#![forbid(unsafe_code)]

use badger_dma::DmaAddress;

/// SATA Register Host-to-Device FIS type (`0x27`).
pub const FIS_TYPE_REG_H2D: u8 = 0x27;

/// ATA LBA48 DMA Read command (`READ DMA EXT`, `0x25`).
pub const ATA_CMD_READ_DMA_EX: u8 = 0x25;
/// ATA LBA48 DMA Write command (`WRITE DMA EXT`, `0x35`).
pub const ATA_CMD_WRITE_DMA_EX: u8 = 0x35;
/// ATA LBA48 Cache Flush command (`FLUSH CACHE EXT`, `0xEA`).
pub const ATA_CMD_FLUSH_CACHE_EXT: u8 = 0xEA;
/// ATA Device Identification command (`IDENTIFY DEVICE`, `0xEC`).
pub const ATA_CMD_IDENTIFY: u8 = 0xEC;

/// SATA Device register LBA mode bit (`1 << 6`).
pub const ATA_DEV_LBA: u8 = 1 << 6;

/// Size in bytes of a serialized Register H2D FIS (5 dwords = 20 bytes).
pub const FIS_REG_H2D_BYTES: usize = 20;
/// Size in bytes of one AHCI Command List Header slot (32 bytes).
pub const COMMAND_HEADER_BYTES: usize = 32;
/// Size in bytes of one AHCI PRDT descriptor entry (16 bytes).
pub const PRDT_ENTRY_BYTES: usize = 16;
/// Size in bytes of a single-PRDT AHCI Command Table (`64 CFIS + 16 ACMD + 48 rsvd + 16 PRDT = 144`).
pub const COMMAND_TABLE_BYTES: usize = 144;

/// Immutable SATA Register Host-to-Device FIS (`FIS_TYPE_REG_H2D = 0x27`) for LBA48 commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FisRegH2D {
    command: u8,
    lba: u64,
    sector_count: u16,
    device: u8,
}

impl FisRegH2D {
    /// Primary code-free constructor for an LBA48 command (`lba` masked to 48 bits).
    #[must_use]
    pub const fn new(command: u8, lba: u64, sector_count: u16, device: u8) -> Self {
        Self {
            command,
            lba: lba & 0x0000_FFFF_FFFF_FFFF,
            sector_count,
            device,
        }
    }

    /// Secondary constructor for an ATA `READ DMA EXT` (`0x25`) LBA48 transfer.
    #[must_use]
    pub const fn read_dma_ext(lba: u64, sector_count: u16) -> Self {
        Self::new(ATA_CMD_READ_DMA_EX, lba, sector_count, ATA_DEV_LBA)
    }

    /// Secondary constructor for an ATA `WRITE DMA EXT` (`0x35`) LBA48 transfer.
    #[must_use]
    pub const fn write_dma_ext(lba: u64, sector_count: u16) -> Self {
        Self::new(ATA_CMD_WRITE_DMA_EX, lba, sector_count, ATA_DEV_LBA)
    }

    /// Secondary constructor for an ATA `FLUSH CACHE EXT` (`0xEA`) barrier.
    #[must_use]
    pub const fn flush_cache_ext() -> Self {
        Self::new(ATA_CMD_FLUSH_CACHE_EXT, 0, 0, ATA_DEV_LBA)
    }

    /// Secondary constructor for an ATA `IDENTIFY DEVICE` (`0xEC`) 512-byte inquiry.
    #[must_use]
    pub const fn identify() -> Self {
        Self::new(ATA_CMD_IDENTIFY, 0, 0, 0)
    }

    /// ATA command opcode byte.
    #[must_use]
    pub const fn command(self) -> u8 {
        self.command
    }

    /// 48-bit Logical Block Address.
    #[must_use]
    pub const fn lba(self) -> u64 {
        self.lba
    }

    /// 16-bit sector count.
    #[must_use]
    pub const fn sector_count(self) -> u16 {
        self.sector_count
    }

    /// Serializes this FIS into its architectural 20-byte (5-dword) little-endian wire layout.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; FIS_REG_H2D_BYTES] {
        let lba0 = (self.lba & 0xFF) as u8;
        let lba1 = ((self.lba >> 8) & 0xFF) as u8;
        let lba2 = ((self.lba >> 16) & 0xFF) as u8;
        let lba3 = ((self.lba >> 24) & 0xFF) as u8;
        let lba4 = ((self.lba >> 32) & 0xFF) as u8;
        let lba5 = ((self.lba >> 40) & 0xFF) as u8;
        let count_lo = (self.sector_count & 0xFF) as u8;
        let count_hi = ((self.sector_count >> 8) & 0xFF) as u8;
        [
            FIS_TYPE_REG_H2D,
            0x80, // Command bit `C=1`
            self.command,
            0, // feature_lo
            lba0,
            lba1,
            lba2,
            self.device,
            lba3,
            lba4,
            lba5,
            0, // feature_hi
            count_lo,
            count_hi,
            0, // icc
            0, // control
            0,
            0,
            0,
            0,
        ]
    }
}

/// Immutable 16-byte AHCI Physical Region Descriptor Table (PRDT) entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AhciPrdtEntry {
    data_base: DmaAddress,
    byte_count: usize,
    interrupt_on_completion: bool,
}

impl AhciPrdtEntry {
    /// Validated primary constructor (`byte_count` in `1..=4 MiB` and even per AHCI 1.1 spec).
    #[must_use]
    pub const fn new(
        data_base: DmaAddress,
        byte_count: usize,
        interrupt_on_completion: bool,
    ) -> Option<Self> {
        if byte_count == 0 || byte_count > (4 * 1024 * 1024) || !byte_count.is_multiple_of(2) {
            return None;
        }
        Some(Self {
            data_base,
            byte_count,
            interrupt_on_completion,
        })
    }

    /// Physical / bus DMA address of the payload buffer.
    #[must_use]
    pub const fn data_base(self) -> DmaAddress {
        self.data_base
    }

    /// Byte length of the DMA payload region.
    #[must_use]
    pub const fn byte_count(self) -> usize {
        self.byte_count
    }

    /// Serializes this PRDT entry into its architectural 16-byte little-endian descriptor.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; PRDT_ENTRY_BYTES] {
        let addr = self.data_base.raw();
        let dba = (addr as u32).to_le_bytes();
        let dbau = ((addr >> 32) as u32).to_le_bytes();
        let dbc = ((self.byte_count as u32) - 1)
            | if self.interrupt_on_completion {
                1 << 31
            } else {
                0
            };
        let dbc_bytes = dbc.to_le_bytes();
        [
            dba[0],
            dba[1],
            dba[2],
            dba[3],
            dbau[0],
            dbau[1],
            dbau[2],
            dbau[3],
            0,
            0,
            0,
            0,
            dbc_bytes[0],
            dbc_bytes[1],
            dbc_bytes[2],
            dbc_bytes[3],
        ]
    }
}

/// Immutable 32-byte AHCI Command List Header slot (`PxCLB[slot]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AhciCommandHeader {
    cfl_dwords: u8,
    write: bool,
    prdt_len: u16,
    ctba: DmaAddress,
}

impl AhciCommandHeader {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(cfl_dwords: u8, write: bool, prdt_len: u16, ctba: DmaAddress) -> Self {
        Self {
            cfl_dwords: cfl_dwords & 0x1F,
            write,
            prdt_len,
            ctba,
        }
    }

    /// Serializes this command header into its 32-byte little-endian descriptor.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; COMMAND_HEADER_BYTES] {
        let flags: u16 = (self.cfl_dwords as u16) | if self.write { 1 << 6 } else { 0 };
        let f = flags.to_le_bytes();
        let p = self.prdt_len.to_le_bytes();
        let ctba_raw = self.ctba.raw();
        let ctba_lo = (ctba_raw as u32).to_le_bytes();
        let ctba_hi = ((ctba_raw >> 32) as u32).to_le_bytes();
        [
            f[0], f[1], p[0], p[1], // DW0: CFL/W + PRDTL
            0, 0, 0, 0, // DW1: PRDBC (filled by hardware)
            ctba_lo[0], ctba_lo[1], ctba_lo[2], ctba_lo[3], // DW2: CTBA
            ctba_hi[0], ctba_hi[1], ctba_hi[2], ctba_hi[3], // DW3: CTBAU
            0, 0, 0, 0, // DW4..DW7 reserved
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ]
    }
}

/// Immutable single-PRDT AHCI Command Table (`64B CFIS + 16B ACMD + 48B rsvd + 16B PRDT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AhciCommandTable {
    fis: FisRegH2D,
    prdt: Option<AhciPrdtEntry>,
}

impl AhciCommandTable {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(fis: FisRegH2D, prdt: Option<AhciPrdtEntry>) -> Self {
        Self { fis, prdt }
    }

    /// Serializes this command table into its 144-byte architectural layout.
    #[must_use]
    pub fn to_bytes(self) -> [u8; COMMAND_TABLE_BYTES] {
        let mut out = [0u8; COMMAND_TABLE_BYTES];
        out[0..FIS_REG_H2D_BYTES].copy_from_slice(&self.fis.to_bytes());
        if let Some(prdt) = self.prdt {
            out[128..128 + PRDT_ENTRY_BYTES].copy_from_slice(&prdt.to_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fis_reg_h2d_encodes_48bit_lba_and_sector_count_for_read_and_write() {
        let fis = FisRegH2D::write_dma_ext(0x0000_1234_5678_9ABC, 8);
        let bytes = fis.to_bytes();
        assert_eq!(bytes[0], FIS_TYPE_REG_H2D);
        assert_eq!(bytes[1], 0x80);
        assert_eq!(bytes[2], ATA_CMD_WRITE_DMA_EX);
        assert_eq!(bytes[4], 0xBC);
        assert_eq!(bytes[5], 0x9A);
        assert_eq!(bytes[6], 0x78);
        assert_eq!(bytes[7], ATA_DEV_LBA);
        assert_eq!(bytes[8], 0x56);
        assert_eq!(bytes[9], 0x34);
        assert_eq!(bytes[10], 0x12);
        assert_eq!(bytes[12], 8);
        assert_eq!(bytes[13], 0);
    }

    #[test]
    fn prdt_and_command_header_encode_64bit_dma_addresses_and_dbc() {
        let data = DmaAddress::new(0x0000_0001_2345_6000);
        assert!(AhciPrdtEntry::new(data, 0, true).is_none());
        assert!(AhciPrdtEntry::new(data, 511, true).is_none()); // odd byte count rejected
        let prdt = AhciPrdtEntry::new(data, 512, true).unwrap();
        let pb = prdt.to_bytes();
        assert_eq!(
            u32::from_le_bytes([pb[0], pb[1], pb[2], pb[3]]),
            0x2345_6000
        );
        assert_eq!(
            u32::from_le_bytes([pb[4], pb[5], pb[6], pb[7]]),
            0x0000_0001
        );
        assert_eq!(
            u32::from_le_bytes([pb[12], pb[13], pb[14], pb[15]]),
            511 | (1 << 31)
        );

        let ctba = DmaAddress::new(0x0000_0002_0000_1000);
        let hdr = AhciCommandHeader::new(5, true, 1, ctba);
        let hb = hdr.to_bytes();
        assert_eq!(u16::from_le_bytes([hb[0], hb[1]]), 5 | (1 << 6));
        assert_eq!(u16::from_le_bytes([hb[2], hb[3]]), 1);
        assert_eq!(
            u32::from_le_bytes([hb[8], hb[9], hb[10], hb[11]]),
            0x0000_1000
        );
        assert_eq!(
            u32::from_le_bytes([hb[12], hb[13], hb[14], hb[15]]),
            0x0000_0002
        );
    }
}
