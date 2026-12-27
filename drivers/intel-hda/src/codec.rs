//! Intel HDA codec topology discovery and output path configuration (AFG → DAC → Mixer → Pin).

use crate::regs::{
    HdaVerb, FG_TYPE_AUDIO, HDA_FMT_48KHZ_16BIT_STEREO, OUTPUT_STREAM_TAG, PARAM_AUDIO_WIDGET_CAP,
    PARAM_CONN_LIST_LEN, PARAM_FUNCTION_GROUP_TYPE, PARAM_OUT_AMP_CAP,
    PARAM_SUBORDINATE_NODE_COUNT, VERB4_SET_CONVERTER_FORMAT, VERB_GET_CONFIG_DEFAULT,
    VERB_GET_CONN_LIST_ENTRY, VERB_GET_PARAMETER, VERB_SET_CONNECT_SEL, VERB_SET_EAPD_BTL,
    VERB_SET_PIN_WIDGET_CTRL, VERB_SET_POWER_STATE, VERB_SET_STREAM_CHANNEL, WIDGET_AUDIO_MIXER,
    WIDGET_AUDIO_OUTPUT, WIDGET_AUDIO_SELECTOR, WIDGET_PIN_COMPLEX,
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

/// Summary of the configured HDA audio output path discovered on a codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfiguredOutput {
    codec_addr: u8,
    afg_nid: u8,
    dac_nid: u8,
    pin_count: u8,
}

impl ConfiguredOutput {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(codec_addr: u8, afg_nid: u8, dac_nid: u8, pin_count: u8) -> Self {
        Self {
            codec_addr,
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

    fn trace_to_dac(&self, pin: &WidgetInfo) -> Option<OutputPath> {
        // 1-hop direct connection Pin -> DAC.
        for (i, &target) in pin.connections().iter().enumerate() {
            if self
                .find(target)
                .is_some_and(|w| w.kind() == WIDGET_AUDIO_OUTPUT)
            {
                return Some(OutputPath {
                    dac_nid: target,
                    mid_nid: None,
                    pin_conn_idx: i as u8,
                    mid_conn_idx: 0,
                });
            }
        }
        // 2-hop connection Pin -> Mixer/Selector -> DAC.
        for (i, &mid_nid) in pin.connections().iter().enumerate() {
            let Some(mid) = self.find(mid_nid) else {
                continue;
            };
            if matches!(mid.kind(), WIDGET_AUDIO_MIXER | WIDGET_AUDIO_SELECTOR) {
                for (j, &dac_nid) in mid.connections().iter().enumerate() {
                    if self
                        .find(dac_nid)
                        .is_some_and(|w| w.kind() == WIDGET_AUDIO_OUTPUT)
                    {
                        return Some(OutputPath {
                            dac_nid,
                            mid_nid: Some(mid_nid),
                            pin_conn_idx: i as u8,
                            mid_conn_idx: j as u8,
                        });
                    }
                }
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
        let root_nodes = self.param(0, PARAM_SUBORDINATE_NODE_COUNT)?;
        let fg_start = ((root_nodes >> 16) & 0xFF) as u8;
        let fg_count = (root_nodes & 0xFF) as u8;
        let afg_nid = self.find_afg(fg_start, fg_count)?;

        self.power_d0(afg_nid);
        let afg_amp = self.param(afg_nid, PARAM_OUT_AMP_CAP).unwrap_or(0);
        let table = self.scan_widgets(afg_nid)?;

        let mut primary_dac = None;
        let mut enabled_pins = 0u8;

        for pin in table.iter().filter(|w| w.kind() == WIDGET_PIN_COMPLEX) {
            let cfg = self.cmd12(pin.nid, VERB_GET_CONFIG_DEFAULT, 0).unwrap_or(0);
            if !is_usable_output_pin(cfg) {
                continue;
            }
            let Some(path) = table.trace_to_dac(pin) else {
                continue;
            };
            self.configure_dac(&table, path.dac_nid, afg_amp);
            if primary_dac.is_none() {
                primary_dac = Some(path.dac_nid);
            }
            if let Some(mid_nid) = path.mid_nid {
                self.configure_mid(&table, mid_nid, path.mid_conn_idx, afg_amp);
            }
            self.enable_pin(pin, path.pin_conn_idx, afg_amp);
            enabled_pins = enabled_pins.saturating_add(1);
        }

        if enabled_pins == 0 {
            let dac = table.iter().find(|w| w.kind() == WIDGET_AUDIO_OUTPUT)?;
            self.configure_dac(&table, dac.nid, afg_amp);
            return Some(ConfiguredOutput::new(self.addr, afg_nid, dac.nid, 0));
        }

        Some(ConfiguredOutput::new(
            self.addr,
            afg_nid,
            primary_dac?,
            enabled_pins,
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

    fn enable_pin(&mut self, pin: &WidgetInfo, conn_idx: u8, afg_amp: u32) {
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
        // Output Enable (bit 6) + Headphone Amp (bit 7) + External Amp Power Enable (EAPD bit 1).
        let _ = self.cmd12(pin.nid, VERB_SET_PIN_WIDGET_CTRL, 0xC0);
        let _ = self.cmd12(pin.nid, VERB_SET_EAPD_BTL, 0x02);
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
