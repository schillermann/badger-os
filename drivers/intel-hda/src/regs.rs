//! Intel High Definition Audio (HDA 1.0a) MMIO register offsets, exact-width [`HdaMmio`]
//! contract, stream format words, and typed [`HdaVerb`] codec command value objects.

use badger_x86_64::BusFault;

/// Minimum Intel HDA MMIO register window size mapped from PCI `BAR0` (`16 KiB`).
pub const HDA_MMIO_SPAN: usize = 0x4000;

/// Exact MMIO access width required by Intel HDA 1.0a registers (`8`, `16`, or `32` bits).
///
/// Real Intel PCH HDA controllers (e.g. Lynx Point-LP `8086:9c20`) require width-accurate writes
/// for adjacent 8-bit and 16-bit registers (`CORBWP`/`CORBRP`, `CORBCTL`/`CORBSIZE`, `RIRBWP`/
/// `RINTCNT`, `SDnCTL`/`SDnSTS`, `SDnFIFOS`/`SDnFMT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MmioWidth {
    /// 8-bit MMIO access (1-byte aligned).
    U8,
    /// 16-bit MMIO access (2-byte aligned).
    U16,
    /// 32-bit MMIO access (4-byte aligned).
    U32,
}

impl MmioWidth {
    /// Access size in bytes (`1`, `2`, or `4`).
    #[must_use]
    pub const fn bytes(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::U16 => 2,
            Self::U32 => 4,
        }
    }
}

/// Hardware-blind exact-width MMIO contract for Intel HDA 1.0a controllers (strictly 2 methods).
pub trait HdaMmio {
    /// Reads an 8-, 16-, or 32-bit little-endian register at `offset` (zero-extended to `u32`).
    fn read(&self, offset: usize, width: MmioWidth) -> Result<u32, BusFault>;

    /// Writes the low 8, 16, or 32 bits of `value` to the register at `offset`.
    fn write(&mut self, offset: usize, width: MmioWidth, value: u32) -> Result<(), BusFault>;
}

/// Global Capabilities (`GCAP`, 16-bit at `0x00`).
pub const REG_GCAP: usize = 0x00;
/// Global Control (`GCTL`, 32-bit at `0x08`): bit 0 = `CRST` (Controller Reset).
pub const REG_GCTL: usize = 0x08;
/// Wake Enable (`WAKEEN`, 16-bit at `0x0C`).
pub const REG_WAKEEN: usize = 0x0C;
/// State Change Status (`STATESTS`, 16-bit RW1C at `0x0E`).
pub const REG_STATESTS: usize = 0x0E;
/// Interrupt Control (`INTCTL`, 32-bit at `0x20`).
pub const REG_INTCTL: usize = 0x20;
/// Stream Synchronization (`SSYNC`, 32-bit at `0x38`).
pub const REG_SSYNC: usize = 0x38;
/// CORB Lower Base Address (`CORBLBASE`, 32-bit at `0x40`).
pub const REG_CORBLBASE: usize = 0x40;
/// CORB Upper Base Address (`CORBUBASE`, 32-bit at `0x44`).
pub const REG_CORBUBASE: usize = 0x44;
/// CORB Write Pointer (`CORBWP`, 16-bit at `0x48`).
pub const REG_CORBWP: usize = 0x48;
/// CORB Read Pointer (`CORBRP`, 16-bit at `0x4A`).
pub const REG_CORBRP: usize = 0x4A;
/// CORB Control (`CORBCTL`, 8-bit at `0x4C`).
pub const REG_CORBCTL: usize = 0x4C;
/// CORB Status (`CORBSTS`, 8-bit RW1C at `0x4D`).
pub const REG_CORBSTS: usize = 0x4D;
/// CORB Size (`CORBSIZE`, 8-bit at `0x4E`).
pub const REG_CORBSIZE: usize = 0x4E;
/// RIRB Lower Base Address (`RIRBLBASE`, 32-bit at `0x50`).
pub const REG_RIRBLBASE: usize = 0x50;
/// RIRB Upper Base Address (`RIRBUBASE`, 32-bit at `0x54`).
pub const REG_RIRBUBASE: usize = 0x54;
/// RIRB Write Pointer (`RIRBWP`, 16-bit at `0x58`).
pub const REG_RIRBWP: usize = 0x58;
/// Response Interrupt Count (`RINTCNT`, 16-bit at `0x5A`).
pub const REG_RINTCNT: usize = 0x5A;
/// RIRB Control (`RIRBCTL`, 8-bit at `0x5C`).
pub const REG_RIRBCTL: usize = 0x5C;
/// RIRB Status (`RIRBSTS`, 8-bit RW1C at `0x5D`).
pub const REG_RIRBSTS: usize = 0x5D;
/// RIRB Size (`RIRBSIZE`, 8-bit at `0x5E`).
pub const REG_RIRBSIZE: usize = 0x5E;
/// Immediate Command Write (`ICW`, 32-bit at `0x60` fallback when CORB is unimplemented).
pub const REG_ICW: usize = 0x60;
/// Immediate Response Read (`IRR`, 32-bit at `0x64` fallback).
pub const REG_IRR: usize = 0x64;
/// Immediate Command Status (`ICS`, 16-bit at `0x68`).
pub const REG_ICS: usize = 0x68;
/// DMA Position Lower Base Address (`DPLBASE`, 32-bit at `0x70`).
pub const REG_DPLBASE: usize = 0x70;
/// DMA Position Upper Base Address (`DPUBASE`, 32-bit at `0x74`).
pub const REG_DPUBASE: usize = 0x74;

/// Base MMIO offset of Stream Descriptor 0 (`ISS` input streams first, then `OSS` output streams).
pub const REG_SD_BASE: usize = 0x80;
/// Stride in bytes between consecutive Stream Descriptors.
pub const REG_SD_STRIDE: usize = 0x20;

/// Stream Descriptor Control low byte (`SDnCTL[7:0]`, 8-bit at `sd + 0x00`: `SRST`, `RUN`, IRQs).
pub const SD_OFF_CTL_LO: usize = 0x00;
/// Stream Descriptor Control high byte (`SDnCTL[23:16]`, 8-bit at `sd + 0x02`: `STRM[7:4]`).
pub const SD_OFF_CTL_HI: usize = 0x02;
/// Stream Descriptor Status (`SDnSTS`, 8-bit RW1C at `sd + 0x03`).
pub const SD_OFF_STS: usize = 0x03;
/// Stream Descriptor Link Position in Buffer (`SDnLPIB`, 32-bit byte offset at `sd + 0x04`).
pub const SD_OFF_LPIB: usize = 0x04;
/// Stream Descriptor Cyclic Buffer Length (`SDnCBL`, 32-bit byte length at `sd + 0x08`).
pub const SD_OFF_CBL: usize = 0x08;
/// Stream Descriptor Last Valid Index (`SDnLVI`, 16-bit at `sd + 0x0C`).
pub const SD_OFF_LVI: usize = 0x0C;
/// Stream Descriptor Format (`SDnFMT`, 16-bit at `sd + 0x12`).
pub const SD_OFF_FMT: usize = 0x12;
/// Stream Descriptor BDL Pointer Lower 32 bits (`SDnBDLPL`, 32-bit at `sd + 0x18`).
pub const SD_OFF_BDLPL: usize = 0x18;
/// Stream Descriptor BDL Pointer Upper 32 bits (`SDnBDLPU`, 32-bit at `sd + 0x1C`).
pub const SD_OFF_BDLPU: usize = 0x1C;

/// `GCTL` bit 0: Controller Reset (`1` = operational, `0` = held in reset).
pub const GCTL_CRST: u32 = 1 << 0;
/// `GCTL` bit 8: Accept Unsolicited Response Enable (`UNSOL`, always set by Linux).
pub const GCTL_UNSOL: u32 = 1 << 8;
/// `CORBRP` bit 15: CORB Read Pointer Reset.
pub const CORBRP_RST: u32 = 1 << 15;
/// `CORBCTL` bit 1: CORB DMA Engine Run.
pub const CORBCTL_RUN: u32 = 1 << 1;
/// `CORBSTS` bit 0: CORB Memory Error Indication (RW1C).
pub const CORBSTS_CMEI: u32 = 1 << 0;
/// `RIRBWP` bit 15: RIRB Write Pointer Reset.
pub const RIRBWP_RST: u32 = 1 << 15;
/// `RIRBCTL` bit 1: RIRB DMA Engine Enable.
pub const RIRBCTL_DMA_EN: u32 = 1 << 1;
/// `RIRBSTS` RW1C mask (`RINTFL` bit 0 | `RIRBOIS` bit 2).
pub const RIRBSTS_CLEAR_ALL: u32 = 0x05;
/// `ICS` bit 0: Immediate Command Busy.
pub const ICS_ICB: u32 = 1 << 0;
/// `ICS` bit 1: Immediate Result Valid (RW1C).
pub const ICS_IRV: u32 = 1 << 1;

/// `SDnCTL[7:0]` bit 0: Stream Reset (`SRST`).
pub const SD_CTL_SRST: u32 = 1 << 0;
/// `SDnCTL[7:0]` bit 1: Stream Run (`RUN`).
pub const SD_CTL_RUN: u32 = 1 << 1;
/// `SDnCTL[23:16]` shift for 4-bit stream tag (`STRM` = bits `7:4` of byte `0x02`).
pub const SD_CTL_HI_STRM_SHIFT: u32 = 4;
/// `SDnSTS` RW1C clear mask (`BCIS | FIFOE | DESE` = `0x1C`).
pub const SD_STS_CLEAR_ALL: u32 = 0x1C;

/// Universal HDA PCM stream format word: `48 kHz`, `16-bit signed PCM`, `2 channels (stereo)`.
pub const HDA_FMT_48KHZ_16BIT_STEREO: u16 = 0x0011;

/// Stream tag assigned to our primary output stream (`1..=15`; `0` is reserved).
pub const OUTPUT_STREAM_TAG: u8 = 1;

// Standard HDA Codec Verb IDs (12-bit verbs, shifted by 8).
pub const VERB_GET_PARAMETER: u32 = 0xF00;
pub const VERB_GET_CONNECT_SEL: u32 = 0xF01;
pub const VERB_GET_CONN_LIST_ENTRY: u32 = 0xF02;
pub const VERB_GET_POWER_STATE: u32 = 0xF05;
pub const VERB_GET_STREAM_CHANNEL: u32 = 0xF06;
pub const VERB_GET_PIN_WIDGET_CTRL: u32 = 0xF07;
pub const VERB_GET_PIN_SENSE: u32 = 0xF09;
pub const VERB_GET_CONFIG_DEFAULT: u32 = 0xF1C;

/// `GET_PIN_SENSE` bit 31: Jack Presence Detect (`1` = plugged in, `0` = unplugged).
pub const PIN_SENSE_PRESENCE: u32 = 1 << 31;
pub const VERB_SET_CONNECT_SEL: u32 = 0x701;
pub const VERB_SET_POWER_STATE: u32 = 0x705;
pub const VERB_SET_STREAM_CHANNEL: u32 = 0x706;
pub const VERB_SET_PIN_WIDGET_CTRL: u32 = 0x707;
pub const VERB_SET_UNSOLICITED_ENABLE: u32 = 0x708;
pub const VERB_SET_EAPD_BTL: u32 = 0x70C;

// Standard HDA Codec Verb IDs (4-bit verbs, shifted by 16).
pub const VERB4_SET_CONVERTER_FORMAT: u32 = 0x2;
pub const VERB4_SET_AMP_GAIN_MUTE: u32 = 0x3;
pub const VERB4_SET_PROC_COEF: u32 = 0x4;
pub const VERB4_SET_COEF_INDEX: u32 = 0x5;
pub const VERB4_GET_CONVERTER_FORMAT: u32 = 0xA;
pub const VERB4_GET_AMP_GAIN_MUTE: u32 = 0xB;
pub const VERB4_GET_PROC_COEF: u32 = 0xC;

/// Realtek ALC269/ALC288/ALC298 Vendor-Defined Processing/COEF widget NID (`0x20`).
pub const REALTEK_COEF_NID: u8 = 0x20;

// Standard `GET_PARAMETER` IDs.
pub const PARAM_VENDOR_ID: u8 = 0x00;
pub const PARAM_SUBORDINATE_NODE_COUNT: u8 = 0x04;
pub const PARAM_FUNCTION_GROUP_TYPE: u8 = 0x05;
pub const PARAM_AUDIO_WIDGET_CAP: u8 = 0x09;
pub const PARAM_PIN_CAP: u8 = 0x0C;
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

    /// Encodes `SET_AMP_GAIN_MUTE` unmuting only the right output amplifier channel at `gain`.
    #[must_use]
    pub const fn unmute_output_amp_right(codec: u8, nid: u8, gain: u8) -> Self {
        Self::cmd4(
            codec,
            nid,
            VERB4_SET_AMP_GAIN_MUTE,
            0x9000 | ((gain & 0x7F) as u16),
        )
    }

    /// Encodes `SET_AMP_GAIN_MUTE` unmuting only the left output amplifier channel at `gain`.
    #[must_use]
    pub const fn unmute_output_amp_left(codec: u8, nid: u8, gain: u8) -> Self {
        Self::cmd4(
            codec,
            nid,
            VERB4_SET_AMP_GAIN_MUTE,
            0xA000 | ((gain & 0x7F) as u16),
        )
    }

    /// Encodes `SET_AMP_GAIN_MUTE` muting the output amplifier (both left & right).
    #[must_use]
    pub const fn mute_output_amp(codec: u8, nid: u8) -> Self {
        Self::cmd4(codec, nid, VERB4_SET_AMP_GAIN_MUTE, 0xB080)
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
    /// Parses `GCAP` from the raw 16-bit `REG_GCAP` register.
    #[must_use]
    pub const fn from_gcap(gcap: u16) -> Self {
        Self {
            input_streams: ((gcap >> 8) & 0x0F) as u8,
            output_streams: ((gcap >> 12) & 0x0F) as u8,
            bidi_streams: ((gcap >> 3) & 0x1F) as u8,
            supports_64bit: (gcap & 1) != 0,
        }
    }

    /// Parses `GCAP` from the low 16 bits of a 32-bit `0x00` read.
    #[must_use]
    pub const fn from_gcap_reg(raw: u32) -> Self {
        Self::from_gcap((raw & 0xFFFF) as u16)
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
