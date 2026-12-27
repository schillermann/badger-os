//! Immutable behavioral 30-byte Microsoft HID-over-I²C 1.0 descriptor ([`I2cHidDescriptor`]).
//!
//! Encapsulates register addresses and builds protocol wire frames (`SET_POWER`, `RESET`,
//! report-descriptor fetch) directly rather than exposing a passive getter DTO (`R14`).

#![forbid(unsafe_code)]

use crate::i2c::I2cFault;

/// Exact byte length of a HID-over-I²C 1.0 descriptor (`wHIDDescLength == 0x001E`).
pub const I2C_HID_DESC_LEN: usize = 30;
/// Required HID-over-I²C specification BCD version (`1.00`).
pub const I2C_HID_BCD_VERSION: u16 = 0x0100;
/// Maximum supported HID Report Descriptor byte length (zero-heap stack buffer limit).
pub const MAX_REPORT_DESC_LEN: usize = 2048;
/// Maximum supported single Input Report frame length (`NTRG0001` uses up to ~260 bytes).
pub const MAX_INPUT_FRAME_LEN: usize = 512;

/// HID-over-I²C command opcode: `RESET` (`0x01`).
const OPCODE_RESET: u8 = 0x01;
/// HID-over-I²C command opcode: `SET_POWER` (`0x08`).
const OPCODE_SET_POWER: u8 = 0x08;
/// HID-over-I²C power state: `ON` (`0x00`).
const POWER_STATE_ON: u8 = 0x00;

/// Immutable validated HID-over-I²C 1.0 device descriptor speaking protocol wire frames (`R14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct I2cHidDescriptor {
    report_desc_len: u16,
    report_desc_reg: u16,
    max_input_len: u16,
    command_reg: u16,
    vendor_id: u16,
    product_id: u16,
}

impl I2cHidDescriptor {
    /// Parses and validates a raw 30-byte HID-over-I²C 1.0 descriptor read from `wHIDDescRegister`.
    pub fn from_bytes(raw: &[u8; I2C_HID_DESC_LEN]) -> Result<Self, I2cFault> {
        let desc_len = u16::from_le_bytes([raw[0], raw[1]]);
        let bcd_version = u16::from_le_bytes([raw[2], raw[3]]);
        let report_desc_len = u16::from_le_bytes([raw[4], raw[5]]);
        let report_desc_reg = u16::from_le_bytes([raw[6], raw[7]]);
        let max_input_len = u16::from_le_bytes([raw[10], raw[11]]);
        let command_reg = u16::from_le_bytes([raw[16], raw[17]]);
        let vendor_id = u16::from_le_bytes([raw[20], raw[21]]);
        let product_id = u16::from_le_bytes([raw[22], raw[23]]);

        if usize::from(desc_len) != I2C_HID_DESC_LEN || bcd_version != I2C_HID_BCD_VERSION {
            return Err(I2cFault::InvalidDescriptor);
        }
        // Per HID-over-I²C 1.0, `wInputRegister` (raw[8..10]) may legally be `0x0000` because
        // input reports are read with a bare I²C Read; reject only invalid lengths or floating
        // `0xFFFF` register addresses.
        if report_desc_len == 0
            || usize::from(report_desc_len) > MAX_REPORT_DESC_LEN
            || max_input_len < 3
            || usize::from(max_input_len) > MAX_INPUT_FRAME_LEN
            || report_desc_reg == 0xFFFF
            || command_reg == 0xFFFF
        {
            return Err(I2cFault::InvalidDescriptor);
        }

        Ok(Self {
            report_desc_len,
            report_desc_reg,
            max_input_len,
            command_reg,
            vendor_id,
            product_id,
        })
    }

    /// Encodes the 4-byte `SET_POWER(ON)` command frame for `I2cBus::write`.
    #[must_use]
    pub const fn power_on_cmd(&self) -> [u8; 4] {
        let reg = self.command_reg.to_le_bytes();
        [reg[0], reg[1], POWER_STATE_ON, OPCODE_SET_POWER]
    }

    /// Encodes the 4-byte `RESET` command frame for `I2cBus::write`.
    #[must_use]
    pub const fn reset_cmd(&self) -> [u8; 4] {
        let reg = self.command_reg.to_le_bytes();
        [reg[0], reg[1], 0x00, OPCODE_RESET]
    }

    /// Encodes the 2-byte little-endian `wReportDescRegister` address for `I2cBus::write_read`.
    #[must_use]
    pub const fn report_desc_reg_bytes(&self) -> [u8; 2] {
        self.report_desc_reg.to_le_bytes()
    }

    /// Validated byte length of the device's HID Report Descriptor (`1..=MAX_REPORT_DESC_LEN`).
    #[must_use]
    pub const fn report_desc_len(&self) -> usize {
        self.report_desc_len as usize
    }

    /// Full Input Report frame byte length to read on every poll (`3..=MAX_INPUT_FRAME_LEN`).
    #[must_use]
    pub const fn input_frame_len(&self) -> usize {
        self.max_input_len as usize
    }

    /// HID Vendor ID (e.g. `0x1B96` for N-trig DuoSense).
    #[must_use]
    pub const fn vendor_id(&self) -> u16 {
        self.vendor_id
    }

    /// HID Product ID (e.g. `0x1B05` for Surface Pro 3 N-trig).
    #[must_use]
    pub const fn product_id(&self) -> u16 {
        self.product_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ntrig_descriptor() -> [u8; I2C_HID_DESC_LEN] {
        let mut raw = [0u8; I2C_HID_DESC_LEN];
        raw[0..2].copy_from_slice(&0x001Eu16.to_le_bytes()); // wHIDDescLength
        raw[2..4].copy_from_slice(&0x0100u16.to_le_bytes()); // bcdVersion = 1.00
        raw[4..6].copy_from_slice(&512u16.to_le_bytes()); // wReportDescLength
        raw[6..8].copy_from_slice(&0x0002u16.to_le_bytes()); // wReportDescRegister
        raw[8..10].copy_from_slice(&0x0003u16.to_le_bytes()); // wInputRegister
        raw[10..12].copy_from_slice(&96u16.to_le_bytes()); // wMaxInputLength
        raw[16..18].copy_from_slice(&0x0005u16.to_le_bytes()); // wCommandRegister
        raw[20..22].copy_from_slice(&0x1B96u16.to_le_bytes()); // wVendorID (N-trig)
        raw[22..24].copy_from_slice(&0x1B05u16.to_le_bytes()); // wProductID (Surface Pro 3)
        raw
    }

    #[test]
    fn hid_descriptor_validates_and_builds_protocol_wire_frames() {
        let desc = I2cHidDescriptor::from_bytes(&sample_ntrig_descriptor()).unwrap();
        assert_eq!(desc.vendor_id(), 0x1B96);
        assert_eq!(desc.product_id(), 0x1B05);
        assert_eq!(desc.report_desc_len(), 512);
        assert_eq!(desc.input_frame_len(), 96);
        assert_eq!(desc.report_desc_reg_bytes(), [0x02, 0x00]);
        assert_eq!(desc.power_on_cmd(), [0x05, 0x00, 0x00, 0x08]);
        assert_eq!(desc.reset_cmd(), [0x05, 0x00, 0x00, 0x01]);
    }

    #[test]
    fn hid_descriptor_accepts_zero_input_register_and_260_byte_frame() {
        let mut raw = sample_ntrig_descriptor();
        raw[8..10].copy_from_slice(&0x0000u16.to_le_bytes()); // wInputRegister = 0x0000 (legal in HID-over-I2C 1.0)
        raw[10..12].copy_from_slice(&260u16.to_le_bytes()); // wMaxInputLength > 256
        let desc = I2cHidDescriptor::from_bytes(&raw).unwrap();
        assert_eq!(desc.input_frame_len(), 260);
    }

    #[test]
    fn hid_descriptor_rejects_bad_version_or_oversized_frame() {
        let mut bad_ver = sample_ntrig_descriptor();
        bad_ver[2..4].copy_from_slice(&0x0200u16.to_le_bytes());
        assert_eq!(
            I2cHidDescriptor::from_bytes(&bad_ver),
            Err(I2cFault::InvalidDescriptor)
        );

        let mut oversized = sample_ntrig_descriptor();
        oversized[10..12].copy_from_slice(&1024u16.to_le_bytes());
        assert_eq!(
            I2cHidDescriptor::from_bytes(&oversized),
            Err(I2cFault::InvalidDescriptor)
        );
    }
}
