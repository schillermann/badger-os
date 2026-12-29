//! Intel HDA codec topology discovery and output path configuration (AFG → DAC → Mixer → Pin).

use crate::regs::{
    HdaVerb, FG_TYPE_AUDIO, HDA_FMT_48KHZ_16BIT_STEREO, OUTPUT_STREAM_TAG, PARAM_AUDIO_WIDGET_CAP,
    PARAM_CONN_LIST_LEN, PARAM_FUNCTION_GROUP_TYPE, PARAM_OUT_AMP_CAP, PARAM_PIN_CAP,
    PARAM_SUBORDINATE_NODE_COUNT, PARAM_VENDOR_ID, REALTEK_COEF_NID, VERB4_GET_PROC_COEF,
    VERB4_SET_COEF_INDEX, VERB4_SET_CONVERTER_FORMAT, VERB4_SET_PROC_COEF, VERB_GET_CONFIG_DEFAULT,
    VERB_GET_CONNECT_SEL, VERB_GET_CONN_LIST_ENTRY, VERB_GET_PARAMETER, VERB_GET_POWER_STATE,
    VERB_SET_CONNECT_SEL, VERB_SET_EAPD_BTL, VERB_SET_PIN_WIDGET_CTRL, VERB_SET_POWER_STATE,
    VERB_SET_STREAM_CHANNEL, VERB_SET_UNSOLICITED_ENABLE, WIDGET_AUDIO_MIXER, WIDGET_AUDIO_OUTPUT,
    WIDGET_AUDIO_SELECTOR, WIDGET_PIN_COMPLEX,
};

/// Maximum AFG widgets scanned per codec (zero-heap fixed table).
const MAX_WIDGETS: usize = 64;
/// Maximum connection entries inspected per widget.
const MAX_CONNS: usize = 8;

/// Narrow 1-method polymorphic codec verb transport (backed by CORB/RIRB or Immediate Command).
pub trait CodecVerbBus {
    /// Sends one encoded [`HdaVerb`] and returns the codec's 32-bit response.
    fn send_verb(&mut self, verb: HdaVerb) -> Option<u32>;
}

/// Summary of the configured HDA audio output path discovered on a codec (strictly 5 attributes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfiguredOutput {
    codec_addr: u8,
    vendor_id: u32,
    afg_nid: u8,
    dac_nid: u8,
    pin_count: u8,
}

impl ConfiguredOutput {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        codec_addr: u8,
        vendor_id: u32,
        afg_nid: u8,
        dac_nid: u8,
        pin_count: u8,
    ) -> Self {
        Self {
            codec_addr,
            vendor_id,
            afg_nid,
            dac_nid,
            pin_count,
        }
    }

    /// HDA link codec address (`0..15`).
    #[must_use]
    pub const fn codec_addr(self) -> u8 {
        self.codec_addr
    }

    /// 32-bit HDA codec Vendor + Device ID (e.g. `0x10EC_0288` for Realtek ALC288).
    #[must_use]
    pub const fn vendor_id(self) -> u32 {
        self.vendor_id
    }

    /// Audio Function Group node ID.
    #[must_use]
    pub const fn afg_nid(self) -> u8 {
        self.afg_nid
    }

    /// Primary Audio Output Converter (DAC) node ID bound to stream tag `1`.
    #[must_use]
    pub const fn dac_nid(self) -> u8 {
        self.dac_nid
    }

    /// Number of enabled output pins (Speaker / Headphone / Line-Out).
    #[must_use]
    pub const fn pin_count(self) -> u8 {
        self.pin_count
    }

    /// Returns `true` when at least one analog Speaker / Headphone / Line-Out pin was enabled
    /// (distinguishes real analog PCH codecs like ALC288 from HDMI-only display audio codecs).
    #[must_use]
    pub const fn has_analog_pins(self) -> bool {
        self.pin_count > 0
    }
}

/// Discovered analog Speaker and Headphone Pin Complex node IDs and their resolved DAC-path
/// connection indices for automatic jack switching.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JackPins {
    speaker_pin: Option<u8>,
    speaker_conn_idx: u8,
    headphone_pin: Option<u8>,
    headphone_conn_idx: u8,
}

impl JackPins {
    /// Code-free primary constructor (connection indices default to `0`).
    #[must_use]
    pub const fn new(speaker_pin: Option<u8>, headphone_pin: Option<u8>) -> Self {
        Self::with_conn_indices(speaker_pin, 0, headphone_pin, 0)
    }

    /// Code-free constructor recording both Pin Complex NIDs and their resolved connection indices.
    #[must_use]
    pub const fn with_conn_indices(
        speaker_pin: Option<u8>,
        speaker_conn_idx: u8,
        headphone_pin: Option<u8>,
        headphone_conn_idx: u8,
    ) -> Self {
        Self {
            speaker_pin,
            speaker_conn_idx,
            headphone_pin,
            headphone_conn_idx,
        }
    }

    /// Fixed internal speaker Pin Complex NID (e.g. `0x14` on Realtek ALC288).
    #[must_use]
    pub const fn speaker_pin(self) -> Option<u8> {
        self.speaker_pin
    }

    /// Resolved connection-list index for [`Self::speaker_pin`] (e.g. `1` → `Mixer 0x0d` on ALC288).
    #[must_use]
    pub const fn speaker_conn_idx(self) -> u8 {
        self.speaker_conn_idx
    }

    /// External 3.5 mm headphone jack Pin Complex NID (e.g. `0x21` on Realtek ALC288).
    #[must_use]
    pub const fn headphone_pin(self) -> Option<u8> {
        self.headphone_pin
    }

    /// Resolved connection-list index for [`Self::headphone_pin`] (e.g. `0` → `Mixer 0x0c` on ALC288).
    #[must_use]
    pub const fn headphone_conn_idx(self) -> u8 {
        self.headphone_conn_idx
    }

    /// Returns `true` when both distinct speaker and headphone pins exist for jack switching.
    #[must_use]
    pub const fn supports_switching(self) -> bool {
        matches!((self.speaker_pin, self.headphone_pin), (Some(s), Some(h)) if s != h)
    }
}

/// Immutable HDA widget metadata queried from `AUDIO_WIDGET_CAP` + connection list.
#[derive(Clone, Copy, Default)]
struct WidgetInfo {
    nid: u8,
    raw_cap: u32,
    conns: [u8; MAX_CONNS],
    conn_count: u8,
}

impl WidgetInfo {
    const fn new(nid: u8, raw_cap: u32, conns: [u8; MAX_CONNS], conn_count: u8) -> Self {
        Self {
            nid,
            raw_cap,
            conns,
            conn_count,
        }
    }

    const fn kind(&self) -> u8 {
        ((self.raw_cap >> 20) & 0x0F) as u8
    }

    const fn has_in_amp(&self) -> bool {
        (self.raw_cap & (1 << 1)) != 0
    }

    const fn has_out_amp(&self) -> bool {
        (self.raw_cap & (1 << 2)) != 0
    }

    const fn amp_override(&self) -> bool {
        (self.raw_cap & (1 << 3)) != 0
    }

    const fn has_conn_list(&self) -> bool {
        (self.raw_cap & (1 << 8)) != 0
    }

    const fn has_power_ctrl(&self) -> bool {
        (self.raw_cap & (1 << 10)) != 0
    }

    fn connections(&self) -> &[u8] {
        &self.conns[..usize::from(self.conn_count)]
    }
}

/// Resolved signal path from a Pin Complex back to an Audio Output Converter (DAC).
#[derive(Clone, Copy)]
struct OutputPath {
    dac_nid: u8,
    mid_nid: Option<u8>,
    pin_conn_idx: u8,
    mid_conn_idx: u8,
}

/// Zero-heap scanned widget graph of one Audio Function Group.
struct WidgetTable {
    items: [WidgetInfo; MAX_WIDGETS],
    len: usize,
}

impl WidgetTable {
    fn find(&self, nid: u8) -> Option<&WidgetInfo> {
        self.items[..self.len].iter().find(|w| w.nid == nid)
    }

    fn iter(&self) -> core::slice::Iter<'_, WidgetInfo> {
        self.items[..self.len].iter()
    }

    fn trace_pin_conn(&self, pin: &WidgetInfo, idx: usize) -> Option<OutputPath> {
        let &target = pin.connections().get(idx)?;
        if self
            .find(target)
            .is_some_and(|w| w.kind() == WIDGET_AUDIO_OUTPUT)
        {
            return Some(OutputPath {
                dac_nid: target,
                mid_nid: None,
                pin_conn_idx: idx as u8,
                mid_conn_idx: 0,
            });
        }
        let mid = self.find(target)?;
        if matches!(mid.kind(), WIDGET_AUDIO_MIXER | WIDGET_AUDIO_SELECTOR) {
            for (j, &dac_nid) in mid.connections().iter().enumerate() {
                if self
                    .find(dac_nid)
                    .is_some_and(|w| w.kind() == WIDGET_AUDIO_OUTPUT)
                {
                    return Some(OutputPath {
                        dac_nid,
                        mid_nid: Some(target),
                        pin_conn_idx: idx as u8,
                        mid_conn_idx: j as u8,
                    });
                }
            }
        }
        None
    }

    fn trace_to_dac(
        &self,
        pin: &WidgetInfo,
        preferred_idx: Option<usize>,
        used_dacs: &[u8],
    ) -> Option<OutputPath> {
        // 1. Honor the codec's active connection selector if it points to an unused DAC.
        if let Some(pref) = preferred_idx {
            if let Some(path) = self.trace_pin_conn(pin, pref) {
                if !used_dacs.contains(&path.dac_nid) {
                    return Some(path);
                }
            }
        }
        // 2. Prefer any distinct unused DAC so Speaker & Headphone pins each get their own DAC
        //    (e.g. ALC288 Pin 0x14 -> 0x0d -> DAC 0x03, Pin 0x21 -> 0x0c -> DAC 0x02).
        for idx in 0..pin.connections().len() {
            if let Some(path) = self.trace_pin_conn(pin, idx) {
                if !used_dacs.contains(&path.dac_nid) {
                    return Some(path);
                }
            }
        }
        // 3. Fall back to the preferred or first valid shared DAC path.
        if let Some(pref) = preferred_idx {
            if let Some(path) = self.trace_pin_conn(pin, pref) {
                return Some(path);
            }
        }
        for idx in 0..pin.connections().len() {
            if let Some(path) = self.trace_pin_conn(pin, idx) {
                return Some(path);
            }
        }
        None
    }
}

/// Bound codec handle encapsulating `(bus, codec_addr)` verb framing and output path bring-up.
pub struct HdaCodec<'a, B> {
    bus: &'a mut B,
    addr: u8,
}

impl<'a, B: CodecVerbBus> HdaCodec<'a, B> {
    /// Code-free primary constructor binding `bus` and HDA link slot `addr` (`0..15`).
    #[must_use]
    pub fn new(bus: &'a mut B, addr: u8) -> Self {
        Self { bus, addr }
    }

    /// Probes this codec, powers up its Audio Function Group, and configures all active
    /// Speaker/Headphone/Line-Out paths for `48 kHz` 16-bit stereo on stream tag `1`.
    pub fn configure_output(&mut self) -> Option<ConfiguredOutput> {
        self.configure_output_with_pins().map(|(out, _)| out)
    }

    /// Locates this codec's Audio Function Group node ID (e.g. `0x01` on Realtek ALC288) so the
    /// driver can wake the AFG to `D0` before [`Self::configure_output`].
    pub fn audio_function_group(&mut self) -> Option<u8> {
        let root_nodes = self.param(0, PARAM_SUBORDINATE_NODE_COUNT)?;
        let fg_start = ((root_nodes >> 16) & 0xFF) as u8;
        let fg_count = (root_nodes & 0xFF) as u8;
        self.find_afg(fg_start, fg_count)
    }

    /// Same as [`Self::configure_output`], also returning the discovered Speaker/Headphone
    /// [`JackPins`] so the driver can perform jack-sense auto-switching without re-scanning.
    pub fn configure_output_with_pins(&mut self) -> Option<(ConfiguredOutput, JackPins)> {
        let vendor_id = self.param(0, PARAM_VENDOR_ID).unwrap_or(0);
        let afg_nid = self.audio_function_group()?;

        self.power_d0(afg_nid);
        self.apply_vendor_coefs(vendor_id);
        let afg_amp = self.param(afg_nid, PARAM_OUT_AMP_CAP).unwrap_or(0);
        let table = self.scan_widgets(afg_nid)?;
        // Linux powers EVERY power-controllable widget to `D0` after an AFG power-up (verified in
        // the Surface Pro 3 `ftrace`: `0x02, 0x03, 0x06, 0x08, 0x09, 0x11..0x14, 0x17..0x1a, 0x1d,
        // 0x1e, 0x21`), not just the active output path, since `PS-SettingsReset` may leave them off.
        self.power_all_widgets(&table);

        let mut primary_dac = None;
        let mut used_dacs = [0u8; 8];
        let mut used_dac_len = 0usize;
        let mut enabled_pins = 0u8;
        let mut speaker_pin = None;
        let mut speaker_conn_idx = 0u8;
        let mut headphone_pin = None;
        let mut headphone_conn_idx = 0u8;

        // Configure Jack / Headphone pins before fixed Speaker pins so dual-DAC codecs like Realtek
        // ALC288 bind Headphones to the primary DAC (`0x0c -> DAC 0x02`) and Speakers to the
        // dedicated secondary DAC (`0x0d -> DAC 0x03`), matching standard HDA topology.
        for &jack_pass in &[true, false] {
            for pin in table.iter().filter(|w| w.kind() == WIDGET_PIN_COMPLEX) {
                let cfg = self.cmd12(pin.nid, VERB_GET_CONFIG_DEFAULT, 0).unwrap_or(0);
                if !is_usable_output_pin(cfg) || is_jack_output_pin(cfg) != jack_pass {
                    continue;
                }
                let pin_cap = self.param(pin.nid, PARAM_PIN_CAP).unwrap_or(0);
                if pin_cap != 0 && (pin_cap & (1 << 4)) == 0 {
                    continue;
                }
                let preferred_idx = if pin.conn_count > 1 {
                    self.cmd12(pin.nid, VERB_GET_CONNECT_SEL, 0)
                        .map(|raw| (raw & 0xFF) as usize)
                } else {
                    None
                };
                let Some(path) = table.trace_to_dac(pin, preferred_idx, &used_dacs[..used_dac_len])
                else {
                    continue;
                };
                self.configure_dac(&table, path.dac_nid, afg_amp);
                if primary_dac.is_none() {
                    primary_dac = Some(path.dac_nid);
                }
                if !used_dacs[..used_dac_len].contains(&path.dac_nid)
                    && used_dac_len < used_dacs.len()
                {
                    used_dacs[used_dac_len] = path.dac_nid;
                    used_dac_len += 1;
                }
                if let Some(mid_nid) = path.mid_nid {
                    self.configure_mid(&table, mid_nid, path.mid_conn_idx, afg_amp);
                }
                self.enable_pin(pin, path.pin_conn_idx, pin_cap, afg_amp);
                if jack_pass {
                    if headphone_pin.is_none() && (pin_cap == 0 || (pin_cap & (1 << 2)) != 0) {
                        headphone_pin = Some(pin.nid);
                        headphone_conn_idx = path.pin_conn_idx;
                    }
                } else if speaker_pin.is_none() {
                    speaker_pin = Some(pin.nid);
                    speaker_conn_idx = path.pin_conn_idx;
                }
                enabled_pins = enabled_pins.saturating_add(1);
            }
        }

        let pins = JackPins::with_conn_indices(
            speaker_pin,
            speaker_conn_idx,
            headphone_pin,
            headphone_conn_idx,
        );
        if enabled_pins == 0 {
            let dac = table.iter().find(|w| w.kind() == WIDGET_AUDIO_OUTPUT)?;
            self.configure_dac(&table, dac.nid, afg_amp);
            return Some((
                ConfiguredOutput::new(self.addr, vendor_id, afg_nid, dac.nid, 0),
                pins,
            ));
        }

        Some((
            ConfiguredOutput::new(self.addr, vendor_id, afg_nid, primary_dac?, enabled_pins),
            pins,
        ))
    }

    fn cmd12(&mut self, nid: u8, verb: u32, payload: u8) -> Option<u32> {
        self.bus
            .send_verb(HdaVerb::cmd12(self.addr, nid, verb, payload))
    }

    fn param(&mut self, nid: u8, param_id: u8) -> Option<u32> {
        self.cmd12(nid, VERB_GET_PARAMETER, param_id)
    }

    fn power_d0(&mut self, nid: u8) {
        let _ = self.cmd12(nid, VERB_SET_POWER_STATE, 0x00);
        // Poll actual power state (bits 7:4 == 0 -> D0) so Realtek AFG/widgets settle before verbs.
        for _ in 0..64 {
            if self
                .cmd12(nid, VERB_GET_POWER_STATE, 0x00)
                .is_none_or(|state| ((state >> 4) & 0x0F) == 0)
            {
                break;
            }
        }
    }

    /// Sends `SET_POWER_STATE D0` to every widget advertising Power Control (`wcaps` bit 10).
    fn power_all_widgets(&mut self, table: &WidgetTable) {
        for w in table.iter().filter(|w| w.has_power_ctrl()) {
            let _ = self.cmd12(w.nid, VERB_SET_POWER_STATE, 0x00);
        }
    }

    /// Read-modify-writes a Realtek `Node 0x20` vendor processing coefficient register.
    ///
    /// Skips the write entirely when the read-back times out, so a lost RIRB response can never
    /// clobber the whole 16-bit coefficient (e.g. `COEF 0x10`) with `0x0000`.
    fn update_realtek_coef(&mut self, index: u16, mask: u16, value: u16) {
        let _ = self.bus.send_verb(HdaVerb::cmd4(
            self.addr,
            REALTEK_COEF_NID,
            VERB4_SET_COEF_INDEX,
            index,
        ));
        let Some(raw) = self.bus.send_verb(HdaVerb::cmd4(
            self.addr,
            REALTEK_COEF_NID,
            VERB4_GET_PROC_COEF,
            0x0000,
        )) else {
            return;
        };
        let cur = raw as u16;
        let next = (cur & !mask) | (value & mask);
        let _ = self.bus.send_verb(HdaVerb::cmd4(
            self.addr,
            REALTEK_COEF_NID,
            VERB4_SET_COEF_INDEX,
            index,
        ));
        let _ = self.bus.send_verb(HdaVerb::cmd4(
            self.addr,
            REALTEK_COEF_NID,
            VERB4_SET_PROC_COEF,
            next,
        ));
    }

    /// Applies Realtek ALC286/ALC288/ALC298 `COEF 0x10` bit-9 clear and auxiliary pin power/EAPD
    /// setup matching the verified Linux `ftrace` verb log for Surface Pro 3 (`0000:00:1b.0:0`):
    /// - `COEF 0x10` bit 9 cleared (the ONLY COEF the Linux unbind/bind trace modifies on ALC288).
    /// - `Pin 0x17` (`EAPD = 0x02`) alongside `Pin 0x14` (`EAPD = 0x02`).
    /// - Combo-jack mic `Pin 0x18` (`D0`, `IN | VREF_80`, `Unsol 0x82`) and `Pin 0x21` (`Unsol 0x81`).
    fn apply_vendor_coefs(&mut self, vendor_id: u32) {
        if !matches!(vendor_id, 0x10EC_0286 | 0x10EC_0288 | 0x10EC_0298) {
            return;
        }
        self.update_realtek_coef(0x0010, 1 << 9, 0x0000);
        if vendor_id == 0x10EC_0288 {
            self.power_d0(0x17);
            let _ = self.cmd12(0x17, VERB_SET_EAPD_BTL, 0x02);
            self.power_d0(0x18);
            let _ = self.cmd12(0x18, VERB_SET_PIN_WIDGET_CTRL, 0x24);
            let _ = self.cmd12(0x18, VERB_SET_UNSOLICITED_ENABLE, 0x82);
            self.power_d0(0x21);
            let _ = self.cmd12(0x21, VERB_SET_UNSOLICITED_ENABLE, 0x81);
        }
    }

    fn find_afg(&mut self, start: u8, count: u8) -> Option<u8> {
        for i in 0..count {
            let nid = start.checked_add(i)?;
            if self
                .param(nid, PARAM_FUNCTION_GROUP_TYPE)
                .is_some_and(|fg| (fg & 0xFF) as u8 == FG_TYPE_AUDIO)
            {
                return Some(nid);
            }
        }
        None
    }

    fn scan_widgets(&mut self, afg_nid: u8) -> Option<WidgetTable> {
        let sub = self.param(afg_nid, PARAM_SUBORDINATE_NODE_COUNT)?;
        let start = ((sub >> 16) & 0xFF) as u8;
        let count = ((sub & 0xFF) as usize).min(MAX_WIDGETS);
        if count == 0 {
            return None;
        }
        let mut items = [WidgetInfo::default(); MAX_WIDGETS];
        let mut len = 0usize;
        for idx in 0..count {
            let Some(nid) = start.checked_add(idx as u8) else {
                break;
            };
            let Some(raw_cap) = self.param(nid, PARAM_AUDIO_WIDGET_CAP) else {
                continue;
            };
            let probe = WidgetInfo::new(nid, raw_cap, [0; MAX_CONNS], 0);
            let (conns, conn_count) = if probe.has_conn_list()
                && matches!(
                    probe.kind(),
                    WIDGET_PIN_COMPLEX | WIDGET_AUDIO_MIXER | WIDGET_AUDIO_SELECTOR
                ) {
                self.read_connections(nid)
            } else {
                ([0; MAX_CONNS], 0)
            };
            items[len] = WidgetInfo::new(nid, raw_cap, conns, conn_count);
            len += 1;
        }
        Some(WidgetTable { items, len })
    }

    fn read_connections(&mut self, nid: u8) -> ([u8; MAX_CONNS], u8) {
        let mut conns = [0u8; MAX_CONNS];
        let mut count = 0u8;
        let Some(raw_len) = self.param(nid, PARAM_CONN_LIST_LEN) else {
            return (conns, 0);
        };
        let long_form = (raw_len & 0x80) != 0;
        let total = ((raw_len & 0x7F) as usize).min(MAX_CONNS);
        let step = if long_form { 2 } else { 4 };
        let mut idx = 0usize;
        while idx < total {
            let Some(entry) = self.cmd12(nid, VERB_GET_CONN_LIST_ENTRY, idx as u8) else {
                break;
            };
            for lane in 0..step {
                if idx + lane >= total {
                    break;
                }
                let raw_nid = if long_form {
                    ((entry >> (lane * 16)) & 0x7FFF) as u8
                } else {
                    ((entry >> (lane * 8)) & 0x7F) as u8
                };
                if raw_nid != 0 && usize::from(count) < MAX_CONNS {
                    conns[usize::from(count)] = raw_nid;
                    count += 1;
                }
            }
            idx += step;
        }
        (conns, count)
    }

    fn configure_dac(&mut self, table: &WidgetTable, dac_nid: u8, afg_amp: u32) {
        self.power_d0(dac_nid);
        let _ = self.cmd12(dac_nid, VERB_SET_STREAM_CHANNEL, OUTPUT_STREAM_TAG << 4);
        let _ = self.bus.send_verb(HdaVerb::cmd4(
            self.addr,
            dac_nid,
            VERB4_SET_CONVERTER_FORMAT,
            HDA_FMT_48KHZ_16BIT_STEREO,
        ));
        if let Some(dac) = table.find(dac_nid) {
            if dac.has_out_amp() {
                let gain = self.output_gain(dac, afg_amp);
                let _ = self
                    .bus
                    .send_verb(HdaVerb::unmute_output_amp(self.addr, dac_nid, gain));
            }
        }
    }

    fn configure_mid(&mut self, table: &WidgetTable, mid_nid: u8, conn_idx: u8, afg_amp: u32) {
        self.power_d0(mid_nid);
        let Some(mid) = table.find(mid_nid) else {
            return;
        };
        if mid.kind() == WIDGET_AUDIO_SELECTOR && mid.conn_count > 1 {
            let _ = self.cmd12(mid_nid, VERB_SET_CONNECT_SEL, conn_idx);
        }
        if mid.has_in_amp() {
            let _ = self
                .bus
                .send_verb(HdaVerb::unmute_input_amp(self.addr, mid_nid, conn_idx, 0));
        }
        if mid.has_out_amp() {
            let gain = self.output_gain(mid, afg_amp);
            let _ = self
                .bus
                .send_verb(HdaVerb::unmute_output_amp(self.addr, mid_nid, gain));
        }
    }

    fn enable_pin(&mut self, pin: &WidgetInfo, conn_idx: u8, pin_cap: u32, afg_amp: u32) {
        self.power_d0(pin.nid);
        if pin.conn_count > 1 {
            let _ = self.cmd12(pin.nid, VERB_SET_CONNECT_SEL, conn_idx);
        }
        if pin.has_out_amp() {
            let gain = self.output_gain(pin, afg_amp);
            let _ = self
                .bus
                .send_verb(HdaVerb::unmute_output_amp(self.addr, pin.nid, gain));
        }
        // Output Enable (bit 6), plus Headphone Amp (bit 7) only when PinCap advertises HP (bit 3).
        let pin_ctrl = if pin_cap == 0 || (pin_cap & (1 << 3)) != 0 {
            0xC0
        } else {
            0x40
        };
        let _ = self.cmd12(pin.nid, VERB_SET_PIN_WIDGET_CTRL, pin_ctrl);
        // External Amp Power Enable (EAPD bit 1) only when PinCap advertises EAPD (bit 16).
        if pin_cap == 0 || (pin_cap & (1 << 16)) != 0 {
            let _ = self.cmd12(pin.nid, VERB_SET_EAPD_BTL, 0x02);
        }
    }

    fn output_gain(&mut self, widget: &WidgetInfo, afg_amp: u32) -> u8 {
        let cap = if widget.amp_override() {
            self.param(widget.nid, PARAM_OUT_AMP_CAP).unwrap_or(afg_amp)
        } else {
            afg_amp
        };
        let num_steps = ((cap >> 8) & 0x7F) as u8;
        let zero_db = (cap & 0x7F) as u8;
        if zero_db > 0 && zero_db <= num_steps {
            zero_db
        } else {
            num_steps
        }
    }
}

/// Returns `true` for connected Line-Out (`0x0`), Speaker (`0x1`), or Headphone-Out (`0x2`) pins.
const fn is_usable_output_pin(config_default: u32) -> bool {
    let port_conn = (config_default >> 30) & 0x03;
    if port_conn == 0x01 {
        return false;
    }
    let default_dev = ((config_default >> 20) & 0x0F) as u8;
    matches!(default_dev, 0x00..=0x02)
}

/// Returns `true` for external jack outputs (e.g. 3.5 mm Headphones / Line-Out) vs fixed speakers.
const fn is_jack_output_pin(config_default: u32) -> bool {
    let port_conn = (config_default >> 30) & 0x03;
    let default_dev = ((config_default >> 20) & 0x0F) as u8;
    port_conn == 0x00 || default_dev == 0x02
}
