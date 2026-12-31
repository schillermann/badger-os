//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap USB HID 1.11 Gamepad / Joystick
//! Report Descriptor parser ([`GamepadReportLayout`]) and edge-detecting report decoder
//! ([`UsbHidGamepad`]) emitting semantic [`badger_compositor::InputEvent`] values.

#![forbid(unsafe_code)]

use badger_compositor::GamepadState;

/// Maximum USB HID Gamepad Interrupt-IN report byte length accepted by [`UsbHidGamepad`].
pub const HID_GAMEPAD_MAX_REPORT_LEN: usize = 64;

const DIR_UP: u8 = GamepadState::DIR_UP;
const DIR_DOWN: u8 = GamepadState::DIR_DOWN;
const DIR_LEFT: u8 = GamepadState::DIR_LEFT;
const DIR_RIGHT: u8 = GamepadState::DIR_RIGHT;

// --- HID Usage Pages & Usages (USB HID Usage Tables 1.12) ---
const USAGE_PAGE_GENERIC_DESKTOP: u16 = 0x0001;
const USAGE_PAGE_BUTTON: u16 = 0x0009;
const USAGE_JOYSTICK: u16 = 0x0004;
const USAGE_GAMEPAD: u16 = 0x0005;
const USAGE_X: u16 = 0x0030;
const USAGE_Y: u16 = 0x0031;
const USAGE_Z: u16 = 0x0032;
const USAGE_RX: u16 = 0x0033;
const USAGE_HAT_SWITCH: u16 = 0x0039;

/// Maximum local usages tracked within a single HID Main item.
const MAX_LOCAL_USAGES: usize = 16;
/// Maximum buttons tracked in [`UsbHidGamepad`] (`u16` bitmask).
const MAX_TRACKED_BUTTONS: u8 = 16;

/// Immutable bit-field descriptor for one signed or unsigned analog/digital axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidAxisField {
    bit_offset: u16,
    bit_size: u8,
    logical_min: i32,
    logical_max: i32,
}

impl HidAxisField {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(bit_offset: u16, bit_size: u8, logical_min: i32, logical_max: i32) -> Self {
        Self {
            bit_offset,
            bit_size,
            logical_min,
            logical_max,
        }
    }

    /// Evaluates the axis against a centered deadzone, returning `-1`, `0`, or `+1`.
    #[must_use]
    pub fn direction(self, report: &[u8]) -> i8 {
        self.deflection(report).sign()
    }

    fn deflection(self, report: &[u8]) -> AxisDeflection {
        let Some(val) = read_bits_le(report, self.bit_offset, self.bit_size, self.logical_min < 0)
        else {
            return AxisDeflection::ZERO;
        };
        let span = self.logical_max.saturating_sub(self.logical_min);
        if span < 4 {
            return AxisDeflection::ZERO;
        }
        let center = self.logical_min.saturating_add(span / 2);
        let deadzone = (span / 8).max(1);
        let delta = val.saturating_sub(center);
        if delta < -deadzone || delta > deadzone {
            AxisDeflection::new(delta, span)
        } else {
            AxisDeflection::ZERO
        }
    }
}

/// Immutable signed analog deflection beyond the deadzone, normalized by logical `span`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AxisDeflection {
    delta: i32,
    span: i32,
}

impl AxisDeflection {
    const ZERO: Self = Self { delta: 0, span: 1 };

    const fn new(delta: i32, span: i32) -> Self {
        Self { delta, span }
    }

    const fn sign(self) -> i8 {
        self.delta.signum() as i8
    }

    /// Returns `true` when `other` exceeds `2x` this axis's normalized deflection (axial gate).
    fn is_dominated_by(self, other: Self) -> bool {
        let self_mag = i64::from(self.delta.unsigned_abs()) * i64::from(other.span);
        let other_mag = i64::from(other.delta.unsigned_abs()) * i64::from(self.span);
        other_mag > self_mag.saturating_mul(2)
    }
}

/// Cohesive 3-field axis set (`X`, `Y`, and optional right-stick horizontal axis `Rx` / `Z`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct GamepadAxes {
    x: Option<HidAxisField>,
    y: Option<HidAxisField>,
    right_x: Option<HidAxisField>,
}

impl GamepadAxes {
    fn directions(self, report: &[u8]) -> u8 {
        let horiz = self
            .x
            .map_or(AxisDeflection::ZERO, |ax| ax.deflection(report));
        let vert = self
            .y
            .map_or(AxisDeflection::ZERO, |ay| ay.deflection(report));

        let mut dirs = 0u8;
        if !horiz.is_dominated_by(vert) {
            dirs |= match horiz.sign() {
                -1 => DIR_LEFT,
                1 => DIR_RIGHT,
                _ => 0,
            };
        }
        if !vert.is_dominated_by(horiz) {
            dirs |= match vert.sign() {
                -1 => DIR_UP,
                1 => DIR_DOWN,
                _ => 0,
            };
        }
        dirs
    }

    fn right_directions(self, report: &[u8]) -> u8 {
        match self.right_x.map_or(0, |rx| rx.direction(report)) {
            d if d < 0 => DIR_LEFT,
            d if d > 0 => DIR_RIGHT,
            _ => 0,
        }
    }
}

/// Immutable bit-field descriptor for a 4- or 8-way HID Hat Switch (`GenericDesktop.HatSwitch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidHatField {
    bit_offset: u16,
    bit_size: u8,
    logical_min: i32,
    logical_max: i32,
}

impl HidHatField {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(bit_offset: u16, bit_size: u8, logical_min: i32, logical_max: i32) -> Self {
        Self {
            bit_offset,
            bit_size,
            logical_min,
            logical_max,
        }
    }

    /// Decodes the Hat Switch into a `DIR_*` bitmask (returns `0` on null/centered values).
    #[must_use]
    pub fn directions(self, report: &[u8]) -> u8 {
        let Some(raw) = read_bits_le(report, self.bit_offset, self.bit_size, self.logical_min < 0)
        else {
            return 0;
        };
        if raw < self.logical_min || raw > self.logical_max {
            return 0;
        }
        let normalized = raw - self.logical_min;
        let span = self.logical_max - self.logical_min;
        if span == 3 {
            match normalized {
                0 => DIR_UP,
                1 => DIR_RIGHT,
                2 => DIR_DOWN,
                3 => DIR_LEFT,
                _ => 0,
            }
        } else {
            match normalized {
                0 => DIR_UP,
                1 => DIR_UP | DIR_RIGHT,
                2 => DIR_RIGHT,
                3 => DIR_DOWN | DIR_RIGHT,
                4 => DIR_DOWN,
                5 => DIR_DOWN | DIR_LEFT,
                6 => DIR_LEFT,
                7 => DIR_UP | DIR_LEFT,
                _ => 0,
            }
        }
    }
}

/// Immutable bit-field descriptor for contiguous 1-bit HID buttons (`Usage Page 0x09`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidButtonField {
    bit_offset: u16,
    count: u8,
}

impl HidButtonField {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(bit_offset: u16, count: u8) -> Self {
        Self { bit_offset, count }
    }

    /// Reads up to 16 button bits into a `u16` bitmask (bit `0` = Button 1, bit `9` = Button 10).
    #[must_use]
    pub fn read_mask(self, report: &[u8]) -> u16 {
        let limit = self.count.min(MAX_TRACKED_BUTTONS);
        let mut mask = 0u16;
        for i in 0..limit {
            if let Some(bit) = read_bits_le(
                report,
                self.bit_offset.saturating_add(u16::from(i)),
                1,
                false,
            ) {
                if bit != 0 {
                    mask |= 1u16 << i;
                }
            }
        }
        mask
    }
}

/// Immutable parsed layout of a USB HID Gamepad / Joystick Input Report (4 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GamepadReportLayout {
    report_id: Option<u8>,
    axes: GamepadAxes,
    hat: Option<HidHatField>,
    buttons: Option<HidButtonField>,
}

impl GamepadReportLayout {
    /// Parses a raw USB HID 1.11 Report Descriptor, returning `Some(layout)` only when the
    /// descriptor declares a `Generic Desktop` `Joystick` (`0x04`) or `Gamepad` (`0x05`)
    /// application collection with at least one directional control or button field.
    #[must_use]
    pub fn parse_report_descriptor(desc: &[u8]) -> Option<Self> {
        let mut parser = DescriptorParser::new();
        parser.parse(desc);
        parser.finish()
    }

    /// Optional HID Report ID byte expected at `report[0]` (`None` when omitted).
    #[must_use]
    pub const fn report_id(&self) -> Option<u8> {
        self.report_id
    }

    /// Primary horizontal axis (`GenericDesktop.X`), if declared.
    #[must_use]
    pub const fn axis_x(&self) -> Option<HidAxisField> {
        self.axes.x
    }

    /// Primary vertical axis (`GenericDesktop.Y`), if declared.
    #[must_use]
    pub const fn axis_y(&self) -> Option<HidAxisField> {
        self.axes.y
    }

    /// Right analog stick horizontal axis (`GenericDesktop.Rx` or `GenericDesktop.Z`), if declared.
    #[must_use]
    pub const fn axis_right_x(&self) -> Option<HidAxisField> {
        self.axes.right_x
    }

    /// Hat Switch (`GenericDesktop.HatSwitch`), if declared.
    #[must_use]
    pub const fn hat(&self) -> Option<HidHatField> {
        self.hat
    }

    /// Contiguous button field (`Usage Page 0x09`), if declared.
    #[must_use]
    pub const fn buttons(&self) -> Option<HidButtonField> {
        self.buttons
    }
}

/// Stateful USB HID Gamepad decoder emitting hardware-blind [`GamepadState`] snapshots on any
/// directional or button change (including releases).
#[derive(Clone, Copy, Debug)]
pub struct UsbHidGamepad {
    layout: GamepadReportLayout,
    prev_dirs: u8,
    prev_right_dirs: u8,
    prev_buttons: u16,
}

impl UsbHidGamepad {
    /// Primary code-free constructor binding the parsed [`GamepadReportLayout`].
    #[must_use]
    pub const fn with_layout(layout: GamepadReportLayout) -> Self {
        Self {
            layout,
            prev_dirs: 0,
            prev_right_dirs: 0,
            prev_buttons: 0,
        }
    }

    /// Consumes one raw HID Gamepad report and returns `Some(GamepadState)` whenever directional
    /// or button state changed (including releases), tagged with `pad_id` (`0..4`).
    pub fn decode_state(&mut self, pad_id: u8, report: &[u8]) -> Option<GamepadState> {
        if let Some(expected_id) = self.layout.report_id {
            if report.first().copied() != Some(expected_id) {
                return None;
            }
        }

        let dirs = self.layout.hat.map_or(0, |h| h.directions(report))
            | self.layout.axes.directions(report);
        let right_dirs = self.layout.axes.right_directions(report);
        let buttons = self
            .layout
            .buttons
            .map_or(0, |field| field.read_mask(report));

        if dirs == self.prev_dirs
            && right_dirs == self.prev_right_dirs
            && buttons == self.prev_buttons
        {
            return None;
        }
        self.prev_dirs = dirs;
        self.prev_right_dirs = right_dirs;
        self.prev_buttons = buttons;
        Some(GamepadState::with_right_stick(
            pad_id, dirs, right_dirs, buttons,
        ))
    }
}

/// Cohesive 5-field HID 1.11 Global Item table.
#[derive(Default)]
struct GlobalItems {
    usage_page: u16,
    logical_min: i32,
    logical_max: i32,
    report_size: u16,
    report_count: u16,
}

/// Cohesive 4-field HID 1.11 Local Item table (cleared after every Main item).
struct LocalItems {
    usages: [u16; MAX_LOCAL_USAGES],
    usage_count: usize,
    usage_min: Option<u16>,
    usage_max: Option<u16>,
}

impl LocalItems {
    const fn empty() -> Self {
        Self {
            usages: [0; MAX_LOCAL_USAGES],
            usage_count: 0,
            usage_min: None,
            usage_max: None,
        }
    }

    fn clear(&mut self) {
        self.usage_count = 0;
        self.usage_min = None;
        self.usage_max = None;
    }

    fn push_usage(&mut self, usage: u16) {
        if self.usage_count < MAX_LOCAL_USAGES {
            self.usages[self.usage_count] = usage;
            self.usage_count += 1;
        }
    }

    fn usage_at(&self, index: usize) -> Option<u16> {
        if index < self.usage_count {
            Some(self.usages[index])
        } else if let (Some(min), Some(max)) = (self.usage_min, self.usage_max) {
            Some(min.saturating_add(index as u16).min(max))
        } else if self.usage_count > 0 {
            Some(self.usages[self.usage_count - 1])
        } else {
            None
        }
    }
}

/// Internal HID 1.11 Report Descriptor parser (5 cohesive fields, zero-heap, fixed-stack).
struct DescriptorParser {
    global: GlobalItems,
    local: LocalItems,
    bit_offset: u16,
    layout: GamepadReportLayout,
    flags: u8,
}

impl DescriptorParser {
    const FLAG_GAMEPAD_APP: u8 = 1 << 0;
    const FLAG_RIGHT_X_EXPLICIT: u8 = 1 << 1;

    const fn new() -> Self {
        Self {
            global: GlobalItems {
                usage_page: 0,
                logical_min: 0,
                logical_max: 0,
                report_size: 0,
                report_count: 0,
            },
            local: LocalItems::empty(),
            bit_offset: 0,
            layout: GamepadReportLayout {
                report_id: None,
                axes: GamepadAxes {
                    x: None,
                    y: None,
                    right_x: None,
                },
                hat: None,
                buttons: None,
            },
            flags: 0,
        }
    }

    fn parse(&mut self, desc: &[u8]) {
        let mut pos = 0usize;
        while pos < desc.len() {
            let prefix = desc[pos];
            pos += 1;
            if prefix == 0xFE {
                if pos + 2 > desc.len() {
                    break;
                }
                pos = pos.saturating_add(2 + usize::from(desc[pos]));
                continue;
            }
            let size_code = prefix & 0x03;
            let data_len = if size_code == 3 {
                4
            } else {
                usize::from(size_code)
            };
            if pos + data_len > desc.len() {
                break;
            }
            let payload = &desc[pos..pos + data_len];
            pos += data_len;

            let item_type = (prefix >> 2) & 0x03;
            let tag = (prefix >> 4) & 0x0F;
            match item_type {
                0 => self.handle_main(tag, decode_u32(payload)),
                1 => self.handle_global(tag, payload),
                2 => self.handle_local(tag, decode_u32(payload)),
                _ => {}
            }
        }
    }

    fn handle_global(&mut self, tag: u8, payload: &[u8]) {
        match tag {
            0x0 => self.global.usage_page = decode_u32(payload) as u16,
            0x1 => self.global.logical_min = decode_i32(payload),
            0x2 => self.global.logical_max = decode_i32(payload),
            0x7 => self.global.report_size = decode_u32(payload) as u16,
            0x8 => {
                let id = decode_u32(payload) as u8;
                if id != 0 && self.layout.report_id.is_none() {
                    self.layout.report_id = Some(id);
                    self.bit_offset = self.bit_offset.max(8);
                }
            }
            0x9 => self.global.report_count = decode_u32(payload) as u16,
            _ => {}
        }
    }

    fn handle_local(&mut self, tag: u8, value: u32) {
        let u16_val = (value & 0xFFFF) as u16;
        match tag {
            0x0 => self.local.push_usage(u16_val),
            0x1 => self.local.usage_min = Some(u16_val),
            0x2 => self.local.usage_max = Some(u16_val),
            _ => {}
        }
    }

    fn handle_main(&mut self, tag: u8, flags: u32) {
        match tag {
            0xA if flags == 0x01 && self.global.usage_page == USAGE_PAGE_GENERIC_DESKTOP => {
                if matches!(self.local.usage_at(0), Some(USAGE_JOYSTICK | USAGE_GAMEPAD)) {
                    self.flags |= Self::FLAG_GAMEPAD_APP;
                }
            }
            0x8 => self.handle_input(flags),
            _ => {}
        }
        self.local.clear();
    }

    fn handle_input(&mut self, flags: u32) {
        let total_bits = self
            .global
            .report_size
            .saturating_mul(self.global.report_count);
        let is_data_var = (flags & 0x01) == 0 && (flags & 0x02) != 0;

        if (self.flags & Self::FLAG_GAMEPAD_APP) != 0
            && is_data_var
            && self.global.report_size <= 16
        {
            let size_u8 = self.global.report_size as u8;
            if self.global.usage_page == USAGE_PAGE_BUTTON
                && size_u8 == 1
                && self.layout.buttons.is_none()
            {
                let count = self.global.report_count.min(u16::from(MAX_TRACKED_BUTTONS)) as u8;
                if count > 0 {
                    self.layout.buttons = Some(HidButtonField::new(self.bit_offset, count));
                }
            } else if self.global.usage_page == USAGE_PAGE_GENERIC_DESKTOP && size_u8 > 0 {
                for i in 0..usize::from(self.global.report_count) {
                    let Some(usage) = self.local.usage_at(i) else {
                        continue;
                    };
                    let field_off = self
                        .bit_offset
                        .saturating_add((i as u16).saturating_mul(self.global.report_size));
                    let axis = HidAxisField::new(
                        field_off,
                        size_u8,
                        self.global.logical_min,
                        self.global.logical_max,
                    );
                    match usage {
                        USAGE_X if self.layout.axes.x.is_none() => self.layout.axes.x = Some(axis),
                        USAGE_Y if self.layout.axes.y.is_none() => self.layout.axes.y = Some(axis),
                        USAGE_Z if (self.flags & Self::FLAG_RIGHT_X_EXPLICIT) == 0 => {
                            // Standard single-Z controllers carry Right Stick X on Usage(Z);
                            // DragonRise 0079:0006 declares two Usage(Z) fields where the second
                            // carries Right Stick X and the first must never leak into left/right.
                            self.layout.axes.right_x = Some(axis);
                        }
                        USAGE_RX if (self.flags & Self::FLAG_RIGHT_X_EXPLICIT) == 0 => {
                            self.layout.axes.right_x = Some(axis);
                            self.flags |= Self::FLAG_RIGHT_X_EXPLICIT;
                        }
                        USAGE_HAT_SWITCH if self.layout.hat.is_none() => {
                            self.layout.hat = Some(HidHatField::new(
                                field_off,
                                size_u8,
                                self.global.logical_min,
                                self.global.logical_max,
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }

        self.bit_offset = self.bit_offset.saturating_add(total_bits);
    }

    fn finish(self) -> Option<GamepadReportLayout> {
        if (self.flags & Self::FLAG_GAMEPAD_APP) == 0 {
            return None;
        }
        if self.layout.axes.x.is_none()
            && self.layout.axes.y.is_none()
            && self.layout.axes.right_x.is_none()
            && self.layout.hat.is_none()
            && self.layout.buttons.is_none()
        {
            return None;
        }
        Some(self.layout)
    }
}

fn decode_u32(payload: &[u8]) -> u32 {
    match payload.len() {
        1 => u32::from(payload[0]),
        2 => u32::from(u16::from_le_bytes([payload[0], payload[1]])),
        4 => u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]),
        _ => 0,
    }
}

fn decode_i32(payload: &[u8]) -> i32 {
    match payload.len() {
        1 => i32::from(payload[0] as i8),
        2 => i32::from(i16::from_le_bytes([payload[0], payload[1]])),
        4 => i32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]),
        _ => 0,
    }
}

fn read_bits_le(report: &[u8], bit_offset: u16, bit_size: u8, signed: bool) -> Option<i32> {
    if bit_size == 0 || bit_size > 16 {
        return None;
    }
    let start = usize::from(bit_offset);
    let len = usize::from(bit_size);
    if start.saturating_add(len) > report.len().saturating_mul(8) {
        return None;
    }
    let mut raw = 0u32;
    for i in 0..len {
        let abs_bit = start + i;
        let bit = (report[abs_bit / 8] >> (abs_bit % 8)) & 1;
        raw |= u32::from(bit) << i;
    }
    if signed {
        let shift = 32 - u32::from(bit_size);
        Some(((raw << shift) as i32) >> shift)
    } else {
        Some(raw as i32)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Exact 101-byte HID Report Descriptor captured from the Hama / DragonRise `0079:0006` gamepad.
    pub(crate) const HAMA_DRAGONRISE_RDESC: [u8; 101] = [
        0x05, 0x01, 0x09, 0x04, 0xa1, 0x01, 0xa1, 0x02, 0x75, 0x08, 0x95, 0x05, 0x15, 0x00, 0x26,
        0xff, 0x00, 0x35, 0x00, 0x46, 0xff, 0x00, 0x09, 0x30, 0x09, 0x31, 0x09, 0x32, 0x09, 0x32,
        0x09, 0x35, 0x81, 0x02, 0x75, 0x04, 0x95, 0x01, 0x25, 0x07, 0x46, 0x3b, 0x01, 0x65, 0x14,
        0x09, 0x39, 0x81, 0x42, 0x65, 0x00, 0x75, 0x01, 0x95, 0x0c, 0x25, 0x01, 0x45, 0x01, 0x05,
        0x09, 0x19, 0x01, 0x29, 0x0c, 0x81, 0x02, 0x06, 0x00, 0xff, 0x75, 0x01, 0x95, 0x08, 0x25,
        0x01, 0x45, 0x01, 0x09, 0x01, 0x81, 0x02, 0xc0, 0xa1, 0x02, 0x75, 0x08, 0x95, 0x07, 0x46,
        0xff, 0x00, 0x26, 0xff, 0x00, 0x09, 0x02, 0x91, 0x02, 0xc0, 0xc0,
    ];

    #[test]
    fn parses_hama_dragonrise_report_descriptor_fields() {
        let layout = GamepadReportLayout::parse_report_descriptor(&HAMA_DRAGONRISE_RDESC)
            .expect("valid DragonRise gamepad descriptor");
        assert_eq!(layout.report_id(), None);
        assert_eq!(layout.axis_x(), Some(HidAxisField::new(0, 8, 0, 255)));
        assert_eq!(layout.axis_y(), Some(HidAxisField::new(8, 8, 0, 255)));
        assert_eq!(
            layout.axis_right_x(),
            Some(HidAxisField::new(24, 8, 0, 255))
        );
        assert_eq!(layout.hat(), Some(HidHatField::new(40, 4, 0, 7)));
        assert_eq!(layout.buttons(), Some(HidButtonField::new(44, 12)));
    }

    #[test]
    fn decodes_hama_standard_mode_dpad_buttons_and_ignores_idle_jitter() {
        let layout = GamepadReportLayout::parse_report_descriptor(&HAMA_DRAGONRISE_RDESC).unwrap();
        let mut pad = UsbHidGamepad::with_layout(layout);

        // Idle standard reports with byte[2] jittering 0x85..0x87 emit nothing.
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x7f, 0x87, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]),
            None
        );
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x7f, 0x85, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]),
            None
        );

        // D-Pad Up, Down, Left, Right (exact captured reports).
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x00, 0x86, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]),
            Some(GamepadState::new(0, DIR_UP, 0))
        );
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x00, 0x85, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]),
            None
        );
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0xff, 0x85, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]),
            Some(GamepadState::new(0, DIR_DOWN, 0))
        );
        assert_eq!(
            pad.decode_state(0, &[0x00, 0x7f, 0x85, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]),
            Some(GamepadState::new(0, DIR_LEFT, 0))
        );
        assert_eq!(
            pad.decode_state(0, &[0xff, 0x7f, 0x86, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]),
            Some(GamepadState::new(0, DIR_RIGHT, 0))
        );

        // Release to idle emits cleared state; buttons B10, B9, B2, B4, B1, B3, L1 decode cleanly.
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x7f, 0x86, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]),
            Some(GamepadState::new(0, 0, 0))
        );
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x7f, 0x86, 0x7f, 0x7f, 0x0f, 0x20, 0xc0]),
            Some(GamepadState::new(0, 0, 1 << 9))
        );
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x7f, 0x86, 0x7f, 0x7f, 0x0f, 0x10, 0xc0]),
            Some(GamepadState::new(0, 0, 1 << 8))
        );
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x7f, 0x86, 0x7f, 0x7f, 0x2f, 0x00, 0xc0]),
            Some(GamepadState::new(0, 0, 1 << 1))
        );
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x7f, 0x86, 0x7f, 0x7f, 0x8f, 0x00, 0xc0]),
            Some(GamepadState::new(0, 0, 1 << 3))
        );
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x7f, 0x85, 0x7f, 0x7f, 0x1f, 0x00, 0xc0]),
            Some(GamepadState::new(0, 0, 1 << 0))
        );
        assert_eq!(
            pad.decode_state(0, &[0x7f, 0x7f, 0x86, 0x7f, 0x7f, 0x4f, 0x00, 0xc0]),
            Some(GamepadState::new(0, 0, 1 << 2))
        );
    }

    #[test]
    fn decodes_hama_analog_mode_hat_switch_and_left_stick() {
        let layout = GamepadReportLayout::parse_report_descriptor(&HAMA_DRAGONRISE_RDESC).unwrap();
        let mut pad = UsbHidGamepad::with_layout(layout);

        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x85, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            None
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x86, 0x80, 0x80, 0x00, 0x00, 0x40]),
            Some(GamepadState::new(1, DIR_UP, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x86, 0x80, 0x80, 0x02, 0x00, 0x40]),
            Some(GamepadState::new(1, DIR_RIGHT, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x86, 0x80, 0x80, 0x04, 0x00, 0x40]),
            Some(GamepadState::new(1, DIR_DOWN, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x85, 0x80, 0x80, 0x06, 0x00, 0x40]),
            Some(GamepadState::new(1, DIR_LEFT, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x85, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::new(1, 0, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x00, 0x86, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::new(1, DIR_UP, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0xde, 0x87, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::new(1, DIR_DOWN, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x00, 0x80, 0x86, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::new(1, DIR_LEFT, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0xff, 0x80, 0x86, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::new(1, DIR_RIGHT, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x86, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::new(1, 0, 0))
        );

        // First Usage(Z) (byte[2]) must never leak into primary `dirs` or `right_dirs`.
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x00, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            None
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0xff, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            None
        );

        // Right Analog Stick Left/Right (byte[3], second Usage(Z)) decodes strictly into
        // `right_dirs` without touching primary `dirs`; Right Stick Up/Down (byte[4], Rz) is ignored.
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x86, 0x00, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::with_right_stick(1, 0, DIR_LEFT, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x86, 0xff, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::with_right_stick(1, 0, DIR_RIGHT, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x86, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::new(1, 0, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x86, 0x80, 0x00, 0x0f, 0x00, 0x40]),
            None
        );
        assert_eq!(
            pad.decode_state(1, &[0x80, 0x80, 0x86, 0x80, 0xff, 0x0f, 0x00, 0x40]),
            None
        );

        // Axial gate: full Right (byte[0]=0xff) with slight accidental Down drift (byte[1]=0xa5)
        // decodes strictly as DIR_RIGHT, whereas a true 45-degree diagonal emits DIR_RIGHT | DIR_DOWN.
        assert_eq!(
            pad.decode_state(1, &[0xff, 0xa5, 0x86, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::new(1, DIR_RIGHT, 0))
        );
        assert_eq!(
            pad.decode_state(1, &[0xff, 0xff, 0x86, 0x80, 0x80, 0x0f, 0x00, 0x40]),
            Some(GamepadState::new(1, DIR_RIGHT | DIR_DOWN, 0))
        );
    }

    #[test]
    fn decodes_standard_rx_and_single_z_right_analog_stick_axes() {
        // Standard HID Gamepad with X, Y, Z, Rz (e.g. DirectInput / PS-style twin stick).
        let single_z_desc = [
            0x05, 0x01, 0x09, 0x05, 0xa1, 0x01, 0x75, 0x08, 0x95, 0x04, 0x15, 0x00, 0x26, 0xff,
            0x00, 0x09, 0x30, 0x09, 0x31, 0x09, 0x32, 0x09, 0x35, 0x81, 0x02, 0xc0,
        ];
        let layout_z = GamepadReportLayout::parse_report_descriptor(&single_z_desc).unwrap();
        assert_eq!(
            layout_z.axis_right_x(),
            Some(HidAxisField::new(16, 8, 0, 255))
        );
        let mut pad_z = UsbHidGamepad::with_layout(layout_z);
        assert_eq!(
            pad_z.decode_state(0, &[0x80, 0x80, 0x00, 0x80]),
            Some(GamepadState::with_right_stick(0, 0, DIR_LEFT, 0))
        );

        // Standard HID Gamepad with X, Y, Z (triggers), Rx, Ry (Xbox-style twin stick).
        let rx_desc = [
            0x05, 0x01, 0x09, 0x05, 0xa1, 0x01, 0x75, 0x08, 0x95, 0x05, 0x15, 0x00, 0x26, 0xff,
            0x00, 0x09, 0x30, 0x09, 0x31, 0x09, 0x32, 0x09, 0x33, 0x09, 0x34, 0x81, 0x02, 0xc0,
        ];
        let layout_rx = GamepadReportLayout::parse_report_descriptor(&rx_desc).unwrap();
        assert_eq!(
            layout_rx.axis_right_x(),
            Some(HidAxisField::new(24, 8, 0, 255))
        );
        let mut pad_rx = UsbHidGamepad::with_layout(layout_rx);
        assert_eq!(
            pad_rx.decode_state(0, &[0x80, 0x80, 0x00, 0xff, 0x80]),
            Some(GamepadState::with_right_stick(0, 0, DIR_RIGHT, 0))
        );
    }

    #[test]
    fn rejects_non_gamepad_consumer_control_hid_descriptor() {
        let consumer_desc = [
            0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x04,
            0x81, 0x02, 0xc0,
        ];
        assert_eq!(
            GamepadReportLayout::parse_report_descriptor(&consumer_desc),
            None
        );
    }
}
