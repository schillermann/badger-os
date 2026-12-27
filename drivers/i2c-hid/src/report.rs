//! Minimal single-pass `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap HID Digitizer
//! Touch Screen (`0x0D/0x04`) report format parser ([`TouchReportFormat`]) and single-contact
//! coordinate decoder (`R8`, `R14`).

#![forbid(unsafe_code)]

use crate::i2c::I2cFault;

const USAGE_TOUCH_SCREEN: u32 = (0x000D << 16) | 0x0004;
const USAGE_TIP_SWITCH: u32 = (0x000D << 16) | 0x0042;
const USAGE_CONTACT_ID: u32 = (0x000D << 16) | 0x0051;
const USAGE_GENERIC_X: u32 = (0x0001 << 16) | 0x0030;
const USAGE_GENERIC_Y: u32 = (0x0001 << 16) | 0x0031;

/// Immutable bitfield location (`bit_offset`, `bit_width`) inside a HID input report payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitField {
    bit_offset: u16,
    bit_width: u8,
}

impl BitField {
    /// Validated primary constructor (`bit_width` in `1..=32`).
    #[must_use]
    pub const fn new(bit_offset: u16, bit_width: u8) -> Option<Self> {
        if bit_width == 0 || bit_width > 32 {
            return None;
        }
        Some(Self {
            bit_offset,
            bit_width,
        })
    }

    /// Extracts the little-endian unsigned value of this bitfield from `payload`, or `None` if out
    /// of bounds.
    #[must_use]
    pub fn read_unsigned(self, payload: &[u8]) -> Option<u32> {
        let end_bit = usize::from(self.bit_offset).checked_add(usize::from(self.bit_width))?;
        if end_bit > payload.len().saturating_mul(8) {
            return None;
        }
        let mut value = 0u32;
        for bit_idx in 0..usize::from(self.bit_width) {
            let abs_bit = usize::from(self.bit_offset) + bit_idx;
            let byte = payload[abs_bit / 8];
            let bit = (byte >> (abs_bit % 8)) & 1;
            value |= u32::from(bit) << bit_idx;
        }
        Some(value)
    }

    /// Minimum byte length required in `payload` to read this bitfield.
    #[must_use]
    pub const fn min_payload_bytes(self) -> usize {
        ((self.bit_offset as usize) + (self.bit_width as usize)).div_ceil(8)
    }
}

/// Immutable absolute touch axis descriptor (`BitField` + validated `logical_min < logical_max`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisRange {
    field: BitField,
    logical_min: u32,
    logical_max: u32,
}

impl AxisRange {
    /// Validated primary constructor requiring `logical_max > logical_min`.
    #[must_use]
    pub const fn new(field: BitField, logical_min: u32, logical_max: u32) -> Option<Self> {
        if logical_max <= logical_min {
            return None;
        }
        Some(Self {
            field,
            logical_min,
            logical_max,
        })
    }

    /// Decodes the raw axis value from `payload` and scales it linearly onto `0..screen_extent`
    /// using overflow-free `u64` integer arithmetic.
    #[must_use]
    pub fn decode_scaled(self, payload: &[u8], screen_extent: u32) -> Option<u32> {
        if screen_extent == 0 {
            return Some(0);
        }
        let raw = self.field.read_unsigned(payload)?;
        let clamped = raw.clamp(self.logical_min, self.logical_max);
        let span = u64::from(self.logical_max - self.logical_min);
        let rel = u64::from(clamped - self.logical_min);
        let max_pixel = u64::from(screen_extent - 1);
        Some(((rel * max_pixel) / span) as u32)
    }
}

/// Immutable decoded finger contact snapshot in clamped framebuffer coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TouchContact {
    tip_down: bool,
    contact_id: Option<u16>,
    x: u32,
    y: u32,
}

impl TouchContact {
    /// Code-free primary constructor including optional HID `Contact Identifier`.
    #[must_use]
    pub const fn with_contact_id(tip_down: bool, contact_id: Option<u16>, x: u32, y: u32) -> Self {
        Self {
            tip_down,
            contact_id,
            x,
            y,
        }
    }

    /// Secondary constructor for controllers without a `Contact Identifier` field.
    #[must_use]
    pub const fn new(tip_down: bool, x: u32, y: u32) -> Self {
        Self::with_contact_id(tip_down, None, x, y)
    }

    /// `true` while the finger is touching the digitizer (`Tip Switch == 1`).
    #[must_use]
    pub const fn tip_down(self) -> bool {
        self.tip_down
    }

    /// Optional HID `Contact Identifier` (`0x0D/0x51`) distinguishing simultaneous fingers.
    #[must_use]
    pub const fn contact_id(self) -> Option<u16> {
        self.contact_id
    }

    /// Clamped horizontal framebuffer coordinate.
    #[must_use]
    pub const fn x(self) -> u32 {
        self.x
    }

    /// Clamped vertical framebuffer coordinate.
    #[must_use]
    pub const fn y(self) -> u32 {
        self.y
    }
}

/// Immutable HID Touch Screen (`0x0D/0x04`) input report layout (`R14`, 5 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TouchReportFormat {
    report_id: Option<u8>,
    tip_switch: BitField,
    contact_id: Option<BitField>,
    x_axis: AxisRange,
    y_axis: AxisRange,
}

impl TouchReportFormat {
    /// Code-free primary constructor with optional `Contact Identifier` bitfield.
    #[must_use]
    pub const fn from_fields(
        report_id: Option<u8>,
        tip_switch: BitField,
        contact_id: Option<BitField>,
        x_axis: AxisRange,
        y_axis: AxisRange,
    ) -> Self {
        Self {
            report_id,
            tip_switch,
            contact_id,
            x_axis,
            y_axis,
        }
    }

    /// Secondary constructor for direct deterministic unit tests without `Contact Identifier`.
    #[must_use]
    pub const fn new(
        report_id: Option<u8>,
        tip_switch: BitField,
        x_axis: AxisRange,
        y_axis: AxisRange,
    ) -> Self {
        Self::from_fields(report_id, tip_switch, None, x_axis, y_axis)
    }

    /// Optional `Contact Identifier` [`BitField`] discovered in the HID Report Descriptor.
    #[must_use]
    pub const fn contact_id(&self) -> Option<BitField> {
        self.contact_id
    }

    /// Single-pass parser extracting Finger #1 (`Tip Switch`, `X`, `Y`) from the first top-level
    /// `Digitizer (0x0D)` / `Touch Screen (0x04)` Application collection in `descriptor`.
    pub fn from_hid_descriptor(descriptor: &[u8]) -> Result<Self, I2cFault> {
        let mut parser = HidScanState::new();
        let mut idx = 0usize;
        while idx < descriptor.len() {
            let b0 = descriptor[idx];
            idx += 1;

            // HID 1.11 §6.2.2.3 Long Item (`0xFE`): skip data bytes cleanly.
            if b0 == 0xFE {
                let Some(&data_size) = descriptor.get(idx) else {
                    break;
                };
                idx = idx.saturating_add(2 + usize::from(data_size));
                continue;
            }

            let size = match b0 & 0x03 {
                0 => 0usize,
                1 => 1,
                2 => 2,
                _ => 4,
            };
            let Some(data) = descriptor.get(idx..idx + size) else {
                break;
            };
            idx += size;

            let item_type = (b0 >> 2) & 0x03;
            let tag = (b0 >> 4) & 0x0F;
            let uval = decode_u32_le(data);
            let sval = decode_i32_le(data);

            match item_type {
                1 => parser.apply_global(tag, uval, sval),
                2 => parser.apply_local(tag, uval, size),
                0 => parser.apply_main(tag, uval),
                _ => {}
            }
        }
        parser.finish()
    }

    /// Optional HID Report ID (`1..=255`) required at byte `0` of the HID report payload.
    #[must_use]
    pub const fn report_id(&self) -> Option<u8> {
        self.report_id
    }

    /// Decodes Finger #1 from a raw HID report payload (after stripping the 2-byte I²C-HID length
    /// header), returning `None` for non-matching Report IDs (e.g. Pen/Config) or short frames.
    #[must_use]
    pub fn decode_contact(
        &self,
        report_payload: &[u8],
        screen_width: u32,
        screen_height: u32,
    ) -> Option<TouchContact> {
        let body = match self.report_id {
            Some(expected_id) => {
                if *report_payload.first()? != expected_id {
                    return None;
                }
                &report_payload[1..]
            }
            None => report_payload,
        };
        let tip = self.tip_switch.read_unsigned(body)? != 0;
        let contact_id = match self.contact_id {
            Some(field) => Some(field.read_unsigned(body)? as u16),
            None => None,
        };
        let x = self.x_axis.decode_scaled(body, screen_width)?;
        let y = self.y_axis.decode_scaled(body, screen_height)?;
        Some(TouchContact::with_contact_id(tip, contact_id, x, y))
    }
}

fn decode_u32_le(bytes: &[u8]) -> u32 {
    let mut out = 0u32;
    for (shift, &b) in bytes.iter().enumerate() {
        out |= u32::from(b) << (shift * 8);
    }
    out
}

fn decode_i32_le(bytes: &[u8]) -> i32 {
    match bytes.len() {
        0 => 0,
        1 => i32::from(bytes[0] as i8),
        2 => i32::from(i16::from_le_bytes([bytes[0], bytes[1]])),
        4 => i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        _ => 0,
    }
}

#[derive(Clone, Copy)]
struct GlobalState {
    usage_page: u32,
    logical_min: i32,
    logical_max_raw: u32,
    logical_max_signed: i32,
    report_size: u32,
    report_count: u32,
    report_id: Option<u8>,
}

impl GlobalState {
    const fn new() -> Self {
        Self {
            usage_page: 0,
            logical_min: 0,
            logical_max_raw: 0,
            logical_max_signed: 0,
            report_size: 0,
            report_count: 0,
            report_id: None,
        }
    }

    const fn axis_bounds(self) -> Option<(u32, u32)> {
        if self.logical_min < 0 {
            if self.logical_max_signed <= 0 {
                return None;
            }
            Some((0, self.logical_max_signed as u32))
        } else {
            let min = self.logical_min as u32;
            let max = self.logical_max_raw;
            if max <= min {
                None
            } else {
                Some((min, max))
            }
        }
    }
}

#[derive(Clone, Copy)]
struct LocalState {
    usages: [u32; 32],
    usage_count: usize,
    usage_min: Option<u32>,
    usage_max: Option<u32>,
}

impl LocalState {
    const fn new() -> Self {
        Self {
            usages: [0; 32],
            usage_count: 0,
            usage_min: None,
            usage_max: None,
        }
    }

    fn reset(&mut self) {
        self.usage_count = 0;
        self.usage_min = None;
        self.usage_max = None;
    }

    fn push_usage(&mut self, full_usage: u32) {
        if self.usage_count < self.usages.len() {
            self.usages[self.usage_count] = full_usage;
            self.usage_count += 1;
        }
    }

    fn usage_for(&self, index: u32) -> Option<u32> {
        if self.usage_count > 0 {
            let idx = (index as usize).min(self.usage_count - 1);
            Some(self.usages[idx])
        } else if let (Some(min), Some(max)) = (self.usage_min, self.usage_max) {
            Some(min.saturating_add(index).min(max))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy)]
struct ReportBitCursor {
    report_id: Option<u8>,
    bit_offset: u16,
}

/// Bounded stack-only HID report descriptor scanner locking onto Finger #1 of the first Touch
/// Screen (`0x0D/0x04`) top-level collection.
struct HidScanState {
    global: GlobalState,
    stack: [GlobalState; 4],
    stack_depth: usize,
    local: LocalState,
    collection_depth: usize,
    in_touch_screen: bool,
    touch_depth: usize,
    cursors: [Option<ReportBitCursor>; 32],
    cursor_count: usize,
    matched_report_id: Option<Option<u8>>,
    tip_switch: Option<BitField>,
    contact_id: Option<BitField>,
    x_axis: Option<AxisRange>,
    y_axis: Option<AxisRange>,
    locked: bool,
}

impl HidScanState {
    const fn new() -> Self {
        Self {
            global: GlobalState::new(),
            stack: [GlobalState::new(); 4],
            stack_depth: 0,
            local: LocalState::new(),
            collection_depth: 0,
            in_touch_screen: false,
            touch_depth: 0,
            cursors: [None; 32],
            cursor_count: 0,
            matched_report_id: None,
            tip_switch: None,
            contact_id: None,
            x_axis: None,
            y_axis: None,
            locked: false,
        }
    }

    fn apply_global(&mut self, tag: u8, uval: u32, sval: i32) {
        match tag {
            0x0 => self.global.usage_page = uval,
            0x1 => self.global.logical_min = sval,
            0x2 => {
                self.global.logical_max_raw = uval;
                self.global.logical_max_signed = sval;
            }
            0x7 => self.global.report_size = uval,
            0x8 => self.global.report_id = u8::try_from(uval).ok().filter(|&id| id != 0),
            0x9 => self.global.report_count = uval,
            0xA if self.stack_depth < self.stack.len() => {
                self.stack[self.stack_depth] = self.global;
                self.stack_depth += 1;
            }
            0xB if self.stack_depth > 0 => {
                self.stack_depth -= 1;
                self.global = self.stack[self.stack_depth];
            }
            _ => {}
        }
    }

    fn apply_local(&mut self, tag: u8, uval: u32, size: usize) {
        let full = if size == 4 {
            uval
        } else {
            (self.global.usage_page << 16) | (uval & 0xFFFF)
        };
        match tag {
            0x0 => self.local.push_usage(full),
            0x1 => self.local.usage_min = Some(full),
            0x2 => self.local.usage_max = Some(full),
            _ => {}
        }
    }

    fn cursor_offset(&mut self, report_id: Option<u8>) -> Option<&mut u16> {
        let found = self
            .cursors
            .iter()
            .take(self.cursor_count)
            .position(|slot| slot.is_some_and(|cur| cur.report_id == report_id));
        let idx = match found {
            Some(i) => i,
            None => {
                if self.cursor_count >= self.cursors.len() {
                    return None;
                }
                let i = self.cursor_count;
                self.cursors[i] = Some(ReportBitCursor {
                    report_id,
                    bit_offset: 0,
                });
                self.cursor_count += 1;
                i
            }
        };
        self.cursors[idx].as_mut().map(|c| &mut c.bit_offset)
    }

    fn apply_main(&mut self, tag: u8, uval: u32) {
        match tag {
            0xA => {
                // Collection
                if self.collection_depth == 0
                    && !self.locked
                    && self.local.usage_for(0) == Some(USAGE_TOUCH_SCREEN)
                {
                    self.in_touch_screen = true;
                    self.touch_depth = 1;
                }
                self.collection_depth = self.collection_depth.saturating_add(1);
            }
            0xC => {
                // End Collection
                self.collection_depth = self.collection_depth.saturating_sub(1);
                if self.in_touch_screen
                    && self.tip_switch.is_some()
                    && self.x_axis.is_some()
                    && self.y_axis.is_some()
                {
                    self.locked = true;
                }
                if self.in_touch_screen && self.collection_depth < self.touch_depth {
                    self.in_touch_screen = false;
                }
            }
            0x8 => {
                // Input item: advance bit offset for this Report ID; inspect data fields only.
                let is_constant = (uval & 0x01) != 0;
                let report_id = self.global.report_id;
                let report_size = self.global.report_size;
                let report_count = self.global.report_count;
                let Some(start_bit) = self.cursor_offset(report_id).map(|off| *off) else {
                    self.local.reset();
                    return;
                };

                if self.in_touch_screen && !self.locked && !is_constant && report_size > 0 {
                    let allow_report = match self.matched_report_id {
                        Some(bound) => bound == report_id,
                        None => true,
                    };
                    if allow_report {
                        for k in 0..report_count {
                            let Some(bit_off) = u16::try_from(
                                u32::from(start_bit).saturating_add(k.saturating_mul(report_size)),
                            )
                            .ok() else {
                                break;
                            };
                            let Some(width) = u8::try_from(report_size).ok() else {
                                break;
                            };
                            let Some(usage) = self.local.usage_for(k) else {
                                continue;
                            };
                            match usage {
                                USAGE_TIP_SWITCH if self.tip_switch.is_some() => {
                                    // A second Finger collection began: lock Finger #1 immediately.
                                    self.locked = true;
                                    break;
                                }
                                USAGE_TIP_SWITCH if width <= 8 => {
                                    self.tip_switch = BitField::new(bit_off, width);
                                    self.matched_report_id.get_or_insert(report_id);
                                }
                                USAGE_CONTACT_ID
                                    if self.contact_id.is_none()
                                        && self.matched_report_id == Some(report_id)
                                        && width <= 16 =>
                                {
                                    self.contact_id = BitField::new(bit_off, width);
                                }
                                USAGE_GENERIC_X if self.x_axis.is_none() => {
                                    if let (Some(field), Some((min, max))) =
                                        (BitField::new(bit_off, width), self.global.axis_bounds())
                                    {
                                        self.x_axis = AxisRange::new(field, min, max);
                                        self.matched_report_id.get_or_insert(report_id);
                                    }
                                }
                                USAGE_GENERIC_Y if self.y_axis.is_none() => {
                                    if let (Some(field), Some((min, max))) =
                                        (BitField::new(bit_off, width), self.global.axis_bounds())
                                    {
                                        self.y_axis = AxisRange::new(field, min, max);
                                        self.matched_report_id.get_or_insert(report_id);
                                    }
                                }
                                _ => {}
                            }
                            if self.tip_switch.is_some()
                                && self.x_axis.is_some()
                                && self.y_axis.is_some()
                            {
                                self.locked = true;
                                break;
                            }
                        }
                    }
                }

                let total_bits = report_size.saturating_mul(report_count);
                if let Some(off) = self.cursor_offset(report_id) {
                    *off = off.saturating_add(total_bits.min(u32::from(u16::MAX)) as u16);
                }
            }
            // Output (0x9) and Feature (0xB) use separate report buffers; only clear local state.
            _ => {}
        }
        self.local.reset();
    }

    fn finish(self) -> Result<TouchReportFormat, I2cFault> {
        let Some(tip) = self.tip_switch else {
            return Err(I2cFault::UnsupportedReport);
        };
        let Some(x) = self.x_axis else {
            return Err(I2cFault::UnsupportedReport);
        };
        let Some(y) = self.y_axis else {
            return Err(I2cFault::UnsupportedReport);
        };
        Ok(TouchReportFormat::from_fields(
            self.matched_report_id.flatten(),
            tip,
            self.contact_id,
            x,
            y,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Realistic multi-collection N-trig style HID Report Descriptor:
    /// - Collection 1: Pen (`0x0D/0x02`, Report ID 1) — must be ignored!
    /// - Collection 2: Touch Screen (`0x0D/0x04`, Report ID 4) with `Push`/`Pop`, Feature item,
    ///   Finger #1 (`TipSwitch` 1b, pad 7b, ContactID 8b, `X` 16b `0..=9600`, `Y` 16b `0..=7200`),
    ///   and Finger #2 (same usages — must NOT overwrite Finger #1!).
    const NTRIG_MULTI_COLLECTION_DESC: &[u8] = &[
        // --- Pen Collection (Report ID 1) ---
        0x05, 0x0D, // Usage Page (Digitizers)
        0x09, 0x02, // Usage (Pen)
        0xA1, 0x01, // Collection (Application)
        0x85, 0x01, //   Report ID (1)
        0x09, 0x42, //   Usage (Tip Switch)
        0x15, 0x00, //   Logical Minimum (0)
        0x25, 0x01, //   Logical Maximum (1)
        0x75, 0x01, //   Report Size (1)
        0x95, 0x01, //   Report Count (1)
        0x81, 0x02, //   Input (Data, Var, Abs)
        0x75, 0x07, 0x95, 0x01, 0x81, 0x03, // 7-bit pad
        0x05, 0x01, //   Usage Page (Generic Desktop)
        0x09, 0x30, 0x09, 0x31, // X, Y
        0x26, 0xFF, 0x0F, // Logical Max (4095)
        0x75, 0x10, 0x95, 0x02, 0x81, 0x02, // Input X, Y
        0xC0, // End Collection (Pen)
        // --- Touch Screen Collection (Report ID 4) ---
        0x05, 0x0D, // Usage Page (Digitizers)
        0x09, 0x04, // Usage (Touch Screen)
        0xA1, 0x01, // Collection (Application)
        0x85, 0x04, //   Report ID (4)
        // Feature item inside Touch Screen (must NOT shift Input bit offsets!)
        0x09, 0x55, 0x75, 0x08, 0x95, 0x01, 0xB1, 0x02, // Finger #1 Logical Collection
        0x09, 0x22, //   Usage (Finger)
        0xA1, 0x02, //   Collection (Logical)
        0xA4, //     Push global state
        0x09, 0x42, //     Usage (Tip Switch)
        0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02, // bit 0
        0x75, 0x07, 0x95, 0x01, 0x81, 0x03, // bits 1..8 constant pad
        0x09, 0x51, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02, // bits 8..16 Contact ID
        0x05, 0x01, //     Usage Page (Generic Desktop)
        0x09, 0x30, //     Usage (X)
        0x15, 0x00, 0x26, 0x80, 0x25, // Logical Max (9600 = 0x2580)
        0x75, 0x10, 0x95, 0x01, 0x81, 0x02, // bits 16..32 X
        0x09, 0x31, //     Usage (Y)
        0x26, 0x20, 0x1C, // Logical Max (7200 = 0x1C20)
        0x75, 0x10, 0x95, 0x01, 0x81, 0x02, // bits 32..48 Y
        0xB4, //     Pop global state (restores Usage Page 0x0D)
        0xC0, //   End Collection (Finger #1)
        // Finger #2 Logical Collection (must NOT overwrite Finger #1!)
        0x09, 0x22, 0xA1, 0x02, 0x09, 0x42, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81,
        0x02, 0x75, 0x07, 0x95, 0x01, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x26, 0xE8,
        0x03, 0x75, 0x10, 0x95, 0x02, 0x81, 0x02, 0xC0, 0xC0, // End Collection (Touch Screen)
    ];

    #[test]
    fn parses_ntrig_multi_collection_descriptor_locks_finger1_and_scales_surface_pro3() {
        let format = TouchReportFormat::from_hid_descriptor(NTRIG_MULTI_COLLECTION_DESC).unwrap();
        assert_eq!(format.report_id(), Some(4));

        // Pen report (Report ID 1) must be ignored cleanly.
        let pen_report = [0x01, 0x01, 0x00, 0x08, 0x00, 0x08];
        assert_eq!(format.decode_contact(&pen_report, 2160, 1440), None);

        // Touch report (Report ID 4): Finger #1 down at center (X=4800/9600, Y=3600/7200),
        // Finger #2 garbage at (0, 0) must not affect result.
        let mut touch_report = [0u8; 16];
        touch_report[0] = 0x04; // Report ID 4
        touch_report[1] = 0x01; // Tip Switch = 1
        touch_report[2] = 0x07; // Contact ID = 7
        touch_report[3..5].copy_from_slice(&4800u16.to_le_bytes()); // X mid
        touch_report[5..7].copy_from_slice(&3600u16.to_le_bytes()); // Y mid
        let contact = format
            .decode_contact(&touch_report, 2160, 1440)
            .expect("decoded Finger #1 contact");
        assert!(contact.tip_down());
        assert_eq!(contact.contact_id(), Some(7));
        assert_eq!(contact.x(), 1079);
        assert_eq!(contact.y(), 719);

        // Finger #1 lifted -> tip_down = false.
        touch_report[1] = 0x00;
        let lifted = format.decode_contact(&touch_report, 2160, 1440).unwrap();
        assert!(!lifted.tip_down());
    }

    #[test]
    fn parses_real_surface_pro3_455_byte_ntrig_report_descriptor_and_decodes_report_id_3() {
        const SURFACE_PRO3_REAL_REPORT_DESC: &[u8] = &[
            0x05, 0x0D, 0x09, 0x02, 0xA1, 0x01, 0x85, 0x01, 0x09, 0x20, 0x35, 0x00, 0xA1, 0x00,
            0x09, 0x32, 0x09, 0x42, 0x09, 0x44, 0x09, 0x3C, 0x09, 0x45, 0x15, 0x00, 0x25, 0x01,
            0x75, 0x01, 0x95, 0x05, 0x81, 0x02, 0x95, 0x03, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30,
            0x75, 0x10, 0x95, 0x01, 0xA4, 0x55, 0x0E, 0x65, 0x11, 0x46, 0xEC, 0x09, 0x26, 0x80,
            0x25, 0x81, 0x42, 0x09, 0x31, 0x46, 0x9D, 0x06, 0x26, 0x20, 0x1C, 0x81, 0x42, 0xB4,
            0x05, 0x0D, 0x09, 0x30, 0x26, 0x00, 0x01, 0x81, 0x02, 0x06, 0x00, 0xFF, 0x09, 0x01,
            0x81, 0x02, 0xC0, 0x85, 0x0C, 0x06, 0x00, 0xFF, 0x09, 0x0C, 0x75, 0x08, 0x95, 0x06,
            0x26, 0xFF, 0x00, 0xB1, 0x02, 0x85, 0x0B, 0x09, 0x0B, 0x95, 0x02, 0xB1, 0x02, 0x85,
            0x11, 0x09, 0x11, 0xB1, 0x02, 0x85, 0x15, 0x09, 0x15, 0x95, 0x05, 0xB1, 0x02, 0x85,
            0x18, 0x09, 0x18, 0x95, 0x0C, 0xB1, 0x02, 0xC0, 0x05, 0x0D, 0x09, 0x04, 0xA1, 0x01,
            0x85, 0x03, 0x06, 0x00, 0xFF, 0x09, 0x01, 0x75, 0x10, 0x95, 0x01, 0x15, 0x00, 0x27,
            0xFF, 0xFF, 0x00, 0x00, 0x81, 0x02, 0x05, 0x0D, 0x09, 0x22, 0xA1, 0x02, 0x09, 0x42,
            0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02, 0x95, 0x01, 0x81, 0x03,
            0x09, 0x47, 0x81, 0x02, 0x95, 0x05, 0x81, 0x03, 0x75, 0x10, 0x09, 0x51, 0x27, 0xFF,
            0xFF, 0x00, 0x00, 0x95, 0x01, 0x81, 0x02, 0x05, 0x01, 0x09, 0x30, 0x75, 0x10, 0x95,
            0x02, 0xA4, 0x55, 0x0E, 0x65, 0x11, 0x46, 0xEC, 0x09, 0x26, 0x80, 0x25, 0x81, 0x02,
            0x09, 0x31, 0x46, 0x9D, 0x06, 0x26, 0x20, 0x1C, 0x81, 0x02, 0x05, 0x0D, 0x09, 0x48,
            0x95, 0x01, 0x26, 0x80, 0x25, 0x81, 0x02, 0x09, 0x49, 0x26, 0x20, 0x1C, 0x81, 0x02,
            0xB4, 0x06, 0x00, 0xFF, 0x09, 0x02, 0x75, 0x08, 0x95, 0x04, 0x15, 0x00, 0x26, 0xFF,
            0x00, 0x81, 0x02, 0xC0, 0x05, 0x0D, 0x09, 0x54, 0x95, 0x01, 0x75, 0x08, 0x81, 0x02,
            0x09, 0x56, 0x75, 0x20, 0x95, 0x01, 0x27, 0xFF, 0xFF, 0xFF, 0x0F, 0x81, 0x02, 0x85,
            0x04, 0x09, 0x55, 0x75, 0x08, 0x95, 0x01, 0x25, 0x0B, 0xB1, 0x02, 0x85, 0x0A, 0x06,
            0x00, 0xFF, 0x09, 0x03, 0x15, 0x00, 0xB1, 0x02, 0x85, 0x1B, 0x06, 0x00, 0xFF, 0x09,
            0xC5, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x75, 0x08, 0x96, 0x00, 0x01, 0xB1, 0x02, 0xC0,
            0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x85, 0x02, 0x09, 0x01, 0xA1, 0x00, 0x05, 0x09,
            0x19, 0x01, 0x29, 0x02, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x02, 0x81, 0x02,
            0x95, 0x06, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x81, 0x25, 0x7F,
            0x75, 0x08, 0x95, 0x02, 0x81, 0x06, 0xC0, 0xC0, 0x06, 0x0C, 0xFF, 0x09, 0x0D, 0xA1,
            0x01, 0x75, 0x20, 0x95, 0x01, 0x85, 0x58, 0x09, 0x01, 0x81, 0x02, 0x09, 0x02, 0x81,
            0x02, 0xC0, 0x75, 0x08, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x06, 0x0B, 0xFF, 0x09, 0x0C,
            0xA1, 0x01, 0x95, 0x3C, 0x09, 0x05, 0x85, 0x05, 0xB1, 0x02, 0x95, 0x04, 0x09, 0x07,
            0x85, 0x07, 0xB1, 0x02, 0x95, 0x1C, 0x09, 0x06, 0x85, 0x06, 0x81, 0x02, 0x95, 0x01,
            0x09, 0x08, 0x85, 0x08, 0x81, 0x02, 0xC0,
        ];

        assert_eq!(SURFACE_PRO3_REAL_REPORT_DESC.len(), 455);
        let format = TouchReportFormat::from_hid_descriptor(SURFACE_PRO3_REAL_REPORT_DESC).unwrap();
        assert_eq!(format.report_id(), Some(3));

        // Pen (ID 1) and Mouse (ID 2) reports must be ignored cleanly.
        assert_eq!(
            format.decode_contact(&[0x01, 0x03, 0x00, 0x10], 2160, 1440),
            None
        );
        assert_eq!(
            format.decode_contact(&[0x02, 0x01, 0x02, 0x03], 2160, 1440),
            None
        );

        // Real Report ID 3 payload (1 byte Report ID + 26 byte body):
        // body[0..2] = vendor 16-bit, body[2] = tip(bit0) | confidence(bit2),
        // body[3..5] = ContactID, body[5..7] = X1 (0..=9600), body[7..9] = X2,
        // body[9..11] = Y1 (0..=7200), body[11..13] = Y2.
        let mut payload = [0u8; 27];
        payload[0] = 0x03; // Report ID 3
        payload[3] = 0x05; // TipSwitch=1 | Confidence=1
        payload[4..6].copy_from_slice(&0x0102u16.to_le_bytes()); // Contact ID = 258
        payload[6..8].copy_from_slice(&4800u16.to_le_bytes()); // X mid
        payload[10..12].copy_from_slice(&3600u16.to_le_bytes()); // Y mid
        let contact = format
            .decode_contact(&payload, 2160, 1440)
            .expect("decoded Surface Pro 3 Report ID 3 contact");
        assert!(contact.tip_down());
        assert_eq!(contact.contact_id(), Some(0x0102));
        assert_eq!(contact.x(), 1079);
        assert_eq!(contact.y(), 719);
    }
}
