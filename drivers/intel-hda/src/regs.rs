//! Intel High Definition Audio (HDA 1.0a) MMIO register offsets, stream format words, and typed
//! [`HdaVerb`] codec command value objects.

/// Minimum Intel HDA MMIO register window size mapped from PCI `BAR0` (`16 KiB`).
pub const HDA_MMIO_SPAN: usize = 0x4000;

/// Global Capabilities (`GCAP`, 16-bit at `0x00`) + `VMIN` (`0x02`) + `VMAJ` (`0x03`).
pub const REG_GCAP_VER: usize = 0x00;
/// Global Control (`GCTL`, 32-bit): bit 0 = `CRST` (Controller Reset).
pub const REG_GCTL: usize = 0x08;
/// Wake Enable (`0x0C`, low 16) + State Change Status (`STATESTS`, `0x0E`, high 16).
pub const REG_WAKEEN_STATESTS: usize = 0x0C;
/// Interrupt Control (`INTCTL`, 32-bit).
pub const REG_INTCTL: usize = 0x20;
/// CORB Lower Base Address (`CORBLBASE`, 32-bit).
pub const REG_CORBLBASE: usize = 0x40;
/// CORB Upper Base Address (`CORBUBASE`, 32-bit).
pub const REG_CORBUBASE: usize = 0x44;
/// CORB Write Pointer (`0x48`, low 16) + CORB Read Pointer (`0x4A`, high 16).
pub const REG_CORBWP_RP: usize = 0x48;
/// CORB Control (`0x4C`), CORB Status (`0x4D`), CORB Size (`0x4E`).
pub const REG_CORBCTL_STS_SIZE: usize = 0x4C;
/// RIRB Lower Base Address (`RIRBLBASE`, 32-bit).
pub const REG_RIRBLBASE: usize = 0x50;
/// RIRB Upper Base Address (`RIRBUBASE`, 32-bit).
pub const REG_RIRBUBASE: usize = 0x54;
/// RIRB Write Pointer (`0x58`, low 16) + Response Interrupt Count (`0x5A`, high 16).
pub const REG_RIRBWP_RINTCNT: usize = 0x58;
/// RIRB Control (`0x5C`), RIRB Status (`0x5D`), RIRB Size (`0x5E`).
pub const REG_RIRBCTL_STS_SIZE: usize = 0x5C;
/// Immediate Command Write (`ICW`, 32-bit fallback when CORB is unimplemented).
pub const REG_ICW: usize = 0x60;
/// Immediate Response Read (`IRR`, 32-bit fallback).
pub const REG_IRR: usize = 0x64;
/// Immediate Command Status (`ICS`, low 16 bits at `0x68`).
pub const REG_ICS: usize = 0x68;

/// Base MMIO offset of Stream Descriptor 0 (`ISS` input streams first, then `OSS` output streams).
pub const REG_SD_BASE: usize = 0x80;
/// Stride in bytes between consecutive Stream Descriptors.
pub const REG_SD_STRIDE: usize = 0x20;

/// Stream Descriptor Control (`0x00..0x02`) + Status (`0x03`, RW1C high byte).
pub const SD_OFF_CTL_STS: usize = 0x00;
/// Stream Descriptor Link Position in Buffer (`SD_LPIB`, 32-bit byte offset).
pub const SD_OFF_LPIB: usize = 0x04;
/// Stream Descriptor Cyclic Buffer Length (`SD_CBL`, 32-bit byte length).
pub const SD_OFF_CBL: usize = 0x08;
/// Stream Descriptor Last Valid Index (`SD_LVI`, low 16 bits).
pub const SD_OFF_LVI: usize = 0x0C;
/// Stream Descriptor FIFO Size (`0x10`, low 16 RO) + Stream Format (`SD_FMT`, `0x12`, high 16).
pub const SD_OFF_FIFOS_FMT: usize = 0x10;
/// Stream Descriptor BDL Pointer Lower 32 bits (`SD_BDLPL`).
pub const SD_OFF_BDLPL: usize = 0x18;
/// Stream Descriptor BDL Pointer Upper 32 bits (`SD_BDLPU`).
pub const SD_OFF_BDLPU: usize = 0x1C;

/// `GCTL` bit 0: Controller Reset (`1` = operational, `0` = held in reset).
pub const GCTL_CRST: u32 = 1 << 0;
/// `CORBWP_RP` bit 31 (`CORBRP` bit 15): CORB Read Pointer Reset.
pub const CORBRP_RST: u32 = 1 << 31;
/// `CORBCTL` bit 1: CORB DMA Engine Run.
pub const CORBCTL_RUN: u32 = 1 << 1;
/// `RIRBWP_RINTCNT` bit 15: RIRB Write Pointer Reset.
pub const RIRBWP_RST: u32 = 1 << 15;
/// `RIRBCTL` bit 1: RIRB DMA Engine Enable.
pub const RIRBCTL_DMA_EN: u32 = 1 << 1;
/// `ICS` bit 0: Immediate Command Busy.
pub const ICS_ICB: u32 = 1 << 0;
/// `ICS` bit 1: Immediate Result Valid (RW1C).
pub const ICS_IRV: u32 = 1 << 1;

/// `SD_CTL` bit 0: Stream Reset (`SRST`).
pub const SD_CTL_SRST: u32 = 1 << 0;
/// `SD_CTL` bit 1: Stream Run (`RUN`).
pub const SD_CTL_RUN: u32 = 1 << 1;
/// `SD_CTL` shift for 4-bit stream number (`STRM` = bits `20..24`).
pub const SD_CTL_STRM_SHIFT: u32 = 20;
/// `SD_STS` RW1C clear mask (`BCIS | FIFOE | DESE` = `0x1C` in byte 3).
pub const SD_STS_CLEAR_ALL: u32 = 0x1C << 24;

/// Universal HDA PCM stream format word: `48 kHz`, `16-bit signed PCM`, `2 channels (stereo)`.
pub const HDA_FMT_48KHZ_16BIT_STEREO: u16 = 0x0011;

/// Stream tag assigned to our primary output stream (`1..=15`; `0` is reserved).
pub const OUTPUT_STREAM_TAG: u8 = 1;

// Standard HDA Codec Verb IDs (12-bit verbs, shifted by 8).
pub const VERB_GET_PARAMETER: u32 = 0xF00;
pub const VERB_GET_CONN_LIST_ENTRY: u32 = 0xF02;
pub const VERB_GET_CONFIG_DEFAULT: u32 = 0xF1C;
pub const VERB_SET_CONNECT_SEL: u32 = 0x701;
pub const VERB_SET_POWER_STATE: u32 = 0x705;
pub const VERB_SET_STREAM_CHANNEL: u32 = 0x706;
pub const VERB_SET_PIN_WIDGET_CTRL: u32 = 0x707;
pub const VERB_SET_EAPD_BTL: u32 = 0x70C;

// Standard HDA Codec Verb IDs (4-bit verbs, shifted by 16).
pub const VERB4_SET_CONVERTER_FORMAT: u32 = 0x2;
pub const VERB4_SET_AMP_GAIN_MUTE: u32 = 0x3;

// Standard `GET_PARAMETER` IDs.
pub const PARAM_SUBORDINATE_NODE_COUNT: u8 = 0x04;
pub const PARAM_FUNCTION_GROUP_TYPE: u8 = 0x05;
pub const PARAM_AUDIO_WIDGET_CAP: u8 = 0x09;
pub const PARAM_CONN_LIST_LEN: u8 = 0x0E;
pub const PARAM_OUT_AMP_CAP: u8 = 0x12;

/// Function group type identifying an Audio Function Group (`AFG`).
pub const FG_TYPE_AUDIO: u8 = 0x01;

/// Widget type (`AUDIO_WIDGET_CAP[23:20]`): Audio Output Converter (DAC).
pub const WIDGET_AUDIO_OUTPUT: u8 = 0x0;
/// Widget type (`AUDIO_WIDGET_CAP[23:20]`): Audio Mixer.
pub const WIDGET_AUDIO_MIXER: u8 = 0x2;
/// Widget type (`AUDIO_WIDGET_CAP[23:20]`): Audio Selector.
pub const WIDGET_AUDIO_SELECTOR: u8 = 0x3;
/// Widget type (`AUDIO_WIDGET_CAP[23:20]`): Pin Complex.
pub const WIDGET_PIN_COMPLEX: u8 = 0x4;

/// Immutable encoded 32-bit Intel HDA codec command verb.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdaVerb(u32);

impl HdaVerb {
    /// Wraps a raw encoded 32-bit HDA verb word.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Encodes a 12-bit HDA codec command verb with an 8-bit payload.
    #[must_use]
    pub const fn cmd12(codec: u8, nid: u8, verb: u32, payload: u8) -> Self {
        Self(
            ((codec as u32 & 0x0F) << 28)
                | ((nid as u32) << 20)
                | ((verb & 0x0FFF) << 8)
                | (payload as u32),
        )
    }

    /// Encodes a 4-bit HDA codec command verb with a 16-bit payload.
    #[must_use]
    pub const fn cmd4(codec: u8, nid: u8, verb: u32, payload: u16) -> Self {
        Self(
            ((codec as u32 & 0x0F) << 28)
                | ((nid as u32) << 20)
                | ((verb & 0x0F) << 16)
                | (payload as u32),
        )
    }

    /// Encodes `SET_AMP_GAIN_MUTE` unmuting the output amplifier (both left & right) at `gain`.
    #[must_use]
    pub const fn unmute_output_amp(codec: u8, nid: u8, gain: u8) -> Self {
        Self::cmd4(
            codec,
            nid,
            VERB4_SET_AMP_GAIN_MUTE,
            0xB000 | ((gain & 0x7F) as u16),
        )
    }

    /// Encodes `SET_AMP_GAIN_MUTE` unmuting input amplifier `index` (left & right) at `gain`.
    #[must_use]
    pub const fn unmute_input_amp(codec: u8, nid: u8, index: u8, gain: u8) -> Self {
        let payload: u16 = 0x7000 | (((index & 0x0F) as u16) << 8) | ((gain & 0x7F) as u16);
        Self::cmd4(codec, nid, VERB4_SET_AMP_GAIN_MUTE, payload)
    }

    /// Raw 32-bit wire encoding written to CORB or `ICW`.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Decoded controller capabilities from `GCAP` (`0x00`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdaCapabilities {
    input_streams: u8,
    output_streams: u8,
    bidi_streams: u8,
    supports_64bit: bool,
}

impl HdaCapabilities {
    /// Parses `GCAP` from the raw 32-bit `REG_GCAP_VER` word.
    #[must_use]
    pub const fn from_gcap_reg(raw: u32) -> Self {
        let gcap = (raw & 0xFFFF) as u16;
        Self {
            input_streams: ((gcap >> 8) & 0x0F) as u8,
            output_streams: ((gcap >> 12) & 0x0F) as u8,
            bidi_streams: ((gcap >> 3) & 0x1F) as u8,
            supports_64bit: (gcap & 1) != 0,
        }
    }

    /// Number of input stream descriptors preceding output streams.
    #[must_use]
    pub const fn input_streams(self) -> u8 {
        self.input_streams
    }

    /// Number of dedicated output stream descriptors.
    #[must_use]
    pub const fn output_streams(self) -> u8 {
        self.output_streams
    }

    /// Number of bidirectional stream descriptors.
    #[must_use]
    pub const fn bidi_streams(self) -> u8 {
        self.bidi_streams
    }

    /// Whether the controller supports 64-bit DMA addresses.
    #[must_use]
    pub const fn supports_64bit(self) -> bool {
        self.supports_64bit
    }

    /// MMIO base offset of Output Stream Descriptor #0 (`0x80 + input_streams * 0x20`).
    #[must_use]
    pub const fn output_stream0_offset(self) -> usize {
        REG_SD_BASE + (self.input_streams as usize) * REG_SD_STRIDE
    }
}
